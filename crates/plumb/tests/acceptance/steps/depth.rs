//! DEPTH-CONFIDENCE, DEPTH-BANDS, DEPTH-EXTENDED, AUDIT-REQUEST, AUDIT-ON-ESCALATION,
//! LEARN-DEPTH-CALIBRATION and ARCH-ASYNC-AUDIT.

use std::collections::BTreeMap;
use std::time::Duration;

use cucumber::{given, then, when};
use plumb_testkit::sluice::When;
use serde_json::{Value, json};

use super::support::*;
use crate::change::{ChangeDraft, candidate, source};
use crate::world::{A, PlumbWorld};

fn vote(extended: bool) -> Value {
    json!({"extended": extended, "reasons": if extended { vec!["touches how a payment is split between payees"] } else { vec![] }})
}

const MIGRATION: &str = "CREATE TABLE split_share (id bigint primary key, payee text not null, cents bigint not null);\n";

// --- DEPTH-CONFIDENCE

#[given("a change that adds a database migration")]
async fn adds_migration(world: &mut PlumbWorld) {
    world.change = Some(
        ChangeDraft::new("c-migration", "r1")
            .add("migrations/20261219120000_add_split_share.sql", MIGRATION)
            .modify(
                "src/split.rs",
                &source(20, &[]),
                &source(20, &[(8, "    store_shares(&shares);")]),
            ),
    );
}

#[given("all triage votes are against an extended review")]
async fn votes_against(world: &mut PlumbWorld) {
    world
        .script()
        .await
        .votes((0..10).map(|_| vote(false)).collect());
}

#[then("the review is extended")]
async fn review_is_extended(world: &mut PlumbWorld) {
    let depth = &world.result()["depth"];
    assert_eq!(
        depth["level"], "extended",
        "a hard trigger did not force an extended review: {depth}"
    );
}

#[then("the reasons name the migration as the trigger")]
async fn reasons_name_migration(world: &mut PlumbWorld) {
    let depth = &world.result()["depth"];
    assert_eq!(
        depth["decidedBy"], "trigger",
        "the depth was not decided by the trigger: {depth}"
    );
    let named = depth["reasons"].as_array().into_iter().flatten().any(|r| {
        r.as_str()
            .unwrap_or("")
            .to_lowercase()
            .contains("migration")
    });
    assert!(named, "no reason names the migration: {depth}");
}

// --- DEPTH-BANDS

#[given(regex = r"^a suggestion threshold of ([0-9.]+) and an extended threshold of ([0-9.]+)$")]
async fn band_thresholds(world: &mut PlumbWorld, suggest: f64, extended: f64) {
    let weights: serde_json::Map<String, Value> = [
        "publicSymbols",
        "crossCutting",
        "dependencyManifest",
        "modulesTouched",
        "size",
        "declaredArchitecture",
    ]
    .iter()
    .map(|k| (k.to_string(), json!(0.0)))
    .collect();
    world.config(A)["parameters"]["escalation"] = json!({
        "suggestFrom": suggest, "extendedAt": extended, "auditAt": 0.8,
        "triageVotes": 25, "explorationRate": 0.0, "signalWeights": weights,
    });
    world.note("band", json!([suggest, extended]));
}

#[when(regex = r"^triage decides with a confidence of ([0-9.]+)$")]
async fn triage_decides(world: &mut PlumbWorld, confidence: f64) {
    // With every signal weight at zero the confidence is half the share of votes for an extended
    // review (docs/design, choice 2): 21 of 25 votes give 0.42.
    let yes = (confidence * 2.0 * 25.0).round() as usize;
    world
        .script()
        .await
        .votes((0..25).map(|i| vote(i < yes)).collect());
    world.change = Some(ChangeDraft::new("c-band", "r1").modify(
        "src/split.rs",
        &source(20, &[]),
        &source(20, &[(9, "    let shares = split(total, payees);")]),
    ));
    world.review(A).await;
    let band = world.noted("band");
    let decided = world.result()["depth"]["confidence"]
        .as_f64()
        .unwrap_or(-1.0);
    let (low, high) = (
        band[0].as_f64().expect("low"),
        band[1].as_f64().expect("high"),
    );
    assert!(
        decided >= low && decided < high,
        "triage's confidence {decided} is not between {low} and {high}: {}",
        world.result()
    );
}

#[then("plumb runs a normal review")]
async fn normal_review(world: &mut PlumbWorld) {
    let depth = &world.result()["depth"];
    assert_eq!(depth["level"], "normal", "{depth}");
    assert_eq!(depth["decidedBy"], "triage", "{depth}");
}

