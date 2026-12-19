//! Review engine: triage, context reading, proposal, verification, the gate and placement.

use async_trait::async_trait;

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

/// The only way into the Review engine.
#[async_trait]
pub trait ReviewPort: Send + Sync {
    /// Review an archived request again and return the result in the contract's `ReviewResult`
    /// shape; a replay writes nothing and starts no audit.
    async fn replay(&self, job: ReplayJob) -> Result<serde_json::Value, PortError>;

    /// The findings returned for a change, from the finding ledger.
    async fn findings_for_change(
        &self,
        project: &ProjectRef,
        change: &ChangeId,
    ) -> Result<Vec<LedgerFinding>, PortError>;
}

pub(crate) struct StubReview;

#[async_trait]
impl ReviewPort for StubReview {
    async fn replay(&self, _job: ReplayJob) -> Result<serde_json::Value, PortError> {
        Err(PortError::NotImplemented("ReviewPort::replay"))
    }

    async fn findings_for_change(
        &self,
        _project: &ProjectRef,
        _change: &ChangeId,
    ) -> Result<Vec<LedgerFinding>, PortError> {
        Err(PortError::NotImplemented("ReviewPort::findings_for_change"))
    }
}
