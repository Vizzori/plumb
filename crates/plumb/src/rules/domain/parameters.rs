//! Every number in plumb's behaviour, with its documented default (RULES-PARAMETERS). Layers are
//! merged as JSON from the most general up, and the result is read into typed parameters.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The defaults openapi.yaml documents for `Parameters`.
pub fn defaults() -> Value {
    json!({
        "review": {
            "maxInlineFindings": 5,
            "verifierDifferentFamily": true,
            "secondVerificationBelow": 0.7,
            "categories": ["correctness", "errorHandling", "security", "dataLoss", "concurrency"]
        },
        "limits": {"retryAttempts": 3},
        "escalation": {
            "suggestFrom": 0.3, "extendedAt": 0.5, "auditAt": 0.8, "triageVotes": 3,
            "explorationRate": 0.05, "coalesceMinutes": 60, "callerDepth": 2,
            "signalWeights": {
                "publicSymbols": 0.3, "crossCutting": 0.3, "dependencyManifest": 0.2,
                "modulesTouched": 0.15, "size": 0.05, "declaredArchitecture": 0.3
            }
        },
        "learning": {
            "minSimilarDismissals": 3, "minDistinctPeople": 2, "windowDays": 90, "similarity": 0.85,
            "shadowReviews": 10, "approval": "riskBased", "revisitAfterDays": 90, "replaySample": 300,
            "dismissedWeight": 0.5, "missedWeight": 2.0, "minImprovement": 1.0, "replayProtectSeverity": "high"
        },
        "models": {}
    })
}

/// The steps plumb asks a model for. `embed` is in the contract and waits for sluice to offer an
/// embeddings route (Q26).
pub const STEPS: [&str; 6] = [
    "triage", "context", "propose", "verify", "classify", "critic",
];

