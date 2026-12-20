//! The HTTP contract of FEAT-1's openapi.yaml. Each handler authenticates, validates, has the
//! dispatcher record and hand over, and relays the owner's answer or refusal unchanged.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use serde_json::{Value, json};

use super::auth::{Caller, Keys};
use super::dispatcher::Dispatcher;
use crate::archive::{RecordKind, SnapshotRegistration};
use crate::config::KeyRole;
use crate::contract::{self, Violation, is_digest};
use crate::port::PortError;
use crate::project::{FindingId, ProjectRef, RuleId};
use crate::rules::RuleStatus;

#[derive(Clone)]
pub struct Intake {
    keys: Arc<Keys>,
    max_body_bytes: usize,
    dispatcher: Dispatcher,
}

type Answer = Result<Response, Response>;
type Params = Query<HashMap<String, String>>;

fn error(status: StatusCode, code: &str, message: &str, rule: Option<&str>) -> Response {
    let mut body = json!({"code": code, "message": message});
    if let Some(rule) = rule {
        body["details"] = json!({"rule": rule});
    }
    (status, axum::Json(body)).into_response()
}

fn violation(v: Violation) -> Response {
    error(StatusCode::BAD_REQUEST, &v.code, &v.message, Some(&v.rule))
}

/// Relay an owning context's refusal with the status the contract names for it.
fn refusal(e: PortError) -> Response {
    match e {
        PortError::NotFound => error(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such record for this project",
            None,
        ),
        PortError::Refused { code, message } => {
            let status = match code.as_str() {
                "pack_version_conflict"
                | "rule_not_awaiting_decision"
                | "snapshot_incomplete"
                | "reverified_already" => StatusCode::CONFLICT,
                _ => StatusCode::BAD_REQUEST,
            };
            error(status, &code, &message, Some(&code))
        }
        PortError::Failed(message) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            &message,
            None,
        ),
    }
}

fn json_answer(status: StatusCode, body: Value) -> Response {
    (status, axum::Json(body)).into_response()
}

fn parse_json(bytes: &[u8], schema: &str) -> Result<Value, Response> {
    serde_json::from_slice(bytes).map_err(|e| {
        violation(Violation::contract(
            schema,
            format!("{schema} is not JSON: {e}"),
        ))
    })
}

fn wait_of(params: &HashMap<String, String>) -> Result<u64, Response> {
    match params.get("wait") {
        None => Ok(0),
        Some(w) => w.parse::<u64>().ok().filter(|w| *w <= 60).ok_or_else(|| {
            violation(Violation::contract(
                "wait",
                "wait is a number of seconds from 0 to 60",
            ))
        }),
    }
}

impl Intake {
    /// The body of a call whose caller is known: nothing is read for anyone else.
    async fn read(&self, body: Body) -> Result<Bytes, Response> {
        to_bytes(body, self.max_body_bytes).await.map_err(|_| {
            violation(Violation::contract(
                "body",
                format!(
                    "the body did not arrive whole, or is larger than the {} bytes this deployment reads",
                    self.max_body_bytes
                ),
            ))
        })
    }

    fn caller(
        &self,
        headers: &HeaderMap,
        role: KeyRole,
        project: Option<&str>,
    ) -> Result<Caller, Response> {
        let authorization = headers.get("authorization").and_then(|v| v.to_str().ok());
        self.keys
            .authenticate(authorization, role, project)
            .ok_or_else(|| {
                error(
                    StatusCode::UNAUTHORIZED,
                    "unauthorized",
                    "the key is missing, unknown, of another role or of another project",
                    None,
                )
            })
    }
}

