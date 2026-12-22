//! Input bodies for creating and updating a shot.

use serde::Deserialize;

use crate::patch::double_option;

/// The fields accepted when logging a shot.
#[derive(Debug, Deserialize)]
pub struct CreateShot {
    pub roll_id: i32,
    pub frame_number: String,
    pub aperture: Option<String>,
    pub shutter_speed: Option<String>,
    pub date: Option<String>,
    pub time: Option<String>,
    pub location: Option<String>,
    pub gps_lat: Option<f64>,
    pub gps_lon: Option<f64>,
    pub notes: Option<String>,
    pub lens_ids: Option<Vec<i32>>,
}

/// A partial update to a shot. An absent field is left untouched; a nullable
/// field given as `null` is cleared. A given `lens_ids` replaces the shot's
/// lens links.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UpdateShot {
    pub frame_number: Option<String>,
    #[serde(deserialize_with = "double_option")]
    pub aperture: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub shutter_speed: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub date: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub time: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub location: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub gps_lat: Option<Option<f64>>,
    #[serde(deserialize_with = "double_option")]
    pub gps_lon: Option<Option<f64>>,
    #[serde(deserialize_with = "double_option")]
    pub notes: Option<Option<String>>,
    pub lens_ids: Option<Vec<i32>>,
}

/// A correction to a shot that is already logged, found by its frame. Every
/// field is optional: a given field replaces the stored value, an omitted field
/// leaves it alone, and no field can be cleared. A field given as an empty or
/// whitespace-only string counts as omitted.
#[derive(Debug, Default)]
pub struct ShotCorrection {
    /// The frame number the shot should have afterwards.
    pub new_frame: Option<String>,
    /// The lens the shot should have afterwards. It replaces every lens link.
    pub lens_id: Option<i32>,
    pub aperture: Option<String>,
    pub shutter_speed: Option<String>,
    pub date: Option<String>,
    pub time: Option<String>,
    pub location: Option<String>,
    pub notes: Option<String>,
}
