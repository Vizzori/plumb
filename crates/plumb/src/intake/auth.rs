//! Keys: kept only as SHA-256 hashes in the deployment configuration, up to two active per role
//! and project, so a key can be rotated without downtime.

use sha2::{Digest, Sha256};

use crate::config::{KeyHash, KeyRole};
use crate::project::ProjectRef;

pub struct Keys {
    keys: Vec<KeyHash>,
}

/// Who called: the organization, the project for project keys, and the role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub organization: String,
    pub project: Option<String>,
    pub role: KeyRole,
}

impl Caller {
    pub fn project(&self) -> ProjectRef {
        ProjectRef::new(&self.organization, self.project.clone().unwrap_or_default())
    }
}

impl Keys {
    pub fn new(keys: Vec<KeyHash>) -> Self {
        Self { keys }
    }

    /// The caller a bearer key belongs to, if it is known and of `role`, and — for a project's
    /// path — of that project.
    pub fn authenticate(
        &self,
        authorization: Option<&str>,
        role: KeyRole,
        path_project: Option<&str>,
    ) -> Option<Caller> {
        let key = authorization?.strip_prefix("Bearer ")?.trim();
        if key.is_empty() {
            return None;
        }
        let hash = hex::encode(Sha256::digest(key.as_bytes()));
        let found = self
            .keys
            .iter()
            .find(|k| k.sha256 == hash && k.role == role)?;
        if let Some(project) = path_project
            && found.project.as_deref() != Some(project)
        {
            return None;
        }
        Some(Caller {
            organization: found.organization.clone(),
            project: found.project.clone(),
            role,
        })
    }
}