/// Every operation of the contract, by its operationId.
pub fn router(keys: Keys, max_body_bytes: usize, dispatcher: Dispatcher) -> Router {
    let state = Intake {
        keys: Arc::new(keys),
        max_body_bytes,
        dispatcher,
    };
    Router::new()
        .route("/v1/blobs/{digest}", put(upload_blob))
        .route("/v1/snapshots/{digest}", put(put_snapshot))
        .route("/v1/projects/{project_id}/reviews", post(submit_review))
        .route("/v1/reviews/{review_id}", get(get_review))
        .route(
            "/v1/projects/{project_id}/changes/{change_id}",
            get(get_change),
        )
        .route("/v1/projects/{project_id}/feedback", post(post_feedback))
        .route("/v1/projects/{project_id}/audits", post(submit_audit))
        .route("/v1/audits/{audit_id}", get(get_audit))
        .route("/v1/packs/{pack_id}/versions/{version}", put(put_rule_pack))
        .route("/v1/projects/{project_id}/config", put(put_project_config))
        .route("/v1/projects/{project_id}/rules", get(list_rules))
        .route(
            "/v1/projects/{project_id}/rules/{rule_id}/decision",
            post(decide_rule),
        )
        .route(
            "/v1/projects/{project_id}/configurations",
            get(list_configurations),
        )
        .route(
            "/v1/projects/{project_id}/configurations/{version}/activate",
            post(activate_configuration),
        )
        .route("/v1/projects/{project_id}/report", get(get_report))
        .fallback(|| async {
            error(
                StatusCode::NOT_FOUND,
                "route_unknown",
                "no such operation",
                None,
            )
        })
        .with_state(state)
}

async fn upload_blob(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path(digest): Path<String>,
    body: Body,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Integration, None)?;
    let body = s.read(body).await?;
    if !is_digest(&digest) {
        return Err(violation(Violation::contract(
            "Digest",
            "a digest is sha256:<64 hex>",
        )));
    }
    let created = s
        .dispatcher
        .archive
        .put_blob(&caller.project(), &digest, body.to_vec())
        .await
        .map_err(refusal)?;
    Ok(if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    }
    .into_response())
}

async fn put_snapshot(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path(digest): Path<String>,
    body: Body,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Integration, None)?;
    let body = s.read(body).await?;
    if !is_digest(&digest) {
        return Err(violation(Violation::contract(
            "Digest",
            "a digest is sha256:<64 hex>",
        )));
    }
    let value = parse_json(&body, "SnapshotManifest")?;
    if !value["files"].is_array() {
        return Err(violation(Violation::contract(
            "SnapshotManifest.files",
            "a manifest lists its files",
        )));
    }
    let project = caller.project();
    match s
        .dispatcher
        .archive
        .put_snapshot(&project, &digest, &body)
        .await
        .map_err(refusal)?
    {
        SnapshotRegistration::Registered => {
            s.dispatcher
                .archive
                .record(&project, RecordKind::SnapshotManifest, &body)
                .await
                .map_err(refusal)?;
            Ok(StatusCode::CREATED.into_response())
        }
        SnapshotRegistration::AlreadyRegistered => Ok(StatusCode::OK.into_response()),
        SnapshotRegistration::Missing(missing) => Ok(json_answer(
            StatusCode::CONFLICT,
            json!({"missing": missing}),
        )),
    }
}

async fn submit_review(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    body: Body,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Integration, Some(&project_id))?;
    let body = s.read(body).await?;
    let value = parse_json(&body, "ReviewRequest")?;
    let request = contract::review_request(&value).map_err(violation)?;
    let project = caller.project();
    let review = s.dispatcher.review.clone();
    let accepted = s
        .dispatcher
        .accepted(&project, RecordKind::ReviewRequest, &body, async |record| {
            review.submit_review(&project, record, request).await
        })
        .await
        .map_err(refusal)?;
    let status = if accepted.existing {
        StatusCode::OK
    } else {
        StatusCode::ACCEPTED
    };
    Ok(json_answer(
        status,
        json!({"id": accepted.id, "status": accepted.status}),
    ))
}

async fn get_review(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(params): Params,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Integration, None)?;
    let wait = wait_of(&params)?;
    let result = s
        .dispatcher
        .review
        .review(&caller.project(), &id, wait)
        .await
        .map_err(refusal)?;
    Ok(json_answer(StatusCode::OK, result))
}

