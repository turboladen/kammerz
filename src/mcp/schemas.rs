//! Tool inputs. Every struct denies unknown fields, so a misspelled argument is
//! an error the model can correct, never a silently ignored one.

use schemars::JsonSchema;
use serde::Deserialize;

/// The input of a tool that takes no arguments.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct NoInput {}
