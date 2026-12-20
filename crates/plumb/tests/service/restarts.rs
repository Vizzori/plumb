//! Every job and every piece of feedback plumb accepted ends, whatever happens to the daemon, the
//! model or another review meanwhile (REVIEW-FAIL-LOUD, REVIEW-NO-REPEATS, LEARN-OUTCOMES).

use std::time::Duration;

use plumb_testkit::sluice::{Reply, When, gate};
use serde_json::{Value, json};

use crate::change::{ChangeDraft, candidate, source};
use crate::harness::{Plumb, config, eventually};

const PATH: &str = "src/a.rs";

fn defective(id: &str, revision: &str) -> ChangeDraft {
    ChangeDraft::new(id, revision).modify(
        PATH,
        &source(20, &[]),
        &source(20, &[(8, "    let n = v[9]; // DEFECT")]),
    )
}

fn defect() -> Value {
    candidate(
        PATH,
        (8, 8),
        "correctness",
        "high",
        0.9,
        "indexes past the end",
    )
}

async fn plumb() -> Plumb {
    let plumb = Plumb::start().await;
    plumb.configure(config()).await;
    plumb.plant("DEFECT", defect());
    plumb
}

async fn held(plumb: &Plumb) {
    eventually(10, "the model is asked", async || plumb.sluice.held() > 0).await;
}

/// The one finding of a change's first review.
async fn finding(plumb: &Plumb, change: &str) -> String {
    let result = plumb.review(&defective(change, "r1")).await;
    result["findings"][0]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("no finding: {result}"))
        .to_string()
}

fn reply(finding: &str) -> Value {
    json!([{"type": "reply", "findingId": finding, "text": "The caller checks it.",
            "author": {"id": "maintainer-1", "role": "maintainer"}}])
}

async fn status_becomes(plumb: &Plumb, change: &str, status: &str) {
    eventually(20, &format!("{change} becomes {status}"), async || {
        plumb.finding_status(change).await == status
    })
    .await;
}

#[tokio::test]
async fn a_review_and_an_audit_a_restart_cuts_off_say_so() {
    let mut plumb = plumb().await;
    let (_gate, closed) = gate();
    plumb
        .sluice
        .on(When::step("plumb_propose").held(closed), Reply::refusal());
    let review = plumb.submit(&defective("c-1", "r1")).await;
    let running = plumb.job("reviews", &review, 0).await;
    assert_eq!(running["status"], "running", "{running}");
    assert_eq!(running["changeId"], "c-1", "{running}");
    assert_eq!(running["revision"], "r1", "{running}");
    let digest = plumb
        .upload_snapshot(&[(PATH.to_string(), source(20, &[]))].into())
        .await;
    let audit = plumb
        .submit_audit(
            json!({"schema": "plumb.audit/v1", "snapshot": {"digest": digest}, "scope": "whole"}),
        )
        .await;
    eventually(10, "both models are asked", async || {
        plumb.sluice.held() == 2
    })
    .await;

    plumb.restart().await;

    for (kind, id) in [("reviews", review), ("audits", audit)] {
        let ended = plumb.job(kind, &id, 0).await;
        assert_eq!(ended["status"], "not_completed", "{ended}");
        let reason = ended["reason"].as_str().expect("reason");
        assert!(reason.contains("restarted"), "{ended}");
        assert_eq!(ended["findings"], json!([]));
        if kind == "reviews" {
            assert_eq!(ended["changeId"], "c-1", "{ended}");
            assert_eq!(ended["revision"], "r1", "{ended}");
        }
    }
    plumb.finish().await;
}

#[tokio::test]
async fn feedback_a_restart_cuts_off_is_applied_afterwards() {
    let mut plumb = plumb().await;
    let id = finding(&plumb, "c-1").await;
    let (_gate, closed) = gate();
    // The newest rule answers first.
    plumb.sluice.on(
        When::step("plumb_classify"),
        Reply::Tool(json!({"class": "falsePositive", "argument": false})),
    );
    plumb.sluice.on(
        When::step("plumb_classify").held(closed).times(1),
        Reply::refusal(),
    );
    plumb.feedback(reply(&id)).await.expect(&[202, 204]);
    held(&plumb).await;
    plumb.restart().await;
    status_becomes(&plumb, "c-1", "dismissed").await;
    plumb.finish().await;
}

#[tokio::test]
async fn feedback_a_model_failed_on_is_tried_again_and_counts_once() {
    let plumb = plumb().await;
    let id = finding(&plumb, "c-1").await;
    plumb.sluice.on(
        When::step("plumb_classify"),
        Reply::Tool(json!({"class": "falsePositive", "argument": false})),
    );
    plumb
        .sluice
        .on(When::step("plumb_classify").times(1), Reply::refusal());
    plumb.feedback(reply(&id)).await.expect(&[202, 204]);
    status_becomes(&plumb, "c-1", "dismissed").await;
    assert_eq!(plumb.sluice.requests_for("plumb_classify").len(), 2);
    let replies = plumb
        .query("outcomes", "SELECT count(*)::text FROM outcomes.replies")
        .await;
    assert_eq!(replies, "1");
    plumb.finish().await;
}

