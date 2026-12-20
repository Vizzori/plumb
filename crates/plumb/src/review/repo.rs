//! The Review engine's port and its ledger repository: the only code that touches the review
//! schema. Review and audit jobs run apart, and a review never waits for an audit
//! (ARCH-ASYNC-AUDIT).

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use super::domain::finding::{Candidate, Finding};
use super::engine::{AreaAudit, Engine, ReviewInputs, reason};
use super::model_client::ModelClient;
use super::{Accepted, LedgerFinding, ReplayJob, ReturnedFinding, ReviewPort, ReviewedRevision};
use crate::archive::ArchivePort;
use crate::contract::{AuditRequest, ContextItem, ReviewRequest};
use crate::gateway::ModelPort;
use crate::port::PortError;
use crate::project::{ChangeId, FindingId, ProjectRef, RecordDigest};
use crate::rules::RulesPort;
use crate::shared::store::{Store, failed};
use crate::shared::window::days;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS review.reviews (
    id text PRIMARY KEY,
    seq bigserial,
    organization text NOT NULL,
    project text NOT NULL,
    change_id text NOT NULL,
    revision text NOT NULL,
    request_digest text NOT NULL,
    status text NOT NULL,
    result jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    completed_at timestamptz,
    UNIQUE (organization, project, change_id, revision)
);
CREATE TABLE IF NOT EXISTS review.ledger (
    organization text NOT NULL,
    project text NOT NULL,
    change_id text NOT NULL,
    finding_id text NOT NULL,
    revision text NOT NULL,
    review_id text NOT NULL,
    review_seq bigint NOT NULL,
    finding jsonb NOT NULL,
    PRIMARY KEY (organization, project, change_id, finding_id)
);
CREATE TABLE IF NOT EXISTS review.produced (
    review_id text NOT NULL,
    finding_id text NOT NULL,
    PRIMARY KEY (review_id, finding_id)
);
CREATE TABLE IF NOT EXISTS review.follow_ups (
    organization text NOT NULL,
    project text NOT NULL,
    finding_id text NOT NULL,
    kind text NOT NULL,
    message text NOT NULL,
    evidence jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organization, project, finding_id)
);
CREATE TABLE IF NOT EXISTS review.audits (
    id text PRIMARY KEY,
    organization text NOT NULL,
    project text NOT NULL,
    status text NOT NULL,
    trigger text NOT NULL,
    area_key text,
    snapshot text,
    result jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    completed_at timestamptz
);
CREATE TABLE IF NOT EXISTS review.shadow_notes (
    organization text NOT NULL,
    project text NOT NULL,
    review_id text NOT NULL,
    rule_id text NOT NULL,
    finding_id text NOT NULL
);
CREATE TABLE IF NOT EXISTS review.explorations (
    review_id text PRIMARY KEY,
    organization text NOT NULL,
    project text NOT NULL,
    result jsonb NOT NULL
);
";

struct Inner {
    store: Store,
    engine: Engine,
    archive: Arc<dyn ArchivePort>,
    rules: Arc<dyn RulesPort>,
    model: Arc<dyn ModelPort>,
}

/// What the Review engine runs on its own after a call returned.
#[derive(Clone, Copy)]
enum Job {
    Review,
    Audit,
}

impl Job {
    /// Ends unfinished jobs: `$1` is the reason, `$2` one job's id or null for all of them.
    fn abandon(self) -> &'static str {
        match self {
            Self::Review => {
                "UPDATE review.reviews SET status = 'not_completed', completed_at = now(), result = jsonb_build_object(
                    'reviewId', id, 'changeId', change_id, 'revision', revision, 'status', 'not_completed',
                    'reason', $1::text, 'findings', '[]'::jsonb)
                 WHERE status IN ('queued', 'running') AND ($2::text IS NULL OR id = $2)"
            }
            Self::Audit => {
                "UPDATE review.audits SET status = 'not_completed', completed_at = now(), result = jsonb_build_object(
                    'auditId', id, 'trigger', trigger, 'status', 'not_completed',
                    'reason', $1::text, 'findings', '[]'::jsonb)
                 WHERE status IN ('queued', 'running') AND ($2::text IS NULL OR id = $2)"
            }
        }
    }
}

/// The Review engine's port.
#[derive(Clone)]
pub struct Review {
    inner: Arc<Inner>,
}

fn new_id(prefix: &str) -> String {
    format!(
        "{prefix}-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..16]
    )
}

