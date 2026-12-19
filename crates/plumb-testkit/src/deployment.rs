//! The deployment configuration a scenario starts plumb with: keys as hashes, a store per
//! context, the blob bucket, the fake trusted edge with its CA, the connection profiles, the
//! paying sluice team per project and profile, model prices and Tuning's sweep interval.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::key_hash;
use crate::pki::Pki;
use crate::stores::Stores;

/// A project and the keys its callers hold. Key values never leave the test process; the
/// daemon gets their hashes only.
#[derive(Debug, Clone)]
pub struct ProjectKeys {
    pub organization: String,
    pub project: String,
    pub integration: String,
    pub maintainer: String,
    pub organization_key: String,
}

impl ProjectKeys {
    pub fn new(organization: &str, project: &str) -> Self {
        let key = |role: &str| format!("plumb-test-{role}-{}", uuid::Uuid::new_v4().simple());
        Self {
            organization: organization.to_string(),
            project: project.to_string(),
            integration: key("integration"),
            maintainer: key("maintainer"),
            organization_key: key("organization"),
        }
    }
}

/// A connection profile as the deployment defines it.
#[derive(Debug, Clone)]
pub struct Profile {
    pub name: String,
    pub format: String,
}

pub struct Deployment {
    pub projects: Vec<ProjectKeys>,
    pub profiles: Vec<Profile>,
    /// (organization, project, profile) → paying sluice team.
    pub teams: Vec<(String, String, String, String)>,
    /// model → (input, output) USD per million tokens.
    pub prices: BTreeMap<String, (f64, f64)>,
    pub sweep_every_seconds: u64,
}

impl Deployment {
    pub fn to_toml(&self, stores: &Stores, pki: &Pki, sluice_url: &str) -> String {
        let mut keys = Vec::new();
        for p in &self.projects {
            keys.push(json!({"organization": p.organization, "project": p.project, "role": "integration", "sha256": key_hash(&p.integration)}));
            keys.push(json!({"organization": p.organization, "project": p.project, "role": "maintainer", "sha256": key_hash(&p.maintainer)}));
            keys.push(json!({"organization": p.organization, "role": "organization", "sha256": key_hash(&p.organization_key)}));
        }
        let mut profiles = serde_json::Map::new();
        for profile in &self.profiles {
            profiles.insert(
                profile.name.clone(),
                json!({"format": profile.format, "client_certificate_ref": format!("file:{}", pki.client_path.display())}),
            );
        }
        let teams: Vec<Value> = self
            .teams
            .iter()
            .map(|(o, p, profile, team)| json!({"organization": o, "project": p, "profile": profile, "team": team}))
            .collect();
        let prices: serde_json::Map<String, Value> = self
            .prices
            .iter()
            .map(|(m, (i, o))| {
                (
                    m.clone(),
                    json!({"input_usd_per_mtok": i, "output_usd_per_mtok": o}),
                )
            })
            .collect();
        let stores_table: serde_json::Map<String, Value> = stores
            .urls
            .iter()
            .map(|(k, v)| (k.to_string(), json!(v)))
            .collect();
        let document = json!({
            "server": {"listen": "127.0.0.1:0"},
            "keys": keys,
            "stores": stores_table,
            "blobs": {
                "endpoint": stores.s3_endpoint,
                "region": "us-east-1",
                "bucket": stores.bucket,
                "access_key_id": "plumb-test",
                "secret_access_key_ref": "file:/dev/null",
            },
            "sluice": {
                "edge": sluice_url,
                "ca_certificate_ref": format!("file:{}", pki.ca_path.display()),
                "profiles": profiles,
                "teams": teams,
            },
            "prices": prices,
            "tuning": {"sweep_every_seconds": self.sweep_every_seconds},
        });
        toml::to_string(&document).expect("deployment configuration as TOML")
    }
}
