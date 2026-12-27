//! Input bodies for creating and updating a lab development record.

use serde::Deserialize;

use crate::patch::double_option;

/// The fields accepted when recording a lab development for a roll.
#[derive(Debug, Default, Deserialize)]
pub struct CreateLabDev {
    pub roll_id: i32,
    pub lab_id: Option<i32>,
    pub date_dropped_off: Option<String>,
    pub date_received: Option<String>,
    pub date_expected: Option<String>,
    pub cost: Option<f64>,
    pub notes: Option<String>,
}

/// A partial update to a lab development. An absent field is left untouched;
/// a nullable field given as `null` is cleared.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UpdateLabDev {
    #[serde(deserialize_with = "double_option")]
    pub lab_id: Option<Option<i32>>,
    #[serde(deserialize_with = "double_option")]
    pub date_dropped_off: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub date_received: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub date_expected: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub cost: Option<Option<f64>>,
    #[serde(deserialize_with = "double_option")]
    pub notes: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub date_negatives_picked_up: Option<Option<String>>,
    pub negatives_not_collecting: Option<bool>,
}
