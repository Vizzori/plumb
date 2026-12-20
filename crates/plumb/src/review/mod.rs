//! Review engine: triage, context reading, proposal, verification, the gate and placement, and
//! audits. It owns findings: the ledger, results and follow-ups.

pub mod domain;
mod engine;
mod model_client;
mod prompts;
mod reading;
mod repo;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;

pub use self::repo::Review;
use crate::contract::{AuditRequest, ReviewRequest};
use crate::port::PortError;
use crate::project::{ChangeId, FindingId, ProjectRef, RecordDigest, RuleId};

/// A replay of one archived request (ARCH-PURE-ENGINE, ARCH-REPLAY-ISOLATION).
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayJob {
    pub project: ProjectRef,
    pub request: RecordDigest,
    pub configuration_version: u32,
    /// A rule candidate to apply on top of the active rules, if the replay is for one.
    pub rule_candidate: Option<RuleId>,
}

/// A finding in the ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerFinding {
    pub id: FindingId,
    pub revision: String,
}

/// A job the port accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    pub id: String,
    pub status: String,
    /// The revision was already submitted; this is its review.
    pub existing: bool,
}

/// A finding returned for a change, with its follow-ups.
#[derive(Debug, Clone, PartialEq)]
pub struct ReturnedFinding {
    pub change: String,
    pub revision: String,
    pub review_id: String,
    pub finding: Value,
    pub follow_ups: Vec<Value>,
}

/// A reviewed revision of a change, and the identities its review produced, returned or not.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewedRevision {
    pub review_id: String,
    pub revision: String,
    pub request: RecordDigest,
    /// Whether the review finished and checked everything. One that did not cannot show that a
    /// finding is gone.
    pub completed: bool,
    pub produced: Vec<String>,
    /// When it stopped, completed or not; none while it runs.
    pub completed_at: Option<DateTime<Utc>>,
}

/// The only way into the Review engine.
#[async_trait]
pub trait ReviewPort: Send + Sync {
    /// Review an archived request again and return the result in the contract's `ReviewResult`
    /// shape; a replay writes nothing and starts no audit. Refused with `review_not_completed`
    /// when the request's own review did not complete.
    async fn replay(&self, job: ReplayJob) -> Result<Value, PortError>;

    /// The findings returned for a change, from the finding ledger.
    async fn findings_for_change(
        &self,
        project: &ProjectRef,
        change: &ChangeId,
    ) -> Result<Vec<LedgerFinding>, PortError>;

    /// Accept a review of an archived request; a revision already submitted returns its review.
    async fn submit_review(
        &self,
        project: &ProjectRef,
        record: RecordDigest,
        request: ReviewRequest,
    ) -> Result<Accepted, PortError>;

    /// A review result, waiting up to `wait` seconds while it is queued or running.
    async fn review(&self, project: &ProjectRef, id: &str, wait: u64) -> Result<Value, PortError>;

    /// Accept an audit of a snapshot.
    async fn submit_audit(
        &self,
        project: &ProjectRef,
        record: RecordDigest,
        request: AuditRequest,
    ) -> Result<Accepted, PortError>;

    /// An audit result, waiting up to `wait` seconds.
    async fn audit(&self, project: &ProjectRef, id: &str, wait: u64) -> Result<Value, PortError>;

    /// Every finding returned for a change, with follow-ups, and its last reviewed revision.
    async fn change(
        &self,
        project: &ProjectRef,
        change: &str,
    ) -> Result<(Option<String>, Vec<ReturnedFinding>), PortError>;

    /// One returned finding.
    async fn finding(
        &self,
        project: &ProjectRef,
        finding: &FindingId,
    ) -> Result<ReturnedFinding, PortError>;

    /// Verify a disputed finding once more with the reply as context (ARCH-REVERIFY-ONCE).
    async fn reverify(
        &self,
        project: &ProjectRef,
        finding: &FindingId,
        argument: &str,
    ) -> Result<Value, PortError>;

    /// The reviewed revisions of a change, oldest first.
    async fn revisions(
        &self,
        project: &ProjectRef,
        change: &str,
    ) -> Result<Vec<ReviewedRevision>, PortError>;

    /// The findings returned in the project's reviews completed after `since`.
    async fn returned(
        &self,
        project: &ProjectRef,
        since: DateTime<Utc>,
    ) -> Result<Vec<ReturnedFinding>, PortError>;

    /// How many live reviews of the project completed after `since` (the shadow-mode tally).
    async fn reviews_since(
        &self,
        project: &ProjectRef,
        since: DateTime<Utc>,
    ) -> Result<i64, PortError>;
}
