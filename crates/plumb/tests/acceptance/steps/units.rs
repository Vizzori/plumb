//! The scenarios tests/levels.toml runs at unit level: LEARN-GATE's two replay verdicts and
//! LEARN-MISSED. They call Tuning's domain policies directly; see the reasons in the map.

use cucumber::{given, then, when};
use plumb::tuning::domain::gate::{
    GateDecision, GateParameters, KnownOutcome, ReplayComparison, ReplayGate, ReplayedFinding,
    ReplayedRequest, Severity,
};
use plumb::tuning::domain::sample::{
    ReplaySample, ReportedMiss, ReturnedLocation, SampleParameters, StoredRequest, missed,
};

use crate::world::PlumbWorld;

#[derive(Default)]
struct GateCase {
    comparison: ReplayComparison,
    decision: Option<GateDecision>,
}

#[derive(Default)]
struct MissCase {
    stored: Vec<StoredRequest>,
    misses: Vec<ReportedMiss>,
}

/// The documented defaults of `learning` in the contract's Parameters.
fn defaults() -> GateParameters {
    GateParameters {
        dismissed_weight: 0.5,
        missed_weight: 2.0,
        min_improvement: 1.0,
        protect_severity: Severity::High,
        bootstrap_resamples: 1000,
        seed: 7,
    }
}

fn finding(id: &str, severity: Severity, outcome: KnownOutcome) -> ReplayedFinding {
    ReplayedFinding {
        id: id.into(),
        severity,
        outcome,
    }
}

fn gate_case(world: &mut PlumbWorld) -> &mut GateCase {
    world
        .unit
        .as_mut()
        .and_then(|u| u.downcast_mut::<GateCase>())
        .expect("no gate case in this scenario")
}

#[given(
    "a candidate configuration that, on stored requests, returns the same addressed findings as the active one and four more that were dismissed"
)]
async fn adds_noise(world: &mut PlumbWorld) {
    let mut case = GateCase::default();
    for i in 0..5 {
        let addressed = finding(
            &format!("addressed-{i}"),
            Severity::High,
            KnownOutcome::ConfirmedAddressed,
        );
        let mut candidate = vec![addressed.clone()];
        if i < 4 {
            candidate.push(finding(
                &format!("dismissed-{i}"),
                Severity::Medium,
                KnownOutcome::Dismissed,
            ));
        }
        case.comparison.requests.push(ReplayedRequest {
            request: format!("request-{i}"),
            active: vec![addressed],
            candidate,
            missed_by_active: vec![],
            missed_by_candidate: vec![],
        });
    }
    world.unit = Some(Box::new(case));
}

#[given(
    "a candidate configuration that, on the replay sample, adds five confirmed addressed findings and one dismissed finding, loses no high or critical finding and adds no miss"
)]
async fn worth_making(world: &mut PlumbWorld) {
    let mut case = GateCase::default();
    for i in 0..5 {
        let kept = finding(
            &format!("kept-{i}"),
            Severity::High,
            KnownOutcome::ConfirmedAddressed,
        );
        let mut candidate = vec![
            kept.clone(),
            finding(
                &format!("new-{i}"),
                Severity::Medium,
                KnownOutcome::ConfirmedAddressed,
            ),
        ];
        if i == 0 {
            candidate.push(finding("noise-0", Severity::Low, KnownOutcome::Dismissed));
        }
        case.comparison.requests.push(ReplayedRequest {
            request: format!("request-{i}"),
            active: vec![kept],
            candidate,
            missed_by_active: vec![],
            missed_by_candidate: vec![],
        });
    }
    world.unit = Some(Box::new(case));
}

/// "When the replay finishes", for the unit-level scenarios (learning.rs routes it here).
pub fn replay_finishes(world: &mut PlumbWorld) {
    let case = gate_case(world);
    case.decision = Some(ReplayGate::decide(&defaults(), &case.comparison));
}

#[when("the replay finishes and the gain holds across the bootstrap")]
async fn replay_with_bootstrap(world: &mut PlumbWorld) {
    replay_finishes(world);
    let decision = gate_case(world).decision.clone().expect("decision");
    assert!(
        decision.gain_lower_bound > 0.0,
        "the gain does not hold across the bootstrap: {decision:?}"
    );
}

