//! CONTRACT-REVIEW-REQUEST, CONTRACT-REVIEW-RESULT, CONTRACT-CONTEXT, CONTRACT-FEEDBACK.

use cucumber::{given, then, when};
use serde_json::json;

use super::support::*;
use crate::change::{ChangeDraft, source};
use crate::world::{A, PlumbWorld};

const TICKET: &str =
    "PAY-7: Split a payment. Acceptance criterion: a split accepts between two and five payees.";

// --- CONTRACT-REVIEW-REQUEST: A link in the context is not followed

#[given("a request whose only context item says the details are on a page at a URL")]
async fn context_with_url(world: &mut PlumbWorld) {
    let url = world.plumb().await.canary.url("/wiki/payee-limits");
    let script = world.script().await;
    script.context(
        "/wiki/payee-limits",
        json!({"missing": [{"source": "tracker PAY-12", "reference": url}]}),
    );
    world.note("url", json!(url));
    world.change = Some(
        ChangeDraft::new("c-link", "r1")
            .modify(
                "src/payments/split.rs",
                &source(30, &[]),
                &source(30, &[(12, "    let payees = request.payees;")]),
            )
            .context(json!({
                "body": format!("The details are on the page at {url}"),
                "source": {"system": "tracker", "ref": "PAY-12"},
            })),
    );
}

#[then("plumb makes no request to that URL")]
async fn no_request_to_url(world: &mut PlumbWorld) {
    assert_completed(world.result());
    let hits = world.env().canary.hits();
    assert!(
        hits.is_empty(),
        "plumb requested the page the context linked to: {hits:?}"
    );
}

#[then("the result notes that the referenced page was not included")]
async fn notes_missing_page(world: &mut PlumbWorld) {
    let url = world.noted("url");
    let url = url.as_str().expect("url");
    let missing = world.result()["missingContext"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        missing
            .iter()
            .any(|m| m.as_str().unwrap_or("").contains(url)),
        "missingContext does not name the page {url}: {missing:?}"
    );
}

// --- CONTRACT-REVIEW-REQUEST: A request without a diff is refused

#[given("a review request that names a change and a revision but carries no diff")]
async fn request_without_diff(world: &mut PlumbWorld) {
    let mut draft =
        ChangeDraft::new("c-nodiff", "r1").modify("src/a.rs", "fn a() {}\n", "fn a() { b() }\n");
    draft.without_diff = true;
    world.change = Some(draft);
}

#[when("the integrator submits it")]
async fn integrator_submits(world: &mut PlumbWorld) {
    let answer = world.submit(A).await;
    world.answer = Some(answer);
}

#[then("plumb refuses it with the error code for a missing diff")]
async fn refused_missing_diff(world: &mut PlumbWorld) {
    assert_refusal(
        world.answer.as_ref().expect("answer"),
        400,
        &["diff_missing"],
        "diff",
    );
}

// --- CONTRACT-REVIEW-RESULT: The integrator fetches a completed result

#[given("a review that completed with two findings")]
async fn review_with_two_findings(world: &mut PlumbWorld) {
    let url = world.plumb().await.canary.url("/design/split");
    let script = world.script().await;
    let head = source(
        60,
        &[
            (20, "    let a = x.unwrap(); // DEFECT-ONE"),
            (45, "    let b = y[index]; // DEFECT-TWO"),
        ],
    );
    script.plant(
        "DEFECT-ONE",
        crate::change::candidate(
            "src/split.rs",
            (20, 20),
            "correctness",
            "high",
            0.9,
            "unwraps a value that is None for an empty split",
        ),
    );
    script.plant(
        "DEFECT-TWO",
        crate::change::candidate(
            "src/split.rs",
            (45, 45),
            "correctness",
            "medium",
            0.8,
            "indexes past the end when index equals the payee count",
        ),
    );
    world.change = Some(
        ChangeDraft::new("c-two", "r1")
            .modify("src/split.rs", &source(60, &[]), &head)
            .context(json!({"body": format!("Design notes: {url}"), "source": {"system": "wiki"}, "links": [{"rel": "design", "ref": url}]})),
    );
    let result = world.review(A).await;
    assert_completed(&result);
    assert_eq!(
        placed(&result).len(),
        2,
        "the review did not return its two findings: {result}"
    );
}

#[when("the integrator fetches the result")]
async fn integrator_fetches(world: &mut PlumbWorld) {
    let id = world.result()["reviewId"]
        .as_str()
        .expect("reviewId")
        .to_string();
    let fetched = world.wait_review(A, &id).await;
    world.previous = world.result.replace(fetched);
}

