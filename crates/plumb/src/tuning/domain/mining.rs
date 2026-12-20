//! Rule mining (LEARN-RULE-CANDIDATES): repeated, structurally similar dismissals in one project
//! become a candidate no wider than its evidence. Stage one groups by category and path scope;
//! stage two, comparing the meaning of claims by embedding, waits for an embeddings route (Q26).
//! Until then the configured similarity is asked of the claims' words.

use std::collections::BTreeSet;

use crate::rules::domain::learned::claim_similarity;

/// A dismissal as the miner reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Dismissed {
    pub finding: String,
    pub path: String,
    pub category: String,
    pub claim: String,
    /// falsePositive and convention withhold; minor only downgrades (LEARN-REPLIES).
    pub withholds: bool,
    pub author: String,
}

/// A group of similar dismissals, and the candidate it supports.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub key: String,
    pub withholds: bool,
    pub category: String,
    pub directory: String,
    pub claim: String,
    pub findings: Vec<String>,
    pub paths: Vec<String>,
    pub people: usize,
}

impl Group {
    /// The path scope the evidence supports: the directory all of it lies in.
    pub fn scope(&self) -> Vec<String> {
        vec![if self.directory.is_empty() {
            "*".to_string()
        } else {
            format!("{}/**", self.directory)
        }]
    }

    pub fn description(&self) -> String {
        format!(
            "{} {} findings like \"{}\" under {}",
            if self.withholds {
                "Withhold"
            } else {
                "Downgrade"
            },
            self.category,
            self.claim,
            self.scope().join(", ")
        )
    }
}

fn directory(path: &str) -> String {
    path.rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_default()
}

/// Group dismissals; return the groups that reach the configured minimums.
pub fn groups(
    dismissed: &[Dismissed],
    min_count: usize,
    min_people: usize,
    similarity: f64,
) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut authors: Vec<BTreeSet<String>> = Vec::new();
    for d in dismissed {
        let dir = directory(&d.path);
        let found = groups.iter().position(|g| {
            g.withholds == d.withholds
                && g.category == d.category
                && g.directory == dir
                && claim_similarity(&g.claim, &d.claim) >= similarity
        });
        let i = match found {
            Some(i) => i,
            None => {
                groups.push(Group {
                    key: String::new(),
                    withholds: d.withholds,
                    category: d.category.clone(),
                    directory: dir.clone(),
                    claim: d.claim.clone(),
                    findings: Vec::new(),
                    paths: Vec::new(),
                    people: 0,
                });
                authors.push(BTreeSet::new());
                groups.len() - 1
            }
        };
        if !groups[i].findings.contains(&d.finding) {
            groups[i].findings.push(d.finding.clone());
        }
        if !groups[i].paths.contains(&d.path) {
            groups[i].paths.push(d.path.clone());
        }
        authors[i].insert(d.author.clone());
    }
    groups
        .into_iter()
        .zip(authors)
        .map(|(mut g, a)| {
            g.people = a.len();
            g.key = format!(
                "{}|{}|{}|{}",
                if g.withholds { "withhold" } else { "downgrade" },
                g.category,
                g.directory,
                g.claim
            );
            g
        })
        .filter(|g| g.findings.len() >= min_count && g.people >= min_people)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(finding: &str, path: &str, author: &str) -> Dismissed {
        Dismissed {
            finding: finding.into(),
            path: path.into(),
            category: "correctness".into(),
            claim: "misses a null check in the DTO mapper".into(),
            withholds: true,
            author: author.into(),
        }
    }

    #[test]
    fn the_configured_similarity_decides_what_is_alike() {
        let mut all = [
            d("1", "src/api/dto/a.rs", "m1"),
            d("2", "src/api/dto/b.rs", "m2"),
        ];
        all[1].claim = "misses a null check in the order mapper".into();
        assert_eq!(groups(&all, 2, 2, 0.7).len(), 1);
        assert!(groups(&all, 2, 2, 0.85).is_empty());
    }

    #[test]
    fn a_candidate_is_no_wider_than_its_evidence() {
        let all = [
            d("1", "src/api/dto/a.rs", "m1"),
            d("2", "src/api/dto/b.rs", "m2"),
            d("3", "src/api/dto/c.rs", "m1"),
            d("4", "src/domain/x.rs", "m1"),
        ];
        let found = groups(&all, 3, 2, 0.85);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].scope(), vec!["src/api/dto/**"]);
        assert!(groups(&all, 4, 2, 0.85).is_empty());
        assert!(groups(&all[..3], 3, 3, 0.85).is_empty());
    }
}
