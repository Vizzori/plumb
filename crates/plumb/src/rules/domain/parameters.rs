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
#[serde(rename_all = "camelCase")]
pub struct ModelChoice {
    pub provider: String,
    pub model: String,
    pub profile: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewParameters {
    pub max_inline_findings: usize,
    pub verifier_different_family: bool,
    pub second_verification_below: f64,
    pub categories: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitParameters {
    pub max_tokens: Option<u64>,
    pub max_steps: Option<u32>,
    pub max_wall_seconds: Option<u64>,
    pub max_usd: Option<f64>,
    pub retry_attempts: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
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
#[serde(rename_all = "camelCase")]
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
