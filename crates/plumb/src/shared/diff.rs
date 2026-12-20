//! Unified diffs: which lines of each file a diff shows on either side, and diffs between two
//! texts.

use std::collections::BTreeMap;

/// What one line of a diff is. Inside a hunk the header's line counts decide, never the line's
/// text: an added line that reads `++ /dev/null` is code, not a file header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Header,
    Hunk,
    Context,
    Added,
    Removed,
}

/// One line of a diff, with where it is. `old` and `new` are its 1-based line numbers before and
/// after the change; each counts only for the kinds that exist on that side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffLine<'a> {
    pub kind: LineKind,
    pub old_path: Option<&'a str>,
    pub new_path: Option<&'a str>,
    pub old: u32,
    pub new: u32,
    /// The line as the diff has it, with its prefix.
    pub raw: &'a str,
}

impl<'a> DiffLine<'a> {
    /// The line's text in the file it is from.
    pub fn text(&self) -> &'a str {
        match self.kind {
            LineKind::Header | LineKind::Hunk => self.raw,
            _ => self.raw.get(1..).unwrap_or(""),
        }
    }
}

/// `start,count` of one side of a hunk header; a missing count is 1.
fn range(part: &str) -> (u32, u32) {
    let mut numbers = part.split(',');
    let start = numbers.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let count = match numbers.next() {
        Some(text) => text.parse().unwrap_or(0),
        None => 1,
    };
    (start, count)
}

/// The old and new ranges of `@@ -a,b +c,d @@`, or none when the line is not a hunk header.
fn hunk_header(raw: &str) -> Option<((u32, u32), (u32, u32))> {
    let mut parts = raw.strip_prefix("@@ ")?.split_whitespace();
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    Some((range(old), range(new)))
}

fn header_path<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let path = text.trim();
    (path != "/dev/null").then(|| path.strip_prefix(prefix).unwrap_or(path))
}

/// Read a diff line by line.
pub fn read(diff: &str) -> Vec<DiffLine<'_>> {
    let mut out = Vec::new();
    let (mut old_path, mut new_path) = (None, None);
    let (mut old, mut new) = (0u32, 0u32);
    let (mut old_left, mut new_left) = (0u32, 0u32);
    for raw in diff.lines() {
        let mut line = DiffLine {
            kind: LineKind::Header,
            old_path,
            new_path,
            old,
            new,
            raw,
        };
        if old_left > 0 || new_left > 0 {
            let kind = match raw.as_bytes().first() {
                Some(b'+') if new_left > 0 => Some(LineKind::Added),
                Some(b'-') if old_left > 0 => Some(LineKind::Removed),
                // Some tools drop the single space of an empty context line.
                Some(b' ') | None => Some(LineKind::Context),
                Some(b'\\') => {
                    out.push(line);
                    continue;
                }
                _ => None,
            };
            if let Some(kind) = kind {
                line.kind = kind;
                if kind != LineKind::Added {
                    old = old.saturating_add(1);
                    old_left = old_left.saturating_sub(1);
                }
                if kind != LineKind::Removed {
                    new = new.saturating_add(1);
                    new_left = new_left.saturating_sub(1);
                }
                out.push(line);
                continue;
            }
            // The hunk is shorter than its header says; read on as headers.
            (old_left, new_left) = (0, 0);
        }
        if let Some((o, n)) = hunk_header(raw) {
            ((old, old_left), (new, new_left)) = (o, n);
            line.kind = LineKind::Hunk;
        } else if raw.starts_with("diff --git") {
            (old_path, new_path) = (None, None);
        } else if let Some(path) = raw.strip_prefix("--- ") {
            old_path = header_path(path, "a/");
        } else if let Some(path) = raw.strip_prefix("+++ ") {
            new_path = header_path(path, "b/");
        }
        line.old_path = old_path;
        line.new_path = new_path;
        (line.old, line.new) = (old, new);
        out.push(line);
    }
    out
}

/// Every line the diff adds, as text of the changed files.
pub fn added_text(diff: &str) -> String {
    read(diff)
        .iter()
        .filter(|l| l.kind == LineKind::Added)
        .map(|l| l.text())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The line ranges each file's hunks cover on one side, and the lines that exist only there.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DiffSide {
    pub hunks: BTreeMap<String, Vec<(u32, u32)>>,
    pub changed: BTreeMap<String, Vec<u32>>,
}