async fn get_change(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path((project_id, change)): Path<(String, String)>,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Integration, Some(&project_id))?;
    let project = caller.project();
    let (last, findings) = s
        .dispatcher
        .review
        .change(&project, &change)
        .await
        .map_err(refusal)?;
    let outcomes = s
        .dispatcher
        .outcomes
        .change_state(&project, &change)
        .await
        .map_err(refusal)?;
    let findings: Vec<Value> = findings
        .into_iter()
        .map(|f| {
            let id = f.finding["id"].as_str().unwrap_or("").to_string();
            let withdrawn = f.follow_ups.iter().any(|u| u["kind"] == "withdrawn");
            let status = if withdrawn {
                "withdrawn".to_string()
            } else {
                outcomes
                    .statuses
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| "returned".into())
            };
            json!({"finding": f.finding, "status": status, "followUps": f.follow_ups})
        })
        .collect();
    let mut state = json!({"changeId": change, "findings": findings});
    if let Some(last) = last {
        state["lastReviewedRevision"] = json!(last);
    }
    if let Some((closed, revision)) = outcomes.closed {
        state["closed"] = json!({"state": closed, "finalRevision": revision});
    }
    Ok(json_answer(StatusCode::OK, state))
}

async fn post_feedback(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    body: Body,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Integration, Some(&project_id))?;
    let body = s.read(body).await?;
    let value = parse_json(&body, "FeedbackBatch")?;
    let batch = contract::feedback(&value).map_err(violation)?;
    let project = caller.project();
    let (review, outcomes) = (s.dispatcher.review.clone(), s.dispatcher.outcomes.clone());
    s.dispatcher
        .accepted(&project, RecordKind::FeedbackEvent, &body, async |record| {
            for event in &batch.events {
                let Some(id) = &event.finding_id else {
                    continue;
                };
                match review.finding(&project, &FindingId(id.clone())).await {
                    Ok(_) => {}
                    Err(PortError::NotFound) => {
                        return Err(PortError::refused(
                            "finding_unknown",
                            format!("plumb never returned the finding {id} for this project"),
                        ));
                    }
                    Err(error) => return Err(error),
                }
            }
            outcomes.record(&project, record, batch.events).await
        })
        .await
        .map_err(refusal)?;
    Ok(StatusCode::ACCEPTED.into_response())
}

async fn submit_audit(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    body: Body,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Integration, Some(&project_id))?;
    let body = s.read(body).await?;
    let value = parse_json(&body, "AuditRequest")?;
    let request = contract::audit_request(&value).map_err(violation)?;
    let project = caller.project();
    let review = s.dispatcher.review.clone();
    let accepted = s
        .dispatcher
        .accepted(&project, RecordKind::AuditRequest, &body, async |record| {
            review
                .submit_audit(&project, record, request)
                .await
                .map_err(|e| match e {
                    PortError::NotFound => PortError::refused(
                        "snapshot_unknown",
                        "the audit names a snapshot that is not registered",
                    ),
                    other => other,
                })
        })
        .await
        .map_err(refusal)?;
    Ok(json_answer(
        StatusCode::ACCEPTED,
        json!({"id": accepted.id, "status": accepted.status}),
    ))
}

async fn get_audit(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(params): Params,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Integration, None)?;
    let wait = wait_of(&params)?;
    let result = s
        .dispatcher
        .review
        .audit(&caller.project(), &id, wait)
        .await
        .map_err(refusal)?;
    Ok(json_answer(StatusCode::OK, result))
}

async fn put_rule_pack(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path((pack, version)): Path<(String, String)>,
    body: Body,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Organization, None)?;
    let body = s.read(body).await?;
    let value = parse_json(&body, "RulePack")?;
    if !value["rules"].is_array() {
        return Err(violation(Violation::contract(
            "RulePack.rules",
            "a rule pack lists its rules",
        )));
    }
    let organization = ProjectRef::new(&caller.organization, "");
    let rules = s.dispatcher.rules.clone();
    let created = s
        .dispatcher
        .accepted(&organization, RecordKind::RulePack, &body, async |_| {
            rules
                .put_pack(&caller.organization, &pack, &version, &value)
                .await
        })
        .await
        .map_err(refusal)?;
    Ok(if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    }
    .into_response())
}

