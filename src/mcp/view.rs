//! The shapes tools answer with.

use std::collections::HashMap;

use chrono::NaiveDate;
use kammerz_core::display::{camera_labels, lens_labels};
use kammerz_core::error::DomainResult;
use kammerz_core::services::{
    camera_service::CameraService, lens_service::LensService, roll_service::RollWithDetails,
    shot_service::ShotService,
};
use sea_orm::DatabaseConnection;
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
    pub fn parse(date: &str) -> Option<Day> {
        NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .ok()
            .map(Day::from)
    }
}

/// The day for an optional stored date string. A value that is not a date reads
/// as absent.
pub(crate) fn day_opt(date: Option<&str>) -> Option<Day> {
    date.and_then(Day::parse)
}

/// What a roll summary needs to name the records a roll points at: the
/// disambiguated camera and lens labels, and the last frame of each roll.
pub(crate) struct Labels {
    cameras: HashMap<i32, String>,
    lenses: HashMap<i32, String>,
    last_frames: HashMap<i32, String>,
}

impl Labels {
    /// Loads the labels of every camera and lens, and every roll's last frame.
    pub async fn load(db: &DatabaseConnection) -> DomainResult<Labels> {
        Ok(Labels {
            cameras: camera_labels(&CameraService::list_all(db).await?),
            lenses: lens_labels(&LensService::list_all(db).await?),
            last_frames: ShotService::last_frame_by_roll(db).await?,
        })
    }

    pub fn camera(&self, id: i32) -> Option<String> {
        self.cameras.get(&id).cloned()
    }

    pub fn lens(&self, id: i32) -> Option<String> {
        self.lenses.get(&id).cloned()
    }
}

/// A roll as the read tools show it.
#[derive(Debug, Serialize)]
pub(crate) struct RollSummary {
    /// The roll's label, such as `2026-014`.
    pub roll: String,
    pub camera: Option<String>,
    pub film_stock: Option<String>,
    pub default_lens: Option<String>,
    pub badge: String,
    pub group_key: i32,
    pub done: bool,
    pub shot_count: i64,
    /// The frame number of the highest-numbered shot, if the roll has shots.
    pub last_frame: Option<String>,
    pub loaded: Option<Day>,
    pub finished: Option<Day>,
}

impl RollSummary {
    pub fn from_details(roll: &RollWithDetails, labels: &Labels) -> RollSummary {
        let activity = roll.activity();
        RollSummary {
            roll: roll.roll_id.clone(),
            camera: roll.camera_id.and_then(|id| labels.camera(id)),
            film_stock: roll.film_stock_brand.as_ref().map(|brand| {
                format!("{brand} {}", roll.film_stock_name.as_deref().unwrap_or(""))
                    .trim()
                    .to_string()
            }),
            default_lens: roll.lens_id.and_then(|id| labels.lens(id)),
            badge: activity.badge,
            group_key: activity.group_key,
            done: activity.done,
            shot_count: roll.shot_count,
            last_frame: labels.last_frames.get(&roll.id).cloned(),
            loaded: day_opt(roll.date_loaded.as_deref()),
            finished: day_opt(roll.date_finished.as_deref()),
        }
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
