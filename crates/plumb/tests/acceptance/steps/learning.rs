//! DIALOG-REVERIFY, LEARN-OUTCOMES, LEARN-REPLIES, LEARN-METRIC, LEARN-RULE-CANDIDATES,
//! LEARN-RULE-VALIDATION, LEARN-RULE-LIFECYCLE, LEARN-RULE-EFFECTS, LEARN-GATE (activation),
//! and the architecture scenarios that run through learning: ARCH-REVERIFY-ONCE,
//! ARCH-LEARNING-PIPELINE, ARCH-REPLAY-ISOLATION, ARCH-PROJECT-ISOLATION.

use std::time::Duration;

use cucumber::{given, then, when};
use plumb_testkit::client::Body;
use reqwest::Method;
use serde_json::{Value, json};

use super::support::*;
use crate::change::{ChangeDraft, candidate, source};
use crate::model_script::{confirmed, refuted};
use crate::world::{A, B, PROJECTS, PlumbWorld};

const DTO_CLAIM: &str = "misses a null check in the DTO mapper";
const FALSE_POSITIVE: &str = "false positive: the mapper only ever sees validated input";
const MINOR: &str = "true, but not critical here";

async fn classify_replies(world: &mut PlumbWorld) {
    let script = world.script().await;
    script.reply_class(
        "false positive",
        json!({"class": "falsePositive", "argument": false}),
    );
    script.reply_class("not critical", json!({"class": "minor", "argument": false}));
}

fn status_of(rule: &Value) -> String {
    rule["status"].as_str().unwrap_or("").to_string()
}

