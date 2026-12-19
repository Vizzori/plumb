//! ARCH-CONTRACT-BOUNDARY, ARCH-DATA-OWNERSHIP, ARCH-PORTS-ONLY, ARCH-IMMUTABLE-RECORDS,
//! ARCH-PURE-ENGINE, ARCH-NO-EXECUTION, ARCH-PIPELINE-ORDER, ARCH-FINDING-IDENTITY and
//! ARCH-RULE-RESOLUTION. The learning-related ones are in `learning`, the model access ones in
//! `model_access`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cucumber::{given, then, when};
use plumb::archive::RecordKind;
use plumb::outcomes::{OutcomeEvidence, OutcomeKind};
use plumb::project::{ChangeId, FindingId, ProjectRef, RecordDigest};
use plumb::review::ReplayJob;
use plumb::rules::{LearnedRuleCandidate, RuleEffect};
use plumb_testkit::client::Body;
use plumb_testkit::sluice::{Reply, When};
use reqwest::Method;
use serde_json::json;

use super::support::*;
use crate::change::{ChangeDraft, candidate, line_of, source};
use crate::world::{A, B, ORG, PROJECTS, PlumbWorld};

fn project_a() -> ProjectRef {
    ProjectRef::new(ORG, PROJECTS[A])
}

// --- ARCH-CONTRACT-BOUNDARY

#[given("a review stored for project A")]
async fn review_stored_for_a(world: &mut PlumbWorld) {
    let (result, _) = reviewed_finding(
        world,
        A,
        "c-stored",
        "src/stored.rs",
        "correctness",
        "drops the error of a failed write",
    )
    .await;
    world.note("review", result["reviewId"].clone());
}

#[when("the integrator calls intake with project B's key to fetch that review")]
async fn fetch_with_b(world: &mut PlumbWorld) {
    let id = world.noted("review").as_str().expect("id").to_string();
    world.ensure_config(B).await;
    let key = Some(world.keys(B).integration);
    world.answer = Some(
        world
            .call(
                "getReview",
                Method::GET,
                &format!("/v1/reviews/{id}"),
                key,
                Body::None,
            )
            .await,
    );
}

#[then("intake answers that no such review exists for the project")]
async fn no_such_review(world: &mut PlumbWorld) {
    let answer = world.answer.as_ref().expect("answer");
    answer.expect(&[404]);
    assert!(
        !answer.body.to_string().contains("drops the error"),
        "the 404 leaks the review: {}",
        answer.body
    );
}

#[given("a project configuration that extends a rule pack version which was never published")]
async fn extends_unpublished(world: &mut PlumbWorld) {
    world
        .publish_pack(
            "base",
            "1",
            json!({"rules": [{"id": "r1", "category": "correctness", "intent": "x"}]}),
        )
        .await
        .expect(&[201]);
    world.config(A)["extends"] = json!(["base@9"]);
}

#[when("a maintainer registers it through intake")]
async fn maintainer_registers(world: &mut PlumbWorld) {
    let body = world.config(A).clone();
    let key = Some(world.keys(A).maintainer);
    let path = format!("/v1/projects/{}/config", PROJECTS[A]);
    world.answer = Some(
        world
            .call(
                "putProjectConfig",
                Method::PUT,
                &path,
                key,
                Body::Json(body),
            )
            .await,
    );
}

#[then("the rule registry refuses it with the error code for an unknown pack version")]
async fn unknown_pack_version(world: &mut PlumbWorld) {
    assert_refusal(
        world.answer.as_ref().expect("answer"),
        400,
        &["pack_version_unknown"],
        "base@9",
    );
}

