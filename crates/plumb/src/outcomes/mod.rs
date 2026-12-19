//! Outcomes: what happened to each returned finding, derived from facts.

use async_trait::async_trait;

use crate::port::PortError;
use crate::project::{FindingId, ProjectRef};

/// The outcome of a returned finding (LEARN-OUTCOMES).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeKind {
    Touched,
    ConfirmedAddressed,
    Dismissed,
    Unanswered,
}

/// A fact an outcome rests on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutcomeEvidence {
    /// The revision whose diff changed the finding's lines or their enclosing function.
    Revision(String),
    /// The review of the final revision, which no longer produced the finding.
    FinalReview(String),
    /// A reply or thread state of a maintainer or member.
    Feedback(String),
}

/// A finding's outcome with its evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutcomeRecord {
    pub finding: FindingId,
    pub outcome: OutcomeKind,
    pub evidence: Vec<OutcomeEvidence>,
}

/// The only way into Outcomes.
#[async_trait]
pub trait OutcomesPort: Send + Sync {
    async fn outcome(
        &self,
        project: &ProjectRef,
        finding: &FindingId,
    ) -> Result<OutcomeRecord, PortError>;
}

pub(crate) struct StubOutcomes;

#[async_trait]
impl OutcomesPort for StubOutcomes {
    async fn outcome(
        &self,
        _project: &ProjectRef,
        _finding: &FindingId,
    ) -> Result<OutcomeRecord, PortError> {
        Err(PortError::NotImplemented("OutcomesPort::outcome"))
    }
}
