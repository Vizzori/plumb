//! The replay gate (LEARN-GATE): a new configuration is adopted only when a replay on stored
//! requests shows it loses no protected finding, adds no miss, and raises the utility —
//! confirmed addressed, less the weight of dismissed and of missed findings — by at least the
//! configured amount, with the lower bound of its bootstrap interval above zero.

use std::collections::BTreeSet;

use crate::shared::rng::Rng;

/// A finding's severity, highest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Critical,
    High,
    Medium,
    Low,
}

/// What became of a finding in the history the replay runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnownOutcome {
    ConfirmedAddressed,
    Touched,
    Dismissed,
    Unanswered,
}

/// A finding one configuration returned when it replayed a stored request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayedFinding {
    pub id: String,
    pub severity: Severity,
    pub outcome: KnownOutcome,
}

/// One stored request, replayed under the active and the candidate configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayedRequest {
    pub request: String,
    pub active: Vec<ReplayedFinding>,
    pub candidate: Vec<ReplayedFinding>,
    /// Reported missed defects in this request that each configuration did not find.
    pub missed_by_active: Vec<String>,
    pub missed_by_candidate: Vec<String>,
}

/// The replay sample, under both configurations.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReplayComparison {
    pub requests: Vec<ReplayedRequest>,
}

/// The gate's parameters (`learning` in the contract's Parameters).
#[derive(Debug, Clone, PartialEq)]
pub struct GateParameters {
    pub dismissed_weight: f64,
    pub missed_weight: f64,
    pub min_improvement: f64,
    /// No confirmed addressed finding at or above this severity may be lost.
    pub protect_severity: Severity,
    pub bootstrap_resamples: u32,
    pub seed: u64,
}

/// The gate's verdict, with what it rests on.
#[derive(Debug, Clone, PartialEq)]
pub struct GateDecision {
    pub adopt: bool,
    /// Findings the candidate returns that the active configuration does not.
    pub extra_findings: Vec<String>,
    /// Findings the active configuration returns that the candidate does not.
    pub lost_findings: Vec<String>,
    pub utility_gain: f64,
    pub gain_lower_bound: f64,
    pub reason: String,
}

fn utility(findings: &[ReplayedFinding], missed: usize, p: &GateParameters) -> f64 {
    let addressed = findings
        .iter()
        .filter(|f| f.outcome == KnownOutcome::ConfirmedAddressed)
        .count() as f64;
    let dismissed = findings
        .iter()
        .filter(|f| f.outcome == KnownOutcome::Dismissed)
        .count() as f64;
    addressed - p.dismissed_weight * dismissed - p.missed_weight * missed as f64
}

/// The replay gate.
pub struct ReplayGate;

impl ReplayGate {
    /// Decide whether the candidate configuration replaces the active one.
    pub fn decide(p: &GateParameters, comparison: &ReplayComparison) -> GateDecision {
        let mut extra = Vec::new();
        let mut lost = Vec::new();
        let mut lost_protected = Vec::new();
        let mut new_misses = Vec::new();
        let mut deltas = Vec::new();
        for r in &comparison.requests {
            let active: BTreeSet<&str> = r.active.iter().map(|f| f.id.as_str()).collect();
            let candidate: BTreeSet<&str> = r.candidate.iter().map(|f| f.id.as_str()).collect();
            extra.extend(
                r.candidate
                    .iter()
                    .filter(|f| !active.contains(f.id.as_str()))
                    .map(|f| f.id.clone()),
            );
            for f in r
                .active
                .iter()
                .filter(|f| !candidate.contains(f.id.as_str()))
            {
                lost.push(f.id.clone());
                if f.outcome == KnownOutcome::ConfirmedAddressed && f.severity <= p.protect_severity
                {
                    lost_protected.push(f.id.clone());
                }
            }
            new_misses.extend(
                r.missed_by_candidate
                    .iter()
                    .filter(|m| !r.missed_by_active.contains(m))
                    .cloned(),
            );
            deltas.push(
                utility(&r.candidate, r.missed_by_candidate.len(), p)
                    - utility(&r.active, r.missed_by_active.len(), p),
            );
        }
        let gain: f64 = deltas.iter().sum();
        let lower = bootstrap_lower_bound(&deltas, p.bootstrap_resamples, p.seed);
        let (adopt, reason) = if !lost_protected.is_empty() {
            (
                false,
                format!(
                    "the candidate loses {} confirmed addressed finding(s) at or above the protected severity",
                    lost_protected.len()
                ),
            )
        } else if !new_misses.is_empty() {
            (
                false,
                format!(
                    "the candidate misses {} reported defect(s) the active configuration finds",
                    new_misses.len()
                ),
            )
        } else if gain < p.min_improvement {
            (
                false,
                format!(
                    "the utility gain {gain:.2} is below the required {}",
                    p.min_improvement
                ),
            )
        } else if lower <= 0.0 {
            (
                false,
                format!(
                    "the gain does not hold across the bootstrap: its lower bound is {lower:.2}"
                ),
            )
        } else {
            (
                true,
                format!("the utility rises by {gain:.2}, lower bound {lower:.2}"),
            )
        };
        GateDecision {
            adopt,
            extra_findings: extra,
            lost_findings: lost,
            utility_gain: gain,
            gain_lower_bound: lower,
            reason,
        }
    }
}

/// The 2.5th percentile of the total gain over resamples of the requests.
fn bootstrap_lower_bound(deltas: &[f64], resamples: u32, seed: u64) -> f64 {
    if deltas.is_empty() {
        return 0.0;
    }
    let mut rng = Rng::seeded(seed);
    let mut totals: Vec<f64> = (0..resamples.max(1))
        .map(|_| {
            (0..deltas.len())
                .map(|_| deltas[rng.below(deltas.len())])
                .sum()
        })
        .collect();
    totals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    totals[((totals.len() as f64) * 0.025) as usize]
}
