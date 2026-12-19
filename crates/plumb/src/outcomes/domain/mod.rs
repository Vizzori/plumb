//! How an outcome follows from facts (LEARN-OUTCOMES, Q7): touched when a later revision changed
//! the finding's lines, confirmed addressed when it was touched and the final revision's review no
//! longer produces it, dismissed when a maintainer or member rejected it, unanswered otherwise.

use super::OutcomeKind;

/// Whether `later` no longer holds lines `start..=end` of `original` exactly as they were.
pub fn touched(original: &str, start: u32, end: u32, later: Option<&str>) -> bool {
    let block: Vec<&str> = original
        .lines()
        .skip(start.saturating_sub(1) as usize)
        .take((end.saturating_sub(start) + 1) as usize)
        .collect();
    let Some(later) = later else { return true };
    if block.is_empty() {
        return false;
    }
    let lines: Vec<&str> = later.lines().collect();
    !lines.windows(block.len()).any(|w| w == block.as_slice())
}

/// The outcome the facts support.
pub fn derive(touched: bool, still_produced: bool, dismissed: bool) -> OutcomeKind {
    match (touched, still_produced, dismissed) {
        (true, false, _) => OutcomeKind::ConfirmedAddressed,
        (_, _, true) => OutcomeKind::Dismissed,
        (true, true, false) => OutcomeKind::Touched,
        _ => OutcomeKind::Unanswered,
    }
}

/// Reply classes that count towards withholding rules, and towards downgrading ones
/// (LEARN-REPLIES).
pub fn rejects(class: &str) -> bool {
    class == "falsePositive" || class == "convention"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touched_is_any_change_to_the_lines() {
        let original = "a\nb\nc\nd\n";
        assert!(!touched(original, 2, 3, Some("x\na\nb\nc\nd\n")));
        assert!(touched(original, 2, 3, Some("a\n  b\nc\nd\n")));
        assert!(touched(original, 2, 3, None));
    }

    #[test]
    fn outcomes_follow_the_facts() {
        assert_eq!(derive(true, false, false), OutcomeKind::ConfirmedAddressed);
        assert_eq!(derive(true, false, true), OutcomeKind::ConfirmedAddressed);
        assert_eq!(derive(true, true, false), OutcomeKind::Touched);
        assert_eq!(derive(false, true, true), OutcomeKind::Dismissed);
        assert_eq!(derive(false, true, false), OutcomeKind::Unanswered);
        assert!(rejects("falsePositive") && !rejects("minor"));
    }
}
