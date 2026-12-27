//! Tool inputs. Every struct denies unknown fields, so a misspelled argument is
//! an error the model can correct, never a silently ignored one.

use schemars::JsonSchema;
use serde::Deserialize;

/// The input of a tool that takes no arguments.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct NoInput {}

/// The input of a tool that names one roll.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RollInput {
    /// The roll's label, such as `261221-1`. Case and surrounding spaces are ignored.
    pub roll: String,
}

/// The input of the `search` tool.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SearchInput {
    /// The text to look for in cameras, lenses, film stocks, rolls, shots and labs.
    pub query: String,
}

/// The input of the `log_shot` tool.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct LogShotArgs {
    /// The roll's label. Give this or `camera`, not both.
    pub roll: Option<String>,
    /// A camera name. Works only when exactly one roll in the shooting phase is loaded in it.
    pub camera: Option<String>,
    /// The number the frame counter shows after the shot, as the owner said it. Do not subtract one.
    pub counter_reading: Option<i32>,
    /// Set to true only after the owner confirms the frame the counter implies, when it differs
    /// from the next expected frame in either direction.
    #[serde(default)]
    pub confirm_gap: bool,
    /// A lens name. Leave it out to use the lens the roll's last shot used, else the roll's or camera's default.
    pub lens: Option<String>,
    /// The f-number, such as `2.8`.
    pub aperture: Option<String>,
    /// The shutter speed, such as `1/125` or `4`.
    pub shutter_speed: Option<String>,
    /// The date as `YYYY-MM-DD`. Leave it out for today.
    pub date: Option<String>,
    /// The time as 24-hour `HH:MM`.
    pub time: Option<String>,
    /// Where the shot was taken, in the owner's words.
    pub location: Option<String>,
    /// A note about the shot.
    pub notes: Option<String>,
}

/// The input of the `update_shot` tool.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UpdateShotArgs {
    /// The roll's label, such as `261221-1`.
    pub roll: String,
    /// The frame number the shot has now.
    pub frame: String,
    /// The frame number the shot should have. Another shot on the roll must not have it.
    pub new_frame: Option<String>,
    /// A lens name. It replaces the shot's lens.
    pub lens: Option<String>,
    /// The f-number, such as `8`.
    pub aperture: Option<String>,
    /// The shutter speed, such as `1/250` or `4`.
    pub shutter_speed: Option<String>,
    /// The date as `YYYY-MM-DD`.
    pub date: Option<String>,
    /// The time as 24-hour `HH:MM`.
    pub time: Option<String>,
    /// Where the shot was taken. It replaces the stored location.
    pub location: Option<String>,
    /// A note about the shot. It replaces the stored note.
    pub notes: Option<String>,
}

/// The input of the `load_roll` tool.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct LoadRollArgs {
    /// The camera the roll goes into, by name.
    pub camera: String,
    /// The film stock, by name, such as `Kodak Portra 400`. Add the format
    /// (`135`, `120`, `4x5`) when the stock exists in more than one. The full
    /// label from the app, `Kodak Portra 400 (135, ISO 400)`, also works.
    pub film_stock: String,
    /// A lens name. Leave it out for the camera's fixed lens, else its default lens.
    pub lens: Option<String>,
    /// The date the roll was loaded as `YYYY-MM-DD`. Leave it out for today.
    pub date: Option<String>,
    /// The roll's label. Leave it out for the next suggested label.
    pub label: Option<String>,
    /// The number of frames. Leave it out to use the film stock's exposure count.
    pub frame_count: Option<i32>,
    /// A note about the roll.
    pub notes: Option<String>,
}

/// The input of the `finish_roll` tool.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct FinishRollArgs {
    /// The roll's label, such as `261221-1`.
    pub roll: String,
    /// The date the last frame was shot as `YYYY-MM-DD`. Leave it out for today.
    pub date: Option<String>,
}

/// Whether a step of the lifecycle began or ended.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Event {
    Started,
    Completed,
}

/// The input of the `record_scan` and `record_post_processing` tools.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecordEventArgs {
    /// The roll's label, such as `261221-1`.
    pub roll: String,
    /// `started` when the work began, `completed` when it finished.
    pub event: Event,
    /// The date as `YYYY-MM-DD`. Leave it out for today.
    pub date: Option<String>,
}

/// The input of the `archive_roll` tool.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArchiveRollArgs {
    /// The roll's label, such as `261221-1`.
    pub roll: String,
    /// The date as `YYYY-MM-DD`. Leave it out for today.
    pub date: Option<String>,
    /// Where the roll is stored, such as `Binder 3`. A location that differs
    /// from the one already recorded is refused.
    pub location: Option<String>,
}

/// The input of the `drop_off_at_lab` tool.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DropOffArgs {
    /// The roll's label, such as `261221-1`.
    pub roll: String,
    /// The lab's name, such as `Horn Photo`.
    pub lab: String,
    /// The drop-off date as `YYYY-MM-DD`. Leave it out for today.
    pub date: Option<String>,
    /// When the lab expects the negatives to be ready, as `YYYY-MM-DD`.
    pub expected_ready: Option<String>,
}

/// The input of the `record_lab_return` tool.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct LabReturnArgs {
    /// The roll's label, such as `261221-1`.
    pub roll: String,
    /// The date the lab returned the roll as `YYYY-MM-DD`. Leave it out to keep the recorded
    /// return date, or to record today when none is recorded.
    pub date: Option<String>,
    /// What the lab charged.
    pub cost: Option<f64>,
    /// The date the negatives were picked up, as `YYYY-MM-DD`.
    pub negatives_picked_up: Option<String>,
}
