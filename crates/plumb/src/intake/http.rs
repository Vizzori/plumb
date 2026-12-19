//! The HTTP contract of FEAT-1's openapi.yaml. In this stub every operation answers 501.

use axum::Router;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use serde_json::json;

fn not_implemented(operation: &'static str) -> Response {
    (
        StatusCode::NOT_IMPLEMENTED,
        axum::Json(json!({
            "code": "not_implemented",
            "message": format!("{operation} is not implemented yet"),
        })),
    )
        .into_response()
}

macro_rules! stub {
    ($operation:literal) => {
        || async { not_implemented($operation) }
    };
}

/// Every operation of the contract, by its operationId.
pub fn router() -> Router {
    Router::new()
        .route("/v1/blobs/{digest}", put(stub!("uploadBlob")))
        .route("/v1/snapshots/{digest}", put(stub!("putSnapshot")))
        .route(
            "/v1/projects/{project_id}/reviews",
            post(stub!("submitReview")),
        )
        .route("/v1/reviews/{review_id}", get(stub!("getReview")))
        .route(
            "/v1/projects/{project_id}/changes/{change_id}",
            get(stub!("getChange")),
        )
        .route(
            "/v1/projects/{project_id}/feedback",
            post(stub!("postFeedback")),
        )
        .route(
            "/v1/projects/{project_id}/audits",
            post(stub!("submitAudit")),
        )
        .route("/v1/audits/{audit_id}", get(stub!("getAudit")))
        .route(
            "/v1/packs/{pack_id}/versions/{version}",
            put(stub!("putRulePack")),
        )
        .route(
            "/v1/projects/{project_id}/config",
            put(stub!("putProjectConfig")),
        )
        .route("/v1/projects/{project_id}/rules", get(stub!("listRules")))
        .route(
            "/v1/projects/{project_id}/rules/{rule_id}/decision",
            post(stub!("decideRule")),
        )
        .route(
            "/v1/projects/{project_id}/configurations",
            get(stub!("listConfigurations")),
        )
        .route(
            "/v1/projects/{project_id}/configurations/{version}/activate",
            post(stub!("activateConfiguration")),
        )
        .route("/v1/projects/{project_id}/report", get(stub!("getReport")))
}