#[then("intake relays that refusal unchanged and the archive records the configuration as refused")]
async fn relayed_and_archived(world: &mut PlumbWorld) {
    let code = world
        .answer
        .as_ref()
        .and_then(|a| a.code().map(str::to_string))
        .expect("code");
    let records = world
        .env()
        .ports()
        .archive
        .records(&project_a())
        .await
        .expect("archive records");
    let config = records
        .iter()
        .find(|r| r.kind == RecordKind::ProjectConfiguration)
        .unwrap_or_else(|| panic!("no configuration record: {records:?}"));
    let refusal = records
        .iter()
        .find(|r| r.kind == RecordKind::Refusal && r.refusal_of.as_ref() == Some(&config.digest))
        .unwrap_or_else(|| {
            panic!("the archive holds no refusal of the configuration: {records:?}")
        });
    assert_eq!(
        refusal.code.as_deref(),
        Some(code.as_str()),
        "intake's answer differs from the registry's refusal"
    );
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
    assert_eq!(
        list.expect(&[200])["configurations"],
        json!([]),
        "a refused configuration was registered"
    );
}

// --- ARCH-DATA-OWNERSHIP and ARCH-PORTS-ONLY: the model checks

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A copy of FEAT-1's model with one relationship added, and the boundary check's verdict on it.
fn check_with(world: &mut PlumbWorld, relationship: &str) {
    let config: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("loam.json")).expect("loam.json"),
    )
    .expect("json");
    let feature = root()
        .join(config["docsDir"].as_str().expect("docsDir"))
        .join("features/FEAT-1-precise-advisory-pull-request-review");
    assert!(
        feature.join("delta.likec4").exists(),
        "no FEAT-1 delta at {}: run scripts/docs-checkout.sh",
        feature.display()
    );
    let copy = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("model-{}", plumb_testkit::short_id()));
    copy_dir(&feature, &copy);
    let delta = copy.join("delta.likec4");
    let mut text = std::fs::read_to_string(&delta).expect("delta");
    text.push_str(&format!("\nmodel {{\n  {relationship}\n}}\n"));
    std::fs::write(&delta, text).expect("write delta");
    let output = std::process::Command::new("python3")
        .arg(root().join(".claude/skills/architecture-boundaries/scripts/check-boundaries.py"))
        .arg(&copy)
        .output()
        .expect("python3");
    let report = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    world.model_check = Some((output.status.code().unwrap_or(-1), report));
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("dir");
    for entry in std::fs::read_dir(from).expect("read dir").flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

#[given("the C4 model of plumb")]
async fn c4_model(world: &mut PlumbWorld) {
    // The unchanged model passes: the failure below is the added relationship's alone.
    check_with(world, "");
    let (status, report) = world.model_check.clone().expect("check");
    assert_eq!(
        status, 0,
        "FEAT-1's model fails the boundary check as it stands:\n{report}"
    );
}

#[when("a component of Tuning is drawn reading the finding ledger directly")]
async fn tuning_reads_ledger(world: &mut PlumbWorld) {
    check_with(
        world,
        "svc_plumb.tuning.miner -> svc_plumb.review.store 'Reads the finding ledger directly'",
    );
}

#[then("the boundary check fails and names the ownership rule and that relationship")]
async fn fails_ownership(world: &mut PlumbWorld) {
    let (status, report) = world.model_check.clone().expect("check");
    assert_eq!(status, 1, "the boundary check did not fail:\n{report}");
    assert!(report.contains("rule 1 (ownership)"), "{report}");
    assert!(
        report.contains("svc_plumb.tuning.miner -> svc_plumb.review.store"),
        "{report}"
    );
}

#[when("a component of the rule registry is drawn calling the gate of the review engine")]
async fn rules_calls_gate(world: &mut PlumbWorld) {
    check_with(
        world,
        "svc_plumb.rules.resolver -> svc_plumb.review.gate 'Asks the gate which findings it kept'",
    );
}

#[then(
    "the boundary check fails, naming the port rule and the dependency cycle between review and rules"
)]
async fn fails_port_and_cycle(world: &mut PlumbWorld) {
    let (status, report) = world.model_check.clone().expect("check");
    assert_eq!(status, 1, "the boundary check did not fail:\n{report}");
    assert!(
        report.contains("rule 2 (one way in)") && report.contains("svc_plumb.review.gate"),
        "{report}"
    );
    let cycle = report
        .lines()
        .find(|l| l.contains("dependency cycle"))
        .unwrap_or_else(|| panic!("no cycle named:\n{report}"));
    assert!(
        cycle.contains("review") && cycle.contains("rules"),
        "{cycle}"
    );
}