/// What a job that never finished says. plumb runs as one daemon on its database, so at start
/// nobody else is working on one.
const RESTARTED: &str = "plumb restarted before it finished";

/// A lock on one text until the transaction ends. Reviews of one change store their results one
/// after the other, so two of them never both return a finding.
async fn hold(
    tx: &tokio_postgres::Transaction<'_>,
    project: &ProjectRef,
    name: &str,
) -> Result<(), PortError> {
    let key = format!("{}/{}/{name}", project.organization, project.project);
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
        &[&key],
    )
    .await
    .map_err(failed)?;
    Ok(())
}

/// Leave only the findings `keep` names in a result.
fn retain_findings(result: &mut Value, keep: &HashSet<&str>) {
    for list in ["findings", "unplaced"] {
        if let Some(findings) = result[list].as_array_mut() {
            findings.retain(|f| f["id"].as_str().is_some_and(|id| keep.contains(id)));
        }
    }
}

fn terminal(status: &str) -> bool {
    status == "completed" || status == "not_completed"
}

impl Review {
    pub async fn open(
        url: &str,
        archive: Arc<dyn ArchivePort>,
        rules: Arc<dyn RulesPort>,
        model: Arc<dyn ModelPort>,
    ) -> Result<Self, String> {
        let store = Store::open(url, "review").await?;
        store.migrate(SCHEMA).await?;
        let engine = Engine {
            archive: archive.clone(),
            model: model.clone(),
        };
        let review = Self {
            inner: Arc::new(Inner {
                store,
                engine,
                archive,
                rules,
                model,
            }),
        };
        review
            .abandon(Job::Review, None, RESTARTED)
            .await
            .map_err(|e| e.to_string())?;
        review
            .abandon(Job::Audit, None, RESTARTED)
            .await
            .map_err(|e| e.to_string())?;
        Ok(review)
    }

    /// End one unfinished job, or all of them, as not completed (REVIEW-FAIL-LOUD). A job that
    /// has its result keeps it.
    async fn abandon(&self, job: Job, id: Option<&str>, reason: &str) -> Result<(), PortError> {
        let client = self.inner.store.client().await?;
        client
            .execute(job.abandon(), &[&reason, &id])
            .await
            .map_err(failed)?;
        Ok(())
    }

    /// Run a job to its end, whatever happens to it: an error and a panic both end it with a
    /// reason, so nobody waits for a job that no longer runs.
    async fn run(
        &self,
        job: Job,
        id: String,
        work: impl Future<Output = Result<(), PortError>> + Send + 'static,
    ) {
        let reason = match tokio::spawn(work).await {
            Ok(Ok(())) => return,
            Ok(Err(error)) => format!("plumb could not finish it: {error}"),
            Err(_) => "plumb could not finish it: an internal error, see plumbd's log".into(),
        };
        // The store may be what failed; give it a minute before the next start has to do this.
        for pause in [1, 4, 15, 40] {
            match self.abandon(job, Some(&id), &reason).await {
                Ok(()) => return,
                Err(error) => eprintln!("plumbd: could not end job {id} ({reason}): {error}"),
            }
            tokio::time::sleep(Duration::from_secs(pause)).await;
        }
    }

    async fn ledger_ids(
        &self,
        project: &ProjectRef,
        change: &str,
        before_seq: Option<i64>,
    ) -> Result<HashSet<String>, PortError> {
        let client = self.inner.store.client().await?;
        let rows = client
            .query(
                "SELECT finding_id FROM review.ledger WHERE organization = $1 AND project = $2 AND change_id = $3
                 AND ($4::bigint IS NULL OR review_seq < $4)",
                &[&project.organization, &project.project, &change, &before_seq],
            )
            .await
            .map_err(failed)?;
        Ok(rows.iter().map(|r| r.get(0)).collect())
    }

