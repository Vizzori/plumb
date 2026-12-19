//! The replay sample (LEARN-GATE, LEARN-MISSED): stored requests with known outcomes, stratified
//! by category and size, with every reported miss in it.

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

impl ReplaySample {
    /// Draw the sample: stratified by category and size, of the configured size, with the
    /// request of every reported miss always in it.
    pub fn draw(
        _parameters: &SampleParameters,
        _stored: &[StoredRequest],
        _misses: &[ReportedMiss],
    ) -> Self {
        // Stub: draws nothing until the sampler is implemented.
        Self::default()
    }
}

/// The reported misses a configuration did not find when it replayed their requests: a miss
/// counts as found only when a returned finding overlaps its file and lines.
pub fn missed(_misses: &[ReportedMiss], _returned: &[ReturnedLocation]) -> Vec<String> {
    // Stub: counts nothing until the tally is implemented.
    Vec::new()
}
