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
    /// The roll's label, such as `2026-014`. Case and surrounding spaces are ignored.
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
    /// Set to true only after the owner confirms skipping ahead of the next expected frame.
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
    pub location: Option<String>,
    pub notes: Option<String>,
}
