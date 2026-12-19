//! Unified diffs: which head-side lines of each file a diff shows, and diffs between two texts.

use std::collections::BTreeMap;

/// The head-side line ranges each file's hunks cover, and the lines they add or change.
#[derive(Debug, Clone, Default)]
pub struct DiffMap {
    pub hunks: BTreeMap<String, Vec<(u32, u32)>>,
    pub changed: BTreeMap<String, Vec<u32>>,
}

impl DiffMap {
    pub fn parse(diff: &str) -> Self {
        let mut map = Self::default();
        let mut file: Option<String> = None;
        let mut line = 0u32;
        for raw in diff.lines() {
            if let Some(path) = raw.strip_prefix("+++ ") {
                let path = path.trim();
                file = (path != "/dev/null")
                    .then(|| path.strip_prefix("b/").unwrap_or(path).to_string());
                continue;
            }
            if raw.starts_with("--- ") || raw.starts_with("diff --git") {
                continue;
            }
            if let Some(header) = raw.strip_prefix("@@") {
                // @@ -a,b +c,d @@
                let plus = header
                    .split_whitespace()
                    .find(|p| p.starts_with('+'))
                    .unwrap_or("+0");
                let mut parts = plus[1..].split(',');
                let start: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                let count: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
                line = start;
                if let Some(f) = &file {
                    let end = if count == 0 { start } else { start + count - 1 };
                    map.hunks
                        .entry(f.clone())
                        .or_default()
                        .push((start.max(1), end.max(1)));
                }
                continue;
            }
            let Some(f) = &file else { continue };
            if raw.starts_with('+') {
                map.changed.entry(f.clone()).or_default().push(line);
                line += 1;
            } else if raw.starts_with('-') || raw.starts_with('\\') {
            } else {
                line += 1;
            }
        }
        map
    }

    /// Whether lines `start..=end` of `path`, head side, lie inside one of its hunks.
    pub fn covers(&self, path: &str, start: u32, end: u32) -> bool {
        self.hunks
            .get(path)
            .is_some_and(|h| h.iter().any(|(a, b)| *a <= start && end <= *b))
    }

    pub fn changed_lines(&self, path: &str) -> &[u32] {
        self.changed.get(path).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// A unified diff from `base` to `head` for one path.
pub fn unified(path: &str, base: Option<&str>, head: Option<&str>) -> String {
    let old = if base.is_some() {
        format!("a/{path}")
    } else {
        "/dev/null".into()
    };
    let new = if head.is_some() {
        format!("b/{path}")
    } else {
        "/dev/null".into()
    };
    let diff = similar::TextDiff::from_lines(base.unwrap_or(""), head.unwrap_or(""));
    format!(
        "diff --git a/{path} b/{path}\n{}",
        diff.unified_diff().context_radius(3).header(&old, &new)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_hunks_and_changed_lines() {
        let diff = unified(
            "a.rs",
            Some("1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n"),
            Some("1\n2\n3\n4\nX\n6\n7\n8\n9\n10\n"),
        );
        let map = DiffMap::parse(&diff);
        assert_eq!(map.changed_lines("a.rs"), &[5]);
        assert!(map.covers("a.rs", 5, 5));
        assert!(map.covers("a.rs", 2, 8));
        assert!(!map.covers("a.rs", 9, 10));
    }
}