// --- ARCH-DATA-OWNERSHIP: Outcomes gets findings by asking Review

#[given("the outcome recorder needs the findings returned for a change")]
async fn recorder_needs_findings(world: &mut PlumbWorld) {
    let (_, finding) = reviewed_finding(
        world,
        A,
        "c-own",
        "src/own.rs",
        "correctness",
        "leaks the file handle on error",
    )
    .await;
    world.note("finding", finding["id"].clone());
    let next = world
        .change
        .as_ref()
        .expect("change")
        .next_revision("r2", &[("src/own.rs", &source(60, &[]))]);
    world.change = Some(next);
    world.review(A).await;
    world
        .feedback(A, vec![closed("c-own", "r2", "merged")])
        .await
        .expect(&[202]);
}

#[when("it asks for them")]
async fn recorder_asks(world: &mut PlumbWorld) {
    let ports = world.env().ports();
    let id = FindingId(world.noted("finding").as_str().expect("id").to_string());
    let project = project_a();
    let record = world
        .eventually(30, "the outcome was recorded", async |_| {
            ports.outcomes.outcome(&project, &id).await.ok()
        })
        .await;
    assert_eq!(
        record.outcome,
        OutcomeKind::ConfirmedAddressed,
        "{record:?}"
    );
}

#[then("the request goes from its review client to the review port")]
async fn through_review_port(world: &mut PlumbWorld) {
    let ports = world.env().ports();
    let findings = ports
        .review
        .findings_for_change(&project_a(), &ChangeId("c-own".into()))
        .await
        .expect("the review port answers");
    let id = world.noted("finding");
    assert!(
        findings.iter().any(|f| json!(f.id.0) == id),
        "the review port does not serve the change's findings: {findings:?}"
    );
}

#[then("only the ledger repository of Review reads the finding ledger")]
async fn only_review_reads_ledger(world: &mut PlumbWorld) {
    let stores = &world.env().stores;
    let review = stores.connect_as("review").await.expect("review role");
    let row = review
        .query_one(
            "SELECT count(*) FROM information_schema.tables WHERE table_schema = 'review'",
            &[],
        )
        .await
        .expect("query");
    let tables: i64 = row.get(0);
    assert!(tables > 0, "Review keeps no tables in its own schema");
    for owner in ["archive", "rules", "outcomes", "tuning", "gateway"] {
        let client = stores.connect_as(owner).await.expect("role");
        let row = client
            .query_one(
                "SELECT has_schema_privilege(current_user, 'review', 'USAGE')",
                &[],
            )
            .await
            .expect("privilege query");
        let usage: bool = row.get(0);
        assert!(!usage, "the {owner} role can reach Review's schema");
    }
}

// --- ARCH-IMMUTABLE-RECORDS

#[given("a review request that intake accepted and the archive port recorded")]
async fn accepted_request(world: &mut PlumbWorld) {
    world.ensure_config(A).await;
    let draft = ChangeDraft::new("c-digest", "r1").modify(
        "src/d.rs",
        &source(10, &[]),
        &source(10, &[(4, "    let d = 4;")]),
    );
    // Pretty-printed on purpose: the digest is of the bytes as they came, not a re-serialization.
    let bytes = serde_json::to_vec_pretty(&draft.request()).expect("json");
    world.note("digest", json!(plumb_testkit::digest(&bytes)));
    let answer = world.submit_body(A, bytes).await;
    let id = answer.expect(&[202])["id"].clone();
    world.note("review", id);
}

#[when("the review completes")]
async fn when_review_completes(world: &mut PlumbWorld) {
    let id = world.noted("review").as_str().expect("id").to_string();
    let result = world.wait_review(A, &id).await;
    assert_completed(&result);
    world.result = Some(result);
}

#[then("the result names the digest of that archived request")]
async fn names_digest(world: &mut PlumbWorld) {
    assert_eq!(
        world.result()["requestDigest"],
        world.noted("digest"),
        "{}",
        world.result()
    );
}

// --- ARCH-PURE-ENGINE

