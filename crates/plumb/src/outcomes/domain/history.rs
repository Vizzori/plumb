//! What the reviewed revisions of a change say about one place in it, and whether a later one
//! changed that place (LEARN-OUTCOMES). Each revision's request has only the files that differ
//! from its base, so a file it leaves out is as that base has it.

use crate::shared::diff::Side;
use crate::shared::syntax::{enclosing_function, function_lines, function_named};

/// One side of a file: its text, that the side does not have the file, or that nobody knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Text {
    Known(String),
    Absent,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileTexts {
    pub path: String,
    pub previous_path: Option<String>,
    pub base: Text,
    pub head: Text,
}

/// A reviewed revision: the files that differ from its base.
#[derive(Debug, Clone, PartialEq)]
pub struct Revision {
    pub name: String,
    pub base: String,
    pub files: Vec<FileTexts>,
}

impl Revision {
    fn file(&self, path: &str) -> Option<&FileTexts> {
        self.files.iter().find(|f| f.path == path)
    }
}

/// Lines of one side of a file at one revision.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub path: String,
    pub side: Side,
    pub start: u32,
    pub end: u32,
}

/// The reviewed revisions of a change, oldest first.
#[derive(Debug, Clone, Default)]
pub struct History(pub Vec<Revision>);

impl History {
    /// The first revision after `seen`, up to `last`, that changed the lines `place` points at
    /// or the function around them.
    pub fn touched(&self, seen: &str, place: &Place, last: &str) -> Option<&str> {
        let at = |name: &str| self.0.iter().position(|r| r.name == name);
        let (seen, last) = (at(seen)?, at(last)?);
        let file = self.0[seen].file(&place.path)?;
        let mut path = place.path.clone();
        for revision in seen + 1..=last {
            if let Some(renamed) = self.0[revision]
                .files
                .iter()
                .find(|f| f.previous_path.as_ref() == Some(&path) && f.path != path)
            {
                path = renamed.path.clone();
            }
            if changed(file, place, &self.text(revision, &path)) {
                return Some(&self.0[revision].name);
            }
        }
        None
    }

    /// The text of `path` at a revision.
    fn text(&self, revision: usize, path: &str) -> Text {
        let this = &self.0[revision];
        if let Some(file) = this.file(path) {
            return file.head.clone();
        }
        if this
            .files
            .iter()
            .any(|f| f.previous_path.as_deref() == Some(path))
        {
            return Text::Absent;
        }
        // As its base has it: an earlier revision of this change, or the code it started from,
        // which any request that does have the file shows.
        let earlier = |name: &str| self.0[..revision].iter().position(|r| r.name == name);
        if let Some(base) = earlier(&this.base) {
            return self.text(base, path);
        }
        self.0
            .iter()
            .filter(|r| !self.0.iter().any(|other| other.name == r.base))
            .find_map(|r| r.file(path))
            .map_or(Text::Unknown, |f| f.base.clone())
    }
}

/// Whether `now` has the place changed, seen that `file` is how the finding's revision has it.
/// Nothing known is nothing changed.
fn changed(file: &FileTexts, place: &Place, now: &Text) -> bool {
    let now = match now {
        Text::Known(text) => Some(text.as_str()),
        Text::Absent => None,
        Text::Unknown => return false,
    };
    let lines = |text: &str, start: u32, end: u32| crate::shared::text::lines(text, start, end);
    match (place.side, &file.head, &file.base) {
        (Side::Head, Text::Known(seen), _) => {
            let Some(now) = now else { return true };
            let (from, to) = function_lines(seen, place.start).unwrap_or((place.start, place.end));
            let region = lines(seen, from.min(place.start), to.max(place.end));
            !holds(now, &region)
        }
        // The finding is about lines the change removed: they are back, or what is left of their
        // function changed.
        (Side::Base, head, Text::Known(removed)) => {
            let back = now.is_some_and(|now| holds(now, &lines(removed, place.start, place.end)));
            let rest = match (head, enclosing_function(removed, place.start)) {
                (Text::Known(head), Some((name, ..))) => {
                    function_named(head, &name).map(|(from, to)| lines(head, from, to))
                }
                _ => None,
            };
            back || rest.is_some_and(|rest| now.is_none_or(|now| !holds(now, &rest)))
        }
        _ => false,
    }
}

