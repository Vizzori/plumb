//! The layers that make a file's effective rules (RULES-LAYERS), from the most general: built-in
//! core rules, organization rule packs, the project configuration, its path scopes, and learned
//! rules. The nearer layer wins, and a convention counts only where an option is declared
//! (RULES-CONVENTIONS).

use std::collections::BTreeMap;

use serde::Deserialize;

use super::learned::{ALWAYS_PROTECTED, LearnedRule};
use super::parameters::Parameters;
use crate::shared::text::glob_matches;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RuleDefinition {
    pub id: String,
    pub category: String,
    #[serde(default)]
    pub severity: Option<String>,
    pub intent: String,
    #[serde(default)]
    pub scope: Option<RuleScope>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct RuleScope {
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub languages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ConventionOption {
    pub id: String,
    #[serde(default)]
    pub description: Option<String>,
    pub rules: Vec<RuleDefinition>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Convention {
    pub id: String,
    pub options: Vec<ConventionOption>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PathScope {
    pub paths: Vec<String>,
    #[serde(default)]
    pub conventions: BTreeMap<String, String>,
    #[serde(default)]
    pub disable: Vec<String>,
}

/// A rule as it applies to a file, with where it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct AppliedRule {
    /// The qualified id: `core.<id>`, `<pack>@<version>.<id>` or `project.<id>`.
    pub id: String,
    pub leaf: String,
    pub category: String,
    pub intent: String,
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
    })
    .collect()
}

/// The rules of one file, with the categories a finding there may have.
#[derive(Debug, Clone, PartialEq)]
pub struct FileRules {
    pub rules: Vec<AppliedRule>,
    pub categories: Vec<String>,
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
        let mut rules: Vec<AppliedRule> = self
            .rules
            .iter()
            .filter(|r| {
                !disabled
                    .iter()
                    .any(|d| **d == r.leaf || **d == r.id || **d == r.category)
            })
            .cloned()
            .collect();
        for (dimension, option) in self.conventions_for(path) {
            for (qualifier, convention) in &self.conventions {
                if convention.id != dimension {
                    continue;
                }
                if let Some(chosen) = convention.options.iter().find(|o| o.id == option) {
                    for rule in &chosen.rules {
                        rules.push(AppliedRule {
                            id: format!("{qualifier}.{}", rule.id),
                            leaf: rule.id.clone(),
                            category: rule.category.clone(),
                            intent: rule.intent.clone(),
                        });
                    }
                }
            }
        }
        let mut categories: Vec<String> = self.parameters.review.categories.clone();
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
        let leaf = reference.rsplit(['/', '.']).next().unwrap_or(reference);
        !reference.starts_with("core.")
            && self
                .explicit_rules(&[path.to_string()])
                .iter()
                .any(|r| r.leaf == leaf)
    }

    /// Whether a citation of a rule (any of `ref`'s spellings) names a rule that applies to the
    /// file, if it names a convention rule at all.
    pub fn cites_inapplicable_rule(&self, path: &str, reference: &str) -> bool {
        let leaf = reference.rsplit(['/', '.']).next().unwrap_or(reference);
        let convention_rule = self.conventions.iter().any(|(_, c)| {
            c.options
                .iter()
                .any(|o| o.rules.iter().any(|r| r.id == leaf))
        });
        convention_rule && !self.for_file(path).rules.iter().any(|r| r.leaf == leaf)
    }

    /// Categories no learned rule may touch.
    pub fn is_protected(&self, category: &str) -> bool {
        ALWAYS_PROTECTED.contains(&category) || self.protected.iter().any(|p| p == category)
    }
}