impl DiffSide {
    /// Whether lines `start..=end` of `path` lie inside one of its hunks.
    pub fn covers(&self, path: &str, start: u32, end: u32) -> bool {
        self.hunks
            .get(path)
            .is_some_and(|h| h.iter().any(|(a, b)| *a <= start && end <= *b))
    }

    pub fn changed_lines(&self, path: &str) -> &[u32] {
        self.changed.get(path).map(Vec::as_slice).unwrap_or(&[])
    }

    fn hunk(&mut self, path: &str, (start, count): (u32, u32)) {
        let end = start.saturating_add(count.saturating_sub(1));
        self.hunks
            .entry(path.to_string())
            .or_default()
            .push((start.max(1), end.max(1)));
    }

    fn line(&mut self, path: &str, line: u32) {
        self.changed.entry(path.to_string()).or_default().push(line);
    }
}

/// What a diff shows: the head side, and the base side for code the change removes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DiffMap {
    pub head: DiffSide,
    /// By the path before the change and, when the change renames the file, by the new one too.
    pub base: DiffSide,
}

impl DiffMap {
    pub fn side(&self, side: Side) -> &DiffSide {
        match side {
            Side::Head => &self.head,
            Side::Base => &self.base,
        }
    }

    pub fn parse(diff: &str) -> Self {
        let mut map = Self::default();
        for line in read(diff) {
            let renamed = line.new_path.filter(|n| Some(*n) != line.old_path);
            let base_paths = line
                .old_path
                .into_iter()
                .chain(renamed.filter(|_| line.old_path.is_some()));
            match line.kind {
                LineKind::Hunk => {
                    let Some((old, new)) = hunk_header(line.raw) else {
                        continue;
                    };
                    if let Some(path) = line.new_path {
                        map.head.hunk(path, new);
                    }
                    for path in base_paths {
                        map.base.hunk(path, old);
                    }
                }
                LineKind::Added => {
                    if let Some(path) = line.new_path {
                        map.head.line(path, line.new);
                    }
                }
                LineKind::Removed => {
                    for path in base_paths {
                        map.base.line(path, line.old);
                    }
                }
                LineKind::Header | LineKind::Context => {}
            }
        }
        map
    }
}

