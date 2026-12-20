//! Spans of days a caller or a configuration chooses.

use chrono::Duration;

/// `count` days, held to what a calendar can be moved by: anything past a century is for ever.
pub fn days(count: i64) -> Duration {
    Duration::days(count.clamp(0, 36_500))
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;

    #[test]
    fn no_count_of_days_leaves_the_calendar() {
        for count in [i64::MIN, -1, 0, 90, i64::MAX] {
            let _ = Utc::now() - days(count);
            let _ = Utc::now() + days(count);
        }
        assert_eq!(days(90), Duration::days(90));
    }
}