/// Review changes under `dir` until the learned rule leaves shadow mode; return it.
async fn through_shadow(
    world: &mut PlumbWorld,
    project: usize,
    dir: &str,
    category: &str,
    claim: &str,
) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    let mut round = 0;
    loop {
        let rule = learned_rule(world, project, 60).await;
        let status = status_of(&rule);
        if !["candidate", "shadow"].contains(&status.as_str()) {
            return rule;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the learned rule never left shadow mode: {rule}"
        );
        round += 1;
        let change = format!(
            "{}-shadow-{round}-{}",
            PROJECTS[project],
            plumb_testkit::short_id()
        );
        let marker = format!("DEFECT-{change}");
        let (draft, _) = change_with_defect(
            world,
            &change,
            &format!("{dir}shadow_{round}.rs"),
            &marker,
            category,
            "medium",
            claim,
        )
        .await;
        world.change = Some(draft);
        world.review(project).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Review one change under `dir` with a finding of `claim`; return the result.
async fn review_matching(
    world: &mut PlumbWorld,
    project: usize,
    dir: &str,
    category: &str,
    claim: &str,
) -> Value {
    let change = format!("{}-probe-{}", PROJECTS[project], plumb_testkit::short_id());
    let marker = format!("DEFECT-{change}");
    let (draft, _) = change_with_defect(
        world,
        &change,
        &format!("{dir}probe.rs"),
        &marker,
        category,
        "medium",
        claim,
    )
    .await;
    world.change = Some(draft);
    let result = world.review(project).await;
    assert_completed(&result);
    result
}

async fn decide(world: &mut PlumbWorld, project: usize, rule: &str, decision: &str) -> Value {
    let key = Some(world.keys(project).maintainer);
    let path = format!("/v1/projects/{}/rules/{rule}/decision", PROJECTS[project]);
    world
        .call(
            "decideRule",
            Method::POST,
            &path,
            key,
            Body::Json(json!({"decision": decision, "reason": "reviewed"})),
        )
        .await
        .expect(&[200])
        .clone()
}

/// A finding that was returned, then fixed in the final revision of a merged change.
async fn addressed_finding(
    world: &mut PlumbWorld,
    project: usize,
    path: &str,
    severity: &str,
    claim: &str,
) -> String {
    let change = format!(
        "{}-addressed-{}",
        PROJECTS[project],
        plumb_testkit::short_id()
    );
    let marker = format!("DEFECT-{change}");
    let (draft, _) = change_with_defect(
        world,
        &change,
        path,
        &marker,
        "correctness",
        severity,
        claim,
    )
    .await;
    world.change = Some(draft.clone());
    let result = world.review(project).await;
    let id = with_claim(&result, claim)
        .first()
        .and_then(|f| f["id"].as_str().map(str::to_string))
        .expect("finding");
    world.change = Some(draft.next_revision("r2", &[(path, &source(60, &[]))]));
    world.review(project).await;
    world
        .feedback(project, vec![closed(&change, "r2", "merged")])
        .await
        .expect(&[202]);
    world
        .eventually(
            30,
            "the fixed finding was recorded as addressed",
            async |w| {
                (finding_status(w, project, &change, &id).await["status"] == "addressed")
                    .then_some(())
            },
        )
        .await;
    id
}

// --- DIALOG-REVERIFY

#[given("a finding about a missing null check")]
async fn missing_null_check(world: &mut PlumbWorld) {
    let (_, finding) = reviewed_finding(
        world,
        A,
        "c-dispute",
        "src/invoice.rs",
        "correctness",
        "misses a null check on the invoice's customer",
    )
    .await;
    world.note("finding", finding["id"].clone());
}

#[when("a maintainer replies that the value is validated in the caller and names the caller")]
async fn maintainer_disputes(world: &mut PlumbWorld) {
    let script = world.script().await;
    script.reply_class(
        "validated in the caller",
        json!({"class": "falsePositive", "argument": true}),
    );
    script.verdicts(
        "load_invoice",
        vec![refuted(
            "load_invoice rejects an invoice without a customer before this code runs",
        )],
    );
    let id = world.noted("finding").as_str().expect("id").to_string();
    let text = "The value is validated in the caller: load_invoice in src/billing/load.rs rejects an invoice without a customer.";
    world
        .feedback(A, vec![reply(&id, text, "m-1", "maintainer")])
        .await
        .expect(&[202]);
}

#[when("the second verification confirms it")]
async fn second_verification_confirms(world: &mut PlumbWorld) {
    let sluice = world.sluice().await;
    sluice
        .wait_for(
            Duration::from_secs(30),
            "a second verification that read the maintainer's argument",
            |rs| {
                rs.iter()
                    .any(|r| r.tool() == "plumb_verify" && r.contains("load_invoice"))
            },
        )
        .await;
}

#[then("the change's state shows the finding as withdrawn with a short explanation")]
async fn shown_withdrawn(world: &mut PlumbWorld) {
    let id = world.noted("finding").as_str().expect("id").to_string();
    let entry = world
        .eventually(30, "the finding was withdrawn", async |w| {
            let entry = finding_status(w, A, "c-dispute", &id).await;
            (entry["status"] == "withdrawn").then_some(entry)
        })
        .await;
    let follow_ups = entry["followUps"].as_array().cloned().unwrap_or_default();
    assert_eq!(follow_ups.len(), 1, "{entry}");
    assert_eq!(follow_ups[0]["kind"], "withdrawn", "{entry}");
    let message = follow_ups[0]["message"].as_str().unwrap_or("");
    assert!(
        !message.is_empty() && message.len() <= 500,
        "the explanation is missing or not short: {message:?}"
    );
}

// --- LEARN-OUTCOMES

#[given(regex = r"^a finding that points at lines (\d+) to (\d+) of a file$")]
async fn finding_at_lines(world: &mut PlumbWorld, start: u32, end: u32) {
    let lines: Vec<(u32, String)> = (start..=end)
        .map(|n| (n, format!("    let part_{n} = parse(raw)?; // SPAN-{n}")))
        .collect();
    let inserts: Vec<(u32, &str)> = lines.iter().map(|(n, t)| (*n, t.as_str())).collect();
    let head = source(60, &inserts);
    world.script().await.plant(
        &format!("SPAN-{start}"),
        candidate(
            "src/span.rs",
            (start, end),
            "correctness",
            "high",
            0.9,
            "parses the span without checking its length",
        ),
    );
    world.change =
        Some(ChangeDraft::new("c-span", "r1").modify("src/span.rs", &source(60, &[]), &head));
    let result = world.review(A).await;
    let finding = with_claim(&result, "without checking its length")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no finding: {result}"));
    world.note("finding", finding["id"].clone());
    world.note("head", json!(head));
    world.note("span", json!([start, end]));
}

#[when(
    "a later revision alters those lines, the review of the final revision no longer produces the finding, and the change is merged"
)]
async fn fixed_and_merged(world: &mut PlumbWorld) {
    let span = world.noted("span");
    let (start, end) = (
        span[0].as_u64().expect("s") as u32,
        span[1].as_u64().expect("e") as u32,
    );
    let fixed: Vec<(u32, String)> = (start..=end)
        .map(|n| (n, format!("    let part_{n} = parse_checked(raw, {n})?;")))
        .collect();
    let inserts: Vec<(u32, &str)> = fixed.iter().map(|(n, t)| (*n, t.as_str())).collect();
    let next = world
        .change
        .as_ref()
        .expect("change")
        .next_revision("r2", &[("src/span.rs", &source(60, &inserts))]);
    world.change = Some(next);
    let result = world.review(A).await;
    assert!(
        with_claim(&result, "without checking its length").is_empty(),
        "the final revision still produced the finding"
    );
    world
        .feedback(A, vec![closed("c-span", "r2", "merged")])
        .await
        .expect(&[202]);
}

