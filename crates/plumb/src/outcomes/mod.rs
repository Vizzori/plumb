//! Outcomes: what happened to each returned finding, derived from facts — later revisions,
//! closures and what maintainers and members replied (ARCH-OUTCOMES-FROM-FACTS).

pub mod domain;
mod recorder;

use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;

pub use self::recorder::Outcomes;
use crate::contract::FeedbackEvent;
use crate::port::PortError;
use crate::project::{FindingId, ProjectRef, RecordDigest};

/// The outcome of a returned finding (LEARN-OUTCOMES).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeKind {
    Touched,
    ConfirmedAddressed,
    Dismissed,
    Unanswered,
}

impl OutcomeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Touched => "touched",
            Self::ConfirmedAddressed => "addressed",
            Self::Dismissed => "dismissed",
            Self::Unanswered => "unanswered",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            Self::Touched,
            Self::ConfirmedAddressed,
            Self::Dismissed,
            Self::Unanswered,
        ]
        .into_iter()
        .find(|k| k.as_str() == text)
    }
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

/// What Outcomes knows about a change: each finding's status, and how the change closed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChangeOutcomes {
    pub statuses: BTreeMap<String, String>,
    pub closed: Option<(String, String)>,
}

/// A reply of a maintainer or member that rejected or played down a finding, as Tuning mines.
#[derive(Debug, Clone, PartialEq)]
pub struct Dismissal {
    pub finding: String,
    pub change: String,
    pub path: String,
    pub category: String,
    pub claim: String,
    pub severity: String,
    /// The reply's derived class: falsePositive, convention or minor.
    pub class: String,
    pub author: String,
    pub at: DateTime<Utc>,
}

/// A defect a maintainer reported that plumb did not return.
#[derive(Debug, Clone, PartialEq)]
pub struct MissedDefect {
    pub change: String,
    pub revision: Option<String>,
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub at: DateTime<Utc>,
}

/// The only way into Outcomes.
#[async_trait]
pub trait OutcomesPort: Send + Sync {
    async fn outcome(
        &self,
        project: &ProjectRef,
        finding: &FindingId,
    ) -> Result<OutcomeRecord, PortError>;

    /// Take a batch of feedback events the archive recorded; they are processed in order, after
    /// the call returns.
    async fn record(
        &self,
        project: &ProjectRef,
        record: RecordDigest,
        events: Vec<FeedbackEvent>,
    ) -> Result<(), PortError>;

    /// Each finding's status and the change's closure.
    async fn change_state(
        &self,
        project: &ProjectRef,
        change: &str,
    ) -> Result<ChangeOutcomes, PortError>;

    /// The usefulness report over a rolling window (LEARN-METRIC).
    async fn report(&self, project: &ProjectRef, window_days: i64) -> Result<Value, PortError>;

    /// Dismissals and minor replies within the last `days`.
    async fn dismissals(
        &self,
        project: &ProjectRef,
        days: i64,
    ) -> Result<Vec<Dismissal>, PortError>;

    /// Reported missed defects.
    async fn missed_defects(&self, project: &ProjectRef) -> Result<Vec<MissedDefect>, PortError>;

    /// The recorded outcome of every finding of the project that has one.
    async fn outcomes(
        &self,
        project: &ProjectRef,
    ) -> Result<BTreeMap<String, OutcomeKind>, PortError>;
}
