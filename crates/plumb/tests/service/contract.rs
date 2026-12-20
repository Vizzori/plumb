//! What plumb answers when a caller, a store or the edge does not behave (ARCH-INTAKE-GATE,
//! ARCH-EGRESS-GATEWAY).

use plumb_testkit::client::Body;
use plumb_testkit::sluice::{Reply, When};
use reqwest::Method;
use serde_json::{Value, json};

use crate::change::{ChangeDraft, source};
use crate::harness::{PROJECT, Plumb, config};

fn change() -> ChangeDraft {
    ChangeDraft::new("c-1", "r1").modify(
        "src/a.rs",
        &source(9, &[]),
        &source(9, &[(5, "    let a = 1;")]),
    )
}

/// A review request whose context makes it `bytes` long or more.
fn large(bytes: usize) -> Value {
    change()
        .context(json!({"body": "x".repeat(bytes), "source": {"system": "wiki"}}))
        .request()
}

#[tokio::test]
async fn a_large_change_is_reviewed_and_the_configured_size_is_the_limit() {
    let plumb = Plumb::start().await;
    plumb.configure(config()).await;
    // Above the two megabytes the web framework allows by itself.
    let id = plumb.submit_request(large(3 << 20)).await;
    let result = plumb.job("reviews", &id, 60).await;
    assert_eq!(result["status"], "completed", "{result}");
    plumb.finish().await;

    let plumb = Plumb::deploy(
        |_| {},
        |toml| toml.replacen("[server]", "[server]\nmax_body_bytes = 10000", 1),
    )
    .await;
    let path = format!("/v1/projects/{PROJECT}/reviews");
    let body = || Body::Json(large(20_000));
    let answer = plumb
        .call(Method::POST, &path, &plumb.keys.integration, body())
        .await;
    let refused = answer.expect(&[400]);
    assert_eq!(refused["code"], "contract_violation", "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .expect("message")
            .contains("10000"),
        "{refused}"
    );
    // Nobody without a key learns how much plumb would read.
    let stranger = plumb.call(Method::POST, &path, "no-such-key", body()).await;
    stranger.expect(&[401]);
    plumb.finish().await;
}

#[tokio::test]
async fn a_redirect_from_the_edge_leads_nowhere() {
    let plumb = Plumb::start().await;
    plumb.configure(config()).await;
    plumb.sluice.on(
        When::any(),
        Reply::Raw {
            status: 307,
            headers: vec![("location", plumb.canary.url("/v1/messages"))],
            body: String::new(),
        },
    );
    let result = plumb.review(&change()).await;
    assert_eq!(result["status"], "not_completed", "{result}");
    assert_eq!(plumb.canary.hits(), Vec::<String>::new());
    plumb.finish().await;
}

#[tokio::test]
async fn a_store_that_fails_is_not_an_unknown_finding() {
    let plumb = Plumb::start().await;
    plumb.configure(config()).await;
    let shown = || json!([{"type": "shown", "findingId": "f-1", "shown": true}]);
    let unknown = plumb.feedback(shown()).await;
    assert_eq!(unknown.expect(&[400])["code"], "finding_unknown");
    let store = plumb.stores.connect_as("review").await.expect("store");
    store
        .batch_execute("ALTER TABLE review.ledger RENAME TO elsewhere")
        .await
        .expect("rename");
    plumb.feedback(shown()).await.expect(&[500]);
    plumb.finish().await;
}