#[when(
    "a later revision reformats the enclosing function and the review of the final revision still produces the finding"
)]
async fn reformatted_and_merged(world: &mut PlumbWorld) {
    let head = world.noted("head").as_str().expect("head").to_string();
    // Same code, other layout: indentation and blank lines around the span change.
    let reformatted = head
        .replace("    let part_", "        let part_")
        .replace("// unchanged line 39", "// unchanged line 39\n");
    // The proposer reports the finding where its code now is, as a model reading the file would.
    let span = world.noted("span");
    let length = span[1].as_u64().expect("e") as u32 - span[0].as_u64().expect("s") as u32;
    let marker = format!("SPAN-{}", span[0]);
    let start = crate::change::line_of(&reformatted, &marker);
    world.script().await.plant(
        &marker,
        candidate(
            "src/span.rs",
            (start, start + length),
            "correctness",
            "high",
            0.9,
            "parses the span without checking its length",
        ),
    );
    let next = world
        .change
        .as_ref()
        .expect("change")
        .next_revision("r2", &[("src/span.rs", &reformatted)]);
    world.change = Some(next);
    world.review(A).await;
    let state = world.change_state(A, "c-span").await;
    let id = world.noted("finding");
    assert!(
        state["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|f| f["finding"]["id"] == id),
        "{state}"
    );
    let proposed_again = world
        .env()
        .sluice
        .requests_for("plumb_propose")
        .iter()
        .filter(|r| r.contains("SPAN-"))
        .count()
        >= 2;
    assert!(
        proposed_again,
        "the review of the final revision did not produce the finding again"
    );
    world
        .feedback(A, vec![closed("c-span", "r2", "merged")])
        .await
        .expect(&[202]);
}

#[then("the finding's outcome is confirmed addressed")]
async fn outcome_addressed(world: &mut PlumbWorld) {
    let id = world.noted("finding").as_str().expect("id").to_string();
    world
        .eventually(30, "the outcome became confirmed addressed", async |w| {
            (finding_status(w, A, "c-span", &id).await["status"] == "addressed").then_some(())
        })
        .await;
}

#[then("the finding's outcome is touched, not confirmed addressed")]
async fn outcome_touched(world: &mut PlumbWorld) {
    let id = plumb::project::FindingId(world.noted("finding").as_str().expect("id").to_string());
    let ports = world.env().ports();
    let project = plumb::project::ProjectRef::new(crate::world::ORG, PROJECTS[A]);
    let record = world
        .eventually(30, "the outcome recorder recorded an outcome", async |_| {
            ports.outcomes.outcome(&project, &id).await.ok()
        })
        .await;
    assert_eq!(
        record.outcome,
        plumb::outcomes::OutcomeKind::Touched,
        "{record:?}"
    );
}

#[given("a returned security finding")]
async fn returned_security_finding(world: &mut PlumbWorld) {
    classify_replies(world).await;
    let head = source(
        60,
        &[
            (
                12,
                "    db.query(&format!(\"DELETE FROM t WHERE id = {}\", id)); // OUTSIDER-SEC",
            ),
            (30, "    let x = list[0]; // OUTSIDER-CONTROL"),
        ],
    );
    let script = world.script().await;
    script.plant(
        "OUTSIDER-SEC",
        candidate(
            "src/admin.rs",
            (12, 12),
            "security",
            "high",
            0.9,
            "builds a DELETE from the request id, which injects SQL",
        ),
    );
    script.plant(
        "OUTSIDER-CONTROL",
        candidate(
            "src/admin.rs",
            (30, 30),
            "correctness",
            "medium",
            0.8,
            "reads the first item of a list that can be empty",
        ),
    );
    let mut draft =
        ChangeDraft::new("c-outsider", "r1").modify("src/admin.rs", &source(60, &[]), &head);
    draft.author = Some(json!({"id": "ext-1", "role": "outside"}));
    world.change = Some(draft);
    let result = world.review(A).await;
    let sec = with_claim(&result, "injects SQL")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no security finding: {result}"));
    let control = with_claim(&result, "can be empty")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no control finding: {result}"));
    world.note("finding", sec["id"].clone());
    world.note("control", control["id"].clone());
}

#[when(
    "the change's author, whom the integrator reports as an outside contributor, replies that it is wrong"
)]
async fn outsider_replies(world: &mut PlumbWorld) {
    let (sec, control) = (world.noted("finding"), world.noted("control"));
    world
        .feedback(
            A,
            vec![
                reply(
                    sec.as_str().expect("id"),
                    "false positive, this is wrong",
                    "ext-1",
                    "outside",
                ),
                // The control: the same words from a maintainer do dismiss.
                reply(
                    control.as_str().expect("id"),
                    "false positive, the list is never empty",
                    "m-1",
                    "maintainer",
                ),
            ],
        )
        .await
        .expect(&[202]);
}

