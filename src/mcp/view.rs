//! The shapes tools answer with.

use chrono::NaiveDate;
use serde::Serialize;

/// A date with its full English weekday name, so the model never works the
/// weekday out itself.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Day {
    /// The date as `YYYY-MM-DD`.
    pub date: String,
    /// The weekday, such as `Monday`.
    pub weekday: String,
}

impl Day {
    /// The day for a `YYYY-MM-DD` string, or `None` when it does not parse.
    // The catalog tools call this on dates read from the database.
    #[allow(dead_code)]
    pub fn parse(date: &str) -> Option<Day> {
        NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .ok()
            .map(Day::from)
    }
}

impl From<NaiveDate> for Day {
    fn from(date: NaiveDate) -> Self {
        Day {
            date: date.format("%Y-%m-%d").to_string(),
            weekday: date.format("%A").to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Day;

    #[test]
    fn parse_names_the_weekday() {
        assert_eq!(
            Day::parse("2026-12-21"),
            Some(Day {
                date: "2026-12-21".to_string(),
                weekday: "Monday".to_string(),
            })
        );
    }

    #[test]
    fn parse_rejects_a_string_that_is_not_a_date() {
        assert_eq!(Day::parse("2026-13-01"), None);
        assert_eq!(Day::parse("yesterday"), None);
    }
}
