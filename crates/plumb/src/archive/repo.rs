//! The Archive's repository: the only code that reads or writes the archive schema and the
//! blob bucket.

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::Deserialize;

use super::blobs::BlobStore;
use super::{ArchivePort, ArchiveRecord, RecordKind, SnapshotRegistration};
use crate::config::DeploymentConfig;
use crate::port::PortError;
use crate::project::{ProjectRef, RecordDigest};
use crate::shared::store::{Store, failed};
use crate::shared::text::digest;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS archive.records (
    seq bigserial PRIMARY KEY,
    organization text NOT NULL,
    project text NOT NULL,
    digest text NOT NULL,
    kind text NOT NULL,
    body bytea,
    refusal_of text,
    code text,
    pinned boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS records_by_project ON archive.records (organization, project, seq);
CREATE TABLE IF NOT EXISTS archive.blobs (
    organization text NOT NULL,
    project text NOT NULL,
    digest text NOT NULL,
    size bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organization, project, digest)
);
CREATE TABLE IF NOT EXISTS archive.snapshots (
    organization text NOT NULL,
    project text NOT NULL,
    digest text NOT NULL,
    manifest jsonb NOT NULL,
    PRIMARY KEY (organization, project, digest)
);
";

pub struct Archive {
    store: Store,
    blobs: BlobStore,
}

#[derive(Deserialize)]
struct Manifest {
    files: Vec<ManifestEntry>,
}

#[derive(Deserialize)]
struct ManifestEntry {
    path: String,
    digest: String,
}

fn blob_key(project: &ProjectRef, digest: &str) -> String {
    format!(
        "{}/{}/{}",
        project.organization,
        project.project,
        digest.replace(':', "-")
    )
}

impl Archive {
    pub async fn open(config: &DeploymentConfig) -> Result<Self, String> {
        let store = Store::open(&config.stores.archive, "archive").await?;
        store.migrate(SCHEMA).await?;
        let blobs = BlobStore::open(&config.blobs).await?;
        Ok(Self { store, blobs })
    }
}

#[async_trait]
impl ArchivePort for Archive {
    async fn record(
        &self,
        project: &ProjectRef,
        kind: RecordKind,
        bytes: &[u8],
    ) -> Result<RecordDigest, PortError> {
        let digest = digest(bytes);
        let client = self.store.client().await?;
        client
            .execute(
                "INSERT INTO archive.records (organization, project, digest, kind, body) VALUES ($1, $2, $3, $4, $5)",
                &[&project.organization, &project.project, &digest, &kind.as_str(), &bytes],
            )
            .await
            .map_err(failed)?;
        Ok(RecordDigest(digest))
    }

    async fn refuse(
        &self,
        project: &ProjectRef,
        of: &RecordDigest,
        code: &str,
    ) -> Result<(), PortError> {
        let body = format!("refusal of {} with {code}", of.0);
        let client = self.store.client().await?;
        client
            .execute(
                "INSERT INTO archive.records (organization, project, digest, kind, body, refusal_of, code)
                 VALUES ($1, $2, $3, 'refusal', $4, $5, $6)",
                &[&project.organization, &project.project, &digest(body.as_bytes()), &body.as_bytes(), &of.0, &code],
            )
            .await
            .map_err(failed)?;
        Ok(())
    }