#[then("the finding's outcome is not dismissed")]
async fn not_dismissed(world: &mut PlumbWorld) {
    let control = world.noted("control").as_str().expect("id").to_string();
    world
        .eventually(
            30,
            "the maintainer's reply dismissed the control finding",
            async |w| {
                (finding_status(w, A, "c-outsider", &control).await["status"] == "dismissed")
                    .then_some(())
            },
        )
        .await;
    let sec = world.noted("finding").as_str().expect("id").to_string();
    let entry = finding_status(world, A, "c-outsider", &sec).await;
    assert_ne!(
        entry["status"], "dismissed",
        "an outside contributor dismissed a finding: {entry}"
    );
}

// --- LEARN-REPLIES

#[given("four replies classified true but minor to similar findings")]
async fn four_minor_replies(world: &mut PlumbWorld) {
    classify_replies(world).await;
    dismissed_findings(world, A, 4, "src/api/dto/", "correctness", DTO_CLAIM, MINOR).await;
}

#[when("plumb forms rule candidates")]
#[when("plumb forms a candidate from them")]
async fn forms_candidates(world: &mut PlumbWorld) {
    let rule = learned_rule(world, A, 60).await;
    world.note("rule", rule);
}

#[then("any candidate from them downgrades such findings")]
async fn downgrades(world: &mut PlumbWorld) {
    let rules = world.learned_rules(A).await;
    assert!(!rules.is_empty());
    assert!(
        rules.iter().all(|r| r["effect"] == "downgrade"),
        "a 'true but minor' reply produced a rule that does more than downgrade: {rules:?}"
    );
}

#[then("none withholds them")]
async fn none_withholds(world: &mut PlumbWorld) {
    let rules = world.learned_rules(A).await;
    assert!(rules.iter().all(|r| r["effect"] != "withhold"), "{rules:?}");
}

// --- LEARN-METRIC

#[given(
    regex = r"^(\d+) findings returned in the window, of which (\d+) were confirmed addressed$"
)]
async fn findings_in_window(world: &mut PlumbWorld, returned: usize, addressed: usize) {
    let per_change = 5;
    let script = world.script().await;
    let mut fixed = 0;
    for c in 0..returned.div_ceil(per_change) {
        let change = format!("c-metric-{c}");
        let mut lines = Vec::new();
        for k in 0..per_change {
            let marker = format!("METRIC-{c}-{k}-");
            let line = 5 + k as u32 * 8;
            script.plant(
                &marker,
                candidate(
                    "src/metric.rs",
                    (line, line),
                    "correctness",
                    "medium",
                    0.8,
                    &format!("metric defect {c}-{k}"),
                ),
            );
            lines.push((line, format!("    risky_{k}(); // {marker}")));
        }
        let inserts: Vec<(u32, &str)> = lines.iter().map(|(l, t)| (*l, t.as_str())).collect();
        let head = source(50, &inserts);
        let draft =
            ChangeDraft::new(&change, "r1").modify("src/metric.rs", &source(50, &[]), &head);
        world.change = Some(draft.clone());
        let result = world.review(A).await;
        assert_eq!(placed(&result).len(), per_change, "{result}");
        // Fix as many as still need fixing; leave the rest untouched in the final revision.
        let fix_here = (addressed - fixed).min(per_change);
        let kept: Vec<(u32, String)> = lines.iter().skip(fix_here).cloned().collect();
        let mut final_lines: Vec<(u32, &str)> =
            kept.iter().map(|(l, t)| (*l, t.as_str())).collect();
        final_lines.push((49, "    // final revision"));
        fixed += fix_here;
        world.change =
            Some(draft.next_revision("r2", &[("src/metric.rs", &source(50, &final_lines))]));
        world.review(A).await;
        world
            .feedback(A, vec![closed(&change, "r2", "merged")])
            .await
            .expect(&[202]);
    }
    world.note("expected", json!([returned, addressed]));
}

#[when("a maintainer reads the report")]
async fn reads_report(world: &mut PlumbWorld) {
    let expected = world.noted("expected");
    let returned = expected[0].as_i64().expect("n");
    let report = world
        .eventually(60, "the report counted every returned finding", async |w| {
            let key = Some(w.keys(A).maintainer);
            let path = format!("/v1/projects/{}/report", PROJECTS[A]);
            let report = w
                .call("getReport", Method::GET, &path, key, Body::None)
                .await
                .expect(&[200])
                .clone();
            let row = report["categories"]
                .as_array()?
                .iter()
                .find(|c| c["category"] == "correctness")?
                .clone();
            (row["returned"] == json!(returned)).then_some(report)
        })
        .await;
    world.note("report", report);
}

