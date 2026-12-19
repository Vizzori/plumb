//! The messages of the published contract (FEAT-1's openapi.yaml), as Intake validates them and
//! as the contexts read them back from the archive. Transport types only: no context's domain
//! depends on them.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A message the contract does not accept: the stable code and the rule it broke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub code: String,
    pub rule: String,
    pub message: String,
}

impl Violation {
    pub fn new(code: &str, rule: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            rule: rule.into(),
            message: message.into(),
        }
    }

    pub fn contract(rule: &str, message: impl Into<String>) -> Self {
        Self::new("contract_violation", rule, message)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotRef {
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    #[serde(
        rename = "previousPath",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub previous_path: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Author {
    pub id: String,
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub id: String,
    pub revision: String,
    #[serde(rename = "baseRevision")]
    pub base_revision: String,
    pub diff: String,
    pub files: Vec<ChangedFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<SnapshotRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<Author>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub system: String,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub rel: String,
    #[serde(rename = "ref")]
    pub reference: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextItem {
    pub body: String,
    pub source: Source,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<String>,
    #[serde(default)]
    pub links: Vec<Link>,
    /// Named extensions; plumb ignores the names it does not know.
    #[serde(default)]
    pub facets: Value,
}

impl ContextItem {
    /// How results name the item: its system and reference.
    pub fn source_name(&self) -> String {
        match &self.source.reference {
            Some(r) => format!("{} {r}", self.source.system),
            None => self.source.system.clone(),
        }
    }

    /// The trust level; an item without one is untrusted.
    pub fn trust(&self) -> &str {
        self.trust.as_deref().unwrap_or("unknown")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewRequest {
    pub schema: String,
    pub change: Change,
    #[serde(default)]
    pub context: Vec<ContextItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditRequest {
    pub schema: String,
    pub snapshot: SnapshotRef,
    #[serde(default)]
    pub revision: Option<String>,
    pub scope: String,
    #[serde(default)]
    pub areas: Vec<String>,
    #[serde(default)]
    pub context: Vec<ContextItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Location {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    #[serde(rename = "startLine")]
    pub start_line: u32,
    #[serde(rename = "endLine")]
    pub end_line: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedbackEvent {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "findingId", default)]
    pub finding_id: Option<String>,
    #[serde(rename = "changeId", default)]
    pub change_id: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub shown: Option<bool>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub location: Option<Location>,
    #[serde(default)]
    pub author: Option<Author>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedbackBatch {
    pub events: Vec<FeedbackEvent>,
}

const DIGEST_LEN: usize = 7 + 64;

pub fn is_digest(text: &str) -> bool {
    text.len() == DIGEST_LEN
        && text.starts_with("sha256:")
        && text[7..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn parse<T: for<'de> Deserialize<'de>>(value: &Value, schema: &str) -> Result<T, Violation> {
    serde_json::from_value(value.clone())
        .map_err(|e| Violation::contract(schema, format!("{schema}: {e}")))
}

const ROLES: [&str; 4] = ["maintainer", "member", "outside", "bot"];
const TRUST: [&str; 3] = ["approved", "proposed", "unknown"];

fn check_context(items: &[ContextItem]) -> Result<(), Violation> {
    for item in items {
        if let Some(trust) = &item.trust
            && !TRUST.contains(&trust.as_str())
        {
            return Err(Violation::contract(
                "ContextItem.trust",
                format!("trust must be one of {TRUST:?}"),
            ));
        }
    }
    Ok(())
}

/// Validate a review request.
pub fn review_request(value: &Value) -> Result<ReviewRequest, Violation> {
    if value.get("change").is_none() {
        return Err(Violation::contract(
            "ReviewRequest.change",
            "a review request must name the change",
        ));
    }
    if value["change"].get("diff").is_none_or(Value::is_null) {
        return Err(Violation::new(
            "diff_missing",
            "Change.diff",
            "the change carries no diff",
        ));
    }
    let request: ReviewRequest = parse(value, "ReviewRequest")?;
    if request.schema != "plumb.review/v1" {
        return Err(Violation::contract(
            "ReviewRequest.schema",
            "schema must be plumb.review/v1",
        ));
    }
    if let Some(snapshot) = &request.change.snapshot
        && !is_digest(&snapshot.digest)
    {
        return Err(Violation::contract(
            "SnapshotRef.digest",
            "a snapshot digest is sha256:<64 hex>",
        ));
    }
    if let Some(author) = &request.change.author
        && !ROLES.contains(&author.role.as_str())
    {
        return Err(Violation::contract(
            "Author.role",
            format!("role must be one of {ROLES:?}"),
        ));
    }
    for file in &request.change.files {
        if !["added", "modified", "deleted", "renamed"].contains(&file.status.as_str()) {
            return Err(Violation::contract(
                "ChangedFile.status",
                "status must be added, modified, deleted or renamed",
            ));
        }
    }
    if let Some(depth) = &request.depth
        && !["auto", "normal", "extended"].contains(&depth.as_str())
    {
        return Err(Violation::contract(
            "ReviewRequest.depth",
            "depth must be auto, normal or extended",
        ));
    }
    check_context(&request.context)?;
    Ok(request)
}

/// Validate an audit request.
pub fn audit_request(value: &Value) -> Result<AuditRequest, Violation> {
    let request: AuditRequest = parse(value, "AuditRequest")?;
    if request.schema != "plumb.audit/v1" {
        return Err(Violation::contract(
            "AuditRequest.schema",
            "schema must be plumb.audit/v1",
        ));
    }
    if !is_digest(&request.snapshot.digest) {
        return Err(Violation::contract(
            "SnapshotRef.digest",
            "a snapshot digest is sha256:<64 hex>",
        ));
    }
    if !["whole", "changedSinceLastAudit", "areas"].contains(&request.scope.as_str()) {
        return Err(Violation::contract(
            "AuditRequest.scope",
            "scope must be whole, changedSinceLastAudit or areas",
        ));
    }
    check_context(&request.context)?;
    Ok(request)
}

/// Validate a feedback batch.
pub fn feedback(value: &Value) -> Result<FeedbackBatch, Violation> {
    let batch: FeedbackBatch = parse(value, "FeedbackBatch")?;
    if batch.events.is_empty() {
        return Err(Violation::contract(
            "FeedbackBatch.events",
            "a batch holds at least one event",
        ));
    }
    for event in &batch.events {
        let names_finding = ["shown", "reply", "thread"].contains(&event.kind.as_str());
        let names_change =
            ["change_closed", "missed_defect", "human_comment"].contains(&event.kind.as_str());
        if !names_finding && !names_change {
            return Err(Violation::contract(
                "FeedbackEvent.type",
                format!("unknown event type {}", event.kind),
            ));
        }
        if names_finding && event.finding_id.is_none() {
            return Err(Violation::contract(
                "FeedbackEvent.findingId",
                format!("a {} event names a finding", event.kind),
            ));
        }
        if names_change && event.change_id.is_none() {
            return Err(Violation::contract(
                "FeedbackEvent.changeId",
                format!("a {} event names a change", event.kind),
            ));
        }
        if let Some(author) = &event.author
            && !ROLES.contains(&author.role.as_str())
        {
            return Err(Violation::contract(
                "Author.role",
                format!("role must be one of {ROLES:?}"),
            ));
        }
        if let Some(state) = &event.state
            && !["resolved", "reopened", "merged", "closed"].contains(&state.as_str())
        {
            return Err(Violation::contract(
                "FeedbackEvent.state",
                "state must be resolved, reopened, merged or closed",
            ));
        }
        if event.kind == "missed_defect" && event.location.is_none() {
            return Err(Violation::contract(
                "FeedbackEvent.location",
                "a missed defect names its file and lines",
            ));
        }
    }
    Ok(batch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_request_without_a_diff_names_it() {
        let v = json!({"schema": "plumb.review/v1", "change": {"id": "c", "revision": "r", "baseRevision": "b", "files": []}});
        assert_eq!(review_request(&v).unwrap_err().code, "diff_missing");
        let v = json!({"schema": "plumb.review/v1"});
        assert_eq!(review_request(&v).unwrap_err().rule, "ReviewRequest.change");
    }

    #[test]
    fn feedback_needs_its_subject() {
        let v = json!({"events": [{"type": "reply"}]});
        assert_eq!(feedback(&v).unwrap_err().rule, "FeedbackEvent.findingId");
        assert!(feedback(&json!({"events": []})).is_err());
    }

    #[test]
    fn digests() {
        assert!(is_digest(&format!("sha256:{}", "a".repeat(64))));
        assert!(!is_digest("sha256:xyz"));
    }
}