    async fn records(&self, project: &ProjectRef) -> Result<Vec<ArchiveRecord>, PortError> {
        let client = self.store.client().await?;
        let rows = client
            .query(
                "SELECT digest, kind, refusal_of, code FROM archive.records WHERE organization = $1 AND project = $2 ORDER BY seq",
                &[&project.organization, &project.project],
            )
            .await
            .map_err(failed)?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                Some(ArchiveRecord {
                    digest: RecordDigest(r.get(0)),
                    kind: RecordKind::parse(r.get(1))?,
                    refusal_of: r.get::<_, Option<String>>(2).map(RecordDigest),
                    code: r.get(3),
                })
            })
            .collect())
    }

    async fn read(
        &self,
        project: &ProjectRef,
        digest: &RecordDigest,
    ) -> Result<Vec<u8>, PortError> {
        let client = self.store.client().await?;
        let row = client
            .query_opt(
                "SELECT body FROM archive.records WHERE organization = $1 AND project = $2 AND digest = $3 ORDER BY seq LIMIT 1",
                &[&project.organization, &project.project, &digest.0],
            )
            .await
            .map_err(failed)?;
        row.map(|r| r.get(0)).ok_or(PortError::NotFound)
    }

    async fn review_requests(&self, project: &ProjectRef) -> Result<Vec<RecordDigest>, PortError> {
        let client = self.store.client().await?;
        let rows = client
            .query(
                "SELECT r.digest FROM archive.records r
                 WHERE r.organization = $1 AND r.project = $2 AND r.kind = 'review_request'
                   AND NOT EXISTS (SELECT 1 FROM archive.records x WHERE x.organization = r.organization
                                   AND x.project = r.project AND x.kind = 'refusal' AND x.refusal_of = r.digest)
                 GROUP BY r.digest ORDER BY min(r.seq)",
                &[&project.organization, &project.project],
            )
            .await
            .map_err(failed)?;
        Ok(rows.iter().map(|r| RecordDigest(r.get(0))).collect())
    }

    async fn put_blob(
        &self,
        project: &ProjectRef,
        expected: &str,
        bytes: Vec<u8>,
    ) -> Result<bool, PortError> {
        let actual = digest(&bytes);
        if actual != expected {
            return Err(PortError::refused(
                "digest_mismatch",
                format!("the content hashes to {actual}, not to {expected}"),
            ));
        }
        let client = self.store.client().await?;
        let exists = client
            .query_opt(
                "SELECT 1 FROM archive.blobs WHERE organization = $1 AND project = $2 AND digest = $3",
                &[&project.organization, &project.project, &actual],
            )
            .await
            .map_err(failed)?
            .is_some();
        if exists {
            return Ok(false);
        }
        let size = bytes.len() as i64;
        self.blobs
            .put(&blob_key(project, &actual), bytes)
            .await
            .map_err(PortError::Failed)?;
        client
            .execute(
                "INSERT INTO archive.blobs (organization, project, digest, size) VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
                &[&project.organization, &project.project, &actual, &size],
            )
            .await
            .map_err(failed)?;
        Ok(true)
    }

    async fn put_snapshot(
        &self,
        project: &ProjectRef,
        expected: &str,
        manifest: &[u8],
    ) -> Result<SnapshotRegistration, PortError> {
        let actual = digest(manifest);
        if actual != expected {
            return Err(PortError::refused(
                "digest_mismatch",
                format!("the manifest hashes to {actual}, not to {expected}"),
            ));
        }
        let parsed: Manifest = serde_json::from_slice(manifest).map_err(|e| {
            PortError::refused("contract_violation", format!("SnapshotManifest: {e}"))
        })?;
        let client = self.store.client().await?;
        if client
            .query_opt(
                "SELECT 1 FROM archive.snapshots WHERE organization = $1 AND project = $2 AND digest = $3",
                &[&project.organization, &project.project, &actual],
            )
            .await
            .map_err(failed)?
            .is_some()
        {
            return Ok(SnapshotRegistration::AlreadyRegistered);
        }
        let mut missing = Vec::new();
        for entry in &parsed.files {
            let present = client
                .query_opt(
                    "SELECT 1 FROM archive.blobs WHERE organization = $1 AND project = $2 AND digest = $3",
                    &[&project.organization, &project.project, &entry.digest],
                )
                .await
                .map_err(failed)?
                .is_some();
            if !present && !missing.contains(&entry.digest) {
                missing.push(entry.digest.clone());
            }
        }
        if !missing.is_empty() {
            return Ok(SnapshotRegistration::Missing(missing));
        }
        let map: BTreeMap<String, String> = parsed
            .files
            .into_iter()
            .map(|e| (e.path, e.digest))
            .collect();
        let json = serde_json::to_value(&map).expect("json");
        client
            .execute(
                "INSERT INTO archive.snapshots (organization, project, digest, manifest) VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
                &[&project.organization, &project.project, &actual, &json],
            )
            .await
            .map_err(failed)?;
        Ok(SnapshotRegistration::Registered)
    }

    async fn snapshot_manifest(
        &self,
        project: &ProjectRef,
        digest: &str,
    ) -> Result<BTreeMap<String, String>, PortError> {
        let client = self.store.client().await?;
        let row = client
            .query_opt(
                "SELECT manifest FROM archive.snapshots WHERE organization = $1 AND project = $2 AND digest = $3",
                &[&project.organization, &project.project, &digest],
            )
            .await
            .map_err(failed)?
            .ok_or(PortError::NotFound)?;
        serde_json::from_value(row.get(0)).map_err(|e| PortError::Failed(e.to_string()))
    }

    async fn snapshot_files(
        &self,
        project: &ProjectRef,
        digest: &str,
    ) -> Result<BTreeMap<String, String>, PortError> {
        let manifest = self.snapshot_manifest(project, digest).await?;
        let mut files = BTreeMap::new();
        for (path, blob) in manifest {
            let bytes = self
                .blobs
                .get(&blob_key(project, &blob))
                .await
                .map_err(PortError::Failed)?;
            // Read as text, never run (ARCH-NO-EXECUTION).
            files.insert(path, String::from_utf8_lossy(&bytes).into_owned());
        }
        Ok(files)
    }

    async fn pin(
        &self,
        project: &ProjectRef,
        records: &[RecordDigest],
        pinned: bool,
    ) -> Result<(), PortError> {
        let digests: Vec<String> = records.iter().map(|r| r.0.clone()).collect();
        let client = self.store.client().await?;
        client
            .execute(
                "UPDATE archive.records SET pinned = $4 WHERE organization = $1 AND project = $2 AND digest = ANY($3)",
                &[&project.organization, &project.project, &digests, &pinned],
            )
            .await
            .map_err(failed)?;
        Ok(())
    }
}
