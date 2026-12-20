//! A learned rule takes effect only when every step that validates it said so
//! (LEARN-RULE-VALIDATION, LEARN-RULE-LIFECYCLE).

use plumb_testkit::sluice::{Reply, When};
use serde_json::{Value, json};

use crate::change::{ChangeDraft, candidate, source};
use crate::harness::{Plumb, config, eventually};

const CLAIM: &str = "misses a null check in the DTO mapper";

fn answers(plumb: &Plumb, step: &str, input: Value) {
    plumb.sluice.on(When::step(step), Reply::Tool(input));
}

/// Three findings under `src/api/dto/`, each in its own change, dismissed by two people.
async fn dismissals(plumb: &Plumb) {
    answers(
        plumb,
        "plumb_classify",
        json!({"class": "falsePositive", "argument": false}),
    );
    let mut replies = Vec::new();
    for n in 1..=3 {
        let path = format!("src/api/dto/m{n}.rs");
        let defect = candidate(&path, (8, 8), "correctness", "medium", 0.9, CLAIM);
        answers(plumb, "plumb_propose", json!({"candidates": [defect]}));
        let change = ChangeDraft::new(&format!("c-{n}"), "r1").modify(
            &path,
            &source(20, &[]),
            &source(20, &[(8, "    let name = dto.name;")]),
        );
        let result = plumb.review(&change).await;
        let id = result["findings"][0]["id"].as_str().expect("finding");
        replies.push(
            json!({"type": "reply", "findingId": id, "text": "The mapper gets checked input.",
                   "author": {"id": format!("m-{}", n % 2), "role": "maintainer"}}),
        );
    }
    plumb.feedback(json!(replies)).await.expect(&[202]);
}

async fn status_becomes(plumb: &Plumb, seconds: u64, status: &str) {
    eventually(seconds, &format!("the rule becomes {status}"), async || {
        plumb
            .learned_rules()
            .await
            .iter()
            .any(|r| r["status"] == status)
    })
    .await;
    let rules = plumb.learned_rules().await;
    assert_eq!(rules.len(), 1, "one group is one rule: {rules:?}");
}

#[tokio::test]
async fn a_critic_that_fails_is_asked_again_about_the_same_rule() {
    let plumb = Plumb::start().await;
    let mut settings = config();
    settings["rules"] = json!([{"id": "dto-null", "category": "correctness",
                                "intent": "A DTO mapper checks every nullable field."}]);
    plumb.configure(settings).await;
    answers(&plumb, "plumb_critic", json!({"verdict": "accept"}));
    plumb
        .sluice
        .on(When::step("plumb_critic").times(1), Reply::refusal());
    dismissals(&plumb).await;
    status_becomes(&plumb, 20, "shadow").await;
    let asked = plumb.sluice.requests_for("plumb_critic");
    assert_eq!(asked.len(), 2);
    assert!(
        asked[0].contains("project.dto-null") && asked[0].contains("checks every nullable field"),
        "the critic sees the explicit rules"
    );
    plumb.finish().await;
}

#[tokio::test]
async fn a_rule_whose_replay_never_completes_is_rejected_not_promoted() {
    let plumb = Plumb::start().await;
    plumb.configure(config()).await;
    answers(&plumb, "plumb_critic", json!({"verdict": "accept"}));
    dismissals_with_another_model(&plumb).await;
    eventually(10, "the rule is registered", async || {
        !plumb.learned_rules().await.is_empty()
    })
    .await;
    status_becomes(&plumb, 40, "rejected").await;
    let reason = plumb
        .query(
            "rules",
            "SELECT COALESCE(max(reason), '') FROM rules.learned",
        )
        .await;
    assert!(
        reason.contains("could not validate") && reason.contains("did not complete"),
        "{reason}"
    );
    plumb.finish().await;
}

/// The dismissals, with a new proposing model in effect before the miner runs, so a replay has
/// no recorded answer to use, and that model refuses.
async fn dismissals_with_another_model(plumb: &Plumb) {
    let mut none_yet = config();
    none_yet["parameters"]["learning"] = json!({"minSimilarDismissals": 4});
    plumb.configure(none_yet).await;
    dismissals(plumb).await;
    plumb.sluice.on(
        When::step("plumb_propose").model("other-model"),
        Reply::refusal(),
    );
    let mut settings = config();
    settings["parameters"]["models"]["propose"]["model"] = json!("other-model");
    plumb.configure(settings).await;
}
