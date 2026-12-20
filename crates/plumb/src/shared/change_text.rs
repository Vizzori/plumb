//! The text of a change's files on each side, as far as the request, its snapshot or its diff
//! has it. The contract lets a request leave either side out; a file nobody can read must be
//! named, never reviewed as if it were empty.

use std::collections::BTreeMap;

use super::diff;
use crate::contract::ReviewRequest;

/// The changed files, by the path each has after the change.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChangeTexts {
    pub head: BTreeMap<String, String>,
    pub base: BTreeMap<String, String>,
    /// Files the change leaves in place, or deletes, whose text nothing has.
    pub unread: Vec<String>,
}

impl ChangeTexts {
    /// `snapshot` holds the files of the revision under review, so it has no base side.
    pub fn of(request: &ReviewRequest, snapshot: Option<&BTreeMap<String, String>>) -> Self {
        let mut texts = Self::default();
        let lines = diff::read(&request.change.diff);
        for file in &request.change.files {
            let deleted = file.status == "deleted" && file.head.is_none();
            let added = file.status == "added" && file.base.is_none();
            let old = file.previous_path.as_deref().unwrap_or(&file.path);
            let mut head = file.head.clone();
            let mut base = file.base.clone();
            if !deleted {
                head = head
                    .or_else(|| snapshot?.get(&file.path).cloned())
                    .or_else(|| {
                        let base = if added { Some("") } else { base.as_deref() };
                        diff::head_from_base(&lines, &file.path, base?)
                    });
            }
            if !added {
                base = base.or_else(|| {
                    let head = if deleted { Some("") } else { head.as_deref() };
                    diff::base_from_head(&lines, old, head?)
                });
            }
            if (if deleted { &base } else { &head }).is_none() {
                texts.unread.push(file.path.clone());
            }
            if let Some(head) = head {
                texts.head.insert(file.path.clone(), head);
            }
            if let Some(base) = base {
                texts.base.insert(file.path.clone(), base);
            }
        }
        texts
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn texts(files: Value, diff: &str, snapshot: &[(&str, &str)]) -> ChangeTexts {
        let request: ReviewRequest = serde_json::from_value(json!({
            "schema": "plumb.review/v1",
            "change": {"id": "c", "revision": "r", "baseRevision": "b", "diff": diff, "files": files},
        }))
        .expect("request");
        let snapshot = snapshot
            .iter()
            .map(|(p, t)| (p.to_string(), t.to_string()))
            .collect();
        ChangeTexts::of(&request, Some(&snapshot))
    }

    #[test]
    fn a_missing_head_comes_from_the_snapshot_or_the_diff() {
        let diff = diff::unified("a.rs", Some("1\n2\n"), Some("1\nX\n"));
        let files = json!([{"path": "a.rs", "status": "modified"}]);
        let found = texts(files, &diff, &[("a.rs", "1\nX\n")]);
        assert_eq!(found.head["a.rs"], "1\nX\n");
        assert_eq!(found.base["a.rs"], "1\n2\n");

        let files = json!([{"path": "a.rs", "status": "modified", "base": "1\n2\n"}]);
        assert_eq!(texts(files, &diff, &[]).head["a.rs"], "1\nX\n");

        let diff = diff::unified("n.rs", None, Some("a\nb\n"));
        let files = json!([{"path": "n.rs", "status": "added"}]);
        let found = texts(files, &diff, &[]);
        assert_eq!(found.head["n.rs"], "a\nb\n");
        assert!(found.base.is_empty() && found.unread.is_empty());
    }

    #[test]
    fn a_deleted_file_has_its_base_and_no_head() {
        let diff = diff::unified("a.rs", Some("a\nb\n"), None);
        let files = json!([{"path": "a.rs", "status": "deleted"}]);
        let found = texts(files, &diff, &[("a.rs", "never")]);
        assert_eq!(found.base["a.rs"], "a\nb\n");
        assert!(found.head.is_empty() && found.unread.is_empty());
    }

    #[test]
    fn a_file_nothing_has_the_text_of_is_named() {
        let files = json!([{"path": "a.rs", "status": "modified"}, {"path": "logo.png", "status": "deleted"}]);
        let diff = diff::unified("a.rs", Some("1\n2\n"), Some("1\nX\n"));
        assert_eq!(texts(files, &diff, &[]).unread, ["a.rs", "logo.png"]);
    }

    #[test]
    fn a_diff_that_does_not_fit_gives_no_text() {
        let diff = diff::unified("a.rs", Some("1\n2\n"), Some("1\nX\n"));
        let files = json!([{"path": "a.rs", "status": "modified", "head": "other\n"}]);
        assert!(texts(files, &diff, &[]).base.is_empty());
    }

    #[test]
    fn a_renamed_file_finds_its_base_under_the_old_name() {
        let diff = "diff --git a/o.rs b/n.rs\nrename from o.rs\nrename to n.rs\n--- a/o.rs\n+++ b/n.rs\n@@ -2,1 +2,1 @@\n-b\n+B\n";
        let files = json!([{"path": "n.rs", "previousPath": "o.rs", "status": "renamed", "head": "a\nB\nc\n"}]);
        assert_eq!(texts(files, diff, &[]).base["n.rs"], "a\nb\nc\n");
    }
}