    async fn review_job(
        &self,
        project: ProjectRef,
        id: String,
        seq: i64,
        record: RecordDigest,
        request: ReviewRequest,
    ) -> Result<(), PortError> {
        let effective = self.inner.rules.effective(&project, None, None).await?;
        let prior = self.ledger_ids(&project, &request.change.id, None).await?;
        let change = request.change.id.clone();
        let revision = request.change.revision.clone();
        let context = request.context.clone();
        let effective_for_audit = effective.clone();
        let outcome = self
            .inner
            .engine
            .review(ReviewInputs {
                project: project.clone(),
                review_id: id.clone(),
                request,
                digest: record,
                effective,
                prior,
                replay: false,
                candidate: None,
            })
            .await;
        // The result and everything it rests on are stored together or not at all.
        let mut client = self.inner.store.client().await?;
        let tx = client.transaction().await.map_err(failed)?;
        hold(&tx, &project, &format!("change/{change}")).await?;
        let mut returned = HashSet::new();
        for finding in &outcome.returned {
            let inserted = tx
                .execute(
                    "INSERT INTO review.ledger (organization, project, change_id, finding_id, revision, review_id, review_seq, finding)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT DO NOTHING",
                    &[&project.organization, &project.project, &change, &finding.id, &revision, &id, &seq, &finding.to_json()],
                )
                .await
                .map_err(failed)?;
            if inserted == 1 {
                returned.insert(finding.id.as_str());
            }
        }
        // A review of another revision may have returned one while this one ran (REVIEW-NO-REPEATS).
        let mut result = outcome.result;
        retain_findings(&mut result, &returned);
        for produced in &outcome.produced {
            tx.execute("INSERT INTO review.produced (review_id, finding_id) VALUES ($1, $2) ON CONFLICT DO NOTHING", &[&id, produced])
                .await
                .map_err(failed)?;
        }
        for (rule, finding) in &outcome.shadow {
            tx.execute(
                "INSERT INTO review.shadow_notes (organization, project, review_id, rule_id, finding_id) VALUES ($1, $2, $3, $4, $5)",
                &[&project.organization, &project.project, &id, rule, finding],
            )
            .await
            .map_err(failed)?;
        }
        if let Some(explored) = &outcome.explored {
            tx.execute(
                "INSERT INTO review.explorations (review_id, organization, project, result) VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
                &[&id, &project.organization, &project.project, explored],
            )
            .await
            .map_err(failed)?;
        }
        let mut audit = None;
        if let Some(area) = outcome.audit {
            let window = effective_for_audit.parameters.escalation.coalesce_minutes;
            audit = escalate(&tx, &project, &area, window)
                .await?
                .map(|audit| (audit, area.files));
        }
        let status = result["status"].as_str().unwrap_or("not_completed");
        tx.execute(
            "UPDATE review.reviews SET status = $2, result = $3, completed_at = now() WHERE id = $1",
            &[&id, &status, &result],
        )
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        drop(client);
        if let Some((audit, files)) = audit {
            self.start_audit(
                project,
                audit,
                files,
                effective_for_audit,
                context,
                "escalation",
            );
        }
        Ok(())
    }

    fn start_audit(
        &self,
        project: ProjectRef,
        id: String,
        files: BTreeMap<String, String>,
        effective: crate::rules::EffectiveRules,
        context: Vec<ContextItem>,
        trigger: &'static str,
    ) {
        let this = self.clone();
        tokio::spawn(async move {
            let work = {
                let (this, id) = (this.clone(), id.clone());
                async move {
                    this.audit_job(project, id, files, effective, context, trigger)
                        .await
                }
            };
            this.run(Job::Audit, id, work).await
        });
    }

    async fn audit_job(
        &self,
        project: ProjectRef,
        id: String,
        files: BTreeMap<String, String>,
        effective: crate::rules::EffectiveRules,
        context: Vec<ContextItem>,
        trigger: &str,
    ) -> Result<(), PortError> {
        let client = ModelClient::new(
            self.inner.model.clone(),
            project.clone(),
            effective.parameters.clone(),
            false,
        );
        let audit = self
            .inner
            .engine
            .audit(&client, &effective, &files, &context)
            .await;
        let status = if audit.failure.is_none() {
            "completed"
        } else {
            "not_completed"
        };
        let mut result = json!({
            "auditId": id, "status": status, "trigger": trigger,
            "findings": audit.findings.iter().map(Finding::to_json).collect::<Vec<_>>(),
            "cost": client.cost(),
        });
        if let Some(r) = audit.failure {
            result["reason"] = json!(r);
        }
        let client = self.inner.store.client().await?;
        client
            .execute(
                "UPDATE review.audits SET status = $2, result = $3, completed_at = now() WHERE id = $1",
                &[&id, &status, &result],
            )
            .await
            .map_err(failed)?;
        Ok(())
    }