#[tokio::test]
async fn a_change_closed_while_its_last_review_runs_gets_its_outcome_when_it_ends() {
    let plumb = plumb().await;
    finding(&plumb, "c-1").await;
    let (open, closed) = gate();
    plumb.sluice.on(
        When::step("plumb_propose").held(closed).times(1),
        Reply::Tool(json!({"candidates": []})),
    );
    let fixed = defective("c-1", "r1").next_revision("r2", &[(PATH, &source(20, &[]))]);
    let last = plumb.submit(&fixed).await;
    held(&plumb).await;
    plumb
        .feedback(json!([{"type": "change_closed", "changeId": "c-1", "state": "merged", "revision": "r2"}]))
        .await
        .expect(&[202, 204]);
    eventually(10, "the change closes", async || {
        plumb.change_state("c-1").await["closed"].is_object()
    })
    .await;
    assert_ne!(plumb.finding_status("c-1").await, "addressed");
    open.send(true).expect("open");
    plumb.job("reviews", &last, 60).await;
    status_becomes(&plumb, "c-1", "addressed").await;
    plumb.finish().await;
}

#[tokio::test]
async fn a_last_review_that_did_not_complete_shows_nothing_is_fixed() {
    let plumb = plumb().await;
    finding(&plumb, "c-1").await;
    plumb
        .sluice
        .on(When::step("plumb_propose"), Reply::refusal());
    let fixed = defective("c-1", "r1").next_revision("r2", &[(PATH, &source(20, &[]))]);
    assert_eq!(plumb.review(&fixed).await["status"], "not_completed");
    plumb
        .feedback(json!([{"type": "change_closed", "changeId": "c-1", "state": "merged", "revision": "r2"}]))
        .await
        .expect(&[202, 204]);
    eventually(10, "the outcome is derived", async || {
        let derived = "SELECT count(outcome)::text FROM outcomes.statuses";
        plumb.query("outcomes", derived).await == "1"
    })
    .await;
    assert_ne!(plumb.finding_status("c-1").await, "addressed");
    plumb.finish().await;
}

#[tokio::test]
async fn reviews_of_two_revisions_at_once_return_a_finding_once() {
    let plumb = plumb().await;
    let (open, closed) = gate();
    let confirmed = json!({"verdict": "confirmed", "confidence": 0.95, "evidence": []});
    plumb.sluice.on(
        When::step("plumb_verify").held(closed),
        Reply::Tool(confirmed),
    );
    let first = plumb.submit(&defective("c-1", "r1")).await;
    let second = plumb.submit(&defective("c-1", "r2")).await;
    eventually(10, "both reviews verify it", async || {
        plumb.sluice.held() == 2
    })
    .await;
    open.send(true).expect("open");
    let mut returned = 0;
    for id in [first, second] {
        let result = plumb.job("reviews", &id, 60).await;
        assert_eq!(result["status"], "completed", "{result}");
        returned += result["findings"].as_array().expect("findings").len();
    }
    assert_eq!(returned, 1);
    plumb.finish().await;
}

#[tokio::test]
async fn one_defect_in_two_changes_is_two_findings() {
    let plumb = plumb().await;
    let (first, second) = (finding(&plumb, "c-1").await, finding(&plumb, "c-2").await);
    assert_ne!(first, second);
    plumb
        .feedback(
            json!([{"type": "thread", "findingId": second, "state": "resolved",
                          "author": {"id": "maintainer-1", "role": "maintainer"}}]),
        )
        .await
        .expect(&[202, 204]);
    status_becomes(&plumb, "c-2", "dismissed").await;
    assert_ne!(plumb.finding_status("c-1").await, "dismissed");
    plumb.finish().await;
}

#[tokio::test]
async fn more_reviews_at_once_than_connections_all_finish() {
    let plumb = plumb().await;
    let (open, closed) = gate();
    plumb.sluice.on(
        When::step("plumb_propose").held(closed),
        Reply::Tool(json!({"candidates": [defect()]})),
    );
    let mut ids = Vec::new();
    for n in 0..24 {
        ids.push(plumb.submit(&defective(&format!("c-{n}"), "r1")).await);
    }
    eventually(20, "every review asks", async || plumb.sluice.held() == 24).await;
    open.send(true).expect("open");
    let all = async {
        for id in &ids {
            let result = plumb.job("reviews", id, 60).await;
            assert_eq!(result["status"], "completed", "{result}");
        }
    };
    tokio::time::timeout(Duration::from_secs(60), all)
        .await
        .expect("every review ends");
    plumb.finish().await;
}
