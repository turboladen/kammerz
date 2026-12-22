//! The MCP tool handlers. A tool reads its arguments, calls a function in
//! `kammerz_core`, and serializes a view of the result. It holds no query and
//! no business rule of its own, so the MCP and REST surfaces cannot disagree
//! about what is allowed.
//!
//! Each area module defines its tools in its own `#[tool_router]` block, and
//! `TOOL_ROUTER` adds those routers together.

use std::sync::LazyLock;

use chrono::{Local, NaiveDate};
use kammerz_core::error::DomainResult;
use rmcp::{
    ErrorData as McpError, ServerHandler,
    handler::server::{common::FromContextPart, router::tool::ToolRouter, tool::ToolCallContext},
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    tool_handler,
};
use schemars::JsonSchema;
use sea_orm::DatabaseConnection;
use serde::{Serialize, de::DeserializeOwned};

use super::error::{to_mcp, tool_error};

/// Unwraps a tool's [`Parameters`], returning the tool-level error from the
/// enclosing tool when the arguments did not deserialize.
macro_rules! tool_input {
    ($params:expr, $name:literal) => {
        match $params.into_tool_input($name) {
            Ok(v) => v,
            Err(e) => return Ok(e),
        }
    };
}

mod info;
mod lab;
mod reads;
mod rolls;
mod shots;

#[derive(Clone)]
pub(crate) struct KammerzMcp {
    db: DatabaseConnection,
}

impl KammerzMcp {
    pub(crate) fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

/// Every tool the server offers, combined from the per-area routers.
// The router is built once: a fresh handler serves each request, and the
// `#[tool_handler]` expansion evaluates this expression on every call.
pub(crate) static TOOL_ROUTER: LazyLock<ToolRouter<KammerzMcp>> = LazyLock::new(|| {
    KammerzMcp::info_router()
        + KammerzMcp::reads_router()
        + KammerzMcp::shots_router()
        + KammerzMcp::rolls_router()
        + KammerzMcp::lab_router()
});

/// The server's local date, which is the one an omitted date stands for.
fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// What the server tells a client about itself when it connects.
pub(crate) const INSTRUCTIONS: &str = "\
Kammerz is a film photographer's catalog of cameras, lenses, film stocks, labs and rolls. \
You record what the owner reports.

Finding things
- Call `get_overview` before any write. It lists every roll that is not done and `today` with its weekday. \
`get_roll` shows one roll's shots and development record. `list_cameras`, `list_lenses`, \
`list_film_stocks`, `list_labs` and `search` check names. `server_info` checks the connection.
- Name a roll by its label. Name cameras, lenses, film stocks and labs as the owner says them. \
Never guess one. When a tool lists candidates, ask the owner which one is meant, then call again.

Dates
- Every date is YYYY-MM-DD. Work out \"tomorrow\" or \"in a week\" from `today` in \
`get_overview`, never from your own sense of the date, and say the weekday with a date.
- Leave a date out to mean today. Two exceptions: `update_shot` leaves an omitted field as it is, and \
`record_lab_return` keeps the return date already recorded, or records today when there is none. \
`expected_ready` is optional and stays unset when omitted; it is the date the lab promised.

Writing
- `log_shot`: give `roll`, or give `camera` instead (not both). A camera works only while exactly one \
roll in the shooting phase is loaded in it; otherwise the tool refuses. Pass `counter_reading` as the owner \
said it and never subtract one; the tool does. If the owner gave no reading, omit it and the next frame is \
used. Never invent a reading. When the tool refuses a mismatch, report both numbers it names, the frame \
the counter implies and the frame the catalog expects, and ask which is right. Pass `confirm_gap` only after \
the owner confirms the counter's frame.
- `load_roll`, `finish_roll`, `drop_off_at_lab`, `record_lab_return`, `record_scan`, \
`record_post_processing` and `archive_roll` record facts. `record_scan` and `record_post_processing` \
need `event`: `started` or `completed`. Ask if unclear.
- Write tools never replace a value that is already stored; they refuse. `finish_roll`, `record_lab_return`, \
`record_scan`, `record_post_processing` and `archive_roll` succeed on an identical repeat and reply \
`already_set: true`, which means nothing changed. `drop_off_at_lab` refuses a repeat, because a roll takes \
one lab record. `load_roll` makes a new roll on every call. After a doubtful reply from `load_roll`, call \
`get_overview` to see whether the roll exists before trying again.
- `update_shot` is the only tool that replaces a stored value. Confirm the change with the owner \
before you call it.
- A refusal means nothing was written. Report the reason; never retry with other values.
- After a write, tell the owner what the reply says was recorded: dates, frame, lens, the roll's badge.

Not available here
Deleting, clearing or correcting a roll's dates, self-development, and changes to gear or labs \
happen in the Kammerz app. Tell the owner.";

// The `#[tool_handler]` expansion generates async trait methods that contain no `.await`.
#[allow(clippy::unused_async_trait_impl)]
#[tool_handler(router = TOOL_ROUTER)]
impl ServerHandler for KammerzMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("kammerz", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

/// Serialize a domain result as the tool's answer, or report its error
/// through [`to_mcp`].
fn domain_result<T: Serialize>(result: DomainResult<T>) -> Result<CallToolResult, McpError> {
    match result {
        Ok(value) => {
            let json = serde_json::to_string_pretty(&value).map_err(|err| {
                tracing::error!(?err, "MCP tool: failed to serialize a result");
                McpError::internal_error("failed to serialize result", None)
            })?;
            Ok(CallToolResult::success(vec![ContentBlock::text(json)]))
        }
        Err(err) => to_mcp(err),
    }
}

/// A tool's arguments, deserialized into `T`. A failure to deserialize is kept
/// and surfaces from [`Parameters::into_tool_input`] as a tool-level error
/// that names the tool and the argument at fault.
// The `#[tool]` macro recognizes this wrapper by its name and advertises the
// schema of `T`, so a tool needs no `input_schema` attribute.
pub(crate) struct Parameters<T>(Result<T, String>);

impl<T> Parameters<T> {
    /// Unwrap into the deserialized value or a tool-level error naming the
    /// tool. Handlers call it through `tool_input!`.
    pub(crate) fn into_tool_input(self, tool_name: &'static str) -> Result<T, CallToolResult> {
        self.0
            .map_err(|e| tool_error(format!("{tool_name}: {e}. Check the tool's input schema.")))
    }
}

impl<T: JsonSchema> JsonSchema for Parameters<T> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        T::schema_name()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        // Claude Desktop hides the fields behind a `$ref` from the model and sends
        // such an object parameter as a JSON string, so subschemas are inlined
        // instead of collected under `$defs`.
        let mut settings = generator.settings().clone();
        settings.inline_subschemas = true;
        settings.meta_schema = None;
        settings.into_generator().root_schema_for::<T>()
    }
}

impl<S, T> FromContextPart<ToolCallContext<'_, S>> for Parameters<T>
where
    T: DeserializeOwned,
{
    fn from_context_part(context: &mut ToolCallContext<S>) -> Result<Self, McpError> {
        let arguments = context.arguments.take().unwrap_or_default();
        // The path names the argument at fault, which serde's own message for a
        // value of the wrong type leaves out.
        let parsed = serde_path_to_error::deserialize(serde_json::Value::Object(arguments))
            .map_err(|e| e.to_string());
        Ok(Self(parsed))
    }
}