    async fn audit_files(
        &self,
        project: &ProjectRef,
        request: &AuditRequest,
    ) -> Result<BTreeMap<String, String>, PortError> {
        let files = self
            .inner
            .archive
            .snapshot_files(project, &request.snapshot.digest)
            .await?;
        let under =
            |areas: &[String], files: BTreeMap<String, String>| -> BTreeMap<String, String> {
                files
                    .into_iter()
                    .filter(|(p, _)| areas.iter().any(|a| p.starts_with(a.as_str())))
                    .collect()
            };
        match request.scope.as_str() {
            "areas" => Ok(under(&request.areas, files)),
            "changedSinceLastAudit" => {
                let client = self.inner.store.client().await?;
                let last = client
                    .query_opt(
                        "SELECT snapshot FROM review.audits WHERE organization = $1 AND project = $2 AND trigger = 'request'
                         AND status = 'completed' AND snapshot IS NOT NULL ORDER BY created_at DESC LIMIT 1",
                        &[&project.organization, &project.project],
                    )
                    .await
                    .map_err(failed)?;
                let Some(last) = last.map(|r| r.get::<_, String>(0)) else {
                    return Ok(files);
                };
                let before = self.inner.archive.snapshot_manifest(project, &last).await?;
                let now = self
                    .inner
                    .archive
                    .snapshot_manifest(project, &request.snapshot.digest)
                    .await?;
                let mut areas: Vec<String> = now
                    .iter()
                    .filter(|(p, d)| before.get(*p) != Some(*d))
                    .map(|(p, _)| {
                        p.rsplit_once('/')
                            .map(|(dir, _)| format!("{dir}/"))
                            .unwrap_or_else(|| p.clone())
                    })
                    .collect();
                areas.dedup();
                Ok(under(&areas, files))
            }
            _ => Ok(files),
        }
    }

