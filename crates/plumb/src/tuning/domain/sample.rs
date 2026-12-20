//! The replay sample (LEARN-GATE, LEARN-MISSED): stored requests with known outcomes, stratified
//! by category and size, with every reported miss in it.

use std::collections::BTreeMap;

use crate::shared::rng::Rng;

/// A stored request that a replay may use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRequest {
    /// The archived request's digest.
    pub request: String,
    pub change: String,
    /// The category of the findings its outcomes are known for, or `none`.
    pub category: String,
    /// Changed lines, for stratifying by size.
    pub changed_lines: u32,
    /// Whether the change is closed, so its outcomes are known.
    pub closed: bool,
}

/// A defect a maintainer reported that plumb did not return.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportedMiss {
    pub id: String,
    /// The archived request of the reviewed revision the defect was in.
    pub request: String,
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
}

/// Where a configuration placed a finding when it replayed a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnedLocation {
    pub request: String,
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SampleParameters {
    /// `learning.replaySample`.
    pub size: usize,
    pub seed: u64,
}

/// The requests one replay runs on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReplaySample {
    pub requests: Vec<String>,
}

fn size_bucket(lines: u32) -> u32 {
    match lines {
        0..=20 => 0,
        21..=100 => 1,
        101..=400 => 2,
        _ => 3,
    }
}

impl ReplaySample {
    /// Draw the sample: stratified by category and size, of the configured size, with the
    /// request of every reported miss always in it.
    pub fn draw(p: &SampleParameters, stored: &[StoredRequest], misses: &[ReportedMiss]) -> Self {
        let mut rng = Rng::seeded(p.seed);
        let mut strata: BTreeMap<(String, u32), Vec<&StoredRequest>> = BTreeMap::new();
        for s in stored {
            strata
                .entry((s.category.clone(), size_bucket(s.changed_lines)))
                .or_default()
                .push(s);
        }
        for members in strata.values_mut() {
            // Shuffle each stratum, then take from every stratum in turn.
            for i in (1..members.len()).rev() {
                members.swap(i, rng.below(i + 1));
            }
        }
        let mut requests: Vec<String> = Vec::new();
        let mut round = 0;
        while requests.len() < p.size.min(stored.len()) {
            for members in strata.values() {
                if let Some(s) = members.get(round)
                    && requests.len() < p.size
                    && !requests.contains(&s.request)
                {
                    requests.push(s.request.clone());
                }
            }
            round += 1;
        }
        for miss in misses {
            if !requests.contains(&miss.request) {
                requests.push(miss.request.clone());
            }
        }
        Self { requests }
    }
}

/// The reported misses a configuration did not find when it replayed their requests: a miss
/// counts as found only when a returned finding overlaps its file and lines.
pub fn missed(misses: &[ReportedMiss], returned: &[ReturnedLocation]) -> Vec<String> {
    misses
        .iter()
        .filter(|m| {
            !returned.iter().any(|r| {
                r.request == m.request
                    && r.path == m.path
                    && r.start_line <= m.end_line
                    && m.start_line <= r.end_line
            })
        })
        .map(|m| m.id.clone())
        .collect()
}
