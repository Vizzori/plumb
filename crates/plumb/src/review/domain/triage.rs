//! Triage: hard triggers, deterministic signals, and the bands a confidence falls in
//! (DEPTH-CONFIDENCE, DEPTH-BANDS). The confidence is half the weighted signals (capped at 1)
//! plus half the share of triage votes for an extended review, and 1 when a trigger fires.

use std::collections::BTreeMap;

use crate::rules::domain::parameters::EscalationParameters;

/// A changed file as triage sees it.
pub struct ChangedText<'a> {
    pub path: &'a str,
    pub base: Option<&'a str>,
    pub head: Option<&'a str>,
}

fn added_lines<'a>(file: &ChangedText<'a>) -> Vec<&'a str> {
    let base: Vec<&str> = file.base.map(|b| b.lines().collect()).unwrap_or_default();
    file.head
        .map(|h| h.lines().filter(|l| !base.contains(l)).collect())
        .unwrap_or_default()
}

fn top_module(path: &str) -> &str {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() > 2 { parts[1] } else { parts[0] }
}

/// Hard triggers: each forces an extended review, and names itself as the reason.
pub fn triggers(files: &[ChangedText<'_>]) -> Vec<String> {
    let mut out = Vec::new();
    for file in files {
        let lower = file.path.to_lowercase();
        let name = lower.rsplit('/').next().unwrap_or(&lower);
        if lower.contains("migration") || lower.contains("db/migrate") || name.ends_with(".sql") {
            out.push(format!(
                "hard trigger: the change adds or alters a database migration ({})",
                file.path
            ));
        } else if name.starts_with("openapi")
            || name.starts_with("swagger")
            || name.starts_with("asyncapi")
            || name.ends_with(".proto")
            || name.ends_with(".graphql")
        {
            out.push(format!(
                "hard trigger: the change alters a public contract ({})",
                file.path
            ));
        }
        let own = top_module(file.path);
        let base = file.base.unwrap_or("");
        for line in added_lines(file) {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("use crate::") {
                let module: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !module.is_empty()
                    && module != own
                    && !base.contains(&format!("use crate::{module}"))
                {
                    out.push(format!("hard trigger: {} now depends on the module {module}, which no declared architecture shows", file.path));
                }
            }
        }
    }
    out.dedup();
    out
}

/// The deterministic signals, each between 0 and 1.
pub fn signals(
    files: &[ChangedText<'_>],
    declared_architecture: bool,
) -> BTreeMap<&'static str, f64> {
    let mut s = BTreeMap::new();
    let added: Vec<&str> = files.iter().flat_map(added_lines).collect();
    let public = added.iter().any(|l| {
        let t = l.trim_start();
        t.starts_with("pub fn")
            || t.starts_with("pub struct")
            || t.starts_with("pub trait")
            || t.starts_with("export ")
            || t.starts_with("public ")
    });
    s.insert("publicSymbols", if public { 1.0 } else { 0.0 });
    let cross = files.iter().any(|f| {
        let p = f.path.to_lowercase();
        [
            "shared/",
            "common/",
            "util",
            "core/",
            "lib.rs",
            "middleware",
        ]
        .iter()
        .any(|k| p.contains(k))
    });
    s.insert("crossCutting", if cross { 1.0 } else { 0.0 });
    let manifest = files.iter().any(|f| {
        let name = f.path.rsplit('/').next().unwrap_or(f.path);
        [
            "Cargo.toml",
            "package.json",
            "go.mod",
            "requirements.txt",
            "pom.xml",
            "build.gradle",
            "Gemfile",
            "pyproject.toml",
        ]
        .contains(&name)
    });
    s.insert("dependencyManifest", if manifest { 1.0 } else { 0.0 });
    let mut modules: Vec<&str> = files.iter().map(|f| top_module(f.path)).collect();
    modules.sort();
    modules.dedup();
    s.insert(
        "modulesTouched",
        ((modules.len().saturating_sub(1)) as f64 / 3.0).min(1.0),
    );
    s.insert("size", (added.len() as f64 / 500.0).min(1.0));
    s.insert(
        "declaredArchitecture",
        if declared_architecture { 1.0 } else { 0.0 },
    );
    s
}

/// The weighted signals, capped at 1, with a reason for each that counts.
pub fn weighted(
    signals: &BTreeMap<&'static str, f64>,
    escalation: &EscalationParameters,
) -> (f64, Vec<String>) {
    let mut total = 0.0;
    let mut reasons = Vec::new();
    for (name, value) in signals {
        let weight = escalation.signal_weights.get(*name).copied().unwrap_or(0.0);
        if weight > 0.0 && *value > 0.0 {
            total += weight * value;
            reasons.push(format!("signal {name}: {value:.2} at weight {weight}"));
        }
    }
    (total.min(1.0), reasons)
}

/// The combined confidence (docs/design, choice 2).
pub fn confidence(weighted: f64, votes_for: usize, votes: usize) -> f64 {
    let share = if votes == 0 {
        0.0
    } else {
        votes_for as f64 / votes as f64
    };
    ((weighted + share) / 2.0).clamp(0.0, 1.0)
}

/// What a confidence leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    Normal,
    Suggest,
    Extended,
    Audit,
}

pub fn band(confidence: f64, escalation: &EscalationParameters) -> Band {
    if confidence >= escalation.audit_at {
        Band::Audit
    } else if confidence >= escalation.extended_at {
        Band::Extended
    } else if confidence >= escalation.suggest_from {
        Band::Suggest
    } else {
        Band::Normal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn escalation() -> EscalationParameters {
        let mut merged = crate::rules::domain::parameters::defaults();
        crate::rules::domain::parameters::merge(&mut merged, &serde_json::json!({}));
        crate::rules::domain::parameters::Parameters::from_merged(&merged)
            .expect("p")
            .escalation
    }

    #[test]
    fn a_migration_is_a_trigger_and_a_signature_is_not() {
        let migration = [ChangedText {
            path: "migrations/1_add.sql",
            base: None,
            head: Some("CREATE TABLE t();"),
        }];
        assert_eq!(triggers(&migration).len(), 1);
        let signature = [ChangedText {
            path: "src/fees.rs",
            base: Some("pub fn fee(a: i64)"),
            head: Some("pub fn fee(a: i64, b: i64)"),
        }];
        assert!(triggers(&signature).is_empty());
        assert_eq!(signals(&signature, false)["publicSymbols"], 1.0);
    }

    #[test]
    fn bands_follow_thresholds() {
        let e = escalation();
        assert_eq!(confidence(0.0, 21, 25), 0.42);
        assert_eq!(band(0.42, &e), Band::Suggest);
        assert_eq!(band(0.15, &e), Band::Normal);
        assert_eq!(band(0.6, &e), Band::Extended);
        assert_eq!(band(1.0, &e), Band::Audit);
    }

    #[test]
    fn a_new_module_dependency_is_a_trigger() {
        let f = [ChangedText {
            path: "src/billing/a.rs",
            base: Some("fn a() {}"),
            head: Some("use crate::ledger::post;\nfn a() {}"),
        }];
        assert_eq!(triggers(&f).len(), 1);
    }
}