    /// `sql` gives a job's status, its result, and what is known of it before it has one.
    async fn wait_for(
        &self,
        sql: &str,
        project: &ProjectRef,
        id: &str,
        wait: u64,
    ) -> Result<Value, PortError> {
        let deadline = Instant::now() + Duration::from_secs(wait.min(60));
        loop {
            let client = self.inner.store.client().await?;
            let row = client
                .query_opt(sql, &[&project.organization, &project.project, &id])
                .await
                .map_err(failed)?
                .ok_or(PortError::NotFound)?;
            let status: String = row.get(0);
            let result: Option<Value> = row.get(1);
            let known: Value = row.get(2);
            drop(client);
            if terminal(&status) || Instant::now() >= deadline {
                return Ok(result.unwrap_or(known));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn follow_ups(
        &self,
        project: &ProjectRef,
        finding: &str,
    ) -> Result<Vec<Value>, PortError> {
        let client = self.inner.store.client().await?;
        let rows = client
            .query(
                "SELECT kind, message, evidence FROM review.follow_ups WHERE organization = $1 AND project = $2 AND finding_id = $3",
                &[&project.organization, &project.project, &finding],
            )
            .await
            .map_err(failed)?;
        Ok(rows
            .iter()
            .map(|r| json!({"kind": r.get::<_, String>(0), "message": r.get::<_, String>(1), "evidence": r.get::<_, Value>(2)}))
            .collect())
    }
}

/// Record an area audit to start, or join the one already started for the same area within the
/// coalescing window (AUDIT-ON-ESCALATION).
async fn escalate(
    tx: &tokio_postgres::Transaction<'_>,
    project: &ProjectRef,
    area: &AreaAudit,
    window_minutes: i64,
) -> Result<Option<String>, PortError> {
    hold(tx, project, &format!("area/{}", area.key)).await?;
    let window = days(i64::MAX).num_minutes().min(window_minutes) as f64;
    let recent = tx
        .query_opt(
            "SELECT id FROM review.audits WHERE organization = $1 AND project = $2 AND area_key = $3
             AND created_at > now() - make_interval(mins => $4::double precision::int) LIMIT 1",
            &[&project.organization, &project.project, &area.key, &window],
        )
        .await
        .map_err(failed)?;
    if recent.is_some() {
        return Ok(None);
    }
    let id = new_id("audit");
    tx.execute(
        "INSERT INTO review.audits (id, organization, project, status, trigger, area_key) VALUES ($1, $2, $3, 'running', 'escalation', $4)",
        &[&id, &project.organization, &project.project, &area.key],
    )
    .await
    .map_err(failed)?;
    Ok(Some(id))
}

#[async_trait]
impl ReviewPort for Review {
    async fn replay(&self, job: ReplayJob) -> Result<Value, PortError> {
        let client = self.inner.store.client().await?;
        let row = client
            .query_opt(
                "SELECT id, seq, status FROM review.reviews WHERE organization = $1 AND project = $2 AND request_digest = $3 ORDER BY seq LIMIT 1",
                &[&job.project.organization, &job.project.project, &job.request.0],
            )
            .await
            .map_err(failed)?
            .ok_or(PortError::NotFound)?;
        drop(client);
        let (review_id, seq): (String, i64) = (row.get(0), row.get(1));
        if row.get::<_, &str>(2) != "completed" {
            return Err(PortError::refused(
                "review_not_completed",
                format!(
                    "{review_id} did not complete, so a replay of it has nothing to be compared with"
                ),
            ));
        }
        let bytes = self.inner.archive.read(&job.project, &job.request).await?;
        let request: ReviewRequest =
            serde_json::from_slice(&bytes).map_err(|e| PortError::Failed(e.to_string()))?;
        let effective = self
            .inner
            .rules
            .effective(
                &job.project,
                Some(i64::from(job.configuration_version)),
                job.rule_candidate.as_ref(),
            )
            .await?;
        let prior = self
            .ledger_ids(&job.project, &request.change.id, Some(seq))
            .await?;
        let outcome = self
            .inner
            .engine
            .review(ReviewInputs {
                project: job.project.clone(),
                review_id,
                request,
                digest: job.request.clone(),
                effective,
                prior,
                replay: true,
                candidate: job.rule_candidate.map(|r| r.0),
            })
            .await;
        Ok(outcome.result)
    }

    async fn findings_for_change(
        &self,
        project: &ProjectRef,
        change: &ChangeId,
    ) -> Result<Vec<LedgerFinding>, PortError> {
        let client = self.inner.store.client().await?;
        let rows = client
            .query(
                "SELECT finding_id, revision FROM review.ledger WHERE organization = $1 AND project = $2 AND change_id = $3 ORDER BY review_seq, finding_id",
                &[&project.organization, &project.project, &change.0],
            )
            .await
            .map_err(failed)?;
        Ok(rows
            .iter()
            .map(|r| LedgerFinding {
                id: FindingId(r.get(0)),
                revision: r.get(1),
            })
            .collect())
    }

    async fn submit_review(
        &self,
        project: &ProjectRef,
        record: RecordDigest,
        request: ReviewRequest,
    ) -> Result<Accepted, PortError> {
        let id = new_id("review");
        let client = self.inner.store.client().await?;
        let inserted = client
            .query_opt(
                "INSERT INTO review.reviews (id, organization, project, change_id, revision, request_digest, status)
                 VALUES ($1, $2, $3, $4, $5, $6, 'running') ON CONFLICT DO NOTHING RETURNING seq",
                &[&id, &project.organization, &project.project, &request.change.id, &request.change.revision, &record.0],
            )
            .await
            .map_err(failed)?;
        let Some(row) = inserted else {
            let existing = client
                .query_one(
                    "SELECT id, status FROM review.reviews WHERE organization = $1 AND project = $2 AND change_id = $3 AND revision = $4",
                    &[&project.organization, &project.project, &request.change.id, &request.change.revision],
                )
                .await
                .map_err(failed)?;
            return Ok(Accepted {
                id: existing.get(0),
                status: existing.get(1),
                existing: true,
            });
        };
        let seq: i64 = row.get(0);
        let this = self.clone();
        let (project, job_id) = (project.clone(), id.clone());
        tokio::spawn(async move {
            let work = {
                let (this, id) = (this.clone(), job_id.clone());
                async move { this.review_job(project, id, seq, record, request).await }
            };
            this.run(Job::Review, job_id, work).await
        });
        Ok(Accepted {
            id,
            status: "queued".into(),
            existing: false,
        })
    }

    async fn review(&self, project: &ProjectRef, id: &str, wait: u64) -> Result<Value, PortError> {
        self.wait_for(
            "SELECT status, result, jsonb_build_object('reviewId', id, 'changeId', change_id, 'revision', revision, 'status', status, 'findings', '[]'::jsonb)
             FROM review.reviews WHERE organization = $1 AND project = $2 AND id = $3",
            project,
            id,
            wait,
        )
        .await
    }

    async fn submit_audit(
        &self,
        project: &ProjectRef,
        _record: RecordDigest,
        request: AuditRequest,
    ) -> Result<Accepted, PortError> {
        let files = self.audit_files(project, &request).await?;
        let effective = self.inner.rules.effective(project, None, None).await?;
        let id = new_id("audit");
        let client = self.inner.store.client().await?;
        client
            .execute(
                "INSERT INTO review.audits (id, organization, project, status, trigger, snapshot) VALUES ($1, $2, $3, 'running', 'request', $4)",
                &[&id, &project.organization, &project.project, &request.snapshot.digest],
            )
            .await
            .map_err(failed)?;
        self.start_audit(
            project.clone(),
            id.clone(),
            files,
            effective,
            request.context,
            "request",
        );
        Ok(Accepted {
            id,
            status: "queued".into(),
            existing: false,
        })
    }

    async fn audit(&self, project: &ProjectRef, id: &str, wait: u64) -> Result<Value, PortError> {
        self.wait_for(
            "SELECT status, result, jsonb_build_object('auditId', id, 'trigger', trigger, 'status', status, 'findings', '[]'::jsonb)
             FROM review.audits WHERE organization = $1 AND project = $2 AND id = $3",
            project,
            id,
            wait,
        )
        .await
    }

    async fn change(
        &self,
        project: &ProjectRef,
        change: &str,
    ) -> Result<(Option<String>, Vec<ReturnedFinding>), PortError> {
        let client = self.inner.store.client().await?;
        let last = client
            .query_opt(
                "SELECT revision FROM review.reviews WHERE organization = $1 AND project = $2 AND change_id = $3 ORDER BY seq DESC LIMIT 1",
                &[&project.organization, &project.project, &change],
            )
            .await
            .map_err(failed)?
            .ok_or(PortError::NotFound)?;
        let rows = client
            .query(
                "SELECT finding_id, revision, review_id, finding FROM review.ledger
                 WHERE organization = $1 AND project = $2 AND change_id = $3 ORDER BY review_seq, finding_id",
                &[&project.organization, &project.project, &change],
            )
            .await
            .map_err(failed)?;
        drop(client);
        let mut findings = Vec::new();
        for r in &rows {
            let id: String = r.get(0);
            findings.push(ReturnedFinding {
                change: change.to_string(),
                revision: r.get(1),
                review_id: r.get(2),
                finding: r.get(3),
                follow_ups: self.follow_ups(project, &id).await?,
            });
        }
        Ok((Some(last.get(0)), findings))
    }

    async fn finding(
        &self,
        project: &ProjectRef,
        finding: &FindingId,
    ) -> Result<ReturnedFinding, PortError> {
        let client = self.inner.store.client().await?;
        let row = client
            .query_opt(
                "SELECT change_id, revision, review_id, finding FROM review.ledger WHERE organization = $1 AND project = $2 AND finding_id = $3 LIMIT 1",
                &[&project.organization, &project.project, &finding.0],
            )
            .await
            .map_err(failed)?
            .ok_or(PortError::NotFound)?;
        drop(client);
        Ok(ReturnedFinding {
            change: row.get(0),
            revision: row.get(1),
            review_id: row.get(2),
            finding: row.get(3),
            follow_ups: self.follow_ups(project, &finding.0).await?,
        })
    }

    async fn reverify(
        &self,
        project: &ProjectRef,
        finding: &FindingId,
        argument: &str,
    ) -> Result<Value, PortError> {
        let returned = self.finding(project, finding).await?;
        if !returned.follow_ups.is_empty() {
            return Err(PortError::refused(
                "reverified_already",
                "a finding is verified once more at most",
            ));
        }
        let client = self.inner.store.client().await?;
        let digest: String = client
            .query_one(
                "SELECT request_digest FROM review.reviews WHERE id = $1",
                &[&returned.review_id],
            )
            .await
            .map_err(failed)?
            .get(0);
        drop(client);
        let bytes = self
            .inner
            .archive
            .read(project, &RecordDigest(digest))
            .await?;
        let request: ReviewRequest =
            serde_json::from_slice(&bytes).map_err(|e| PortError::Failed(e.to_string()))?;
        let f = &returned.finding;
        let candidate: Candidate = serde_json::from_value(json!({
            "path": f["location"]["path"], "side": f["location"]["side"], "startLine": f["location"]["startLine"], "endLine": f["location"]["endLine"],
            "category": f["category"], "severity": f["severity"], "claim": f["claim"], "failureScenario": f["failureScenario"],
        }))
        .map_err(|e| PortError::Failed(e.to_string()))?;
        let code = self
            .inner
            .engine
            .read(project, &request)
            .await?
            .code(&candidate)
            .ok_or_else(|| {
                PortError::Failed(format!(
                    "nothing has the text of {} to verify the finding on",
                    candidate.path
                ))
            })?;
        let effective = self.inner.rules.effective(project, None, None).await?;
        let client = ModelClient::new(
            self.inner.model.clone(),
            project.clone(),
            effective.parameters.clone(),
            false,
        );
        let verdict = self
            .inner
            .engine
            .verify(
                &client,
                &candidate,
                &code,
                "",
                Some(argument),
                effective.parameters.review.second_verification_below,
            )
            .await
            .map_err(|e| PortError::Failed(reason(&e)))?;
        let (kind, message) = if verdict.confirmed {
            (
                "upheld",
                if verdict.explanation.is_empty() {
                    "verification confirmed the finding".to_string()
                } else {
                    verdict.explanation.clone()
                },
            )
        } else {
            (
                "withdrawn",
                if verdict.explanation.is_empty() {
                    "verification no longer confirms the finding".to_string()
                } else {
                    verdict.explanation.clone()
                },
            )
        };
        let message: String = message.chars().take(300).collect();
        let follow_up = json!({"kind": kind, "message": message, "evidence": verdict.evidence});
        let client = self.inner.store.client().await?;
        let inserted = client
            .execute(
                "INSERT INTO review.follow_ups (organization, project, finding_id, kind, message, evidence) VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT DO NOTHING",
                &[&project.organization, &project.project, &finding.0, &kind, &message, &follow_up["evidence"]],
            )
            .await
            .map_err(failed)?;
        if inserted == 0 {
            return Err(PortError::refused(
                "reverified_already",
                "a finding is verified once more at most",
            ));
        }
        Ok(follow_up)
    }

    async fn revisions(
        &self,
        project: &ProjectRef,
        change: &str,
    ) -> Result<Vec<ReviewedRevision>, PortError> {
        let client = self.inner.store.client().await?;
        let rows = client
            .query(
                "SELECT r.id, r.revision, r.request_digest, r.status = 'completed', r.completed_at,
                        COALESCE((SELECT jsonb_agg(p.finding_id) FROM review.produced p WHERE p.review_id = r.id), '[]'::jsonb)
                 FROM review.reviews r WHERE r.organization = $1 AND r.project = $2 AND r.change_id = $3 ORDER BY r.seq",
                &[&project.organization, &project.project, &change],
            )
            .await
            .map_err(failed)?;
        Ok(rows
            .iter()
            .map(|r| ReviewedRevision {
                review_id: r.get(0),
                revision: r.get(1),
                request: RecordDigest(r.get(2)),
                completed: r.get(3),
                completed_at: r.get(4),
                produced: serde_json::from_value(r.get(5)).unwrap_or_default(),
            })
            .collect())
    }

    async fn returned(
        &self,
        project: &ProjectRef,
        since: DateTime<Utc>,
    ) -> Result<Vec<ReturnedFinding>, PortError> {
        let client = self.inner.store.client().await?;
        let rows = client
            .query(
                "SELECT l.change_id, l.revision, l.review_id, l.finding FROM review.ledger l JOIN review.reviews r ON r.id = l.review_id
                 WHERE l.organization = $1 AND l.project = $2 AND r.completed_at > $3 ORDER BY l.review_seq, l.finding_id",
                &[&project.organization, &project.project, &since],
            )
            .await
            .map_err(failed)?;
        Ok(rows
            .iter()
            .map(|r| ReturnedFinding {
                change: r.get(0),
                revision: r.get(1),
                review_id: r.get(2),
                finding: r.get(3),
                follow_ups: vec![],
            })
            .collect())
    }

    async fn reviews_since(
        &self,
        project: &ProjectRef,
        since: DateTime<Utc>,
    ) -> Result<i64, PortError> {
        let client = self.inner.store.client().await?;
        let row = client
            .query_one(
                "SELECT count(*) FROM review.reviews WHERE organization = $1 AND project = $2 AND completed_at > $3",
                &[&project.organization, &project.project, &since],
            )
            .await
            .map_err(failed)?;
        Ok(row.get(0))
    }
}
