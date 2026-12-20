//! CONTRACT-REFUSALS: every refusal has the status the contract names, and changes nothing.

use cucumber::{given, then, when};
use plumb_testkit::client::Body;
use reqwest::Method;
use serde_json::{Value, json};

use super::support::*;
use crate::world::{A, B, PROJECTS, PlumbWorld};

/// The project holds a published pack, a registered configuration and a reviewed change with a
/// finding, so "changes nothing" is checked against real state.
async fn baseline(world: &mut PlumbWorld, case: &str) {
    world.note("case", json!(case));
    let pack = json!({"rules": [{"id": "no-unwrap", "category": "correctness", "severity": "medium", "intent": "Do not unwrap values that can be absent."}]});
    world.publish_pack("base", "1", pack).await.expect(&[201]);
    world.config(A)["extends"] = json!(["base@1"]);
    world.ensure_config(A).await;
    let (result, finding) = reviewed_finding(
        world,
        A,
        "c-base",
        "src/base.rs",
        "correctness",
        "unwraps an absent customer",
    )
    .await;
    world.note("review", result["reviewId"].clone());
    world.note("finding", finding["id"].clone());
    let state = observable_state(world).await;
    world.note("state", state);
}

/// What a refused call must not change: configurations, rules, the reviewed change and its review.
async fn observable_state(world: &mut PlumbWorld) -> Value {
    let maintainer = Some(world.keys(A).maintainer);
    let integration = Some(world.keys(A).integration);
    let configurations = world
        .call(
            "listConfigurations",
            Method::GET,
            &format!("/v1/projects/{}/configurations", PROJECTS[A]),
            maintainer.clone(),
            Body::None,
        )
        .await;
    let rules = world.rules(A, None).await;
    let change = world.change_state(A, "c-base").await;
    let review_id = world.noted("review");
    let review = world
        .call(
            "getReview",
            Method::GET,
            &format!("/v1/reviews/{}", review_id.as_str().unwrap_or("")),
            integration,
            Body::None,
        )
        .await;
    json!({
        "configurations": configurations.expect(&[200]),
        "rules": rules,
        "change": change,
        "review": review.expect(&[200]),
    })
}

#[given("a call with no key")]
#[given("the project's integration key where a maintainer key is needed")]
#[given("a project key where an organization key is needed")]
#[given("project B's integration key on project A's path")]
#[given("a review request that names no change")]
#[given("a file whose content does not hash to its digest")]
#[given("a feedback event about a finding plumb never returned for the project")]
#[given("a rule decision that is neither accept nor reject")]
#[given("a report window of zero days")]
#[given("a rule status filter the contract does not list")]
#[given("a review of another project, fetched with project B's key")]
#[given("an audit that does not exist for the project")]
#[given("a change plumb never reviewed for the project")]
#[given("a rule that does not exist for the project")]
#[given("a configuration version the project never registered")]
#[given("a snapshot manifest that names a file not yet uploaded")]
#[given("a rule pack version already published with other content")]
#[given("a decision on a rule that is not waiting for one")]
async fn refusal_case(world: &mut PlumbWorld, step: &cucumber::gherkin::Step) {
    baseline(world, &step.value).await;
}