#[then(regex = r"^it shows (\d+)% confirmed addressed, from (\d+) of (\d+) findings$")]
async fn shows_share(world: &mut PlumbWorld, percent: f64, addressed: i64, returned: i64) {
    let report = world.noted("report");
    let row = report["categories"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["category"] == "correctness")
        .cloned()
        .expect("row");
    assert_eq!(row["addressed"], json!(addressed), "{row}");
    assert_eq!(row["returned"], json!(returned), "{row}");
    let share = row["addressedShare"].as_f64().unwrap_or(-1.0);
    assert!(
        (share - percent / 100.0).abs() < 0.005,
        "addressedShare is {share}, not {percent}%: {row}"
    );
}

// --- LEARN-RULE-CANDIDATES

#[given(
    regex = r"^three dismissed findings about null checks in DTO mappers under `([^`]+)`, from two maintainers$"
)]
async fn three_dto_dismissals(world: &mut PlumbWorld, dir: String) {
    classify_replies(world).await;
    // Outside the directory, a similar finding nobody dismissed: the candidate must not reach it.
    reviewed_finding(
        world,
        A,
        "c-domain-null",
        "src/domain/payee.rs",
        "correctness",
        DTO_CLAIM,
    )
    .await;
    dismissed_findings(world, A, 3, &dir, "correctness", DTO_CLAIM, FALSE_POSITIVE).await;
}

#[then(regex = r"^the candidate covers null checks in DTO mappers under `([^`]+)` only$")]
async fn candidate_narrow(world: &mut PlumbWorld, dir: String) {
    let rule = world.noted("rule");
    let paths = scope_paths(&rule);
    assert!(
        !paths.is_empty(),
        "the candidate has no path scope, so it covers the whole project: {rule}"
    );
    assert!(
        paths.iter().all(|p| p.starts_with(&dir)),
        "the candidate reaches outside {dir}: {paths:?}"
    );
    assert!(
        !paths.iter().any(|p| glob_matches(p, "src/domain/payee.rs")),
        "{paths:?}"
    );
    assert!(
        rule["description"]
            .as_str()
            .unwrap_or("")
            .to_lowercase()
            .contains("null"),
        "the candidate does not say it is about null checks: {rule}"
    );
}

// --- LEARN-RULE-VALIDATION

#[given(
    "a candidate that, on stored requests, would have withheld one finding that was later addressed with severity high"
)]
async fn candidate_hiding_addressed(world: &mut PlumbWorld) {
    classify_replies(world).await;
    addressed_finding(world, A, "src/api/dto/mapper_9.rs", "high", DTO_CLAIM).await;
    dismissed_findings(
        world,
        A,
        3,
        "src/api/dto/",
        "correctness",
        DTO_CLAIM,
        FALSE_POSITIVE,
    )
    .await;
}

#[when("the replay finishes")]
async fn replay_finishes(world: &mut PlumbWorld) {
    if world.unit.is_some() {
        super::units::replay_finishes(world);
        return;
    }
    let rule = world
        .eventually(90, "the candidate's replay finished", async |w| {
            w.learned_rules(A).await.into_iter().find(|r| {
                r["status"] == "rejected"
                    || r["provenance"]["replay"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty())
            })
        })
        .await;
    world.note("rule", rule);
}

#[then("the candidate is rejected or narrowed so that it no longer withholds that finding")]
async fn rejected_or_narrowed(world: &mut PlumbWorld) {
    let rule = world.noted("rule");
    let narrowed = !scope_paths(&rule).is_empty()
        && !scope_paths(&rule)
            .iter()
            .any(|p| glob_matches(p, "src/api/dto/mapper_9.rs"));
    assert!(
        rule["status"] == "rejected" || narrowed,
        "the candidate still withholds the addressed high-severity finding: {rule}"
    );
}

// --- LEARN-RULE-LIFECYCLE

#[given("the default, risk-based approval mode")]
async fn risk_based(world: &mut PlumbWorld) {
    classify_replies(world).await;
    world.config(A)["parameters"]["learning"] = json!({"shadowReviews": 1});
}

#[when("a rule that withholds findings completes shadow mode")]
async fn withholding_completes_shadow(world: &mut PlumbWorld) {
    dismissed_findings(
        world,
        A,
        3,
        "src/api/dto/",
        "correctness",
        DTO_CLAIM,
        FALSE_POSITIVE,
    )
    .await;
    let rule = through_shadow(world, A, "src/api/dto/", "correctness", DTO_CLAIM).await;
    assert_eq!(rule["effect"], "withhold", "{rule}");
    world.note("rule", rule);
}

#[then("the rule's status is awaiting decision")]
async fn awaiting_decision(world: &mut PlumbWorld) {
    let rule = world.noted("rule");
    assert_eq!(rule["status"], "awaitingDecision", "{rule}");
}

