//! The tool that describes the server itself.

use rmcp::{ErrorData as McpError, model::CallToolResult, tool, tool_router};
use serde_json::json;

use super::{KammerzMcp, Parameters, domain_result, today};
use crate::mcp::{schemas::NoInput, view::Day};

#[tool_router(router = info_router, vis = "pub(super)")]
impl KammerzMcp {
    #[tool(
        name = "server_info",
        description = "Show the server version and today's date (YYYY-MM-DD) with its weekday. \
                       Use it to check that the connection works and to learn what an omitted \
                       date means.",
        annotations(read_only_hint = true)
    )]
    async fn server_info(&self, params: Parameters<NoInput>) -> Result<CallToolResult, McpError> {
        let NoInput {} = tool_input!(params, "server_info");
        domain_result(Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "today": Day::from(today()),
        })))
    }
}