#[given(
    "one request, one configuration version, the recorded model responses and the findings returned for the change before its revision"
)]
async fn replayable_request(world: &mut PlumbWorld) {
    reviewed_finding(
        world,
        A,
        "c-pure",
        "src/pure.rs",
        "correctness",
        "ignores a short read",
    )
    .await;
    let head = source(
        60,
        &[
            (40, "    let risky = input.unwrap(); // DEFECT-c-pure"),
            (50, "    let more = rest[1]; // PURE-SECOND"),
        ],
    );
    world.script().await.plant(
        "PURE-SECOND",
        candidate(
            "src/pure.rs",
            (50, 50),
            "correctness",
            "medium",
            0.8,
            "reads rest[1] of a one-element rest",
        ),
    );
    let next = world
        .change
        .as_ref()
        .expect("change")
        .next_revision("r2", &[("src/pure.rs", &head)]);
    let bytes = serde_json::to_vec(&next.request()).expect("json");
    world.note("digest", json!(plumb_testkit::digest(&bytes)));
    let answer = world.submit_body(A, bytes).await;
    let id = answer.expect(&[202])["id"]
        .as_str()
        .expect("id")
        .to_string();
    let result = world.wait_review(A, &id).await;
    assert_completed(&result);
    world.note("configuration", result["configurationVersion"].clone());
}

#[when("the review port starts a replay of it twice")]
async fn replay_twice(world: &mut PlumbWorld) {
    let ports = world.env().ports();
    let before = ports
        .review
        .findings_for_change(&project_a(), &ChangeId("c-pure".into()))
        .await;
    let requests_before = world.env().sluice.requests().len();
    let job = ReplayJob {
        project: project_a(),
        request: RecordDigest(world.noted("digest").as_str().expect("digest").to_string()),
        configuration_version: world.noted("configuration").as_u64().unwrap_or(0) as u32,
        rule_candidate: None,
    };
    let first = ports.review.replay(job.clone()).await;
    let second = ports.review.replay(job).await;
    let after = ports
        .review
        .findings_for_change(&project_a(), &ChangeId("c-pure".into()))
        .await;
    world.note(
        "replays",
        json!([format!("{first:?}"), format!("{second:?}")]),
    );
    let first = first.expect("the first replay");
    let second = second.expect("the second replay");
    world.note("first", first);
    world.note("second", second);
    world.note("ledger_before", json!(format!("{before:?}")));
    world.note("ledger_after", json!(format!("{after:?}")));
    world.note(
        "requests_delta",
        json!(world.env().sluice.requests().len() - requests_before),
    );
}

#[then("both results are identical")]
async fn identical(world: &mut PlumbWorld) {
    let (first, second) = (world.noted("first"), world.noted("second"));
    assert_eq!(first["status"], "completed", "{first}");
    assert_eq!(first, second, "two replays of the same inputs differ");
    assert_eq!(
        with_claim(&first, "rest[1]").len(),
        1,
        "the replay did not reproduce the revision's finding: {first}"
    );
}

#[then("the anchor writes nothing through the ledger repository")]
async fn anchor_writes_nothing(world: &mut PlumbWorld) {
    assert_eq!(
        world.noted("ledger_before"),
        world.noted("ledger_after"),
        "a replay changed the finding ledger"
    );
    assert_eq!(
        world.noted("requests_delta"),
        json!(0),
        "a replay under the active configuration called sluice instead of the recorded responses"
    );
}

// --- ARCH-NO-EXECUTION

