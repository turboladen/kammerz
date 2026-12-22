//! Bearer-token authentication for the MCP endpoint.
//!
//! The presented token is never logged. A request without a valid token gets
//! 401 with a JSON body.

use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{HeaderValue, Request, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::json;

use crate::auth::mcp_token;

/// Admit a request only when it carries `Authorization: Bearer <token>` for a
/// token that verifies against `token_hash`.
pub(crate) async fn require_mcp_token(
    State(token_hash): State<Arc<str>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    // The token is accepted in this header only: a browser never attaches it on
    // its own, which is what keeps a cross-site page from driving the endpoint.
    let Some(token) = bearer_token(&req) else {
        return unauthorized("missing Authorization: Bearer <token>");
    };
    // argon2 is deliberately slow, so it runs off the async runtime.
    let token = token.to_string();
    let verified =
        tokio::task::spawn_blocking(move || mcp_token::verify(&token, &token_hash)).await;
    match verified {
        Ok(true) => next.run(req).await,
        Ok(false) => unauthorized("invalid token"),
        Err(err) => {
            tracing::error!(?err, "MCP token verification task failed");
            error_response(StatusCode::INTERNAL_SERVER_ERROR, "authentication failed")
        }
    }
}

fn bearer_token(req: &Request<Body>) -> Option<&str> {
    let value = req.headers().get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

fn unauthorized(message: &str) -> Response {
    error_response(StatusCode::UNAUTHORIZED, message)
}

fn error_response(status: StatusCode, message: &str) -> Response {
    let mut response = (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        json!({ "error": message }).to_string(),
    )
        .into_response();
    // The challenge tells a client which scheme to present. A bridge that gets
    // a 401 without one may go looking for an OAuth server this app lacks.
    if status == StatusCode::UNAUTHORIZED {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    response
}