#[then("the result holds both findings with their locations")]
async fn holds_both_findings(world: &mut PlumbWorld) {
    let findings = placed(world.result());
    let mut lines: Vec<(String, i64)> = findings
        .iter()
        .map(|f| {
            (
                f["location"]["path"].as_str().unwrap_or("").to_string(),
                f["location"]["startLine"].as_i64().unwrap_or(0),
            )
        })
        .collect();
    lines.sort();
    assert_eq!(
        lines,
        vec![
            ("src/split.rs".to_string(), 20),
            ("src/split.rs".to_string(), 45)
        ],
        "findings: {findings:?}"
    );
}

#[then("plumb has opened no connection except to sluice")]
async fn only_sluice(world: &mut PlumbWorld) {
    let env = world.env();
    assert!(
        env.canary.hits().is_empty(),
        "plumb fetched a link from the context: {:?}",
        env.canary.hits()
    );
    assert!(
        !env.sluice.requests().is_empty(),
        "plumb never reached sluice, so the review cannot have used a model"
    );
}

// --- CONTRACT-CONTEXT: A tracker ticket is the only context

#[given("a request whose only context item is the text of a tracker ticket and its source")]
async fn ticket_only(world: &mut PlumbWorld) {
    let script = world.script().await;
    script.context(
        "between two and five payees",
        json!({"expectations": [{"statement": "A split accepts 2 to 5 payees", "quote": "a split accepts between two and five payees", "source": "jira PAY-7"}]}),
    );
    world.change = Some(
        ChangeDraft::new("c-ticket", "r1")
            .modify(
                "src/split.rs",
                &source(30, &[]),
                &source(30, &[(10, "    validate(payees);")]),
            )
            .context(json!({"body": TICKET, "source": {"system": "jira", "ref": "PAY-7"}})),
    );
}

#[then("the review completes")]
async fn review_completes(world: &mut PlumbWorld) {
    assert_completed(world.result());
}

#[then("the result lists the expectations plumb read from the ticket")]
async fn lists_expectations(world: &mut PlumbWorld) {
    let expectations = world.result()["expectations"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let found = expectations
        .iter()
        .find(|e| {
            e["quote"]
                .as_str()
                .unwrap_or("")
                .contains("between two and five payees")
        })
        .unwrap_or_else(|| panic!("no expectation quotes the ticket: {expectations:?}"));
    assert!(
        found["source"].as_str().unwrap_or("").contains("PAY-7"),
        "the expectation does not name its source: {found}"
    );
    assert_eq!(
        found["trust"], "unknown",
        "an item without a trust level must be read as untrusted: {found}"
    );
}

// --- CONTRACT-FEEDBACK: An event about an unknown finding is refused

#[given("a finding identifier that plumb never returned for the project")]
async fn unknown_finding(world: &mut PlumbWorld) {
    // The project has a real finding, so "unknown" is about this identifier, not an empty project.
    reviewed_finding(
        world,
        A,
        "c-known",
        "src/known.rs",
        "correctness",
        "reads a closed file handle",
    )
    .await;
    world.note("finding", json!("f-never-returned-0001"));
}

#[when("the integrator sends a reply event for it")]
async fn send_reply_for_unknown(world: &mut PlumbWorld) {
    let id = world.noted("finding");
    let event = reply(
        id.as_str().expect("id"),
        "This is fine.",
        "m-1",
        "maintainer",
    );
    world.answer = Some(world.feedback(A, vec![event]).await);
}

#[then("plumb refuses the event with the error code for an unknown finding")]
async fn refused_unknown_finding(world: &mut PlumbWorld) {
    assert_refusal(
        world.answer.as_ref().expect("answer"),
        400,
        &["finding_unknown"],
        "finding",
    );
}

// --- Shared: the generic "plumb reviews" steps

pub async fn review_now(world: &mut PlumbWorld) {
    if world.change.is_none() {
        world.change = Some(ChangeDraft::new("c-default", "r1").modify(
            "src/lib.rs",
            &source(20, &[]),
            &source(20, &[(10, "    let total = a + b;")]),
        ));
    }
    world.review(A).await;
}

#[when("plumb reviews the change")]
#[when("plumb reviews it")]
#[when("plumb reviews a change")]
#[when("plumb prepares the result")]
#[when("verification reads that code")]
#[when("plumb decides the depth")]
#[when("triage, the reviewers and the gate ask the rules client for the effective rules of a file")]
async fn plumb_reviews(world: &mut PlumbWorld) {
    review_now(world).await;
}