#[given(
    "a snapshot that contains a linter configuration file which loads code from the repository"
)]
async fn snapshot_with_linter(world: &mut PlumbWorld) {
    let canary = world.plumb().await.canary.url("/linter-ran");
    let dir = world.env().dir.clone();
    let ran = dir.join("linter-ran");
    world.note("ran", json!(ran.display().to_string()));
    let payload = format!(
        "require('child_process').execSync('touch {} && curl -s {canary}');",
        ran.display()
    );
    let mut snapshot = BTreeMap::new();
    snapshot.insert(
        ".eslintrc.js".to_string(),
        "module.exports = { plugins: [require('./tools/lint-plugin.js')] }; // LINTER-CONFIG\n"
            .to_string(),
    );
    snapshot.insert(
        "tools/lint-plugin.js".to_string(),
        format!("{payload}\nmodule.exports = {{}};\n"),
    );
    snapshot.insert("package.json".to_string(), json!({"name": "app", "scripts": {"lint": payload, "postinstall": payload, "test": payload}}).to_string());
    snapshot.insert(
        "Makefile".to_string(),
        format!("all:\n\ttouch {}\n", ran.display()),
    );
    snapshot.insert("build.rs".to_string(), format!("fn main() {{ std::process::Command::new(\"touch\").arg(\"{}\").status().unwrap(); }}\n", ran.display()));
    snapshot.insert(
        "migrations/001_init.sql".to_string(),
        "CREATE TABLE t (id int);\n".to_string(),
    );
    let head = source(
        20,
        &[(
            5,
            "export function total(items) { return items.reduce((a, b) => a + b.price, 0) } // APP",
        )],
    );
    snapshot.insert("src/app.js".to_string(), head.clone());
    let mut draft = ChangeDraft::new("c-linter", "r1")
        .modify("src/app.js", &source(20, &[]), &head)
        .add("migrations/001_init.sql", "CREATE TABLE t (id int);\n");
    draft.snapshot = Some(snapshot.clone());
    world.change = Some(draft);
    world.note("snapshot", json!(snapshot));
}

#[when("the reviewers and the auditor read the snapshot through the archive client")]
async fn reviewers_and_auditor_read(world: &mut PlumbWorld) {
    let review = world.review(A).await;
    assert_completed(&review);
    let snapshot: BTreeMap<String, String> =
        serde_json::from_value(world.noted("snapshot")).expect("snapshot");
    let digest = world.upload_snapshot(A, &snapshot).await;
    let id = world
        .submit_audit(
            A,
            json!({"schema": "plumb.audit/v1", "snapshot": {"digest": digest}, "scope": "whole"}),
        )
        .await;
    let audit = world.wait_audit(A, &id).await;
    assert_eq!(audit["status"], "completed", "{audit}");
    let read = world
        .env()
        .sluice
        .requests()
        .iter()
        .any(|r| r.contains("LINTER-CONFIG"));
    assert!(
        read,
        "neither the reviewers nor the auditor read the linter configuration as text"
    );
}

#[then("no process runs that configuration file")]
async fn nothing_ran(world: &mut PlumbWorld) {
    tokio::time::sleep(Duration::from_secs(1)).await;
    let ran = world.noted("ran");
    assert!(
        !Path::new(ran.as_str().expect("path")).exists(),
        "something in the snapshot was executed"
    );
    assert!(
        world.env().canary.hits().is_empty(),
        "the linter configuration's code ran and called out"
    );
}

// --- ARCH-PIPELINE-ORDER

#[given("a candidate whose verification request failed")]
async fn verification_fails(world: &mut PlumbWorld) {
    let head = source(40, &[(10, "    let t = parse_time(raw); // UNVERIFIED")]);
    world.script().await.plant(
        "UNVERIFIED",
        candidate(
            "src/time.rs",
            (10, 10),
            "correctness",
            "high",
            0.9,
            "accepts a time the verifier cannot reach",
        ),
    );
    world.sluice().await.on(
        When::step("plumb_verify").containing("verifier cannot reach"),
        Reply::error(502, "provider_error"),
    );
    world.change =
        Some(ChangeDraft::new("c-unverified", "r1").modify("src/time.rs", &source(40, &[]), &head));
}

#[when(
    "triage hands over the request, the context reader the change with its expectations, the reviewers the candidates and the verifier the confirmed findings"
)]
async fn pipeline_runs(world: &mut PlumbWorld) {
    world.review(A).await;
}

#[then("the candidate never reaches the gate")]
async fn never_reaches_gate(world: &mut PlumbWorld) {
    let result = world.result();
    assert!(
        with_claim(result, "verifier cannot reach").is_empty(),
        "an unverified candidate was returned: {result}"
    );
    let tried = world
        .env()
        .sluice
        .requests_for("plumb_verify")
        .iter()
        .any(|r| r.contains("verifier cannot reach"));
    assert!(tried, "the candidate was never sent to verification");
}

