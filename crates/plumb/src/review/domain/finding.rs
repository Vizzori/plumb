//! Candidates and findings: what makes a candidate admissible, a finding's identity, and the
//! ranking that decides which findings fit the limit.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::shared::diff::DiffMap;
pub use crate::shared::diff::Side;
use crate::shared::text::{digest, lines, normalize_code, words};

/// A finding's severity, highest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Critical,
    High,
    Medium,
    Low,
}

impl Severity {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "critical" => Some(Self::Critical),
            "high" => Some(Self::High),
            "medium" => Some(Self::Medium),
            "low" => Some(Self::Low),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }

    /// One step lower, as a downgrading rule makes it.
    pub fn lowered(self) -> Self {
        match self {
            Self::Critical => Self::High,
            Self::High => Self::Medium,
            Self::Medium | Self::Low => Self::Low,
        }
    }
}

/// A candidate as the propose step reports it (docs/design, choice 1).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub path: String,
    #[serde(default)]
    pub side: Option<String>,
    pub start_line: u32,
    pub end_line: u32,
    pub category: String,
    pub severity: String,
    #[serde(default)]
    pub confidence: Option<f64>,
    pub claim: String,
    #[serde(default)]
    pub failure_scenario: Option<String>,
    #[serde(default)]
    pub consequence: Option<String>,
    #[serde(default)]
    pub cites: Vec<Value>,
}

impl Candidate {
    /// A candidate that names no inputs or state leading to wrong behaviour is not a finding
    /// (REVIEW-FAILURE-SCENARIO).
    pub fn states_failure(&self) -> bool {
        self.failure_scenario
            .as_deref()
            .is_some_and(|s| s.trim().len() >= 10)
            && !self.claim.trim().is_empty()
    }

    pub fn side(&self) -> Side {
        match self.side.as_deref() {
            Some("base") => Side::Base,
            _ => Side::Head,
        }
    }

    pub fn severity(&self) -> Severity {
        Severity::parse(&self.severity).unwrap_or(Severity::Medium)
    }
}

/// A verified finding, ready for the gate.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub id: String,
    pub candidate: Candidate,
    pub severity: Severity,
    pub confidence: f64,
    pub evidence: Vec<Value>,
}

/// A finding's identity: its change, its file, the normalized code it concerns, its category and
/// its claim,
/// so it survives line shifts and layout changes (ARCH-FINDING-IDENTITY). The code a change
/// removes and the code it leaves are not the same place, even where they read alike.
pub fn identity(change: &str, candidate: &Candidate, content: &str) -> String {
    let code = normalize_code(&lines(content, candidate.start_line, candidate.end_line));
    let claim = words(&candidate.claim).join(" ");
    let mut key = format!(
        "{change}\n{}\n{}\n{}\n{}",
        candidate.path, candidate.category, claim, code
    );
    if candidate.side() == Side::Base {
        key.push_str("\nbase");
    }
    format!("f-{}", &digest(key.as_bytes())[7..23])
}

impl Finding {
    /// The contract's `Finding`.
    pub fn to_json(&self) -> Value {
        let c = &self.candidate;
        let mut v = json!({
            "id": self.id,
            "category": c.category,
            "severity": self.severity.as_str(),
            "confidence": self.confidence,
            "location": {"path": c.path, "side": c.side().as_str(), "startLine": c.start_line, "endLine": c.end_line},
            "claim": c.claim,
            "failureScenario": c.failure_scenario.clone().unwrap_or_default(),
            "evidence": self.evidence,
            "cites": c.cites,
        });
        if let Some(consequence) = &c.consequence {
            v["consequence"] = json!(consequence);
        }
        v
    }
}