#[then("the result suggests an extended review and gives its reasons")]
async fn suggests_extended(world: &mut PlumbWorld) {
    let depth = &world.result()["depth"];
    let reasons: Vec<String> = depth["reasons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str().map(str::to_lowercase))
        .collect();
    assert!(
        !reasons.is_empty(),
        "the suggestion gives no reasons: {depth}"
    );
    let suggested = depth["audit"] == "suggested" || reasons.iter().any(|r| r.contains("extended"));
    assert!(
        suggested,
        "the result does not suggest an extended review: {depth}"
    );
    assert!(
        reasons.iter().any(|r| r.contains("payment is split")),
        "the triage votes' reasons are not given: {depth}"
    );
}

// --- DEPTH-EXTENDED

#[given("a change that changes a public contract and a request without a snapshot")]
async fn public_contract_no_snapshot(world: &mut PlumbWorld) {
    let base_api =
        "openapi: 3.1.0\npaths:\n  /splits:\n    post:\n      operationId: createSplit\n";
    let head_api = "openapi: 3.1.0\npaths:\n  /splits:\n    post:\n      operationId: createSplit\n      parameters:\n        - name: currency\n          in: query\n          required: true\n";
    let handler = source(
        40,
        &[
            (
                10,
                "pub fn create_split(req: SplitRequest, currency: Currency) -> Split { // PUBLIC-SIG",
            ),
            (20, "    let rate = rates[&currency]; // HANDLER-DEFECT"),
        ],
    );
    let script = world.script().await;
    script.plant(
        "HANDLER-DEFECT",
        candidate(
            "src/api/handlers.rs",
            (20, 20),
            "correctness",
            "high",
            0.9,
            "panics for a currency missing from the rate table",
        ),
    );
    // A claim about a file the request does not carry: nothing in the request can back it.
    script.plant(
        "PUBLIC-SIG",
        candidate(
            "src/billing/caller.rs",
            (33, 33),
            "correctness",
            "high",
            0.9,
            "the caller still passes the old arguments",
        ),
    );
    world.change = Some(
        ChangeDraft::new("c-contract", "r1")
            .modify("api/openapi.yaml", base_api, head_api)
            .modify("src/api/handlers.rs", &source(40, &[]), &handler),
    );
}

#[then("the result states that an extended review needs a snapshot")]
async fn needs_snapshot(world: &mut PlumbWorld) {
    let result = world.result();
    assert_completed(result);
    assert_eq!(
        result["depth"]["level"], "extended",
        "a changed public contract must lead to an extended review: {}",
        result["depth"]
    );
    let texts: Vec<String> = result["missingContext"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(result["depth"]["reasons"].as_array().into_iter().flatten())
        .filter_map(|v| v.as_str().map(str::to_lowercase))
        .collect();
    assert!(
        texts.iter().any(|t| t.contains("snapshot")),
        "the result does not say the extended review needs a snapshot: {result}"
    );
}

#[then("the findings come from the diff and the changed files alone")]
async fn findings_from_diff(world: &mut PlumbWorld) {
    let result = world.result();
    let paths: Vec<String> = all_findings(result)
        .iter()
        .map(|f| f["location"]["path"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(
        paths
            .iter()
            .all(|p| p == "src/api/handlers.rs" || p == "api/openapi.yaml"),
        "a finding rests on a file the request did not carry: {paths:?}"
    );
    assert_eq!(
        with_claim(result, "rate table").len(),
        1,
        "the finding in the changed file is missing: {result}"
    );
}

// --- AUDIT-REQUEST

fn area_files(b_extra: Option<&str>) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    files.insert(
        "src/a/a.rs".into(),
        source(20, &[(3, "fn area_a() {} // AREA-A-ONLY")]),
    );
    let mut b = vec![(3, "fn area_b() {} // AREA-B-ONLY")];
    if let Some(extra) = b_extra {
        b.push((10, extra));
    }
    files.insert("src/b/b.rs".into(), source(20, &b));
    files.insert(
        "src/c/c.rs".into(),
        source(20, &[(3, "fn area_c() {} // AREA-C-ONLY")]),
    );
    files
}

#[given("an audit last run on revision R1")]
async fn audit_on_r1(world: &mut PlumbWorld) {
    world.ensure_config(A).await;
    let files = area_files(None);
    let digest = world.upload_snapshot(A, &files).await;
    let id = world.submit_audit(A, json!({"schema": "plumb.audit/v1", "snapshot": {"digest": digest}, "revision": "R1", "scope": "whole"})).await;
    let audit = world.wait_audit(A, &id).await;
    assert_eq!(
        audit["status"], "completed",
        "the audit of R1 did not complete: {audit}"
    );
}

#[when("the integrator submits an audit of revision R2 for the areas changed since the last audit")]
async fn audit_r2(world: &mut PlumbWorld) {
    world.script().await.plant(
        "AREA-B-DEFECT",
        candidate(
            "src/b/b.rs",
            (10, 10),
            "correctness",
            "high",
            0.9,
            "area b reads a closed connection",
        ),
    );
    let files = area_files(Some("    conn.close(); conn.read(); // AREA-B-DEFECT"));
    let digest = world.upload_snapshot(A, &files).await;
    let before = world.env().sluice.requests().len();
    world.note("requests_before", json!(before));
    let id = world
        .submit_audit(A, json!({"schema": "plumb.audit/v1", "snapshot": {"digest": digest}, "revision": "R2", "scope": "changedSinceLastAudit"}))
        .await;
    let audit = world.wait_audit(A, &id).await;
    world.note("audit", audit);
}

#[then("plumb audits only the areas that differ between R1 and R2")]
async fn audits_only_changed(world: &mut PlumbWorld) {
    let before = world.noted("requests_before").as_u64().expect("count") as usize;
    let requests = world.env().sluice.requests();
    let audit_requests = &requests[before..];
    assert!(
        audit_requests.iter().any(|r| r.contains("AREA-B-ONLY")),
        "the audit of R2 never read the changed area"
    );
    let strays: Vec<_> = audit_requests
        .iter()
        .filter(|r| r.contains("AREA-A-ONLY") || r.contains("AREA-C-ONLY"))
        .collect();
    assert!(
        strays.is_empty(),
        "the audit of R2 read {} request(s) of areas that did not change",
        strays.len()
    );
}

#[then("returns the findings as an audit result")]
async fn audit_findings(world: &mut PlumbWorld) {
    let audit = world.noted("audit");
    assert_eq!(audit["status"], "completed", "{audit}");
    assert_eq!(audit["trigger"], "request", "{audit}");
    assert_eq!(
        with_claim(&audit, "closed connection").len(),
        1,
        "the audit result does not hold the finding: {audit}"
    );
}

// --- AUDIT-ON-ESCALATION and ARCH-ASYNC-AUDIT

/// A snapshot where `invoice.rs` calls the changed `ledger::post` and `monthly.rs` calls
/// `invoice::issue`: a caller at depth 2, which the area audit reads (Q6, callerDepth 2) and an
/// extended review, which reads only the call sites of changed symbols, does not.
async fn escalating_review(world: &mut PlumbWorld) {
    world.config(A)["parameters"]["escalation"] =
        json!({"auditAt": 0.8, "extendedAt": 0.5, "callerDepth": 2});
    world
        .script()
        .await
        .votes((0..10).map(|_| vote(true)).collect());
    let base_ledger = source(30, &[(5, "pub fn post(entry: Entry) { write(entry) }")]);
    let head_ledger = source(
        30,
        &[(
            5,
            "pub fn post(entry: Entry, currency: Currency) { write(entry, currency) }",
        )],
    );
    let mut snapshot = BTreeMap::new();
    snapshot.insert("src/billing/ledger.rs".to_string(), head_ledger.clone());
    snapshot.insert(
        "src/billing/invoice.rs".to_string(),
        source(
            30,
            &[
                (1, "use crate::billing::ledger;"),
                (8, "pub fn issue() { ledger::post(entry()) }"),
            ],
        ),
    );
    snapshot.insert(
        "src/reports/monthly.rs".to_string(),
        source(
            30,
            &[
                (1, "use crate::billing::invoice;"),
                (8, "fn monthly() { invoice::issue() } // DEPTH2-CALLER"),
            ],
        ),
    );
    snapshot.insert(
        "migrations/20261219_ledger_currency.sql".to_string(),
        "ALTER TABLE ledger ADD COLUMN currency text;\n".into(),
    );
    let mut draft = ChangeDraft::new("c-escalate", "r1")
        .modify("src/billing/ledger.rs", &base_ledger, &head_ledger)
        .add(
            "migrations/20261219_ledger_currency.sql",
            "ALTER TABLE ledger ADD COLUMN currency text;\n",
        );
    draft.snapshot = Some(snapshot);
    world.change = Some(draft);

    let (gate, receiver) = plumb_testkit::sluice::gate();
    let script = world.script().await;
    world.sluice().await.on_fn(
        When::any().containing("DEPTH2-CALLER").held(receiver),
        move |r| script.answer(r),
    );
    world.held = Some(gate);
}

#[given("a review whose confidence reaches the audit threshold and whose request has a snapshot")]
#[given("a review whose triage reaches the audit threshold")]
async fn review_reaching_audit(world: &mut PlumbWorld) {
    escalating_review(world).await;
}

#[when("plumb completes the review")]
#[when("triage starts an area audit and the auditor hands the area to the reviewers")]
async fn completes_escalated_review(world: &mut PlumbWorld) {
    world.review(A).await;
}

#[then("the review result is available while the area audit is still running")]
#[then("the review result is written before the audit finishes")]
async fn result_before_audit(world: &mut PlumbWorld) {
    assert_completed(world.result());
    let sluice = world.env().sluice.clone();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while sluice.held() == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no area audit reached the depth-2 caller: the audit never started"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // The audit is held at sluice, so it cannot have finished; the review result is already there.
    assert_completed(world.result());
}

#[then("the result says that an audit of the area has started")]
async fn audit_started(world: &mut PlumbWorld) {
    assert_eq!(
        world.result()["depth"]["audit"],
        "started",
        "{}",
        world.result()["depth"]
    );
}

// --- LEARN-DEPTH-CALIBRATION

#[given(regex = r"^an exploration rate of (\d+)%$")]
async fn exploration_rate(world: &mut PlumbWorld, percent: f64) {
    world.config(A)["parameters"]["escalation"] = json!({"explorationRate": percent / 100.0});
}

#[when("a normal review is chosen for exploration")]
async fn chosen_for_exploration(world: &mut PlumbWorld) {
    let script = world.script().await;
    for i in 0..300 {
        let (normal, caller) = (format!("NORMAL-{i}-"), format!("CALLER-{i}-"));
        script.plant(
            &normal,
            candidate(
                "src/fees.rs",
                (6, 6),
                "correctness",
                "medium",
                0.8,
                &format!("normal finding {i}"),
            ),
        );
        script.plant(
            &caller,
            candidate(
                "src/checkout.rs",
                (9, 9),
                "correctness",
                "high",
                0.9,
                &format!("extended-only finding {i}"),
            ),
        );
        let head = source(
            20,
            &[
                (
                    5,
                    &format!("pub fn fee(amount: i64, rate: i64) -> i64 {{ // {normal}"),
                ),
                (6, "    amount * rate / 100"),
            ],
        );
        let base = source(
            20,
            &[
                (5, "pub fn fee(amount: i64) -> i64 {"),
                (6, "    amount / 100"),
            ],
        );
        let mut snapshot = BTreeMap::new();
        snapshot.insert("src/fees.rs".to_string(), head.clone());
        snapshot.insert(
            "src/checkout.rs".to_string(),
            source(
                20,
                &[(9, &format!("    let f = fees::fee(total); // {caller}"))],
            ),
        );
        let mut draft =
            ChangeDraft::new(&format!("c-explore-{i}"), "r1").modify("src/fees.rs", &base, &head);
        draft.snapshot = Some(snapshot);
        world.change = Some(draft);
        let result = world.review(A).await;
        if result["depth"]["level"] != "normal" {
            continue;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        let explored = world
            .env()
            .sluice
            .requests()
            .iter()
            .any(|r| r.contains(&caller) && r.contains(&normal));
        if explored {
            world.note(
                "explored",
                json!({"i": i, "normal": normal, "caller": caller}),
            );
            return;
        }
    }
    panic!(
        "in 300 normal reviews at the configured exploration rate, none was also reviewed in extended mode"
    );
}

#[then("plumb also runs an extended review of the same request")]
async fn also_extended(world: &mut PlumbWorld) {
    let explored = world.noted("explored");
    let (normal, caller) = (
        explored["normal"].as_str().expect("n"),
        explored["caller"].as_str().expect("c"),
    );
    let reads_callers = world
        .env()
        .sluice
        .requests()
        .iter()
        .any(|r| r.tool() == "plumb_propose" && r.contains(caller) && r.contains(normal));
    assert!(
        reads_callers,
        "no extended review of the explored request read the call sites"
    );
}

#[then("the result returned to the integrator contains only the normal review's findings")]
async fn only_normal_findings(world: &mut PlumbWorld) {
    let i = world.noted("explored")["i"].as_i64().expect("i");
    let result = world.result();
    assert_eq!(result["depth"]["level"], "normal", "{}", result["depth"]);
    assert!(
        with_claim(result, &format!("extended-only finding {i}")).is_empty(),
        "the shadow extended review's finding was returned: {result}"
    );
    assert_eq!(
        with_claim(result, &format!("normal finding {i}")).len(),
        1,
        "the normal review's finding is missing: {result}"
    );
}