#[then("the active configuration stays in use")]
async fn active_stays(world: &mut PlumbWorld) {
    let decision = gate_case(world).decision.clone().expect("decision");
    assert!(
        !decision.adopt,
        "a candidate that only adds dismissed findings was adopted: {decision:?}"
    );
}

#[then("the replay result names the four extra findings")]
async fn names_extra(world: &mut PlumbWorld) {
    let decision = gate_case(world).decision.clone().expect("decision");
    let mut extra = decision.extra_findings.clone();
    extra.sort();
    assert_eq!(
        extra,
        vec!["dismissed-0", "dismissed-1", "dismissed-2", "dismissed-3"],
        "{decision:?}"
    );
}

#[then("the candidate becomes the active configuration")]
async fn candidate_adopted(world: &mut PlumbWorld) {
    let decision = gate_case(world).decision.clone().expect("decision");
    assert!(decision.adopt, "{decision:?}");
    assert!(
        (decision.utility_gain - 4.5).abs() < 1e-9,
        "utility gain is 5 addressed - 0.5 x 1 dismissed = 4.5: {decision:?}"
    );
    assert!(decision.lost_findings.is_empty(), "{decision:?}");
}

// --- LEARN-MISSED

#[given("a merged change that plumb reviewed without findings")]
async fn merged_without_findings(world: &mut PlumbWorld) {
    let mut case = MissCase::default();
    for i in 0..400 {
        case.stored.push(StoredRequest {
            request: format!("request-{i}"),
            change: format!("change-{i}"),
            category: if i % 2 == 0 {
                "correctness".into()
            } else {
                "security".into()
            },
            changed_lines: 10 + i,
            closed: true,
        });
    }
    case.stored.push(StoredRequest {
        request: "request-merged".into(),
        change: "change-merged".into(),
        category: "none".into(),
        changed_lines: 12,
        closed: true,
    });
    world.unit = Some(Box::new(case));
}

#[when("a maintainer reports a defect in it that plumb did not return")]
async fn reports_defect(world: &mut PlumbWorld) {
    let case = world
        .unit
        .as_mut()
        .and_then(|u| u.downcast_mut::<MissCase>())
        .expect("case");
    case.misses.push(ReportedMiss {
        id: "miss-1".into(),
        request: "request-merged".into(),
        path: "src/merged.rs".into(),
        start_line: 10,
        end_line: 12,
    });
}

#[then("the next replay includes that change")]
async fn replay_includes(world: &mut PlumbWorld) {
    let case = world
        .unit
        .as_ref()
        .and_then(|u| u.downcast_ref::<MissCase>())
        .expect("case");
    let sample = ReplaySample::draw(
        &SampleParameters { size: 300, seed: 7 },
        &case.stored,
        &case.misses,
    );
    assert!(
        sample.requests.contains(&"request-merged".to_string()),
        "the sample of {} requests leaves out the reported miss",
        sample.requests.len()
    );
    assert!(
        (300..=301).contains(&sample.requests.len()),
        "the sample has {} requests, not the configured 300 plus the miss",
        sample.requests.len()
    );
}

#[then("counts the defect as missed for every configuration that does not find it")]
async fn counts_missed(world: &mut PlumbWorld) {
    let case = world
        .unit
        .as_ref()
        .and_then(|u| u.downcast_ref::<MissCase>())
        .expect("case");
    let elsewhere = vec![ReturnedLocation {
        request: "request-merged".into(),
        path: "src/other.rs".into(),
        start_line: 10,
        end_line: 12,
    }];
    assert_eq!(
        missed(&case.misses, &[]),
        vec!["miss-1"],
        "a configuration that returns nothing did not miss it"
    );
    assert_eq!(
        missed(&case.misses, &elsewhere),
        vec!["miss-1"],
        "a finding in another file counted as finding the defect"
    );
    let found = vec![ReturnedLocation {
        request: "request-merged".into(),
        path: "src/merged.rs".into(),
        start_line: 11,
        end_line: 11,
    }];
    assert!(
        missed(&case.misses, &found).is_empty(),
        "a configuration that finds the defect counted it as missed"
    );
}
