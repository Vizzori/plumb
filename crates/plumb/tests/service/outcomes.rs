//! What became of a finding (LEARN-OUTCOMES, LEARN-METRIC), where the scenarios stop short.

use plumb_testkit::client::Body;
use reqwest::Method;
use serde_json::json;

use crate::change::{ChangeDraft, candidate};
use crate::harness::{PROJECT, Plumb, config, eventually};

const PATH: &str = "src/a.rs";
const BEFORE: &str = "fn f(i: usize) {\n}\n";
const DEFECT: &str = "fn f(i: usize) {\n    let a = i;\n    v[a] // DEFECT\n}\n";

/// Review the defect, then `next` as the final revision, which the model finds nothing in, and
/// close the change; the finding's status once its outcome is there.
async fn status_after(next: impl Fn(&ChangeDraft) -> ChangeDraft) -> String {
    let plumb = Plumb::start().await;
    plumb.configure(config()).await;
    plumb.plant(
        "DEFECT",
        candidate(
            PATH,
            (3, 3),
            "correctness",
            "high",
            0.9,
            "indexes past the end",
        ),
    );
    let first = ChangeDraft::new("c-1", "r1").modify(PATH, BEFORE, DEFECT);
    let result = plumb.review(&first).await;
    assert_eq!(result["findings"].as_array().map(Vec::len), Some(1));
    plumb.sluice.on(
        plumb_testkit::sluice::When::step("plumb_propose"),
        plumb_testkit::sluice::Reply::Tool(json!({"candidates": []})),
    );
    plumb.review(&next(&first)).await;
    plumb
        .feedback(json!([{"type": "change_closed", "changeId": "c-1", "state": "merged", "revision": "r2"}]))
        .await
        .expect(&[202]);
    eventually(10, "the outcome is derived", async || {
        let derived = "SELECT count(outcome)::text FROM outcomes.statuses";
        plumb.query("outcomes", derived).await == "1"
    })
    .await;
    let status = plumb.finding_status("c-1").await;
    plumb.finish().await;
    status
}

#[tokio::test]
async fn a_guard_before_the_line_addresses_the_finding() {
    let fixed = DEFECT.replace("let a = i;", "let a = i.min(v.len() - 1);");
    let status = status_after(|first| first.next_revision("r2", &[(PATH, &fixed)])).await;
    assert_eq!(status, "addressed");
}

#[tokio::test]
async fn taking_the_file_out_of_the_change_addresses_the_finding() {
    let status = status_after(|first| {
        let mut next = first.next_revision("r2", &[("src/b.rs", "fn g() {}\n")]);
        // Against the same target branch as before, where the file is as it was.
        next.base_revision = first.base_revision.clone();
        next
    })
    .await;
    assert_eq!(status, "addressed");
}

#[tokio::test]
async fn a_report_over_any_window_is_a_report() {
    let plumb = Plumb::start().await;
    plumb.configure(config()).await;
    let path = format!("/v1/projects/{PROJECT}/report?windowDays={}", i64::MAX);
    let answer = plumb
        .call(Method::GET, &path, &plumb.keys.maintainer, Body::None)
        .await;
    answer.expect(&[200]);
    plumb.finish().await;
}
