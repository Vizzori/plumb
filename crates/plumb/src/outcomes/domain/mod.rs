//! How an outcome follows from facts (LEARN-OUTCOMES, Q7): touched when a later revision changed
//! the finding's lines, confirmed addressed when it was touched and the final revision's review
//! completed without it, dismissed when a maintainer or member rejected it, unanswered otherwise.

pub mod history;

use super::OutcomeKind;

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
    fn outcomes_follow_the_facts() {
        assert_eq!(derive(true, false, false), OutcomeKind::ConfirmedAddressed);
        assert_eq!(derive(true, false, true), OutcomeKind::ConfirmedAddressed);
        assert_eq!(derive(true, true, false), OutcomeKind::Touched);
        assert_eq!(derive(false, true, true), OutcomeKind::Dismissed);
        assert_eq!(derive(false, true, false), OutcomeKind::Unanswered);
        assert!(rejects("falsePositive") && !rejects("minor"));
    }
}