/// Merge `layer` into `base`: objects key by key, everything else replaced.
pub fn merge(base: &mut Value, layer: &Value) {
    match (base, layer) {
        (Value::Object(b), Value::Object(l)) => {
            for (k, v) in l {
                merge(b.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
        (b, l) if !l.is_null() => *b = l.clone(),
        _ => {}
    }
}

/// The dotted paths of every value a layer sets, which a person set explicitly (pinned).
pub fn set_paths(layer: &Value, prefix: &str, out: &mut Vec<String>) {
    if let Value::Object(map) = layer {
        for (k, v) in map {
            let path = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            if v.is_object() && k != "signalWeights" && prefix != "models" {
                set_paths(v, &path, out);
            } else {
                out.push(path);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelChoice {
    pub provider: String,
    pub model: String,
    pub profile: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewParameters {
    pub max_inline_findings: usize,
    pub verifier_different_family: bool,
    pub second_verification_below: f64,
    pub categories: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LimitParameters {
    pub max_tokens: Option<u64>,
    pub max_steps: Option<u32>,
    pub max_wall_seconds: Option<u64>,
    pub max_usd: Option<f64>,
    pub retry_attempts: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EscalationParameters {
    pub suggest_from: f64,
    pub extended_at: f64,
    pub audit_at: f64,
    pub triage_votes: u32,
    pub exploration_rate: f64,
    pub daily_budget_usd: Option<f64>,
    pub coalesce_minutes: i64,
    pub signal_weights: BTreeMap<String, f64>,
    pub caller_depth: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Approval {
    RiskBased,
    Always,
    Never,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningParameters {
    pub min_similar_dismissals: usize,
    pub min_distinct_people: usize,
    pub window_days: i64,
    pub similarity: f64,
    pub shadow_reviews: i64,
    pub approval: Approval,
    pub revisit_after_days: i64,
    pub replay_sample: usize,
    pub replay_max_usd: Option<f64>,
    pub dismissed_weight: f64,
    pub missed_weight: f64,
    pub min_improvement: f64,
    pub replay_protect_severity: String,
}

/// The parameters in effect for a project.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameters {
    pub review: ReviewParameters,
    pub limits: LimitParameters,
    pub escalation: EscalationParameters,
    pub learning: LearningParameters,
    pub models: BTreeMap<String, ModelChoice>,
}

impl Parameters {
    /// Read merged layers; an error names what the contract does not accept.
    pub fn from_merged(merged: &Value) -> Result<Self, String> {
        serde_json::from_value(merged.clone()).map_err(|e| format!("parameters: {e}"))
    }

    /// What these parameters ask for that plumb cannot do yet, or cannot do at all. Checked when
    /// a person registers them: a limit plumb would ignore must not look like one.
    pub fn unsupported(&self) -> Option<String> {
        if self.escalation.daily_budget_usd.is_some() {
            return Some("parameters: plumb does not support escalation.dailyBudgetUsd yet; limits.maxUsd limits each review and audit".into());
        }
        if self.learning.replay_max_usd.is_some() {
            return Some("parameters: plumb does not support learning.replayMaxUsd yet; learning.replaySample limits a replay".into());
        }
        if let Some(step) = self.models.keys().find(|s| !STEPS.contains(&s.as_str())) {
            return Some(format!(
                "parameters: plumb uses no model for a step {step}; it has {}",
                STEPS.join(", ")
            ));
        }
        let known = defaults();
        let known = &known["escalation"]["signalWeights"];
        if let Some(signal) = self
            .escalation
            .signal_weights
            .keys()
            .find(|s| known[s.as_str()].is_null())
        {
            return Some(format!("parameters: there is no depth signal {signal}"));
        }
        None
    }

    /// Whether the proposer and the verifier are of one provider family though they must not be
    /// (REVIEW-VERIFIED).
    pub fn verifier_of_the_same_family(&self) -> bool {
        let family = |step: &str| self.model(step).map(|m| m.provider.as_str());
        let several = self
            .models
            .values()
            .any(|m| self.models.values().any(|n| n.provider != m.provider));
        self.review.verifier_different_family
            && several
            && family("propose").is_some()
            && family("propose") == family("verify")
    }

    pub fn model(&self, step: &str) -> Option<&ModelChoice> {
        self.models.get(step)
    }

    pub fn weight(&self, signal: &str) -> f64 {
        self.escalation
            .signal_weights
            .get(signal)
            .copied()
            .unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_read_and_layers_override() {
        let mut merged = defaults();
        merge(
            &mut merged,
            &json!({"review": {"maxInlineFindings": 2}, "escalation": {"signalWeights": {"size": 0.5}}}),
        );
        let p = Parameters::from_merged(&merged).expect("parameters");
        assert_eq!(p.review.max_inline_findings, 2);
        assert_eq!(p.review.second_verification_below, 0.7);
        assert_eq!(p.weight("size"), 0.5);
        assert_eq!(p.weight("publicSymbols"), 0.3);
        assert_eq!(p.learning.approval, Approval::RiskBased);
    }

    fn with(layer: Value) -> Result<Parameters, String> {
        let mut merged = defaults();
        merge(&mut merged, &layer);
        Parameters::from_merged(&merged)
    }

    #[test]
    fn a_setting_plumb_would_ignore_is_refused() {
        for layer in [
            json!({"review": {"maxFindings": 3}}),
            json!({"reviews": {}}),
            json!({"models": {"verify": {"provider": "a", "model": "m", "profile": "p", "effort": "low"}}}),
        ] {
            assert!(with(layer.clone()).is_err(), "{layer}");
        }
        let model = json!({"provider": "a", "model": "m", "profile": "p"});
        for layer in [
            json!({"escalation": {"dailyBudgetUsd": 5}}),
            json!({"learning": {"replayMaxUsd": 5}}),
            json!({"models": {"embed": model}}),
            json!({"escalation": {"signalWeights": {"publicSymbol": 0.1}}}),
        ] {
            let read = with(layer.clone()).expect("parameters");
            assert!(read.unsupported().is_some(), "{layer}");
        }
        assert_eq!(with(json!({})).expect("parameters").unsupported(), None);
    }

    #[test]
    fn the_verifier_is_of_another_family_where_there_is_one() {
        let models = |propose: &str, verify: &str, critic: &str, required: bool| {
            let of = |family: &str| json!({"provider": family, "model": "m", "profile": "p"});
            with(json!({"review": {"verifierDifferentFamily": required},
                        "models": {"propose": of(propose), "verify": of(verify), "critic": of(critic)}}))
            .expect("parameters")
            .verifier_of_the_same_family()
        };
        assert!(models("a", "a", "b", true));
        assert!(!models("a", "b", "b", true));
        // Only one family to choose from, or a person said it does not matter.
        assert!(!models("a", "a", "a", true));
        assert!(!models("a", "a", "b", false));
    }

    #[test]
    fn set_paths_are_pinned() {
        let mut out = Vec::new();
        set_paths(
            &json!({"learning": {"shadowReviews": 1}, "escalation": {"signalWeights": {"size": 0}}}),
            "",
            &mut out,
        );
        assert_eq!(
            out,
            vec!["escalation.signalWeights", "learning.shadowReviews"]
        );
    }
}
