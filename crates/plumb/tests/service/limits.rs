//! A job ends at its own limits, and a retry comes when sluice wants it (ARCH-LIMITS-AT-GATEWAY).

use std::time::{Duration, Instant};

use plumb_testkit::sluice::{Reply, When, gate};
use serde_json::{Value, json};

use crate::change::{ChangeDraft, source};
use crate::harness::{Plumb, config};

/// Review a small change under `limits`: the result, and how long it took.
async fn review(plumb: &Plumb, limits: Value) -> (Value, Duration) {
    let mut settings = config();
    settings["parameters"]["limits"] = limits;
    plumb.configure(settings).await;
    let change = ChangeDraft::new("c-1", "r1").modify(
        "src/a.rs",
        &source(9, &[]),
        &source(9, &[(5, "    let a = 1;")]),
    );
    let started = Instant::now();
    (plumb.review(&change).await, started.elapsed())
}

fn overloaded(retry_after: u64) -> Reply {
    Reply::Error {
        status: 503,
        code: "provider_unavailable".into(),
        retry_after: Some(retry_after),
    }
}

#[tokio::test]
async fn a_model_that_never_answers_ends_the_job_at_its_wall_clock() {
    let plumb = Plumb::start().await;
    let (_gate, closed) = gate();
    plumb
        .sluice
        .on(When::step("plumb_propose").held(closed), Reply::refusal());
    let (result, took) = review(&plumb, json!({"maxWallSeconds": 2})).await;
    assert_eq!(result["status"], "not_completed", "{result}");
    assert_eq!(result["limitsReached"], json!(["wallClock"]), "{result}");
    assert!(took < Duration::from_secs(10), "{took:?}");
    plumb.finish().await;
}

#[tokio::test]
async fn a_retry_waits_as_long_as_sluice_asks() {
    let plumb = Plumb::start().await;
    plumb
        .sluice
        .on(When::step("plumb_propose").times(1), overloaded(2));
    let (result, took) = review(&plumb, json!({})).await;
    assert_eq!(result["status"], "completed", "{result}");
    assert!(took >= Duration::from_secs(2), "{took:?}");
    plumb.finish().await;
}

#[tokio::test]
async fn a_wait_longer_than_the_job_may_take_ends_it_now() {
    let plumb = Plumb::start().await;
    plumb
        .sluice
        .on(When::step("plumb_propose"), overloaded(3600));
    let (result, took) = review(&plumb, json!({})).await;
    assert_eq!(result["status"], "not_completed", "{result}");
    let reason = result["reason"].as_str().expect("reason");
    assert!(reason.contains("wait 3600 seconds"), "{reason}");
    assert!(took < Duration::from_secs(10), "{took:?}");
    assert_eq!(plumb.sluice.requests_for("plumb_propose").len(), 1);
    plumb.finish().await;
}

#[tokio::test]
async fn a_spend_limit_without_a_price_is_not_taken_for_a_limit() {
    let plumb = Plumb::deploy(|d| d.prices.clear(), |toml| toml).await;
    let (result, _) = review(&plumb, json!({"maxUsd": 0.01})).await;
    assert_eq!(result["status"], "not_completed", "{result}");
    let reason = result["reason"].as_str().expect("reason");
    assert!(reason.contains("no price for the model"), "{reason}");
    assert_eq!(plumb.sluice.requests().len(), 0);
    plumb.finish().await;
}
