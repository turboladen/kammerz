//! The MCP endpoint: tools an assistant such as Claude Desktop uses to read and
//! record the film catalog.
//!
//! [`mount`] nests [`router`] at `/mcp`. The transport is streamable HTTP
//! without sessions, answering in plain JSON, so a server restart never
//! strands a client. Every request must carry the bearer token and a `Host`
//! header on the allowlist.

mod auth;
mod error;
mod handler;
mod normalize;
mod resolve;
mod schemas;
mod view;

use std::sync::Arc;

use axum::http::StatusCode;
use axum::{Router, middleware};
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager,
    tower::{StreamableHttpServerConfig, StreamableHttpService},
};
use sea_orm::DatabaseConnection;
use tower_http::limit::RequestBodyLimitLayer;

use crate::config::AppConfig;

// The largest legitimate tool call is a few kilobytes. `/mcp` is mounted
// outside the app's other layers, so it needs its own bound on what a request
// can make the server read.
const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024;

/// The MCP service behind the bearer-token check. Mount it outside the session
/// layer: it never reads or sets a cookie.
///
/// `token_hash` is the SHA-256 digest the presented token must verify against.
/// `extra_hosts` adds comma-separated `Host` values to rmcp's loopback
/// defaults. A request with any other `Host` gets 403. A request that
/// declares a body over 1 MiB gets 413. Both checks run only after the token has verified, so a
/// request without a valid token always gets 401.
pub fn router(db: DatabaseConnection, token_hash: String, extra_hosts: Option<&str>) -> Router {
    let defaults = StreamableHttpServerConfig::default();
    let allowed_hosts = merge_allowed_hosts(defaults.allowed_hosts.clone(), extra_hosts);
    // Without sessions there is nothing for a restart to lose, and a plain JSON
    // response suits the HTTP-only bridge Claude Desktop connects through.
    let config = defaults
        .with_allowed_hosts(allowed_hosts)
        .with_legacy_session_mode(false)
        .with_json_response(true);

    let service = StreamableHttpService::new(
        move || Ok(handler::KammerzMcp::new(db.clone())),
        // The constructor requires a session manager. Without sessions it holds
        // none, and it only answers that it has no event store.
        Arc::new(LocalSessionManager::default()),
        config,
    );

    // The token check wraps everything that can reach rmcp, so an
    // unauthenticated request learns nothing from the Host check or the handler,
    // and only an authenticated one gets as far as the body limit.
    Router::new()
        .fallback_service(service)
        .layer(RequestBodyLimitLayer::new(MAX_REQUEST_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            Arc::<str>::from(token_hash),
            auth::require_mcp_token,
        ))
}

/// Nests [`router`] at `/mcp` when `config.mcp_token_hash` is set. Otherwise
/// `/mcp` and every path under it answer 404, whatever fallback `app` has.
pub fn mount(app: Router, db: &DatabaseConnection, config: &AppConfig) -> Router {
    match &config.mcp_token_hash {
        Some(hash) => app.nest(
            "/mcp",
            router(
                db.clone(),
                hash.clone(),
                config.mcp_allowed_hosts.as_deref(),
            ),
        ),
        // Without this route the app's page fallback would answer `/mcp` with
        // the web app and a 200, which reads as a working endpoint.
        None => app.nest(
            "/mcp",
            Router::new().fallback(|| async { StatusCode::NOT_FOUND }),
        ),
    }
}

/// Append the comma-separated hosts in `extra` to rmcp's own defaults. Blank
/// entries are skipped, and an entry without a port matches any port.
// The defaults are read from rmcp at runtime so that an rmcp upgrade which
// changes its loopback list is picked up here.
fn merge_allowed_hosts(defaults: Vec<String>, extra: Option<&str>) -> Vec<String> {
    let mut hosts = defaults;
    hosts.extend(
        // rmcp's host matching is what lets an entry without a port match any port.
        extra
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_string),
    );
    hosts
}

#[cfg(test)]
mod tests {
    use super::merge_allowed_hosts;

    #[test]
    fn merge_appends_listed_hosts_to_the_defaults() {
        let merged = merge_allowed_hosts(
            vec!["localhost".into()],
            Some("kammerz.local, 192.168.10.4:3002,, "),
        );
        assert_eq!(merged, ["localhost", "kammerz.local", "192.168.10.4:3002"]);
    }

    #[test]
    fn merge_without_a_list_keeps_the_defaults() {
        assert_eq!(
            merge_allowed_hosts(vec!["localhost".into()], None),
            ["localhost"]
        );
    }
}
