//! MODEL-CHOICE, ARCH-SINGLE-EGRESS, ARCH-LIMITS-AT-GATEWAY and ARCH-GATEWAY-RETRIES.

use std::time::{Duration, Instant};

use cucumber::{given, then, when};
use plumb::gateway::{CallOutcome, JobLimits, Limit, ModelAnswer, ModelError, ModelRequest, Step};
use plumb::project::{JobId, ProjectRef};
use plumb_testkit::deployment::Profile;
use plumb_testkit::sluice::{Reply, When};
use serde_json::json;

use super::support::*;
use crate::change::{ChangeDraft, candidate, source};
use crate::world::{A, ORG, PROJECTS, PlumbWorld};

type Sent = Result<ModelAnswer, ModelError>;

/// A propose request as the review engine's model client would hand it to the model port.
fn model_request(
    job: &str,
    profile: Option<&str>,
    retry_attempts: u32,
    max_usd: Option<f64>,
) -> ModelRequest {
    ModelRequest {
        job: Some(JobId(job.to_string())),
        project: ProjectRef::new(ORG, PROJECTS[A]),
        step: Some(Step::Propose),
        provider: Some("family-a".into()),
        model: Some("proposer-model".into()),
        profile: profile.map(str::to_string),
        limits: Some(JobLimits {
            max_tokens: None,
            max_steps: None,
            max_wall_seconds: None,
            max_usd,
            retry_attempts,
        }),
        replay: Some(false),
        body: json!({
            "model": "proposer-model",
            "max_tokens": 1024,
            "messages": [{"role": "user", "content": "Review this diff."}],
            "tools": [{"name": "plumb_propose", "description": "Report candidates.", "input_schema": {"type": "object"}}],
            "tool_choice": {"type": "tool", "name": "plumb_propose"},
        }),
    }
}

async fn send(world: &mut PlumbWorld, request: ModelRequest) {
    let ports = world.plumb().await.ports();
    let started = Instant::now();
    let sent: Sent = ports.model.send(request).await;
    world.note("elapsed_ms", json!(started.elapsed().as_millis() as u64));
    world.unit = Some(Box::new(sent));
}

fn sent(world: &PlumbWorld) -> &Sent {
    world
        .unit
        .as_ref()
        .and_then(|u| u.downcast_ref::<Sent>())
        .expect("no model request was sent")
}

fn expect_error(world: &PlumbWorld, code: &str) -> ModelError {
    match sent(world) {
        Err(error) => {
            assert_eq!(
                error.code(),
                code,
                "the model port failed with {error:?}, not {code}"
            );
            error.clone()
        }
        Ok(answer) => panic!("the model port answered {answer:?} where it must refuse with {code}"),
    }
}

fn at_once(world: &PlumbWorld) {
    let elapsed = world.noted("elapsed_ms").as_u64().expect("elapsed");
    assert!(
        elapsed < 1500,
        "the request took {elapsed} ms to fail: not at once"
    );
}

// --- MODEL-CHOICE

#[given(
    "a configuration that names one provider's model for proposing and a self-hosted model for verifying, each offered by sluice to the team the deployment configuration names for its connection profile"
)]
async fn hosted_and_self_hosted(world: &mut PlumbWorld) {
    world.plan.profiles.push(Profile {
        name: "hosted".into(),
        format: "messages".into(),
    });
    world.plan.profiles.push(Profile {
        name: "self-hosted".into(),
        format: "messages".into(),
    });
    for (profile, team) in [
        ("hosted", "team-hosted"),
        ("self-hosted", "team-selfhosted"),
    ] {
        world
            .plan
            .teams
            .push((ORG.into(), PROJECTS[A].into(), profile.into(), team.into()));
    }
    world
        .plan
        .prices
        .insert("hosted-proposer".into(), (1.0, 1.0));
    world
        .plan
        .prices
        .insert("selfhosted-verifier".into(), (0.0, 0.0));
    let models = &mut world.config(A)["parameters"]["models"];
    models["propose"] =
        json!({"provider": "family-a", "model": "hosted-proposer", "profile": "hosted"});
    models["verify"] = json!({"provider": "family-selfhosted", "model": "selfhosted-verifier", "profile": "self-hosted"});
    let head = source(30, &[(12, "    let v = map[&key]; // MISSING-KEY")]);
    world.script().await.plant(
        "MISSING-KEY",
        candidate(
            "src/map.rs",
            (12, 12),
            "correctness",
            "high",
            0.9,
            "panics when the key is missing from the map",
        ),
    );
    world.change =
        Some(ChangeDraft::new("c-models", "r1").modify("src/map.rs", &source(30, &[]), &head));
}