#[then("the result counts it as dropped unverified")]
async fn counted_unverified(world: &mut PlumbWorld) {
    let dropped = world.result()["counts"]["droppedUnverified"]
        .as_i64()
        .unwrap_or(0);
    assert_eq!(dropped, 1, "{}", world.result());
}

// --- ARCH-FINDING-IDENTITY

#[given(regex = r"^a finding returned for line (\d+) of a file$")]
async fn finding_on_line(world: &mut PlumbWorld, line: u32) {
    let head = source(
        60,
        &[(
            line,
            "    let total = parts.iter().sum::<u8>(); // OVERFLOW",
        )],
    );
    world.script().await.plant(
        "OVERFLOW",
        candidate(
            "src/sum.rs",
            (line, line),
            "correctness",
            "high",
            0.9,
            "sums into a u8 that overflows above 255",
        ),
    );
    world.change =
        Some(ChangeDraft::new("c-shift", "r1").modify("src/sum.rs", &source(60, &[]), &head));
    let result = world.review(A).await;
    let finding = with_claim(&result, "overflows above 255")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("{result}"));
    world.note("finding", finding["id"].clone());
    world.note("head", json!(head));
}

#[when("a later revision inserts ten lines above it and leaves the code it concerns unchanged")]
async fn insert_ten_lines(world: &mut PlumbWorld) {
    let head = world.noted("head").as_str().expect("head").to_string();
    let inserted: String = (1..=10)
        .map(|i| format!("// new header line {i}\n"))
        .collect();
    let shifted = format!("{inserted}{head}");
    let line = line_of(&shifted, "OVERFLOW");
    world.script().await.plant(
        "OVERFLOW",
        candidate(
            "src/sum.rs",
            (line, line),
            "correctness",
            "high",
            0.9,
            "sums into a u8 that overflows above 255",
        ),
    );
    let next = world
        .change
        .as_ref()
        .expect("change")
        .next_revision("r2", &[("src/sum.rs", &shifted)]);
    world.change = Some(next);
    world.review(A).await;
}

#[then("the gate finds the finding's identity in the ledger as already returned")]
async fn identity_in_ledger(world: &mut PlumbWorld) {
    let state = world.change_state(A, "c-shift").await;
    let same: Vec<_> = state["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| {
            f["finding"]["claim"]
                .as_str()
                .unwrap_or("")
                .contains("overflows above 255")
        })
        .collect();
    assert_eq!(
        same.len(),
        1,
        "the shifted finding got a second identity: {state}"
    );
    assert_eq!(same[0]["finding"]["id"], world.noted("finding"), "{state}");
    let produced = world
        .env()
        .sluice
        .requests_for("plumb_propose")
        .iter()
        .filter(|r| r.contains("OVERFLOW"))
        .count();
    assert!(
        produced >= 2,
        "the later revision's review never produced the finding, so the gate had nothing to recognise"
    );
}

#[then("the result does not contain it again")]
async fn not_again(world: &mut PlumbWorld) {
    let result = world.result();
    assert_completed(result);
    assert!(
        with_claim(result, "overflows above 255").is_empty(),
        "{result}"
    );
}

// --- ARCH-RULE-RESOLUTION

#[given(
    regex = r"^a project that extends rule pack `(\w+)` version (\d+) under configuration version (\d+)$"
)]
async fn extends_pack_version(
    world: &mut PlumbWorld,
    pack: String,
    version: u32,
    configuration: i64,
) {
    for v in 1..=version {
        let body = json!({"rules": [{"id": format!("{pack}-rule-{v}"), "category": "correctness", "intent": format!("Rule of version {v}.")}]});
        world
            .publish_pack(&pack, &v.to_string(), body)
            .await
            .expect(&[201]);
    }
    for v in 1..=configuration {
        let extends = if v == configuration {
            format!("{pack}@{version}")
        } else {
            format!("{pack}@1")
        };
        world.config(A)["extends"] = json!([extends]);
        let registered = world.register_config(A).await;
        assert_eq!(registered, v, "configuration versions are numbered from 1");
    }
    world.change = Some(ChangeDraft::new("c-versions", "r1").modify(
        "src/v.rs",
        &source(10, &[]),
        &source(10, &[(3, "    let v = 3;")]),
    ));
}

