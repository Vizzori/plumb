//! The level each generated scenario runs at (tests/levels.toml).

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Integration,
    Contract,
    Unit,
    Model,
}

impl Level {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "integration" => Some(Self::Integration),
            "contract" => Some(Self::Contract),
            "unit" => Some(Self::Unit),
            "model" => Some(Self::Model),
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct Entry {
    pub requirement: String,
    pub name: String,
    pub digest: String,
    pub level: Level,
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct File {
    scenario: Vec<Entry>,
}

/// The map, keyed by digest, after checking that it matches the generated suite exactly.
pub fn load(map: &Path, features: &Path) -> BTreeMap<String, Entry> {
    let text = std::fs::read_to_string(map).unwrap_or_else(|e| panic!("{}: {e}", map.display()));
    let file: File = toml::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", map.display()));
    let mut entries = BTreeMap::new();
    for entry in file.scenario {
        assert!(
            entry.level == Level::Integration || entry.reason.is_some(),
            "{}: '{}' ({}) is not integration-level and gives no reason",
            map.display(),
            entry.name,
            entry.requirement
        );
        entries.insert(entry.digest.clone(), entry);
    }
    let mut generated = Vec::new();
    for file in std::fs::read_dir(features)
        .expect("generated features")
        .flatten()
    {
        let text = std::fs::read_to_string(file.path()).expect("feature file");
        for line in text.lines() {
            if let Some(digest) = line.trim().strip_prefix("@loam-digest-") {
                generated.push(digest.to_string());
            }
        }
    }
    let unmapped: Vec<_> = generated
        .iter()
        .filter(|d| !entries.contains_key(*d))
        .collect();
    let stale: Vec<_> = entries.keys().filter(|d| !generated.contains(d)).collect();
    assert!(
        unmapped.is_empty() && stale.is_empty(),
        "tests/levels.toml does not match the generated scenarios: unmapped {unmapped:?}, stale {stale:?}. \
         A scenario changed in the docs; review its level before running it."
    );
    entries
}