/// The head of `path`, from its base and the diff; none when the diff does not fit the base.
pub fn head_from_base(diff: &[DiffLine<'_>], path: &str, base: &str) -> Option<String> {
    let of_file: Vec<_> = diff.iter().filter(|l| l.new_path == Some(path)).collect();
    other_side(&of_file, base, LineKind::Removed)
}

/// The base of `path`, its path before the change, from its head and the diff.
pub fn base_from_head(diff: &[DiffLine<'_>], path: &str, head: &str) -> Option<String> {
    let of_file: Vec<_> = diff.iter().filter(|l| l.old_path == Some(path)).collect();
    other_side(&of_file, head, LineKind::Added)
}

/// Walk the hunks over the side at hand: its own lines, of kind `dropped`, go, and the other
/// side's come in. Without a hunk there is nothing to tell the sides apart by.
fn other_side(diff: &[&DiffLine<'_>], have: &str, dropped: LineKind) -> Option<String> {
    let have: Vec<&str> = have.lines().collect();
    let mut out: Vec<&str> = Vec::new();
    let mut at = 0;
    let mut hunks = 0;
    for line in diff {
        match line.kind {
            LineKind::Header => {}
            LineKind::Hunk => {
                let (old, new) = hunk_header(line.raw)?;
                let (start, count) = if dropped == LineKind::Removed {
                    old
                } else {
                    new
                };
                // A side without lines is named by the line before it.
                let until = (if count == 0 {
                    start
                } else {
                    start.checked_sub(1)?
                }) as usize;
                out.extend(have.get(at..until)?);
                at = until;
                hunks += 1;
            }
            kind if kind == dropped || kind == LineKind::Context => {
                if have.get(at) != Some(&line.text()) {
                    return None;
                }
                at += 1;
                if kind == LineKind::Context {
                    out.push(line.text());
                }
            }
            _ => out.push(line.text()),
        }
    }
    if hunks == 0 {
        return None;
    }
    out.extend(&have[at..]);
    Some(if out.is_empty() {
        String::new()
    } else {
        out.join("\n") + "\n"
    })
}

/// The side of a change a line is on: the code after it, or the code before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Head,
    Base,
}

impl Side {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Head => "head",
            Self::Base => "base",
        }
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
        for side in [&map.head, &map.base] {
            assert_eq!(side.changed_lines("a.rs"), &[5]);
            assert!(side.covers("a.rs", 5, 5));
            assert!(side.covers("a.rs", 2, 8));
            assert!(!side.covers("a.rs", 9, 10));
        }
    }

    #[test]
    fn a_line_that_looks_like_a_header_is_still_code() {
        // `++ /dev/null` added and `-- old` removed read as `+++ /dev/null` and `--- old`.
        let diff = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,2 +1,2 @@\n x\n--- old\n+++ /dev/null\n@@ -20,1 +20,2 @@\n y\n+late\n";
        let map = DiffMap::parse(diff);
        assert_eq!(map.head.changed_lines("a.rs"), &[2, 21]);
        assert_eq!(map.base.changed_lines("a.rs"), &[2]);
        assert!(map.head.covers("a.rs", 21, 21));
        assert_eq!(added_text(diff), "++ /dev/null\nlate");
    }

    #[test]
    fn a_deleted_file_has_only_a_base_side() {
        let diff = unified("gone.rs", Some("a\nb\n"), None);
        let map = DiffMap::parse(&diff);
        assert!(map.base.covers("gone.rs", 1, 2));
        assert_eq!(map.base.changed_lines("gone.rs"), &[1, 2]);
        assert!(map.head.hunks.is_empty());
    }

    #[test]
    fn a_renamed_file_is_found_by_either_path_before_the_change() {
        let diff = "diff --git a/old.rs b/new.rs\nrename from old.rs\nrename to new.rs\n--- a/old.rs\n+++ b/new.rs\n@@ -3,1 +3,1 @@\n-a\n+b\n";
        let map = DiffMap::parse(diff);
        assert!(map.base.covers("old.rs", 3, 3) && map.base.covers("new.rs", 3, 3));
        assert!(map.head.covers("new.rs", 3, 3) && !map.head.covers("old.rs", 3, 3));
    }

    #[test]
    fn absurd_headers_do_not_overflow() {
        let diff = "--- a/a.rs\n+++ b/a.rs\n@@ -4294967295,4294967295 +4294967295,3 @@\n x\n+y\n+z\n@@ nonsense @@\n+w\n";
        let map = DiffMap::parse(diff);
        assert!(map.head.covers("a.rs", u32::MAX, u32::MAX));
        assert_eq!(map.head.changed_lines("a.rs").len(), 2);
    }

    #[test]
    fn either_side_follows_from_the_other_and_the_diff() {
        let base: String = (1..=30).map(|n| format!("{n}\n")).collect();
        let head = base
            .replace("\n3\n", "\nthree\n")
            .replace("\n20\n", "\n")
            .replace("\n28\n", "\n28\nnew\n");
        let diff = unified("a.rs", Some(&base), Some(&head));
        let lines = read(&diff);
        assert_eq!(head_from_base(&lines, "a.rs", &base), Some(head.clone()));
        assert_eq!(base_from_head(&lines, "a.rs", &head), Some(base.clone()));
        assert_eq!(base_from_head(&lines, "a.rs", &base), None);
        assert_eq!(head_from_base(&lines, "b.rs", &base), None);
    }

    #[test]
    fn empty_context_lines_and_missing_newlines_keep_the_count() {
        let diff = "--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,4 @@\n a\n\n-b\n\\ No newline at end of file\n+c\n+d\n\\ No newline at end of file\n";
        let map = DiffMap::parse(diff);
        assert_eq!(map.head.changed_lines("a.rs"), &[3, 4]);
        assert_eq!(map.base.changed_lines("a.rs"), &[3]);
    }
}