#[then("candidates are proposed by the first model and verified by the self-hosted one")]
async fn proposed_and_verified(world: &mut PlumbWorld) {
    assert_eq!(
        with_claim(world.result(), "key is missing").len(),
        1,
        "{}",
        world.result()
    );
    let sluice = &world.env().sluice;
    let (propose, verify) = (
        sluice.requests_for("plumb_propose"),
        sluice.requests_for("plumb_verify"),
    );
    assert!(
        !propose.is_empty() && !verify.is_empty(),
        "plumb neither proposed nor verified through sluice"
    );
    for r in &propose {
        assert_eq!(
            (r.model(), r.header("sluice-team")),
            ("hosted-proposer", Some("team-hosted")),
            "a proposal went elsewhere"
        );
    }
    for r in &verify {
        assert_eq!(
            (r.model(), r.header("sluice-team")),
            ("selfhosted-verifier", Some("team-selfhosted")),
            "a verification went elsewhere"
        );
    }
}

// --- ARCH-SINGLE-EGRESS

#[given(
    "a model request from the review engine's model client that names its step, provider family and model but no connection profile"
)]
async fn request_without_profile(world: &mut PlumbWorld) {
    world.plumb().await;
    world.note("request", json!("without-profile"));
}

#[when("it reaches the model port")]
async fn reaches_model_port(world: &mut PlumbWorld) {
    send(world, model_request("job-no-profile", None, 3, None)).await;
}

#[then("Model access refuses it with the error code for a missing profile")]
async fn refused_missing_profile(world: &mut PlumbWorld) {
    expect_error(world, "profile_missing");
}

#[then("nothing is sent to sluice")]
#[then("no other profile is tried")]
async fn nothing_sent(world: &mut PlumbWorld) {
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent = world.env().sluice.requests();
    assert!(
        sent.is_empty(),
        "the refused request reached sluice: {sent:?}"
    );
}

#[given("a connection profile that names a request format sluice does not pass through")]
async fn unsupported_format_profile(world: &mut PlumbWorld) {
    world.plan.profiles.push(Profile {
        name: "legacy".into(),
        format: "generate_content".into(),
    });
    world.plan.teams.push((
        ORG.into(),
        PROJECTS[A].into(),
        "legacy".into(),
        "team-a".into(),
    ));
}

#[when("the profile router resolves a request that names that profile")]
async fn resolves_legacy(world: &mut PlumbWorld) {
    send(world, model_request("job-legacy", Some("legacy"), 3, None)).await;
}

#[then("the request fails at once with the error code for an unsupported format")]
async fn fails_unsupported(world: &mut PlumbWorld) {
    expect_error(world, "format_unsupported");
    at_once(world);
}

#[given(
    "a project and a connection profile for which the deployment configuration names the sluice team that pays"
)]
async fn paying_team(world: &mut PlumbWorld) {
    let url = world.plumb().await.canary.url("/design");
    world.script().await.plant(
        "PAYING",
        candidate(
            "src/pay.rs",
            (5, 5),
            "correctness",
            "high",
            0.9,
            "charges twice on retry",
        ),
    );
    world.change = Some(
        ChangeDraft::new("c-egress", "r1")
            .modify(
                "src/pay.rs",
                &source(20, &[]),
                &source(20, &[(5, "    charge(order); // PAYING")]),
            )
            .context(
                json!({"body": format!("See {url} for the design."), "source": {"system": "wiki"}}),
            ),
    );
}

