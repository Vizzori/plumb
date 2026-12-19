//! Rule registry: rules, rule packs, configurations and the rule lifecycle. It alone reads and
//! changes configuration (ARCH-RULE-RESOLUTION).

pub mod domain;
mod registry;

use async_trait::async_trait;
use serde_json::Value;

pub use self::domain::layers::EffectiveRules;
pub use self::domain::learned::{LearnedEffect, LearnedRule, RuleStatus};
pub use self::registry::Registry;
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

/// What the candidate was learned from, beyond the finding identities.
#[derive(Debug, Clone, PartialEq)]
pub struct Evidence {
    /// The claim the dismissed findings made.
    pub claim: String,
    /// How many distinct people dismissed them.
    pub people: i64,
}

/// A switch of a learned rule's state, naming the replay it rests on (ARCH-REPLAY-ISOLATION).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RuleSwitch {
    pub status: Option<RuleStatus>,
    pub replay: Option<String>,
    pub paths: Option<Vec<String>>,
    pub reason: Option<String>,
}

/// A registered configuration version.
#[derive(Debug, Clone, PartialEq)]
pub struct Configuration {
    pub version: i64,
    pub active: bool,
    pub origin: String,
    pub based_on_replay: Option<String>,
    pub pinned: Vec<String>,
    pub created_at: String,
}

impl Configuration {
    /// The contract's `Configuration`.
    pub fn to_json(&self) -> Value {
        let mut v = serde_json::json!({
            "version": self.version,
            "active": self.active,
            "origin": self.origin,
            "pinned": self.pinned,
            "createdAt": self.created_at,
        });
        if let Some(replay) = &self.based_on_replay {
            v["basedOnReplay"] = Value::String(replay.clone());
        }
        v
    }
}

/// The only way into the Rule registry.
#[async_trait]
pub trait RulesPort: Send + Sync {
    /// Register a learned candidate; refused with `protected_category` when it would touch a
    /// protected category, and with `learned_rule_adds_check` when it would add a check.
    async fn register_candidate(
        &self,
        candidate: LearnedRuleCandidate,
    ) -> Result<RuleId, PortError>;

    /// The same, with what the candidate was learned from.
    async fn register_learned(
        &self,
        candidate: LearnedRuleCandidate,
        evidence: Evidence,
    ) -> Result<RuleId, PortError>;

    /// Publish an immutable rule pack version; `Ok(false)` when the same content is published.
    async fn put_pack(
        &self,
        organization: &str,
        pack: &str,
        version: &str,
        body: &Value,
    ) -> Result<bool, PortError>;

    /// Register a maintainer's configuration as the new active version.
    async fn register_configuration(
        &self,
        project: &ProjectRef,
        body: &Value,
    ) -> Result<Configuration, PortError>;

    /// Every configuration version, newest first.
    async fn configurations(&self, project: &ProjectRef) -> Result<Vec<Configuration>, PortError>;

    /// Make a registered version the active one.
    async fn activate(
        &self,
        project: &ProjectRef,
        version: i64,
    ) -> Result<Configuration, PortError>;

    /// The rules and parameters of a configuration version (the active one when `None`),
    /// with a rule candidate added for a replay.
    async fn effective(
        &self,
        project: &ProjectRef,
        version: Option<i64>,
        candidate: Option<&RuleId>,
    ) -> Result<EffectiveRules, PortError>;

    /// Rules in effect and learned rules, as the contract's `Rule`.
    async fn list_rules(
        &self,
        project: &ProjectRef,
        status: Option<RuleStatus>,
    ) -> Result<Vec<Value>, PortError>;

    /// A maintainer's decision on a rule awaiting one.
    async fn decide(
        &self,
        project: &ProjectRef,
        rule: &RuleId,
        accept: bool,
        reason: Option<String>,
    ) -> Result<Value, PortError>;

    /// Every learned rule of a project.
    async fn learned(&self, project: &ProjectRef) -> Result<Vec<LearnedRule>, PortError>;

    /// Switch a learned rule, as Tuning's promoter asks.
    async fn switch_rule(
        &self,
        project: &ProjectRef,
        rule: &RuleId,
        switch: RuleSwitch,
    ) -> Result<(), PortError>;
}
