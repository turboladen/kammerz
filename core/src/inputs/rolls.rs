//! Input bodies for creating and updating a roll.

use entity::roll::PushPull;
use serde::Deserialize;

use crate::patch::double_option;

/// The fields accepted when creating a roll.
#[derive(Debug, Default, Deserialize)]
pub struct CreateRoll {
    pub roll_id: String,
    pub camera_id: Option<i32>,
    pub film_stock_id: Option<i32>,
    pub lens_id: Option<i32>,
    pub frame_count: Option<i32>,
    pub date_loaded: Option<String>,
    pub date_finished: Option<String>,
    pub scan_started: Option<String>,
    pub date_scanned: Option<String>,
    pub post_processing_started: Option<String>,
    pub date_post_processed: Option<String>,
    pub date_archived: Option<String>,
    pub archive_location: Option<String>,
    pub archive_na: Option<bool>,
    pub archive_na_reason: Option<String>,
    pub push_pull: Option<PushPull>,
    pub notes: Option<String>,
}

/// A partial update to a roll. An absent field is left untouched; a nullable
/// field given as `null` is cleared.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UpdateRoll {
    pub roll_id: Option<String>,
    #[serde(deserialize_with = "double_option")]
    pub camera_id: Option<Option<i32>>,
    #[serde(deserialize_with = "double_option")]
    pub film_stock_id: Option<Option<i32>>,
    #[serde(deserialize_with = "double_option")]
    pub lens_id: Option<Option<i32>>,
    #[serde(deserialize_with = "double_option")]
    pub frame_count: Option<Option<i32>>,
    #[serde(deserialize_with = "double_option")]
    pub date_loaded: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub date_finished: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub scan_started: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub date_scanned: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub post_processing_started: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub date_post_processed: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub date_archived: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub archive_location: Option<Option<String>>,
    pub archive_na: Option<bool>,
    #[serde(deserialize_with = "double_option")]
    pub archive_na_reason: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub push_pull: Option<Option<PushPull>>,
    #[serde(deserialize_with = "double_option")]
    pub notes: Option<Option<String>>,
}

/// What a caller knows when loading a roll into a camera.
///
/// An omitted label takes the next suggested one, an omitted date takes
/// today's date, and an omitted frame count takes the film stock's exposure
/// count when that is more than one. An omitted lens takes the camera's fixed
/// lens, else the camera's default lens.
#[derive(Debug, Default)]
pub struct LoadRoll {
    pub camera_id: i32,
    pub film_stock_id: i32,
    pub lens_id: Option<i32>,
    /// The date the roll was loaded, `YYYY-MM-DD`.
    pub date: Option<String>,
    pub label: Option<String>,
    pub frame_count: Option<i32>,
    pub notes: Option<String>,
}

/// A roll as [`RollService::load_roll`](crate::services::roll_service::RollService::load_roll)
/// stored it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedRoll {
    pub id: i32,
    pub label: String,
    /// The date loaded, `YYYY-MM-DD`.
    pub date: String,
    pub lens_id: Option<i32>,
    pub frame_count: Option<i32>,
}