/// Whether `text` has the lines of `region` in one run, exactly as they are.
fn holds(text: &str, region: &str) -> bool {
    let region: Vec<&str> = region.lines().collect();
    let text: Vec<&str> = text.lines().collect();
    region.is_empty() || text.windows(region.len()).any(|w| w == region.as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str =
        "use x;\n\nfn f(i: usize) {\n    let a = i;\n    v[a]\n}\n\nfn g() {\n    1\n}\n";

    fn known(text: &str) -> Text {
        Text::Known(text.into())
    }

    fn file(path: &str, base: Text, head: Text) -> FileTexts {
        FileTexts {
            path: path.into(),
            previous_path: None,
            base,
            head,
        }
    }

    fn revision(name: &str, base: &str, files: Vec<FileTexts>) -> Revision {
        Revision {
            name: name.into(),
            base: base.into(),
            files,
        }
    }

    fn place(side: Side, line: u32) -> Place {
        Place {
            path: "a.rs".into(),
            side,
            start: line,
            end: line,
        }
    }

    /// Whether the second revision, as `files` against `base`, touches line 5 of the first.
    fn touches(base: &str, files: Vec<FileTexts>) -> bool {
        let history = History(vec![
            revision(
                "r1",
                "main",
                vec![file("a.rs", known("use x;\n"), known(ONE))],
            ),
            revision("r2", base, files),
        ]);
        history.touched("r1", &place(Side::Head, 5), "r2") == Some("r2")
    }

    #[test]
    fn touched_is_a_change_to_the_lines_or_their_function() {
        let head = |text: &str| vec![file("a.rs", known("use x;\n"), known(text))];
        assert!(!touches("main", head(ONE)));
        // Moved as a whole, or another function changed.
        assert!(!touches("main", head(&format!("// new\n{ONE}"))));
        assert!(!touches("main", head(&ONE.replace("    1\n", "    2\n"))));
        assert!(touches("main", head(&ONE.replace("v[a]", "v.get(a)"))));
        assert!(touches("main", head(&ONE.replace("    v[a]", "  v[a]"))));
        // The fix that leaves the line alone: a guard before it.
        assert!(touches(
            "main",
            head(&ONE.replace("let a = i;", "let a = i.min(v.len() - 1);"))
        ));
        assert!(touches(
            "main",
            vec![file("a.rs", known("use x;\n"), Text::Absent)]
        ));
        assert!(!touches(
            "main",
            vec![file("a.rs", known("use x;\n"), Text::Unknown)]
        ));
    }

    #[test]
    fn a_file_a_later_request_leaves_out_is_as_its_base_has_it() {
        let other = || vec![file("b.rs", Text::Absent, known("x\n"))];
        // Against the target branch, the change no longer touches the file: it was reverted.
        assert!(touches("main", other()));
        // Against the previous revision, it stayed as it was.
        assert!(!touches("r1", other()));
    }

    #[test]
    fn a_renamed_file_is_followed() {
        let renamed = |text: &str| {
            let mut file = file("b.rs", known("use x;\n"), known(text));
            file.previous_path = Some("a.rs".into());
            vec![file]
        };
        assert!(!touches("r1", renamed(ONE)));
        assert!(touches("r1", renamed(&ONE.replace("v[a]", "v.get(a)"))));
    }

    #[test]
    fn a_finding_on_removed_lines_is_touched_when_they_are_back_or_their_function_changed() {
        let before = "fn f(i: usize) {\n    check(i);\n    v[i]\n}\n";
        let after = "fn f(i: usize) {\n    v[i]\n}\n";
        let touches = |now: Text| {
            let history = History(vec![
                revision(
                    "r1",
                    "main",
                    vec![file("a.rs", known(before), known(after))],
                ),
                revision("r2", "r1", vec![file("a.rs", known(after), now)]),
            ]);
            history.touched("r1", &place(Side::Base, 2), "r2").is_some()
        };
        assert!(touches(known(before)));
        assert!(touches(known("fn f(i: usize) {\n    v.get(i)\n}\n")));
        assert!(!touches(known(&format!("{after}\nfn other() {{}}\n"))));
    }
}
