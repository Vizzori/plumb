//! The dispatcher: Intake's single way out. It has the archive record every accepted message
//! before any context works on it, hands it to the context that owns the work, and has a
//! refusal appended to the archive (ARCH-IMMUTABLE-RECORDS).

use std::sync::Arc;

use crate::archive::{ArchivePort, RecordKind};
use crate::outcomes::OutcomesPort;
use crate::port::PortError;
use crate::project::{ProjectRef, RecordDigest};
use crate::review::ReviewPort;
use crate::rules::RulesPort;

#[derive(Clone)]
pub struct Dispatcher {
    pub archive: Arc<dyn ArchivePort>,
    pub review: Arc<dyn ReviewPort>,
    pub outcomes: Arc<dyn OutcomesPort>,
    pub rules: Arc<dyn RulesPort>,
}

impl Dispatcher {
    /// Record a message, run the owner's work on it, and append the owner's refusal if it
    /// refuses.
    pub async fn accepted<T, F>(
        &self,
        project: &ProjectRef,
        kind: RecordKind,
        bytes: &[u8],
        work: F,
    ) -> Result<T, PortError>
    where
        F: AsyncFnOnce(RecordDigest) -> Result<T, PortError>,
    {
        let record = self.archive.record(project, kind, bytes).await?;
        let result = work(record.clone()).await;
        if let Err(PortError::Refused { code, .. }) = &result {
            self.archive.refuse(project, &record, code).await?;
        }
        result
    }
}
