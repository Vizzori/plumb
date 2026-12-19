//! Rule registry: rules, rule packs, configurations and the rule lifecycle.

use async_trait::async_trait;

use crate::port::PortError;
use crate::project::{FindingId, ProjectRef, RuleId};

/// What a rule does to findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleEffect {
    Check,
    Withhold,
    Downgrade,
}

/// A learned rule candidate, as Tuning's critic registers it before its replay.
#[derive(Debug, Clone, PartialEq)]
pub struct LearnedRuleCandidate {
    pub project: ProjectRef,
    pub effect: RuleEffect,
    pub category: String,
    pub paths: Vec<String>,
    pub description: String,
    pub evidence: Vec<FindingId>,
}

/// The only way into the Rule registry.
#[async_trait]
pub trait RulesPort: Send + Sync {
    /// Register a learned candidate; refused with `protected_category` when it would touch a
    /// protected category, and with a code of its own when it would add a check.
    async fn register_candidate(
        &self,
        candidate: LearnedRuleCandidate,
    ) -> Result<RuleId, PortError>;
}

pub(crate) struct StubRules;

#[async_trait]
impl RulesPort for StubRules {
    async fn register_candidate(
        &self,
        _candidate: LearnedRuleCandidate,
    ) -> Result<RuleId, PortError> {
        Err(PortError::NotImplemented("RulesPort::register_candidate"))
    }
}