/// Rank findings: highest severity first, then highest confidence (REVIEW-BUDGET).
pub fn rank(findings: &mut [Finding]) {
    findings.sort_by(|a, b| {
        a.severity.cmp(&b.severity).then(
            b.confidence
                .partial_cmp(&a.confidence)
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
}

/// The function that encloses a line, by name and line range, if the file's syntax shows one.
pub fn enclosing_function(content: &str, line: u32) -> Option<(String, u32, u32)> {
    let all: Vec<&str> = content.lines().collect();
    let name_at = |text: &str| -> Option<String> {
        for keyword in ["fn ", "function ", "def "] {
            if let Some(i) = text.find(keyword) {
                let before = &text[..i];
                if before
                    .chars()
                    .last()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
                {
                    continue;
                }
                let name: String = text[i + keyword.len()..]
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    return Some(name);
                }
            }
        }
        None
    };
    let start = (1..=line.min(all.len() as u32))
        .rev()
        .find_map(|n| name_at(all[(n - 1) as usize]).map(|name| (name, n)))?;
    let end = (start.1 + 1..=all.len() as u32)
        .find(|n| name_at(all[(*n - 1) as usize]).is_some())
        .map(|n| n - 1)
        .unwrap_or(all.len() as u32);
    Some((start.0, start.1, end))
}

/// Whether a candidate concerns a defect the change introduces or makes newly reachable
/// (REVIEW-INTRODUCED-ONLY): its lines are in a hunk, or its enclosing function is edited or
/// newly called by the change, or the file shows no function to tell. Before the change, only
/// what it removes counts: lines in a hunk, or in a function that loses some.
pub fn introduced(candidate: &Candidate, content: &str, diff: &DiffMap, added_text: &str) -> bool {
    let side = candidate.side();
    let lines = diff.side(side);
    if lines.covers(&candidate.path, candidate.start_line, candidate.end_line) {
        return true;
    }
    let Some((name, from, to)) = enclosing_function(content, candidate.start_line) else {
        return side == Side::Head;
    };
    lines
        .changed_lines(&candidate.path)
        .iter()
        .any(|l| (from..=to).contains(l))
        || (side == Side::Head && added_text.contains(&format!("{name}(")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(path: &str, line: u32, claim: &str) -> Candidate {
        serde_json::from_value(json!({
            "path": path, "startLine": line, "endLine": line, "category": "correctness",
            "severity": "high", "claim": claim, "failureScenario": "when the input is empty it panics"
        }))
        .expect("candidate")
    }

    #[test]
    fn identity_survives_shifts_and_layout() {
        let a = "x\ny\n    let a = b;\n";
        let b = "new\nx\ny\n        let a =  b;\n";
        let mut c = candidate("f.rs", 3, "unwraps b");
        let first = identity("c-1", &c, a);
        c.start_line = 4;
        c.end_line = 4;
        assert_eq!(first, identity("c-1", &c, b));
        // Feedback names a finding by its identity alone, so it must name one change's finding.
        assert_ne!(first, identity("c-2", &c, b));
        c.claim = "something else".into();
        assert_ne!(first, identity("c-1", &c, b));
    }

    #[test]
    fn vague_candidates_state_no_failure() {
        let mut c = candidate("f.rs", 1, "might cause problems");
        assert!(c.states_failure());
        c.failure_scenario = Some(String::new());
        assert!(!c.states_failure());
    }

    #[test]
    fn finds_the_enclosing_function() {
        let text = "fn a() {\n  1\n}\nfn b() {\n  2\n}\n";
        assert_eq!(enclosing_function(text, 5), Some(("b".into(), 4, 6)));
        assert_eq!(enclosing_function(text, 2), Some(("a".into(), 1, 3)));
        assert_eq!(enclosing_function("x\ny\n", 2), None);
    }

    #[test]
    fn ranks_by_severity_then_confidence() {
        let f = |s: Severity, c: f64| Finding {
            id: format!("{s:?}{c}"),
            candidate: candidate("f", 1, "x"),
            severity: s,
            confidence: c,
            evidence: vec![],
        };
        let mut all = vec![
            f(Severity::Low, 0.99),
            f(Severity::Critical, 0.5),
            f(Severity::Critical, 0.9),
        ];
        rank(&mut all);
        assert_eq!(
            all.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
            vec!["Critical0.9", "Critical0.5", "Low0.99"]
        );
    }
}
