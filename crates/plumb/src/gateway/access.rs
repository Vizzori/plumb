//! Model access: the profile router, the budget guard, the sluice client and the call log.
//!
//! The sluice client is the only code in plumb that opens a connection out, and only to sluice's
//! trusted edge, with the client certificate the edge accepts. plumb holds no model provider
//! key; the certificate never appears in a log, an error or a result (ARCH-SINGLE-EGRESS).

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;

use super::{
    CallLogEntry, CallOutcome, JobLimits, Limit, ModelAnswer, ModelError, ModelPort, ModelRequest,
    tool_input,
};
use crate::config::{DeploymentConfig, ModelPrice};
use crate::port::PortError;
use crate::project::{JobId, ProjectRef};
use crate::shared::secret;
use crate::shared::store::{Store, failed};
use crate::shared::text::digest;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS gateway.calls (
    id bigserial PRIMARY KEY,
    organization text NOT NULL,
    project text NOT NULL,
    job text NOT NULL,
    step text NOT NULL,
    model text NOT NULL,
    attempt integer NOT NULL,
    at timestamptz NOT NULL DEFAULT now(),
    status integer,
    sluice_code text,
    refused_limit text,
    request_hash text NOT NULL,
    response jsonb,
    input_tokens bigint NOT NULL DEFAULT 0,
    output_tokens bigint NOT NULL DEFAULT 0,
    cost_usd double precision NOT NULL DEFAULT 0,
    replay boolean NOT NULL DEFAULT false
);
ALTER TABLE gateway.calls ADD COLUMN IF NOT EXISTS usable boolean NOT NULL DEFAULT true;
CREATE INDEX IF NOT EXISTS calls_by_job ON gateway.calls (job, id);
CREATE INDEX IF NOT EXISTS calls_by_request ON gateway.calls (organization, project, request_hash, id);
";

/// The request formats plumb speaks, and the path sluice serves each on. sluice passes through
/// `responses` and `chat_completions` too, but every request plumb builds and every answer it
/// reads is in the Messages format, so a profile that names another one is refused.
const FORMATS: [(&str, &str); 1] = [("messages", "/v1/messages")];

/// The longest a model may take to answer. A job without a wall clock limit also waits no longer
/// than this when sluice asks it to.
const PATIENCE: Duration = Duration::from_secs(300);

/// How long to wait before the next attempt: longer after each one, and never shorter than
/// sluice asks for.
fn pause(attempt: u32, status: Option<u16>, retry_after: Option<u64>) -> Duration {
    let own = Duration::from_millis(250 << (attempt - 1).min(7));
    let asked = match (retry_after, status) {
        (Some(seconds), _) => Duration::from_secs(seconds),
        (None, Some(429)) => Duration::from_secs(1),
        (None, _) => Duration::ZERO,
    };
    own.max(asked)
}

/// Code under review and a team's identity leave plumb only over TLS.
fn encrypted(edge: &str) -> Result<(), String> {
    if edge.starts_with("https://") {
        Ok(())
    } else {
        Err(format!(
            "sluice.edge must be an https:// address, not {edge}"
        ))
    }
}

/// A connection profile resolved at start: its format and an HTTPS client that presents the
/// edge's client certificate. Deliberately not `Debug`: it holds the certificate.
struct Route {
    format: String,
    client: Option<reqwest::Client>,
}

#[derive(Default)]
struct JobUsage {
    started: Option<Instant>,
    steps: u32,
    tokens: u64,
    usd: f64,
}

pub struct ModelAccess {
    store: Store,
    edge: String,
    routes: BTreeMap<String, Route>,
    teams: Vec<(String, String, String, String)>,
    prices: BTreeMap<String, ModelPrice>,
    jobs: Mutex<HashMap<String, JobUsage>>,
    replayed: Mutex<HashMap<(String, String), usize>>,
}

struct Attempt<'a> {
    project: &'a ProjectRef,
    job: &'a str,
    step: &'a str,
    model: &'a str,
    hash: &'a str,
    replay: bool,
}