#[then("it withholds nothing until a maintainer accepts it")]
async fn withholds_nothing_until_accepted(world: &mut PlumbWorld) {
    let before = review_matching(world, A, "src/api/dto/", "correctness", DTO_CLAIM).await;
    assert_eq!(
        with_claim(&before, DTO_CLAIM).len(),
        1,
        "a rule awaiting a decision withheld a finding: {before}"
    );
    let id = world.noted("rule")["id"]
        .as_str()
        .expect("rule id")
        .to_string();
    let decided = decide(world, A, &id, "accept").await;
    assert_eq!(decided["status"], "active", "{decided}");
    let after = review_matching(world, A, "src/api/dto/", "correctness", DTO_CLAIM).await;
    assert!(
        with_claim(&after, DTO_CLAIM).is_empty(),
        "the accepted rule withholds nothing: {after}"
    );
    assert!(
        after["counts"]["withheldByRules"].as_i64().unwrap_or(0) >= 1,
        "{after}"
    );
}

#[when(regex = r"^a rule that only downgrades findings under `([^`]+)` completes shadow mode$")]
async fn downgrade_completes_shadow(world: &mut PlumbWorld, scope: String) {
    let dir = scope.trim_end_matches("**").to_string();
    dismissed_findings(world, A, 3, &dir, "correctness", DTO_CLAIM, MINOR).await;
    let rule = through_shadow(world, A, &dir, "correctness", DTO_CLAIM).await;
    assert_eq!(rule["effect"], "downgrade", "{rule}");
    assert!(
        scope_paths(&rule).iter().all(|p| p.starts_with(&dir)),
        "{rule}"
    );
    world.note("rule", rule);
}

#[then("the rule becomes active without a maintainer's decision")]
async fn active_by_itself(world: &mut PlumbWorld) {
    let rule = world.noted("rule");
    assert_eq!(rule["status"], "active", "{rule}");
}

// --- LEARN-RULE-EFFECTS

#[given("three dismissed findings about building SQL by string concatenation")]
async fn dismissed_sql(world: &mut PlumbWorld) {
    classify_replies(world).await;
    dismissed_findings(
        world,
        A,
        3,
        "src/repo/",
        "security",
        "builds SQL by string concatenation",
        FALSE_POSITIVE,
    )
    .await;
}

#[when("a later revision introduces the same pattern and verification confirms it")]
async fn same_pattern_again(world: &mut PlumbWorld) {
    // Give Tuning's scheduler several sweeps to learn whatever it would learn.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let script = world.script().await;
    script.verdicts("string concatenation", vec![confirmed(0.95)]);
    let (draft, _) = change_with_defect(
        world,
        "c-sql-again",
        "src/repo/mapper_7.rs",
        "SQL-AGAIN",
        "security",
        "high",
        "builds SQL by string concatenation",
    )
    .await;
    world.change = Some(draft);
    world.review(A).await;
}

// --- LEARN-GATE: A maintainer returns to an earlier configuration

#[given(regex = r"^configuration (\d+) is active and configuration (\d+) preceded it$")]
async fn configurations_registered(world: &mut PlumbWorld, active: i64, previous: i64) {
    let mut versions = Vec::new();
    for v in 1..=active {
        world.config(A)["parameters"]["review"] = json!({"maxInlineFindings": v});
        versions.push(world.register_config(A).await);
    }
    assert_eq!(
        versions[(previous - 1) as usize],
        previous,
        "configuration versions are numbered from 1: {versions:?}"
    );
    assert_eq!(*versions.last().expect("v"), active, "{versions:?}");
    let key = Some(world.keys(A).maintainer);
    let list = world
        .call(
            "listConfigurations",
            Method::GET,
            &format!("/v1/projects/{}/configurations", PROJECTS[A]),
            key,
            Body::None,
        )
        .await;
    let configurations = list.expect(&[200])["configurations"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let active_now: Vec<_> = configurations
        .iter()
        .filter(|c| c["active"] == true)
        .collect();
    assert_eq!(active_now.len(), 1, "{configurations:?}");
    assert_eq!(active_now[0]["version"], json!(active));
}

#[when(regex = r"^a maintainer makes configuration (\d+) active$")]
async fn activate(world: &mut PlumbWorld, version: i64) {
    let key = Some(world.keys(A).maintainer);
    let path = format!(
        "/v1/projects/{}/configurations/{version}/activate",
        PROJECTS[A]
    );
    let answer = world
        .call(
            "activateConfiguration",
            Method::POST,
            &path,
            key,
            Body::None,
        )
        .await;
    let body = answer.expect(&[200]);
    assert_eq!(body["version"], json!(version), "{body}");
    assert_eq!(body["active"], true, "{body}");
}

#[then(regex = r"^the next review runs under configuration (\d+)$")]
async fn next_review_under(world: &mut PlumbWorld, version: i64) {
    world.change = Some(ChangeDraft::new("c-after-activate", "r1").modify(
        "src/x.rs",
        &source(10, &[]),
        &source(10, &[(3, "    let y = 1;")]),
    ));
    let result = world.review(A).await;
    assert_eq!(result["configurationVersion"], json!(version), "{result}");
}

// --- ARCH-REVERIFY-ONCE

#[given("a finding the verifier already checked once more after a maintainer's dispute")]
async fn already_reverified(world: &mut PlumbWorld) {
    let script = world.script().await;
    script.reply_class(
        "dispute:",
        json!({"class": "falsePositive", "argument": true}),
    );
    let (_, finding) = reviewed_finding(
        world,
        A,
        "c-twice",
        "src/twice.rs",
        "correctness",
        "reads a stale cache entry after expiry",
    )
    .await;
    let id = finding["id"].as_str().expect("id").to_string();
    world
        .feedback(
            A,
            vec![reply(
                &id,
                "dispute: the first dispute, expiry is checked upstream",
                "m-1",
                "maintainer",
            )],
        )
        .await
        .expect(&[202]);
    let entry = world
        .eventually(30, "the first dispute got its follow-up", async |w| {
            let entry = finding_status(w, A, "c-twice", &id).await;
            entry["followUps"]
                .as_array()
                .is_some_and(|f| f.len() == 1)
                .then_some(entry)
        })
        .await;
    world.note("finding", json!(id));
    world.note("follow_ups", entry["followUps"].clone());
}

#[when(
    "the reply classifier asks the review port, through its review client, to verify it again after a second dispute"
)]
async fn second_dispute(world: &mut PlumbWorld) {
    let id = world.noted("finding").as_str().expect("id").to_string();
    world
        .feedback(
            A,
            vec![reply(
                &id,
                "dispute: the second dispute, really, expiry is checked",
                "m-2",
                "maintainer",
            )],
        )
        .await
        .expect(&[202]);
    let sluice = world.sluice().await;
    sluice
        .wait_for(
            Duration::from_secs(30),
            "the second dispute classified",
            |rs| {
                rs.iter()
                    .any(|r| r.tool() == "plumb_classify" && r.contains("second dispute"))
            },
        )
        .await;
    tokio::time::sleep(Duration::from_secs(3)).await;
}

