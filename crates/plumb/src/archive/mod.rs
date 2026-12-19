//! Archive: the immutable, content-addressed record of everything plumb accepted.

use async_trait::async_trait;

use crate::port::PortError;
use crate::project::{ProjectRef, RecordDigest};

/// What an archived record holds.
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// The only way into the Archive.
#[async_trait]
pub trait ArchivePort: Send + Sync {
    /// Every record of the project, oldest first, refusals included.
    async fn records(&self, project: &ProjectRef) -> Result<Vec<ArchiveRecord>, PortError>;
}

pub(crate) struct StubArchive;

#[async_trait]
impl ArchivePort for StubArchive {
    async fn records(&self, _project: &ProjectRef) -> Result<Vec<ArchiveRecord>, PortError> {
        Err(PortError::NotImplemented("ArchivePort::records"))
    }
}
