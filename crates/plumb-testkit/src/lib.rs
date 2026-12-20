//! Test doubles and harness for plumb's black-box suite.
//!
//! Nothing here reaches a real model provider or holds a real key: the model side is a fake of
//! sluice's trusted edge that the test scripts, and every key and certificate is generated for
//! one scenario and thrown away with it.

pub mod canary;
pub mod client;
pub mod deployment;
pub mod pki;
pub mod process;
pub mod sluice;
pub mod stores;

/// `sha256:<hex>` of some bytes, the digest form the contract uses.
pub fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// Lowercase hex SHA-256, the form the deployment configuration keeps keys in.
pub fn key_hash(key: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(key.as_bytes()))
}

/// A random identifier safe for database, role and bucket names.
pub fn short_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}
