//! The layers that make a file's effective rules (RULES-LAYERS), from the most general: built-in
//! core rules, organization rule packs, the project configuration, its path scopes, and learned
//! rules. The nearer layer wins, and a convention counts only where an option is declared
//! (RULES-CONVENTIONS).

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use super::learned::{ALWAYS_PROTECTED, LearnedRule};
use super::parameters::Parameters;
use crate::shared::text::glob_matches;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleDefinition {
    pub id: String,
    pub category: String,
    #[serde(default)]
    pub severity: Option<RuleSeverity>,
    pub intent: String,
    #[serde(default)]
    pub scope: RuleScope,
    #[serde(default)]
    pub examples: RuleExamples,
    #[serde(default)]
    pub pattern: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleSeverity {
    Critical,
    High,
    Medium,
    Low,
}

impl RuleSeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

/// Where a rule applies; everywhere, unless it names paths.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleScope {
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub languages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleExamples {
    #[serde(default)]
    pub good: Vec<String>,
    #[serde(default)]
    pub bad: Vec<String>,
}

impl RuleDefinition {
    /// What the rule asks for that plumb cannot do yet. A setting plumb would ignore is refused
    /// when it is registered, so nobody counts on it.
    pub fn unsupported(&self) -> Option<String> {
        let what = if !self.scope.languages.is_empty() {
            "scope.languages: name the files in scope.paths"
        } else if self.pattern.is_some() {
            "pattern: say what the rule asks for in its intent"
        } else {
            return None;
        };
        Some(format!("rule {}: plumb does not support {what}", self.id))
    }

    /// The rule as a layer applies it.
    pub fn applied(&self, qualifier: &str) -> AppliedRule {
        AppliedRule {
            id: format!("{qualifier}.{}", self.id),
            leaf: self.id.clone(),
            category: self.category.clone(),
            intent: self.intent.clone(),
            severity: self.severity,
            paths: self.scope.paths.clone(),
            examples: self.examples.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConventionOption {
    pub id: String,
    #[serde(default)]
    pub description: Option<String>,
    pub rules: Vec<RuleDefinition>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Convention {
    pub id: String,
    pub options: Vec<ConventionOption>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathScope {
    pub paths: Vec<String>,
    #[serde(default)]
    pub conventions: BTreeMap<String, String>,
    /// Rules, by their id, and categories that do not apply to these paths.
    #[serde(default)]
    pub disable: Vec<String>,
    /// In the contract, and not supported: a review has one set of parameters.
    #[serde(default)]
    pub parameters: Option<Value>,
}

/// A rule as it applies to a file, with where it came from.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AppliedRule {
    /// The qualified id: `core.<id>`, `<pack>@<version>.<id>` or `project.<id>`.
    pub id: String,
    pub leaf: String,
    pub category: String,
    pub intent: String,
    /// The severity of a finding that rests on the rule, where the rule sets one.
    pub severity: Option<RuleSeverity>,
    /// The only files it applies to; every file when empty.
    pub paths: Vec<String>,
    pub examples: RuleExamples,
}

/// Everything the registry resolved for one configuration version of a project.
#[derive(Debug, Clone)]
pub struct EffectiveRules {
    pub configuration_version: i64,
    pub packs: Vec<String>,
    pub parameters: Parameters,
    pub protected: Vec<String>,
    /// Core, pack and project rules, qualified.
    pub rules: Vec<AppliedRule>,
    pub conventions: Vec<(String, Convention)>,
    pub declared: BTreeMap<String, String>,
    pub scopes: Vec<PathScope>,
    /// Learned rules that act: the active ones, plus a candidate under replay.
    pub learned: Vec<LearnedRule>,
    /// Learned rules in shadow mode: recorded, never applied.
    pub shadow: Vec<LearnedRule>,
}

/// The built-in core rules: one per default category.
pub fn core_rules() -> Vec<AppliedRule> {
    [
        (
            "correctness",
            "Code does what it is meant to for every input it can get.",
        ),
        (
            "errorHandling",
            "Errors are handled or passed on, never lost.",
        ),
        (
            "security",
            "Untrusted input never reaches a query, a command, a path or a privilege unchecked.",
        ),
        ("dataLoss", "No path loses or corrupts stored data."),
        ("concurrency", "Shared state is safe under concurrent use."),
    ]
    .into_iter()
    .map(|(id, intent)| AppliedRule {
        id: format!("core.{id}"),
        leaf: id.into(),
        category: id.into(),
        intent: intent.into(),
        ..AppliedRule::default()
    })
    .collect()
}

/// The rules of one file, with the categories a finding there may have.
#[derive(Debug, Clone, PartialEq)]
pub struct FileRules {
    pub rules: Vec<AppliedRule>,
    pub categories: Vec<String>,
}

/// A rule's own id in any spelling of a reference to it: `pack@1.id`, `pack@1/id`, `id`.
fn leaf(reference: &str) -> &str {
    reference.rsplit(['/', '.']).next().unwrap_or(reference)
}

impl EffectiveRules {
    /// The convention options in force for a file: the project's declaration, overridden by the
    /// nearest path scope that declares one.
    pub fn conventions_for(&self, path: &str) -> BTreeMap<String, String> {
        let mut declared = self.declared.clone();
        for scope in &self.scopes {
            if scope.paths.iter().any(|p| glob_matches(p, path)) {
                for (k, v) in &scope.conventions {
                    declared.insert(k.clone(), v.clone());
                }
            }
        }
        declared
    }

    pub fn for_file(&self, path: &str) -> FileRules {
        let disabled: Vec<&String> = self
            .scopes
            .iter()
            .filter(|s| s.paths.iter().any(|p| glob_matches(p, path)))
            .flat_map(|s| s.disable.iter())
            .collect();
        let mut rules = self.rules.clone();
        for (dimension, option) in self.conventions_for(path) {
            for (qualifier, convention) in &self.conventions {
                if convention.id != dimension {
                    continue;
                }
                if let Some(chosen) = convention.options.iter().find(|o| o.id == option) {
                    rules.extend(chosen.rules.iter().map(|r| r.applied(qualifier)));
                }
            }
        }
        rules.retain(|r| {
            (r.paths.is_empty() || r.paths.iter().any(|p| glob_matches(p, path)))
                && !disabled
                    .iter()
                    .any(|d| **d == r.leaf || **d == r.id || **d == r.category)
        });
        let mut categories: Vec<String> = self.parameters.review.categories.clone();
        categories.retain(|c| !disabled.contains(&c));
        for rule in &rules {
            if !categories.contains(&rule.category) {
                categories.push(rule.category.clone());
            }
        }
        FileRules { rules, categories }
    }

    /// The rules a person wrote for any of `paths`: every one but the built-in core rules.
    pub fn explicit_rules(&self, paths: &[String]) -> Vec<AppliedRule> {
        let mut found: Vec<AppliedRule> = Vec::new();
        for rule in paths.iter().flat_map(|p| self.for_file(p).rules) {
            if !rule.id.starts_with("core.") && !found.iter().any(|f| f.id == rule.id) {
                found.push(rule);
            }
        }
        found
    }

    /// Whether a finding rests on a rule a person wrote for its file. Such a rule outranks every
    /// learned one (RULES-LAYERS).
    pub fn cites_explicit_rule(&self, path: &str, reference: &str) -> bool {
        let leaf = leaf(reference);
        !reference.starts_with("core.")
            && self
                .explicit_rules(&[path.to_string()])
                .iter()
                .any(|r| r.leaf == leaf)
    }

    /// The severity the rules a finding cites set for it; the highest, if several do.
    pub fn severity_of(&self, path: &str, references: &[&str]) -> Option<RuleSeverity> {
        let leaves: Vec<&str> = references.iter().map(|r| leaf(r)).collect();
        self.for_file(path)
            .rules
            .iter()
            .filter(|r| leaves.contains(&r.leaf.as_str()))
            .filter_map(|r| r.severity)
            .min_by_key(|s| *s as u8)
    }

    /// Whether a citation (any of `ref`'s spellings) names a rule the project has that does not
    /// apply to the file: a convention not declared there, or a rule scoped or switched away.
    pub fn cites_inapplicable_rule(&self, path: &str, reference: &str) -> bool {
        let leaf = leaf(reference);
        let known = self.rules.iter().any(|r| r.leaf == leaf)
            || self.conventions.iter().any(|(_, c)| {
                c.options
                    .iter()
                    .any(|o| o.rules.iter().any(|r| r.id == leaf))
            });
        known && !self.for_file(path).rules.iter().any(|r| r.leaf == leaf)
    }

    /// Categories no learned rule may touch.
    pub fn is_protected(&self, category: &str) -> bool {
        ALWAYS_PROTECTED.contains(&category) || self.protected.iter().any(|p| p == category)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::rules::domain::parameters::defaults;

    fn effective(rules: Value, scopes: Value) -> EffectiveRules {
        let project: Vec<RuleDefinition> = serde_json::from_value(rules).expect("rules");
        let mut rules = core_rules();
        rules.extend(project.iter().map(|r| r.applied("project")));
        EffectiveRules {
            configuration_version: 1,
            packs: vec![],
            parameters: Parameters::from_merged(&defaults()).expect("parameters"),
            protected: vec![],
            rules,
            conventions: vec![],
            declared: BTreeMap::new(),
            scopes: serde_json::from_value(scopes).expect("scopes"),
            learned: vec![],
            shadow: vec![],
        }
    }

    #[test]
    fn a_scoped_rule_applies_to_its_paths_only() {
        let rules = effective(
            json!([{"id": "thin", "category": "layering", "severity": "low", "intent": "Thin handlers.",
                    "scope": {"paths": ["src/http/**"]}}]),
            json!([]),
        );
        let inside = rules.for_file("src/http/a.rs");
        assert!(inside.categories.contains(&"layering".to_string()));
        assert!(inside.rules.iter().any(|r| r.id == "project.thin"));
        assert!(
            !rules
                .for_file("src/db/a.rs")
                .categories
                .contains(&"layering".to_string())
        );
        assert!(rules.cites_inapplicable_rule("src/db/a.rs", "project.thin"));
        assert!(!rules.cites_inapplicable_rule("src/http/a.rs", "project/thin"));
        let severity = |path| rules.severity_of(path, &["core.correctness", "project.thin"]);
        assert_eq!(severity("src/http/a.rs"), Some(RuleSeverity::Low));
        assert_eq!(severity("src/db/a.rs"), None);
    }

    #[test]
    fn a_path_scope_switches_a_category_off() {
        let rules = effective(
            json!([]),
            json!([{"paths": ["tests/**"], "disable": ["errorHandling"]}]),
        );
        let off = rules.for_file("tests/a.rs");
        assert!(!off.categories.contains(&"errorHandling".to_string()));
        assert!(!off.rules.iter().any(|r| r.id == "core.errorHandling"));
        let on = rules.for_file("src/a.rs");
        assert!(on.categories.contains(&"errorHandling".to_string()));
    }
}
