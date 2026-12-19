//! Archive: the immutable, content-addressed record of everything plumb accepted
//! (ARCH-IMMUTABLE-RECORDS), and the snapshot files, each stored once by its digest.

pub mod blobs;
mod repo;

use std::collections::BTreeMap;

use async_trait::async_trait;

pub use self::repo::Archive;
use crate::port::PortError;
use crate::project::{ProjectRef, RecordDigest};

/// What an archived record holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKind {
    ReviewRequest,
    AuditRequest,
    SnapshotManifest,
    FeedbackEvent,
    ProjectConfiguration,
    RulePack,
    /// The owning context refused the record named by `refusal_of`.
    Refusal,
    BlobRemoval,
}

impl RecordKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReviewRequest => "review_request",
            Self::AuditRequest => "audit_request",
            Self::SnapshotManifest => "snapshot_manifest",
            Self::FeedbackEvent => "feedback_event",
            Self::ProjectConfiguration => "project_configuration",
            Self::RulePack => "rule_pack",
            Self::Refusal => "refusal",
            Self::BlobRemoval => "blob_removal",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            Self::ReviewRequest,
            Self::AuditRequest,
            Self::SnapshotManifest,
            Self::FeedbackEvent,
            Self::ProjectConfiguration,
            Self::RulePack,
            Self::Refusal,
            Self::BlobRemoval,
        ]
        .into_iter()
        .find(|k| k.as_str() == text)
    }
}

/// One archived record, as the archive port lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveRecord {
    pub digest: RecordDigest,
    pub kind: RecordKind,
    /// For a refusal: the record it refuses.
    pub refusal_of: Option<RecordDigest>,
    /// For a refusal: the owning context's error code.
    pub code: Option<String>,
}

/// What registering a snapshot manifest did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotRegistration {
    Registered,
    AlreadyRegistered,
    /// These blobs are not uploaded; nothing was registered.
    Missing(Vec<String>),
}

/// The only way into the Archive.
#[async_trait]
pub trait ArchivePort: Send + Sync {
    /// Record an accepted message exactly as it came, before any context works on it.
    async fn record(
        &self,
        project: &ProjectRef,
        kind: RecordKind,
        bytes: &[u8],
    ) -> Result<RecordDigest, PortError>;

    /// Append the owning context's refusal of a record.
    async fn refuse(
        &self,
        project: &ProjectRef,
        of: &RecordDigest,
        code: &str,
    ) -> Result<(), PortError>;

    /// Every record of the project, oldest first, refusals included.
    async fn records(&self, project: &ProjectRef) -> Result<Vec<ArchiveRecord>, PortError>;

    /// The bytes of one record.
    async fn read(&self, project: &ProjectRef, digest: &RecordDigest)
    -> Result<Vec<u8>, PortError>;

    /// The review requests no context refused, oldest first.
    async fn review_requests(&self, project: &ProjectRef) -> Result<Vec<RecordDigest>, PortError>;

    /// Store a file once by its digest; refused with `digest_mismatch` when the content does
    /// not hash to it. Returns whether it was new.
    async fn put_blob(
        &self,
        project: &ProjectRef,
        digest: &str,
        bytes: Vec<u8>,
    ) -> Result<bool, PortError>;

    /// Register a snapshot manifest named by its own digest.
    async fn put_snapshot(
        &self,
        project: &ProjectRef,
        digest: &str,
        manifest: &[u8],
    ) -> Result<SnapshotRegistration, PortError>;

    /// The manifest of a registered snapshot: path → blob digest.
    async fn snapshot_manifest(
        &self,
        project: &ProjectRef,
        digest: &str,
    ) -> Result<BTreeMap<String, String>, PortError>;

    /// The files of a registered snapshot, as text.
    async fn snapshot_files(
        &self,
        project: &ProjectRef,
        digest: &str,
    ) -> Result<BTreeMap<String, String>, PortError>;

    /// Pin records for a replay sample, or unpin them.
    async fn pin(
        &self,
        project: &ProjectRef,
        records: &[RecordDigest],
        pinned: bool,
    ) -> Result<(), PortError>;
}
