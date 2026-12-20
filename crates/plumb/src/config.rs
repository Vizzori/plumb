//! The deployment configuration: everything about a deployment that no request may change.
//!
//! Read from the TOML file `PLUMB_CONFIG` names. Secrets are never values here, only references
//! (`file:<path>` today; a vault or a cloud secret manager later, Q16), and keys are kept as
//! SHA-256 hashes only (Q15).

use std::collections::BTreeMap;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeploymentConfig {
    pub server: ServerConfig,
    #[serde(default)]
    pub keys: Vec<KeyHash>,
    pub stores: StoresConfig,
    pub blobs: BlobsConfig,
    pub sluice: SluiceConfig,
    #[serde(default)]
    pub prices: BTreeMap<String, ModelPrice>,
    #[serde(default)]
    pub tuning: TuningConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    /// The address to bind, such as `127.0.0.1:0`.
    pub listen: String,
    /// The largest request body plumb reads, in bytes.
    #[serde(default = "default_max_body_bytes")]
    pub max_body_bytes: usize,
}

/// 32 MiB: a review request carries a diff and both sides of every changed file.
fn default_max_body_bytes() -> usize {
    32 << 20
}

/// Which caller a key belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyRole {
    Integration,
    Maintainer,
    Organization,
}

/// One active key, as the hash of its value. Up to two per role and project are active.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyHash {
    pub organization: String,
    /// Absent for an organization key.
    pub project: Option<String>,
    pub role: KeyRole,
    /// Lowercase hex SHA-256 of the key.
    pub sha256: String,
}

/// One connection string per context's store; each names that context's own database role.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoresConfig {
    pub archive: String,
    pub review: String,
    pub rules: String,
    pub outcomes: String,
    pub tuning: String,
    pub gateway: String,
}

/// The object storage that holds snapshot file blobs; only Archive reaches it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlobsConfig {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub access_key_id: String,
    pub secret_access_key_ref: String,
}

/// sluice's trusted edge and the connection profiles that lead to it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SluiceConfig {
    /// The trusted edge's base URL.
    pub edge: String,
    /// The CA that issued the edge's server certificate.
    pub ca_certificate_ref: String,
    pub profiles: BTreeMap<String, ConnectionProfile>,
    /// The sluice team that pays, per project and profile (Q25's default).
    #[serde(default)]
    pub teams: Vec<PayingTeam>,
}

/// A connection profile: a request format sluice passes through and the client certificate
/// the trusted edge accepts (Q16, Q22).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionProfile {
    /// `messages`, the only format plumb speaks yet. sluice also passes through `responses` and
    /// `chat_completions`; a request under a profile that names one is refused.
    pub format: String,
    /// A PEM holding the certificate and its key.
    pub client_certificate_ref: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayingTeam {
    pub organization: String,
    pub project: String,
    pub profile: String,
    pub team: String,
}

/// The price Model access charges a job for a model's tokens.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPrice {
    pub input_usd_per_mtok: f64,
    pub output_usd_per_mtok: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TuningConfig {
    /// How often Tuning's scheduler sweeps: mining, shadow tally, revisits, missed defects.
    pub sweep_every_seconds: u64,
}

impl Default for TuningConfig {
    fn default() -> Self {
        Self {
            sweep_every_seconds: 3600,
        }
    }
}

impl DeploymentConfig {
    pub fn from_toml(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }
}
