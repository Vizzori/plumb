//! Learned rules: they only ever quiet plumb down, never touch a protected category, and apply
//! only in the project they were learned in (LEARN-RULE-EFFECTS).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::shared::text::{glob_matches, words};

/// What a learned rule does to the findings it matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LearnedEffect {
    Withhold,
    Downgrade,
}

/// The lifecycle of a rule (LEARN-RULE-LIFECYCLE).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleStatus {
    Candidate,
    AwaitingDecision,
    Shadow,
    Active,
    Rejected,
    Retired,
}

impl RuleStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::AwaitingDecision => "awaitingDecision",
            Self::Shadow => "shadow",
            Self::Active => "active",
            Self::Rejected => "rejected",
            Self::Retired => "retired",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            Self::Candidate,
            Self::AwaitingDecision,
            Self::Shadow,
            Self::Active,
            Self::Rejected,
            Self::Retired,
        ]
        .into_iter()
        .find(|s| s.as_str() == text)
    }
}

/// A learned rule, as the registry keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LearnedRule {
    pub id: String,
    pub effect: LearnedEffect,
    pub category: String,
    pub paths: Vec<String>,
    /// The claim the dismissed findings made; a finding matches when its claim is close to it.
    pub claim: String,
    pub description: String,
    pub status: RuleStatus,
    pub findings: Vec<String>,
    pub people: i64,
    pub replay: Option<String>,
    /// When the rule entered its current status.
    pub status_at: DateTime<Utc>,
    /// When an active rule goes back to shadow mode for review.
    pub revisit_at: Option<DateTime<Utc>>,
}

/// The two categories no configuration can unprotect.
pub const ALWAYS_PROTECTED: [&str; 2] = ["security", "dataLoss"];

/// How close two claims are, by the overlap of their words.
pub fn claim_similarity(a: &str, b: &str) -> f64 {
    let (a, b) = (words(a), words(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let shared = a.iter().filter(|w| b.contains(w)).count() as f64;
    let union = (a.len() + b.len()) as f64 - shared;
    shared / union
}

impl LearnedRule {
    /// Whether the rule covers a finding of `category` at `path` whose claim is as close to the
    /// rule's as `similarity` asks.
    pub fn matches(&self, category: &str, path: &str, claim: &str, similarity: f64) -> bool {
        self.category == category
            && self.paths.iter().any(|p| glob_matches(p, path))
            && claim_similarity(&self.claim, claim) >= similarity
    }

    /// Whether it covers the whole project rather than a path scope or a layer.
    pub fn whole_project(&self) -> bool {
        self.paths
            .iter()
            .any(|p| p == "**" || p == "*" || p.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(paths: &[&str]) -> LearnedRule {
        LearnedRule {
            id: "r".into(),
            effect: LearnedEffect::Withhold,
            category: "correctness".into(),
            paths: paths.iter().map(|p| p.to_string()).collect(),
            claim: "misses a null check in the DTO mapper".into(),
            description: String::new(),
            status: RuleStatus::Active,
            findings: vec![],
            people: 2,
            replay: None,
            status_at: Utc::now(),
            revisit_at: None,
        }
    }

    #[test]
    fn matches_category_path_and_claim() {
        let r = rule(&["src/api/dto/**"]);
        assert!(r.matches(
            "correctness",
            "src/api/dto/a.rs",
            "misses a null check in the DTO mapper",
            0.85
        ));
        assert!(!r.matches(
            "security",
            "src/api/dto/a.rs",
            "misses a null check in the DTO mapper",
            0.85
        ));
        assert!(!r.matches(
            "correctness",
            "src/domain/a.rs",
            "misses a null check in the DTO mapper",
            0.85
        ));
        assert!(!r.matches("correctness", "src/api/dto/a.rs", "divides by zero", 0.85));
        let close = "misses a null check in the order mapper";
        assert!(r.matches("correctness", "src/api/dto/a.rs", close, 0.7));
        assert!(!r.matches("correctness", "src/api/dto/a.rs", close, 0.85));
        assert!(!r.whole_project());
        assert!(rule(&["**"]).whole_project());
    }
}