impl ModelAccess {
    pub async fn open(config: &DeploymentConfig) -> Result<Self, String> {
        let store = Store::open(&config.stores.gateway, "gateway").await?;
        store.migrate(SCHEMA).await?;
        encrypted(&config.sluice.edge)?;
        let ca = secret::resolve(&config.sluice.ca_certificate_ref)?;
        let mut routes = BTreeMap::new();
        for (name, profile) in &config.sluice.profiles {
            let supported = FORMATS.iter().any(|(f, _)| *f == profile.format);
            // A profile in a format plumb does not speak is kept, so each request that names it
            // fails fast with its own error instead of falling back elsewhere.
            let client = if supported {
                let pem = secret::resolve(&profile.client_certificate_ref).map_err(|_| {
                    format!("connection profile {name}: its client certificate cannot be read")
                })?;
                let identity = reqwest::Identity::from_pem(pem.as_bytes())
                    .map_err(|_| format!("connection profile {name}: its client certificate is not a PEM certificate and key"))?;
                let root = reqwest::Certificate::from_pem(ca.as_bytes())
                    .map_err(|e| format!("sluice CA: {e}"))?;
                Some(
                    reqwest::Client::builder()
                        .use_rustls_tls()
                        .tls_built_in_root_certs(false)
                        .add_root_certificate(root)
                        .identity(identity)
                        .no_proxy()
                        .https_only(true)
                        .redirect(reqwest::redirect::Policy::none())
                        .timeout(PATIENCE)
                        .build()
                        .map_err(|e| format!("connection profile {name}: {e}"))?,
                )
            } else {
                None
            };
            routes.insert(
                name.clone(),
                Route {
                    format: profile.format.clone(),
                    client,
                },
            );
        }
        Ok(Self {
            store,
            edge: config.sluice.edge.trim_end_matches('/').to_string(),
            routes,
            teams: config
                .sluice
                .teams
                .iter()
                .map(|t| {
                    (
                        t.organization.clone(),
                        t.project.clone(),
                        t.profile.clone(),
                        t.team.clone(),
                    )
                })
                .collect(),
            prices: config.prices.clone(),
            jobs: Mutex::new(HashMap::new()),
            replayed: Mutex::new(HashMap::new()),
        })
    }

    /// The budget guard: which limit, if any, the job has reached before this request leaves.
    fn limit_reached(&self, job: &str, limits: &JobLimits) -> Option<Limit> {
        let mut jobs = self.jobs.lock().expect("jobs");
        let usage = jobs.entry(job.to_string()).or_default();
        let started = *usage.started.get_or_insert_with(Instant::now);
        if limits.max_usd.is_some_and(|max| usage.usd >= max) {
            return Some(Limit::Spend);
        }
        if limits.max_tokens.is_some_and(|max| usage.tokens >= max) {
            return Some(Limit::Tokens);
        }
        if limits.max_steps.is_some_and(|max| usage.steps >= max) {
            return Some(Limit::Steps);
        }
        if limits
            .max_wall_seconds
            .is_some_and(|max| started.elapsed() >= Duration::from_secs(max))
        {
            return Some(Limit::WallClock);
        }
        None
    }

    /// How long the job may still run, where its wall clock is limited.
    fn remaining(&self, job: &str, limits: &JobLimits) -> Option<Duration> {
        let max = Duration::from_secs(limits.max_wall_seconds?);
        let jobs = self.jobs.lock().expect("jobs");
        let started = jobs.get(job).and_then(|usage| usage.started);
        Some(started.map_or(max, |at| max.saturating_sub(at.elapsed())))
    }

    fn spend(&self, job: &str, tokens: u64, usd: f64) {
        let mut jobs = self.jobs.lock().expect("jobs");
        let usage = jobs.entry(job.to_string()).or_default();
        usage.steps += 1;
        usage.tokens += tokens;
        usage.usd += usd;
    }

    fn cost(&self, model: &str, input: u64, output: u64) -> f64 {
        self.prices
            .get(model)
            .map(|p| {
                (input as f64 * p.input_usd_per_mtok + output as f64 * p.output_usd_per_mtok)
                    / 1_000_000.0
            })
            .unwrap_or(0.0)
    }

    #[allow(clippy::too_many_arguments)]
    async fn log(
        &self,
        a: &Attempt<'_>,
        attempt: i32,
        status: Option<i32>,
        sluice_code: Option<&str>,
        refused: Option<Limit>,
        response: Option<&Value>,
        tokens: (i64, i64),
        cost: f64,
        usable: bool,
    ) -> Result<(), ModelError> {
        let client = self
            .store
            .client()
            .await
            .map_err(|e| ModelError::Failed(e.to_string()))?;
        client
            .execute(
                "INSERT INTO gateway.calls (organization, project, job, step, model, attempt, status, sluice_code, refused_limit,
                    request_hash, response, input_tokens, output_tokens, cost_usd, replay, usable)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)",
                &[
                    &a.project.organization,
                    &a.project.project,
                    &a.job,
                    &a.step,
                    &a.model,
                    &attempt,
                    &status,
                    &sluice_code,
                    &refused.map(|l| l.as_str()),
                    &a.hash,
                    &response,
                    &tokens.0,
                    &tokens.1,
                    &cost,
                    &a.replay,
                    &usable,
                ],
            )
            .await
            .map_err(|e| ModelError::Failed(format!("call log: {e}")))?;
        Ok(())
    }

    /// The response recorded for the same request of the same project, in the order this job
    /// asks for it (ARCH-LIMITS-AT-GATEWAY, ARCH-PROJECT-ISOLATION).
    async fn recorded(
        &self,
        project: &ProjectRef,
        job: &str,
        hash: &str,
    ) -> Result<Option<(Value, i64, i64)>, ModelError> {
        let client = self
            .store
            .client()
            .await
            .map_err(|e| ModelError::Failed(e.to_string()))?;
        let rows = client
            .query(
                "SELECT response, input_tokens, output_tokens FROM gateway.calls
                 WHERE organization = $1 AND project = $2 AND request_hash = $3 AND status = 200 AND usable AND NOT replay ORDER BY id",
                &[&project.organization, &project.project, &hash],
            )
            .await
            .map_err(|e| ModelError::Failed(format!("call log: {e}")))?;
        if rows.is_empty() {
            return Ok(None);
        }
        let mut replayed = self.replayed.lock().expect("replayed");
        let seen = replayed
            .entry((job.to_string(), hash.to_string()))
            .or_insert(0);
        let row = &rows[(*seen).min(rows.len() - 1)];
        *seen += 1;
        Ok(Some((row.get(0), row.get(1), row.get(2))))
    }
}

