//! Model access: the only way out of plumb, and it leads only to sluice's trusted edge.

mod access;

pub use self::access::ModelAccess;

use std::time::SystemTime;

use async_trait::async_trait;
use thiserror::Error;

use crate::port::PortError;
use crate::project::{JobId, ProjectRef};

/// A step of plumb that uses a model (MODEL-CHOICE).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Triage,
    Context,
    Propose,
    Verify,
    Classify,
    Critic,
    Embed,
}

impl Step {
    /// The step's key in the configuration's `models`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Triage => "triage",
            Self::Context => "context",
            Self::Propose => "propose",
            Self::Verify => "verify",
            Self::Classify => "classify",
            Self::Critic => "critic",
            Self::Embed => "embed",
        }
    }
}

/// A limit a job can reach (REVIEW-LIMITS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Tokens,
    Steps,
    WallClock,
    Spend,
}

impl Limit {
    /// The contract's name for the limit (`limitsReached`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tokens => "tokens",
            Self::Steps => "steps",
            Self::WallClock => "wallClock",
            Self::Spend => "spend",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Tokens, Self::Steps, Self::WallClock, Self::Spend]
            .into_iter()
            .find(|l| l.as_str() == text)
    }
}

/// The limits of the job a model request belongs to.
#[derive(Debug, Clone, PartialEq)]
pub struct JobLimits {
    pub max_tokens: Option<u64>,
    pub max_steps: Option<u32>,
    pub max_wall_seconds: Option<u64>,
    pub max_usd: Option<f64>,
    /// Attempts for an answer sluice allows to be retried (a rate limit or a server error).
    pub retry_attempts: u32,
}

/// One model request as it reaches the model port. Every field but the body is required; a
/// request that lacks one is refused, never completed with a default (ARCH-SINGLE-EGRESS).
#[derive(Debug, Clone, PartialEq)]
pub struct ModelRequest {
    pub job: Option<JobId>,
    pub project: ProjectRef,
    pub step: Option<Step>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub profile: Option<String>,
    pub limits: Option<JobLimits>,
    pub replay: Option<bool>,
    /// The request in the profile's format, without credentials.
    pub body: serde_json::Value,
}

/// A model's answer, with what it cost.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelAnswer {
    pub body: serde_json::Value,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
}

/// The input of `tool`, the tool a request forced, if the model's answer holds it whole. A
/// refusal, an answer in plain text and one cut off at the token limit come back as a success of
/// the request; none of them is an answer to the step.
pub fn tool_input<'a>(
    body: &'a serde_json::Value,
    tool: &str,
) -> Result<&'a serde_json::Value, &'static str> {
    let Some(content) = body["content"].as_array() else {
        return Err("it is not a Messages answer");
    };
    match body["stop_reason"].as_str() {
        Some("max_tokens" | "model_context_window_exceeded") => {
            return Err("it was cut off at the token limit");
        }
        Some("refusal") => return Err("the model refused to answer"),
        _ => {}
    }
    content
        .iter()
        .find(|b| b["type"] == "tool_use" && b["name"] == tool)
        .map(|b| &b["input"])
        .filter(|input| input.is_object())
        .ok_or("it does not use the tool plumb asked for")
}

/// Why a model request failed. `code()` is the stable code a caller branches on.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum ModelError {
    #[error("the request names no {0}")]
    Incomplete(&'static str),
    #[error("no connection profile named {0}")]
    ProfileUnknown(String),
    #[error("plumb cannot speak the request format {0}; it speaks messages")]
    FormatUnsupported(String),
    #[error("the job reached its {0:?} limit")]
    LimitReached(Limit),
    #[error("sluice answered {status} {code}: {cause}")]
    Sluice {
        status: u16,
        code: String,
        cause: String,
    },
    #[error("no sluice team pays for profile {0} in this project")]
    NoPayingTeam(String),
    #[error("sluice's trusted edge cannot be reached: {0}")]
    Unreachable(String),
    /// sluice answered, but a step cannot use what the model said. Never retried, never taken
    /// for an answer that found nothing.
    #[error("the {step} model's answer cannot be used: {cause}")]
    Unreadable { step: &'static str, cause: String },
    /// The job's spend is limited, and nobody could tell when it reaches the limit.
    #[error(
        "limits.maxUsd is set, and the deployment configuration has no price for the model {0}"
    )]
    PriceUnknown(String),
    #[error("{0}")]
    Failed(String),
}

impl ModelError {
    pub fn code(&self) -> String {
        match self {
            Self::Incomplete("connection profile") => "profile_missing".into(),
            Self::Incomplete(_) => "model_request_incomplete".into(),
            Self::ProfileUnknown(_) => "profile_unknown".into(),
            Self::FormatUnsupported(_) => "format_unsupported".into(),
            Self::LimitReached(_) => "limit_reached".into(),
            Self::Sluice { code, .. } => code.clone(),
            Self::NoPayingTeam(_) => "paying_team_unknown".into(),
            Self::Unreachable(_) => "sluice_unreachable".into(),
            Self::Unreadable { .. } => "answer_unreadable".into(),
            Self::PriceUnknown(_) => "model_price_unknown".into(),
            Self::Failed(_) => "model_access_failed".into(),
        }
    }
}

/// What happened to one attempt, as the call log records it (ARCH-LIMITS-AT-GATEWAY).
#[derive(Debug, Clone, PartialEq)]
pub enum CallOutcome {
    /// sluice answered; `sluice_code` is its error code when it refused.
    Answered {
        status: u16,
        sluice_code: Option<String>,
    },
    /// The budget guard refused the request before it left.
    RefusedBeforeSending { limit: Limit },
}

/// One entry of Model access's call log.
#[derive(Debug, Clone, PartialEq)]
pub struct CallLogEntry {
    pub attempt: u32,
    pub at: SystemTime,
    pub outcome: CallOutcome,
}

/// The only way into Model access.
#[async_trait]
pub trait ModelPort: Send + Sync {
    async fn send(&self, request: ModelRequest) -> Result<ModelAnswer, ModelError>;
    async fn call_log(&self, job: &JobId) -> Result<Vec<CallLogEntry>, PortError>;
}