async fn put_project_config(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    body: Body,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Maintainer, Some(&project_id))?;
    let body = s.read(body).await?;
    let value = parse_json(&body, "ProjectConfig")?;
    if !value.is_object() {
        return Err(violation(Violation::contract(
            "ProjectConfig",
            "a project configuration is an object",
        )));
    }
    let project = caller.project();
    let rules = s.dispatcher.rules.clone();
    let configuration = s
        .dispatcher
        .accepted(
            &project,
            RecordKind::ProjectConfiguration,
            &body,
            async |_| rules.register_configuration(&project, &value).await,
        )
        .await
        .map_err(refusal)?;
    Ok(json_answer(StatusCode::OK, configuration.to_json()))
}

async fn list_rules(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(params): Params,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Maintainer, Some(&project_id))?;
    let status = match params.get("status") {
        None => None,
        Some(text) => Some(RuleStatus::parse(text).ok_or_else(|| {
            violation(Violation::contract(
                "RuleStatus",
                "status must be candidate, awaitingDecision, shadow, active, rejected or retired",
            ))
        })?),
    };
    let rules = s
        .dispatcher
        .rules
        .list_rules(&caller.project(), status)
        .await
        .map_err(refusal)?;
    Ok(json_answer(StatusCode::OK, json!({"rules": rules})))
}

async fn decide_rule(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path((project_id, rule)): Path<(String, String)>,
    body: Body,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Maintainer, Some(&project_id))?;
    let body = s.read(body).await?;
    let value = parse_json(&body, "RuleDecision")?;
    let accept = match value["decision"].as_str() {
        Some("accept") => true,
        Some("reject") => false,
        _ => {
            return Err(violation(Violation::contract(
                "RuleDecision.decision",
                "decision must be accept or reject",
            )));
        }
    };
    let reason = value["reason"].as_str().map(str::to_string);
    let decided = s
        .dispatcher
        .rules
        .decide(&caller.project(), &RuleId(rule), accept, reason)
        .await
        .map_err(refusal)?;
    Ok(json_answer(StatusCode::OK, decided))
}

async fn list_configurations(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Maintainer, Some(&project_id))?;
    let list = s
        .dispatcher
        .rules
        .configurations(&caller.project())
        .await
        .map_err(refusal)?;
    Ok(json_answer(
        StatusCode::OK,
        json!({"configurations": list.iter().map(|c| c.to_json()).collect::<Vec<_>>()}),
    ))
}

async fn activate_configuration(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path((project_id, version)): Path<(String, String)>,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Maintainer, Some(&project_id))?;
    let version: i64 = version.parse().map_err(|_| {
        violation(Violation::contract(
            "version",
            "a configuration version is an integer",
        ))
    })?;
    let configuration = s
        .dispatcher
        .rules
        .activate(&caller.project(), version)
        .await
        .map_err(refusal)?;
    Ok(json_answer(StatusCode::OK, configuration.to_json()))
}

async fn get_report(
    State(s): State<Intake>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Query(params): Params,
) -> Answer {
    let caller = s.caller(&headers, KeyRole::Maintainer, Some(&project_id))?;
    let days = match params.get("windowDays") {
        None => 90,
        Some(text) => text
            .parse::<i64>()
            .ok()
            .filter(|d| *d >= 1)
            .ok_or_else(|| {
                violation(Violation::contract(
                    "windowDays",
                    "the report window is at least one day",
                ))
            })?,
    };
    let report = s
        .dispatcher
        .outcomes
        .report(&caller.project(), days)
        .await
        .map_err(refusal)?;
    Ok(json_answer(StatusCode::OK, report))
}