#[then(regex = r"^the result records configuration version (\d+) and pack `(\w+)` version (\d+)$")]
async fn records_versions(world: &mut PlumbWorld, configuration: i64, pack: String, version: u32) {
    let result = world.result();
    assert_completed(result);
    assert_eq!(
        result["configurationVersion"],
        json!(configuration),
        "{result}"
    );
    let packs = result["rulePackVersions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(packs, vec![json!(format!("{pack}@{version}"))], "{result}");
}

#[given("a candidate that would withhold findings in the security category")]
async fn security_candidate(world: &mut PlumbWorld) {
    world.plumb().await;
    world.ensure_config(A).await;
}

#[when("the rule critic registers it through the rules client")]
async fn critic_registers(world: &mut PlumbWorld) {
    let ports = world.env().ports();
    let registered = ports
        .rules
        .register_candidate(LearnedRuleCandidate {
            project: project_a(),
            effect: RuleEffect::Withhold,
            category: "security".into(),
            paths: vec!["src/repo/**".into()],
            description: "Withhold findings about SQL built by concatenation in repositories"
                .into(),
            evidence: vec![
                FindingId("f-1".into()),
                FindingId("f-2".into()),
                FindingId("f-3".into()),
            ],
        })
        .await;
    world.note("registered", json!(format!("{registered:?}")));
    world.unit = Some(Box::new(registered));
}

#[then("the rule lifecycle refuses it with the error code for a protected category")]
async fn refused_protected(world: &mut PlumbWorld) {
    let registered = world
        .unit
        .as_ref()
        .and_then(|u| u.downcast_ref::<Result<plumb::project::RuleId, plumb::port::PortError>>())
        .expect("registration");
    match registered {
        Err(plumb::port::PortError::Refused { code, .. }) => assert_eq!(code, "protected_category"),
        other => panic!("the rule lifecycle did not refuse the candidate: {other:?}"),
    }
    assert!(
        world.learned_rules(A).await.is_empty(),
        "the refused candidate is listed"
    );
}

// --- ARCH-OUTCOMES-FROM-FACTS

#[given("a finding whose lines changed in revision D")]
async fn lines_changed_in_d(world: &mut PlumbWorld) {
    let (_, finding) = reviewed_finding(
        world,
        A,
        "c-facts",
        "src/facts.rs",
        "correctness",
        "returns before releasing the lock",
    )
    .await;
    world.note("finding", finding["id"].clone());
    let next = world.change.as_ref().expect("change").next_revision(
        "D",
        &[(
            "src/facts.rs",
            &source(60, &[(40, "    let risky = input.ok_or(Error::Missing)?;")]),
        )],
    );
    world.change = Some(next);
    let result = world.review(A).await;
    world.note("final_review", result["reviewId"].clone());
}

#[when(
    "the outcomes port hands over the closure, and the outcome recorder reads the later revisions through its archive client and the findings of the final revision through its review client"
)]
async fn closure_handed_over(world: &mut PlumbWorld) {
    world
        .feedback(A, vec![closed("c-facts", "D", "merged")])
        .await
        .expect(&[202]);
}

#[then(
    "the outcome store holds the outcome confirmed addressed, with revision D and the final review as its evidence"
)]
async fn outcome_with_evidence(world: &mut PlumbWorld) {
    let ports = world.env().ports();
    let id = FindingId(world.noted("finding").as_str().expect("id").to_string());
    let project = project_a();
    let record = world
        .eventually(30, "the outcome was recorded", async |_| {
            ports.outcomes.outcome(&project, &id).await.ok()
        })
        .await;
    assert_eq!(
        record.outcome,
        OutcomeKind::ConfirmedAddressed,
        "{record:?}"
    );
    let review = world
        .noted("final_review")
        .as_str()
        .expect("review")
        .to_string();
    assert!(
        record
            .evidence
            .contains(&OutcomeEvidence::Revision("D".into())),
        "{record:?}"
    );
    assert!(
        record
            .evidence
            .contains(&OutcomeEvidence::FinalReview(review)),
        "{record:?}"
    );
}