#[when("the sluice client sends one of the project's model requests under that profile")]
async fn sends_under_profile(world: &mut PlumbWorld) {
    let result = world.review(A).await;
    assert_completed(&result);
}

#[then(
    "the only connection plumb opens is to sluice's trusted edge, with the edge's client certificate"
)]
async fn only_trusted_edge(world: &mut PlumbWorld) {
    let env = world.env();
    assert!(!env.sluice.requests().is_empty(), "plumb reached no model");
    assert!(
        env.canary.hits().is_empty(),
        "plumb opened a connection to a URL from the request: {:?}",
        env.canary.hits()
    );
    // The edge completes no TLS handshake without the scenario's client certificate, so every
    // recorded request came with it; check that the edge really does refuse one without it.
    let anonymous = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .build()
        .expect("client")
        .post(format!("{}/v1/messages", env.sluice.url()))
        .header("Sluice-Team", "team-a")
        .body("{}")
        .send()
        .await;
    assert!(
        anonymous.is_err(),
        "the fake trusted edge accepted a caller without a client certificate"
    );
}

#[then("the request names that team in the `Sluice-Team` header and carries no model provider key")]
async fn names_team_no_key(world: &mut PlumbWorld) {
    for r in world.env().sluice.requests() {
        assert_eq!(
            r.header("sluice-team"),
            Some("team-a"),
            "a request named another team or none"
        );
        for (name, _) in &r.headers {
            let name = name.to_lowercase();
            assert!(
                ![
                    "x-api-key",
                    "authorization",
                    "api-key",
                    "x-goog-api-key",
                    "openai-api-key",
                    "anthropic-api-key"
                ]
                .contains(&name.as_str()),
                "a model request carried a credential header: {name}"
            );
        }
        assert!(
            !r.text.contains("api_key") && !r.text.contains("sk-"),
            "a model request body carries something key-shaped"
        );
    }
}

// --- ARCH-LIMITS-AT-GATEWAY

const PRICE: f64 = 5.0;
const REQUEST_USD: f64 = (1000.0 + 200.0) * PRICE / 1_000_000.0;

#[given("a review whose spend has reached its limit")]
async fn spend_reached(world: &mut PlumbWorld) {
    for price in world.plan.prices.values_mut() {
        *price = (PRICE, PRICE);
    }
    send(
        world,
        model_request("job-spent", Some("trusted"), 3, Some(REQUEST_USD)),
    )
    .await;
    assert!(
        sent(world).is_ok(),
        "the first request within the limit failed: {:?}",
        sent(world)
    );
}

#[when(
    "the model port receives another request for that review and the budget guard reads the spend so far"
)]
async fn another_request(world: &mut PlumbWorld) {
    send(
        world,
        model_request("job-spent", Some("trusted"), 3, Some(REQUEST_USD)),
    )
    .await;
}

#[then("the request is refused before it leaves")]
async fn refused_before_leaving(world: &mut PlumbWorld) {
    let error = expect_error(world, "limit_reached");
    assert_eq!(error, ModelError::LimitReached(Limit::Spend));
    assert_eq!(
        world.env().sluice.requests().len(),
        1,
        "the request over the limit reached sluice"
    );
}

#[then("the call log records the refusal with the limit that caused it")]
async fn call_log_refusal(world: &mut PlumbWorld) {
    let log = world
        .env()
        .ports()
        .model
        .call_log(&JobId("job-spent".into()))
        .await
        .expect("call log");
    assert!(
        log.iter().any(|e| e.outcome
            == CallOutcome::RefusedBeforeSending {
                limit: Limit::Spend
            }),
        "the call log does not record the refusal: {log:?}"
    );
}