#[then("the review port refuses the re-verification")]
async fn reverification_refused(world: &mut PlumbWorld) {
    let verify = world.env().sluice.requests_for("plumb_verify");
    let about: Vec<_> = verify
        .iter()
        .filter(|r| r.contains("stale cache entry"))
        .collect();
    assert_eq!(
        about.len(),
        2,
        "the finding was verified {} time(s): once on review and once per dispute is two",
        about.len()
    );
    assert!(
        !about.iter().any(|r| r.contains("second dispute")),
        "the second dispute reached the verifier"
    );
}

#[then("the finding keeps its first follow-up as its only one")]
async fn keeps_first_follow_up(world: &mut PlumbWorld) {
    let id = world.noted("finding").as_str().expect("id").to_string();
    let entry = finding_status(world, A, "c-twice", &id).await;
    assert_eq!(entry["followUps"], world.noted("follow_ups"), "{entry}");
}

// --- ARCH-LEARNING-PIPELINE

#[given("a candidate the rule miner formed from dismissals it read through its outcomes client")]
async fn mined_candidate(world: &mut PlumbWorld) {
    classify_replies(world).await;
    world
        .script()
        .await
        .critic(json!({"verdict": "reject", "reason": "broader than its evidence"}));
    dismissed_findings(
        world,
        A,
        3,
        "src/api/dto/",
        "correctness",
        DTO_CLAIM,
        FALSE_POSITIVE,
    )
    .await;
}

#[when("the rule critic rejects it as broader than its evidence")]
async fn critic_rejects(world: &mut PlumbWorld) {
    let rule = world
        .eventually(60, "the critic's rejection was recorded", async |w| {
            w.learned_rules(A)
                .await
                .into_iter()
                .find(|r| r["status"] == "rejected")
        })
        .await;
    assert!(
        !world.env().sluice.requests_for("plumb_critic").is_empty(),
        "the critic was never asked"
    );
    world.note("rule", rule);
}

#[then("the replayer is never asked to replay it")]
async fn never_replayed(world: &mut PlumbWorld) {
    tokio::time::sleep(Duration::from_secs(3)).await;
    let id = world.noted("rule")["id"].clone();
    let rule = world
        .learned_rules(A)
        .await
        .into_iter()
        .find(|r| r["id"] == id)
        .expect("rule");
    assert!(
        rule["provenance"]["replay"].is_null(),
        "a rejected candidate was replayed: {rule}"
    );
    assert_eq!(rule["status"], "rejected", "{rule}");
}

// --- ARCH-REPLAY-ISOLATION

