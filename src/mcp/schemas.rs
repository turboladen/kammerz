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
