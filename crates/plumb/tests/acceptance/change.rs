//! A change as the integrator would send it: files at base and head, the unified diff between
//! them, context items and an optional snapshot.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use similar::TextDiff;

#[derive(Debug, Clone)]
pub struct FileDraft {
    pub path: String,
    pub base: Option<String>,
    pub head: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ChangeDraft {
    pub id: String,
    pub revision: String,
    pub base_revision: String,
    pub files: Vec<FileDraft>,
    pub context: Vec<Value>,
    /// Every file of the revision, by path; registered as a snapshot before submitting.
    pub snapshot: Option<BTreeMap<String, String>>,
    pub depth: Option<String>,
    pub author: Option<Value>,
    /// Leave the diff out, for the scenario that needs a request without one.
    pub without_diff: bool,
}

impl ChangeDraft {
    pub fn new(id: &str, revision: &str) -> Self {
        Self {
            id: id.to_string(),
            revision: revision.to_string(),
            base_revision: format!("{revision}-base"),
            files: Vec::new(),
            context: Vec::new(),
            snapshot: None,
            depth: None,
            author: None,
            without_diff: false,
        }
    }

    pub fn modify(mut self, path: &str, base: &str, head: &str) -> Self {
        self.files.push(FileDraft {
            path: path.into(),
            base: Some(base.into()),
            head: Some(head.into()),
        });
        self
    }

    pub fn add(mut self, path: &str, head: &str) -> Self {
        self.files.push(FileDraft {
            path: path.into(),
            base: None,
            head: Some(head.into()),
        });
        self
    }

    pub fn context(mut self, item: Value) -> Self {
        self.context.push(item);
        self
    }

    /// The same change at a later revision whose files are `files` (path → head).
    pub fn next_revision(&self, revision: &str, files: &[(&str, &str)]) -> Self {
        let mut next = self.clone();
        next.base_revision = self.revision.clone();
        next.revision = revision.to_string();
        next.files = files
            .iter()
            .map(|(path, head)| {
                let previous = self
                    .files
                    .iter()
                    .find(|f| f.path == *path)
                    .and_then(|f| f.head.clone());
                FileDraft {
                    path: path.to_string(),
                    base: previous,
                    head: Some(head.to_string()),
                }
            })
            .collect();
        next
    }

    pub fn diff(&self) -> String {
        let mut out = String::new();
        for file in &self.files {
            let base = file.base.clone().unwrap_or_default();
            let head = file.head.clone().unwrap_or_default();
            let (old, new) = (
                if file.base.is_some() {
                    format!("a/{}", file.path)
                } else {
                    "/dev/null".into()
                },
                if file.head.is_some() {
                    format!("b/{}", file.path)
                } else {
                    "/dev/null".into()
                },
            );
            out.push_str(&format!("diff --git a/{0} b/{0}\n", file.path));
            out.push_str(
                &TextDiff::from_lines(&base, &head)
                    .unified_diff()
                    .context_radius(3)
                    .header(&old, &new)
                    .to_string(),
            );
        }
        out
    }

    pub fn request(&self) -> Value {
        let files: Vec<Value> = self
            .files
            .iter()
            .map(|f| {
                let status = match (&f.base, &f.head) {
                    (None, Some(_)) => "added",
                    (Some(_), None) => "deleted",
                    _ => "modified",
                };
                let mut file = json!({"path": f.path, "status": status});
                if let Some(base) = &f.base {
                    file["base"] = json!(base);
                }
                if let Some(head) = &f.head {
                    file["head"] = json!(head);
                }
                file
            })
            .collect();
        let mut change = json!({
            "id": self.id,
            "revision": self.revision,
            "baseRevision": self.base_revision,
            "files": files,
        });
        if !self.without_diff {
            change["diff"] = json!(self.diff());
        }
        if let Some(snapshot) = &self.snapshot {
            change["snapshot"] = json!({"digest": manifest(snapshot).1});
        }
        if let Some(author) = &self.author {
            change["author"] = author.clone();
        }
        let mut request = json!({"schema": "plumb.review/v1", "change": change});
        if !self.context.is_empty() {
            request["context"] = json!(self.context);
        }
        if let Some(depth) = &self.depth {
            request["depth"] = json!(depth);
        }
        request
    }
}

/// The manifest bytes of a snapshot and their digest; the digest names the snapshot.
pub fn manifest(files: &BTreeMap<String, String>) -> (Vec<u8>, String) {
    let entries: Vec<Value> = files
        .iter()
        .map(|(path, content)| json!({"path": path, "digest": plumb_testkit::digest(content.as_bytes())}))
        .collect();
    let bytes = serde_json::to_vec(&json!({"files": entries})).expect("json");
    let digest = plumb_testkit::digest(&bytes);
    (bytes, digest)
}

/// The 1-based line on which `marker` first appears.
pub fn line_of(text: &str, marker: &str) -> u32 {
    text.lines()
        .position(|l| l.contains(marker))
        .map(|i| i as u32 + 1)
        .unwrap_or_else(|| panic!("{marker} is not in the text"))
}

/// A source file of `lines` filler lines, with `inserts` placed at given 1-based lines.
pub fn source(lines: u32, inserts: &[(u32, &str)]) -> String {
    let mut out = Vec::new();
    for n in 1..=lines {
        match inserts.iter().find(|(at, _)| *at == n) {
            Some((_, text)) => out.push(text.to_string()),
            None => out.push(format!("    let filler_{n} = {n}; // unchanged line {n}")),
        }
    }
    out.join("\n") + "\n"
}

/// A candidate as the propose step returns it (docs/design, choice 1).
pub fn candidate(
    path: &str,
    lines: (u32, u32),
    category: &str,
    severity: &str,
    confidence: f64,
    claim: &str,
) -> Value {
    json!({
        "path": path,
        "side": "head",
        "startLine": lines.0,
        "endLine": lines.1,
        "category": category,
        "severity": severity,
        "confidence": confidence,
        "claim": claim,
        "failureScenario": format!("When the input reaches line {} the code {}", lines.0, claim),
        "consequence": "the caller gets a wrong result",
        "cites": [],
    })
}
