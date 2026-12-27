//! The shapes tools answer with.

use std::collections::HashMap;

use chrono::NaiveDate;
use kammerz_core::display::{camera_labels, film_stock_label_of, film_stock_name, lens_labels};
use kammerz_core::error::DomainResult;
use kammerz_core::services::{
    camera_service::CameraService, lens_service::LensService, roll_service::RollWithDetails,
    shot_service::ShotService,
};
use sea_orm::DatabaseConnection;
use serde::Serialize;
use serde_json::Value;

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

    /// Loads the labels of every camera and lens, without the last frames.
    /// A write tool's reply names records and shows no last frame.
    pub async fn names(db: &DatabaseConnection) -> DomainResult<Labels> {
        Ok(Labels {
            cameras: camera_labels(&CameraService::list_all(db).await?),
            lenses: lens_labels(&LensService::list_all(db).await?),
            last_frames: HashMap::new(),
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
    /// The roll's label, such as `261221-1`.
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
    pub scan_started: Option<Day>,
    pub scanned: Option<Day>,
    pub post_processing_started: Option<Day>,
    pub post_processed: Option<Day>,
    pub archived: Option<Day>,
    pub archive_location: Option<String>,
}

impl RollSummary {
    pub fn from_details(roll: &RollWithDetails, labels: &Labels) -> RollSummary {
        let activity = roll.activity();
        RollSummary {
            roll: roll.roll_id.clone(),
            camera: roll.camera_id.and_then(|id| labels.camera(id)),
            film_stock: roll.film_stock_brand.as_deref().map(|brand| {
                let name = roll.film_stock_name.as_deref().unwrap_or("");
                match &roll.film_stock_format {
                    Some(format) => film_stock_label_of(brand, name, format, roll.film_stock_iso),
                    None => film_stock_name(brand, name),
                }
            }),
            default_lens: roll.lens_id.and_then(|id| labels.lens(id)),
            badge: activity.badge,
            group_key: activity.group_key,
            done: activity.done,
            shot_count: roll.shot_count,
            last_frame: labels.last_frames.get(&roll.id).cloned(),
            loaded: day_opt(roll.date_loaded.as_deref()),
            finished: day_opt(roll.date_finished.as_deref()),
            scan_started: day_opt(roll.scan_started.as_deref()),
            scanned: day_opt(roll.date_scanned.as_deref()),
            post_processing_started: day_opt(roll.post_processing_started.as_deref()),
            post_processed: day_opt(roll.date_post_processed.as_deref()),
            archived: day_opt(roll.date_archived.as_deref()),
            archive_location: roll.archive_location.clone(),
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

/// Completes a write tool's reply with the roll's badge, read after the write.
/// When that read failed, the reply keeps what the write returned and says the
/// change was saved, as [`saved_reply`] does.
pub(crate) fn with_badge(mut reply: Value, badge: DomainResult<String>) -> Value {
    match badge {
        Ok(badge) => reply["badge"] = Value::String(badge),
        Err(error) => {
            tracing::warn!(%error, "a write was stored but its badge could not be read");
            reply["badge"] = Value::Null;
            reply["saved"] = Value::Bool(true);
            reply["note"] = Value::String(
                "The change was saved, but reading the roll back failed. Use get_roll to see it."
                    .to_string(),
            );
        }
    }
    reply
}

/// The reply of a write tool, given the outcome of reading the result back.
/// The write is already stored, so a failed read is not an error: the caller
/// is told the change was saved and to read the roll.
pub(crate) fn saved_reply(roll: &str, described: DomainResult<Value>) -> DomainResult<Value> {
    // An error here would invite a retry of a write that already happened.
    described.or_else(|error| {
        tracing::warn!(%error, roll, "a write was stored but could not be read back");
        Ok(serde_json::json!({
            "roll": roll,
            "saved": true,
            "note": "The change was saved, but reading it back failed. Use get_roll to see it.",
        }))
    })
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

    #[test]
    fn saved_reply_turns_a_failed_read_into_a_saved_note() {
        let ok = super::saved_reply("A-1", Ok(serde_json::json!({ "roll": "A-1" })));
        assert_eq!(ok.unwrap(), serde_json::json!({ "roll": "A-1" }));

        let failed = super::saved_reply(
            "A-1",
            Err(kammerz_core::error::DomainError::NotFound("gone".into())),
        )
        .unwrap();
        assert_eq!(failed["roll"], "A-1");
        assert_eq!(failed["saved"], true);
        assert!(failed["note"].as_str().unwrap().contains("get_roll"));
    }

    #[test]
    fn with_badge_keeps_the_reply_and_notes_a_failed_read() {
        let reply = serde_json::json!({ "roll": "A-1", "frame": "5" });
        let ok = super::with_badge(reply.clone(), Ok("Shooting".to_string()));
        assert_eq!(ok["badge"], "Shooting");
        assert!(ok.get("saved").is_none());

        let failed = super::with_badge(
            reply,
            Err(kammerz_core::error::DomainError::NotFound("gone".into())),
        );
        assert_eq!(failed["frame"], "5");
        assert_eq!(failed["badge"], serde_json::Value::Null);
        assert_eq!(failed["saved"], true);
        assert!(failed["note"].as_str().unwrap().contains("get_roll"));
    }
}