#[when(regex = r"^the caller sends (\w+)$")]
async fn caller_sends(world: &mut PlumbWorld, operation: String) {
    let case = world.noted("case").as_str().expect("case").to_string();
    let a = world.keys(A);
    let b = world.keys(B);
    let (pa, _pb) = (PROJECTS[A], PROJECTS[B]);
    let valid_review = crate::change::ChangeDraft::new("c-new", "r1")
        .modify("src/new.rs", "fn a() {}\n", "fn a() { b() }\n")
        .request();
    let rule_id = world
        .rules(A, None)
        .await
        .first()
        .and_then(|r| r["id"].as_str().map(str::to_string))
        .unwrap_or_else(|| "no-unwrap".into());
    let (method, path, key, body) = match case.as_str() {
        "a call with no key" => (
            Method::POST,
            format!("/v1/projects/{pa}/reviews"),
            None,
            Body::Json(valid_review),
        ),
        "the project's integration key where a maintainer key is needed" => (
            Method::PUT,
            format!("/v1/projects/{pa}/config"),
            Some(a.integration),
            Body::Json(json!({"extends": ["base@1"]})),
        ),
        "a project key where an organization key is needed" => (
            Method::PUT,
            "/v1/packs/other/versions/1".into(),
            Some(a.maintainer),
            Body::Json(json!({"rules": [{"id": "r", "category": "correctness", "intent": "x"}]})),
        ),
        "project B's integration key on project A's path" => (
            Method::GET,
            format!("/v1/projects/{pa}/changes/c-base"),
            Some(b.integration),
            Body::None,
        ),
        "a review request that names no change" => (
            Method::POST,
            format!("/v1/projects/{pa}/reviews"),
            Some(a.integration),
            Body::Json(json!({"schema": "plumb.review/v1"})),
        ),
        "a file whose content does not hash to its digest" => {
            let digest = plumb_testkit::digest(b"what the digest promises");
            (
                Method::PUT,
                format!("/v1/blobs/{digest}"),
                Some(a.integration),
                Body::Raw(b"something else".to_vec(), "application/octet-stream"),
            )
        }
        "a feedback event about a finding plumb never returned for the project" => (
            Method::POST,
            format!("/v1/projects/{pa}/feedback"),
            Some(a.integration),
            Body::Json(
                json!({"events": [reply("f-never-returned", "wrong", "m-1", "maintainer")]}),
            ),
        ),
        "a rule decision that is neither accept nor reject" => (
            Method::POST,
            format!("/v1/projects/{pa}/rules/{rule_id}/decision"),
            Some(a.maintainer),
            Body::Json(json!({"decision": "maybe"})),
        ),
        "a report window of zero days" => (
            Method::GET,
            format!("/v1/projects/{pa}/report?windowDays=0"),
            Some(a.maintainer),
            Body::None,
        ),
        "a rule status filter the contract does not list" => (
            Method::GET,
            format!("/v1/projects/{pa}/rules?status=archived"),
            Some(a.maintainer),
            Body::None,
        ),
        "a review of another project, fetched with project B's key" => {
            let id = world.noted("review");
            (
                Method::GET,
                format!("/v1/reviews/{}", id.as_str().unwrap_or("")),
                Some(b.integration),
                Body::None,
            )
        }
        "an audit that does not exist for the project" => (
            Method::GET,
            "/v1/audits/a-does-not-exist".into(),
            Some(a.integration),
            Body::None,
        ),
        "a change plumb never reviewed for the project" => (
            Method::GET,
            format!("/v1/projects/{pa}/changes/c-never-reviewed"),
            Some(a.integration),
            Body::None,
        ),
        "a rule that does not exist for the project" => (
            Method::POST,
            format!("/v1/projects/{pa}/rules/r-does-not-exist/decision"),
            Some(a.maintainer),
            Body::Json(json!({"decision": "accept"})),
        ),
        "a configuration version the project never registered" => (
            Method::POST,
            format!("/v1/projects/{pa}/configurations/999/activate"),
            Some(a.maintainer),
            Body::None,
        ),
        "a snapshot manifest that names a file not yet uploaded" => {
            let missing = plumb_testkit::digest(b"never uploaded");
            let manifest = serde_json::to_vec(
                &json!({"files": [{"path": "src/ghost.rs", "digest": missing}]}),
            )
            .expect("json");
            let digest = plumb_testkit::digest(&manifest);
            world.note("missing_blob", json!(missing));
            (
                Method::PUT,
                format!("/v1/snapshots/{digest}"),
                Some(a.integration),
                Body::Raw(manifest, "application/json"),
            )
        }
        "a rule pack version already published with other content" => (
            Method::PUT,
            "/v1/packs/base/versions/1".into(),
            Some(a.organization_key),
            Body::Json(
                json!({"rules": [{"id": "something-else", "category": "security", "intent": "Different content."}]}),
            ),
        ),
        "a decision on a rule that is not waiting for one" => {
            let active = world
                .rules(A, Some("active"))
                .await
                .first()
                .and_then(|r| r["id"].as_str().map(str::to_string))
                .unwrap_or_else(|| {
                    panic!("the project lists no active rule, though it extends base@1")
                });
            (
                Method::POST,
                format!("/v1/projects/{pa}/rules/{active}/decision"),
                Some(a.maintainer),
                Body::Json(json!({"decision": "accept"})),
            )
        }
        other => panic!("no such refusal case: {other}"),
    };
    let answer = world.call(&operation, method, &path, key, body).await;
    world.answer = Some(answer);
}

#[then(regex = r"^plumb answers (\d{3})$")]
async fn plumb_answers(world: &mut PlumbWorld, status: u16) {
    let answer = world.answer.as_ref().expect("answer");
    answer.expect(&[status]);
    if !world.notes.contains_key("missing_blob") {
        let code = answer.code().unwrap_or("");
        assert!(
            !code.is_empty(),
            "{} refused with {status} but without the contract's Error body: {}",
            answer.operation,
            answer.body
        );
    }
    if status == 400 {
        assert!(
            answer.body["message"]
                .as_str()
                .is_some_and(|m| !m.is_empty()),
            "a 400 must name the rule the message broke: {}",
            answer.body
        );
    }
    if world.notes.contains_key("missing_blob") {
        let missing = world.noted("missing_blob");
        assert!(
            answer.body["missing"]
                .as_array()
                .is_some_and(|m| m.contains(&missing)),
            "putSnapshot must list the file that is missing: {}",
            answer.body
        );
    }
}

#[then("no review, rule, configuration or outcome changes")]
async fn nothing_changes(world: &mut PlumbWorld) {
    let before = world.noted("state");
    let after = observable_state(world).await;
    assert_eq!(before, after, "a refused call changed plumb's state");
}
