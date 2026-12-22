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
pub(crate) const INSTRUCTIONS: &str = "Kammerz MCP: a film photographer's catalog of cameras, lenses, film stocks and rolls. Call \
     `server_info` to learn the server version and today's date with its weekday. Every date is \
     YYYY-MM-DD; when you tell the user a date, say the weekday too.";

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
