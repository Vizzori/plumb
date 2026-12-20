//! Model answers plumb cannot use (REVIEW-FAIL-LOUD).

use plumb_testkit::sluice::{Reply, When};
use serde_json::{Value, json};

use crate::change::{ChangeDraft, candidate, source};
use crate::harness::{Plumb, config};

fn change() -> ChangeDraft {
    ChangeDraft::new("c-1", "r1").modify(
        "src/a.rs",
        &source(20, &[]),
        &source(20, &[(8, "    let n = v[9]; // DEFECT")]),
    )
}

fn defect() -> Value {
    candidate(
        "src/a.rs",
        (8, 8),
        "correctness",
        "high",
        0.9,
        "indexes past the end",
    )
}

#[tokio::test]
async fn a_review_no_model_answered_is_not_a_clean_one() {
    let plumb = Plumb::start().await;
    plumb.configure(config()).await;
    for (revision, reply, why) in [
        ("r1", Reply::text("I found no defects."), "tool"),
        ("r2", Reply::refusal(), "refused"),
        (
            "r3",
            Reply::cut_off("plumb_propose", json!({"candidates": []})),
            "cut off",
        ),
        (
            "r4",
            Reply::Raw {
                status: 200,
                headers: vec![],
                body: String::new(),
            },
            "Messages",
        ),
    ] {
        plumb.sluice.on(When::step("plumb_propose"), reply);
        let mut change = change();
        change.revision = revision.into();
        let result = plumb.review(&change).await;
        assert_eq!(result["status"], "not_completed", "{result}");
        assert!(
            result["reason"].as_str().unwrap_or("").contains(why),
            "{result}"
        );
    }
    plumb.finish().await;
}

#[tokio::test]
async fn an_answer_that_breaks_off_is_asked_for_again() {
    let plumb = Plumb::start().await;
    plumb.configure(config()).await;
    plumb.plant("DEFECT", defect());
    plumb.sluice.on(
        When::step("plumb_propose").times(1),
        Reply::BreaksOff("{\"content\": [".into()),
    );
    let result = plumb.review(&change()).await;
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(result["findings"].as_array().map(Vec::len), Some(1));
    assert_eq!(plumb.sluice.requests_for("plumb_propose").len(), 2);
    plumb.finish().await;
}