#[given(
    regex = r"^the replayer reads (\d+) archived requests through its archive client and asks for replays under a candidate configuration through its review client$"
)]
async fn replayer_reads(world: &mut PlumbWorld, n: usize) {
    classify_replies(world).await;
    world.config(A)["parameters"]["learning"] = json!({"replaySample": n});
    let mut changes = Vec::new();
    for i in 0..n {
        let change = format!("c-archived-{i}");
        let (draft, _) = change_with_defect(
            world,
            &change,
            &format!("src/svc/file_{i}.rs"),
            &format!("ARCHIVED-{i}-"),
            "correctness",
            "medium",
            &format!("archived defect {i}"),
        )
        .await;
        world.change = Some(draft);
        world.review(A).await;
        changes.push(change);
    }
    let mut before = serde_json::Map::new();
    for change in &changes {
        let state = world.change_state(A, change).await;
        before.insert(change.clone(), state["findings"].clone());
    }
    world.note("before", Value::Object(before));
    dismissed_findings(
        world,
        A,
        3,
        "src/api/dto/",
        "correctness",
        DTO_CLAIM,
        FALSE_POSITIVE,
    )
    .await;
}

#[when("it hands the replay results to the promoter")]
async fn hands_to_promoter(world: &mut PlumbWorld) {
    let rule = world
        .eventually(
            180,
            "the promoter switched the candidate on its replay",
            async |w| {
                w.learned_rules(A).await.into_iter().find(|r| {
                    ["shadow", "awaitingDecision", "active"]
                        .contains(&r["status"].as_str().unwrap_or(""))
                        && r["provenance"]["replay"]
                            .as_str()
                            .is_some_and(|s| !s.is_empty())
                })
            },
        )
        .await;
    world.note("rule", rule);
}

#[then("no change's state shows a finding from the replay")]
async fn no_replay_findings(world: &mut PlumbWorld) {
    let before = world.noted("before");
    for (change, findings) in before.as_object().expect("map") {
        let state = world.change_state(A, change).await;
        assert_eq!(
            &state["findings"], findings,
            "the replay changed the state of {change}"
        );
    }
}

#[then("the promoter's switch request names the replay result it rests on")]
async fn switch_names_replay(world: &mut PlumbWorld) {
    let rule = world.noted("rule");
    assert!(
        rule["provenance"]["replay"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "{rule}"
    );
}

// --- ARCH-PROJECT-ISOLATION

fn value_object_claim() -> &'static str {
    "uses a bare String for the IBAN instead of a value object"
}

async fn value_objects(world: &mut PlumbWorld, project: usize) {
    let pack = json!({"rules": [], "conventions": [{"id": "domain-modeling", "options": [
        {"id": "value-objects", "rules": [{"id": "vo-no-primitives", "category": "domain-modeling", "intent": "Use value objects for domain data."}]},
        {"id": "thin-dto", "rules": [{"id": "dto-plain", "category": "domain-modeling", "intent": "DTOs carry plain fields."}]}]}]});
    world
        .publish_pack("modeling", "1", pack)
        .await
        .expect(&[201, 200]);
    let config = world.config(project);
    config["extends"] = json!(["modeling@1"]);
    config["conventions"] = json!({"domain-modeling": "value-objects"});
}

#[given("a rule learned in project B that withholds requests for value objects")]
async fn learned_in_b(world: &mut PlumbWorld) {
    classify_replies(world).await;
    value_objects(world, B).await;
    world.config(B)["parameters"]["learning"] = json!({"shadowReviews": 1});
    dismissed_findings(
        world,
        B,
        3,
        "src/model/",
        "domain-modeling",
        value_object_claim(),
        FALSE_POSITIVE,
    )
    .await;
    let rule = through_shadow(
        world,
        B,
        "src/model/",
        "domain-modeling",
        value_object_claim(),
    )
    .await;
    let rule = if rule["status"] == "awaitingDecision" {
        decide(world, B, rule["id"].as_str().expect("id"), "accept").await
    } else {
        rule
    };
    assert_eq!(rule["status"], "active", "{rule}");
    assert_eq!(rule["effect"], "withhold", "{rule}");
    let in_b = review_matching(
        world,
        B,
        "src/model/",
        "domain-modeling",
        value_object_claim(),
    )
    .await;
    assert!(
        with_claim(&in_b, "value object").is_empty(),
        "the rule does not withhold in project B either: {in_b}"
    );
}

#[when("plumb reviews a change in project A, which declares value objects")]
async fn review_in_a(world: &mut PlumbWorld) {
    value_objects(world, A).await;
    let result = review_matching(
        world,
        A,
        "src/model/",
        "domain-modeling",
        value_object_claim(),
    )
    .await;
    world.result = Some(result);
}

#[then("the rule is not applied")]
async fn rule_not_applied(world: &mut PlumbWorld) {
    let result = world.result();
    assert_eq!(
        with_claim(result, "value object").len(),
        1,
        "project B's rule withheld a finding in project A: {result}"
    );
    assert_eq!(
        result["counts"]["withheldByRules"].as_i64().unwrap_or(0),
        0,
        "{result}"
    );
}