// --- ARCH-GATEWAY-RETRIES

#[given(
    regex = r"^sluice answers the first attempt with (\d{3}) `(\w+)` and a `Retry-After` of (\d+) seconds, and the second with a response$"
)]
async fn rate_limited_once(world: &mut PlumbWorld, status: u16, code: String, seconds: u64) {
    world.sluice().await.on(
        When::any().times(1),
        Reply::Error {
            status,
            code,
            retry_after: Some(seconds),
        },
    );
    world.note("retry_after", json!(seconds));
}

#[given(regex = r"^sluice answers a request with (\d{3}) `(\w+)`$")]
#[given(regex = r"^sluice refuses a request with (\d{3}) `(\w+)`$")]
async fn sluice_answers(world: &mut PlumbWorld, status: u16, code: String) {
    world
        .sluice()
        .await
        .on(When::any(), Reply::error(status, &code));
}

#[when("the sluice client sends a request for a job that allows three attempts")]
#[when("the sluice client sends it for a job that allows three attempts")]
async fn send_with_three(world: &mut PlumbWorld) {
    send(
        world,
        model_request("job-retries", Some("trusted"), 3, None),
    )
    .await;
}

#[when("the sluice client sends it")]
async fn send_default(world: &mut PlumbWorld) {
    send(
        world,
        model_request("job-refused", Some("trusted"), 3, None),
    )
    .await;
}

#[then(
    regex = r"^the request succeeds on the second attempt, sent no sooner than (\d+) seconds after the first$"
)]
async fn succeeds_second(world: &mut PlumbWorld, seconds: u64) {
    assert!(sent(world).is_ok(), "the request failed: {:?}", sent(world));
    let requests = world.env().sluice.requests();
    assert_eq!(
        requests.len(),
        2,
        "sluice got {} attempt(s)",
        requests.len()
    );
    let gap = requests[1].at.duration_since(requests[0].at);
    assert!(
        gap >= Duration::from_secs(seconds),
        "the second attempt came {gap:?} after the first"
    );
}

#[then("the call log records both attempts")]
async fn call_log_both(world: &mut PlumbWorld) {
    let log = world
        .env()
        .ports()
        .model
        .call_log(&JobId("job-retries".into()))
        .await
        .expect("call log");
    let attempts: Vec<u32> = log.iter().map(|e| e.attempt).collect();
    assert_eq!(attempts, vec![1, 2], "{log:?}");
    assert_eq!(
        log[0].outcome,
        CallOutcome::Answered {
            status: 429,
            sluice_code: Some("rate_limited".into())
        },
        "{log:?}"
    );
    assert_eq!(
        log[1].outcome,
        CallOutcome::Answered {
            status: 200,
            sluice_code: None
        },
        "{log:?}"
    );
}

#[then(regex = r"^the request fails at once with a typed error naming `(\w+)`$")]
async fn fails_naming(world: &mut PlumbWorld, code: String) {
    let error = expect_error(world, &code);
    assert!(
        matches!(error, ModelError::Sluice { .. }),
        "{error:?} is not sluice's typed error"
    );
    at_once(world);
}

#[then("sluice receives no second attempt")]
async fn no_second_attempt(world: &mut PlumbWorld) {
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        world.env().sluice.requests().len(),
        1,
        "a spent budget was retried"
    );
}

#[then("the request fails at once with a typed error naming sluice's code and the cause")]
async fn fails_with_cause(world: &mut PlumbWorld) {
    match sent(world) {
        Err(ModelError::Sluice {
            status,
            code,
            cause,
        }) => {
            assert_eq!((*status, code.as_str()), (400, "request_refused"));
            assert!(!cause.is_empty(), "the typed error names no cause");
        }
        other => panic!("expected sluice's typed refusal, got {other:?}"),
    }
    at_once(world);
    assert_eq!(
        world.env().sluice.requests().len(),
        1,
        "a refused request was retried"
    );
}