fn usage(body: &Value) -> (u64, u64) {
    let u = &body["usage"];
    let input = u["input_tokens"]
        .as_u64()
        .or_else(|| u["prompt_tokens"].as_u64())
        .unwrap_or(0);
    let output = u["output_tokens"]
        .as_u64()
        .or_else(|| u["completion_tokens"].as_u64())
        .unwrap_or(0);
    (input, output)
}

#[async_trait]
impl ModelPort for ModelAccess {
    async fn send(&self, request: ModelRequest) -> Result<ModelAnswer, ModelError> {
        let job = request
            .job
            .as_ref()
            .ok_or(ModelError::Incomplete("job id"))?
            .0
            .clone();
        let step = request.step.ok_or(ModelError::Incomplete("step"))?;
        let _provider = request
            .provider
            .as_ref()
            .ok_or(ModelError::Incomplete("provider family"))?;
        let model = request
            .model
            .clone()
            .ok_or(ModelError::Incomplete("model"))?;
        let profile = request
            .profile
            .clone()
            .ok_or(ModelError::Incomplete("connection profile"))?;
        let limits = request
            .limits
            .clone()
            .ok_or(ModelError::Incomplete("job limits"))?;
        let replay = request
            .replay
            .ok_or(ModelError::Incomplete("replay flag"))?;
        let route = self
            .routes
            .get(&profile)
            .ok_or_else(|| ModelError::ProfileUnknown(profile.clone()))?;
        let (Some(client), Some((_, path))) = (
            &route.client,
            FORMATS.iter().find(|(f, _)| *f == route.format),
        ) else {
            return Err(ModelError::FormatUnsupported(route.format.clone()));
        };
        let team = self
            .teams
            .iter()
            .find(|(o, p, pr, _)| {
                *o == request.project.organization
                    && *p == request.project.project
                    && *pr == profile
            })
            .map(|t| t.3.clone())
            .ok_or_else(|| ModelError::NoPayingTeam(profile.clone()))?;
        let body = request.body.to_string();
        let hash = digest(body.as_bytes());
        let attempt_ctx = Attempt {
            project: &request.project,
            job: &job,
            step: step.as_str(),
            model: &model,
            hash: &hash,
            replay,
        };

        if replay
            && let Some((response, input, output)) =
                self.recorded(&request.project, &job, &hash).await?
        {
            self.log(
                &attempt_ctx,
                1,
                Some(200),
                None,
                None,
                Some(&response),
                (input, output),
                0.0,
                true,
            )
            .await?;
            self.spend(&job, (input + output) as u64, 0.0);
            return Ok(ModelAnswer {
                body: response,
                input_tokens: input as u64,
                output_tokens: output as u64,
                cost_usd: 0.0,
            });
        }

        if limits.max_usd.is_some() && !self.prices.contains_key(&model) {
            return Err(ModelError::PriceUnknown(model));
        }
        let attempts = limits.retry_attempts.max(1);
        let mut attempt = 0;
        loop {
            attempt += 1;
            if let Some(limit) = self.limit_reached(&job, &limits) {
                self.log(
                    &attempt_ctx,
                    attempt as i32,
                    None,
                    None,
                    Some(limit),
                    None,
                    (0, 0),
                    0.0,
                    false,
                )
                .await?;
                return Err(ModelError::LimitReached(limit));
            }
            let remaining = self.remaining(&job, &limits);
            let patience = remaining.map_or(PATIENCE, |left| left.min(PATIENCE));
            let call = client
                .post(format!("{}{path}", self.edge))
                .timeout(patience)
                .header("content-type", "application/json")
                .header("Sluice-Team", &team)
                .header("anthropic-version", "2023-06-01")
                .body(body.clone());
            let exchange = async {
                let response = call.send().await?;
                let status = response.status().as_u16();
                let retry_after = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<u64>().ok());
                Ok::<_, reqwest::Error>((status, response.text().await?, retry_after))
            };
            let (status, answer, retry_after) = match exchange.await {
                Ok((status, text, retry_after)) => (
                    status,
                    serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text)),
                    retry_after,
                ),
                Err(error) => {
                    // The error names the edge, never the certificate.
                    let cause = if error.is_timeout() {
                        "timed out"
                    } else if error.is_body() || error.is_decode() {
                        "its answer broke off"
                    } else {
                        "connection failed"
                    };
                    self.log(
                        &attempt_ctx,
                        attempt as i32,
                        None,
                        Some("unreachable"),
                        None,
                        None,
                        (0, 0),
                        0.0,
                        false,
                    )
                    .await?;
                    // A job whose time ran out meanwhile ends at its limit, not at sluice.
                    let left = self.remaining(&job, &limits);
                    if attempt < attempts || left == Some(Duration::ZERO) {
                        let wait = pause(attempt, None, None);
                        tokio::time::sleep(left.map_or(wait, |left| wait.min(left))).await;
                        continue;
                    }
                    return Err(ModelError::Unreachable(cause.to_string()));
                }
            };
            if status == 200 {
                // Kept in the log, but never replayed as if it answered the step.
                let usable = request.body["tool_choice"]["name"]
                    .as_str()
                    .is_none_or(|tool| tool_input(&answer, tool).is_ok());
                let (input, output) = usage(&answer);
                let cost = self.cost(&model, input, output);
                self.log(
                    &attempt_ctx,
                    attempt as i32,
                    Some(200),
                    None,
                    None,
                    Some(&answer),
                    (input as i64, output as i64),
                    cost,
                    usable,
                )
                .await?;
                self.spend(&job, input + output, cost);
                return Ok(ModelAnswer {
                    body: answer,
                    input_tokens: input,
                    output_tokens: output,
                    cost_usd: cost,
                });
            }
            let code = answer["code"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| format!("http_{status}"));
            let cause = answer["message"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| format!("sluice answered {status}"));
            self.log(
                &attempt_ctx,
                attempt as i32,
                Some(status as i32),
                Some(&code),
                None,
                None,
                (0, 0),
                0.0,
                false,
            )
            .await?;
            let retryable = status == 429 || status >= 500;
            if retryable && attempt < attempts {
                let wait = pause(attempt, Some(status), retry_after);
                let left = self.remaining(&job, &limits).unwrap_or(PATIENCE);
                if retry_after.is_none() || wait < left {
                    tokio::time::sleep(wait.min(left)).await;
                    continue;
                }
                return Err(ModelError::Sluice {
                    status,
                    code,
                    cause: format!(
                        "{cause}; it asks to wait {} seconds, longer than plumb may",
                        wait.as_secs()
                    ),
                });
            }
            return Err(ModelError::Sluice {
                status,
                code,
                cause,
            });
        }
    }

    async fn call_log(&self, job: &JobId) -> Result<Vec<CallLogEntry>, PortError> {
        let client = self.store.client().await?;
        let rows = client
            .query("SELECT attempt, at, status, sluice_code, refused_limit FROM gateway.calls WHERE job = $1 ORDER BY id", &[&job.0])
            .await
            .map_err(failed)?;
        Ok(rows
            .iter()
            .map(|r| {
                let at: DateTime<Utc> = r.get(1);
                let outcome = match r.get::<_, Option<String>>(4).and_then(|l| Limit::parse(&l)) {
                    Some(limit) => CallOutcome::RefusedBeforeSending { limit },
                    None => CallOutcome::Answered {
                        status: r.get::<_, Option<i32>>(2).unwrap_or(0) as u16,
                        sluice_code: r.get(3),
                    },
                };
                CallLogEntry {
                    attempt: r.get::<_, i32>(0) as u32,
                    at: at.into(),
                    outcome,
                }
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edge_without_tls_is_refused() {
        assert!(encrypted("https://edge:8443").is_ok());
        assert!(encrypted("http://edge:8080").is_err());
        assert!(encrypted("edge:8443").is_err());
    }

    #[test]
    fn a_retry_waits_longer_each_time_and_never_less_than_asked() {
        let seconds = Duration::from_secs;
        assert_eq!(pause(1, Some(503), None), Duration::from_millis(250));
        assert_eq!(pause(3, Some(503), None), seconds(1));
        assert_eq!(pause(1, Some(429), None), seconds(1));
        assert_eq!(pause(1, Some(503), Some(7)), seconds(7));
        assert_eq!(pause(6, Some(429), Some(2)), seconds(8));
        assert_eq!(pause(400, Some(503), None), seconds(32));
    }
}
