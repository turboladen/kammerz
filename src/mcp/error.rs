//! How a domain error reaches an MCP client.

use kammerz_core::error::DomainError;
use rmcp::{
    ErrorData as McpError,
    model::{CallToolResult, ContentBlock},
};

/// Report a domain error from a tool.
///
/// `Validation` and `NotFound` become a tool-level error result whose text is
/// the error's message, so the model can read it and correct its call.
/// `Database` is logged and becomes an opaque JSON-RPC internal error.
// Most clients show a protocol-level error as a generic failure and drop its
// message, which is why a refusal the model should read is a tool result.
pub(crate) fn to_mcp(err: DomainError) -> Result<CallToolResult, McpError> {
    match err {
        DomainError::Validation(message) | DomainError::NotFound(message) => {
            Ok(tool_error(message))
        }
        DomainError::Database(err) => {
            tracing::error!(%err, "MCP tool: database error");
            Err(McpError::internal_error("internal error", None))
        }
    }
}

/// A tool-level error result carrying `message` for the model to read.
pub(crate) fn tool_error(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::ErrorCode;

    fn text_of(result: &CallToolResult) -> &str {
        &result.content[0].as_text().unwrap().text
    }

    #[test]
    fn a_validation_error_reaches_the_model_with_its_message() {
        let result = to_mcp(DomainError::Validation("aperture must be bare".into())).unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(text_of(&result), "aperture must be bare");
    }

    #[test]
    fn a_not_found_error_reaches_the_model_with_its_message() {
        let result = to_mcp(DomainError::NotFound("roll 7 not found".into())).unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(text_of(&result), "roll 7 not found");
    }

    #[test]
    fn a_database_error_is_opaque() {
        let err = to_mcp(DomainError::Database(sea_orm::DbErr::Custom(
            "disk I/O error at /opt/kammerz/data".into(),
        )))
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::INTERNAL_ERROR);
        assert_eq!(err.message, "internal error");
        assert!(err.data.is_none());
    }
}
