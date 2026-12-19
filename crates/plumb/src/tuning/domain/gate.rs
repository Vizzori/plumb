//! The replay gate (LEARN-GATE): a new configuration is adopted only when a replay on stored
//! requests shows it loses no protected finding, adds no miss, and raises the utility.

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

/// The replay gate.
pub struct ReplayGate;

impl ReplayGate {
    /// Decide whether the candidate configuration replaces the active one.
    pub fn decide(_parameters: &GateParameters, _comparison: &ReplayComparison) -> GateDecision {
        // Stub: decides nothing and names nothing until the gate is implemented.
        GateDecision {
            adopt: false,
            extra_findings: Vec::new(),
            lost_findings: Vec::new(),
            utility_gain: 0.0,
            gain_lower_bound: 0.0,
            reason: "the replay gate is not implemented yet".into(),
        }
    }
}
