// These tests drive the MCP endpoint at the wire level: real JSON-RPC through
// the production router, sent with `tower::ServiceExt::oneshot`.

mod common;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::Local;
use serde_json::{Value, json};
use tower::ServiceExt;

use common::{TEST_MCP_TOKEN, mcp_app, mcp_app_with_hosts, mcp_call};
use kammerz::config::AppConfig;

// The tool list is pinned so that adding or renaming a tool is a deliberate
// edit here as well.
const EXPECTED_TOOLS: &[&str] = &["server_info"];

struct Sent {
    status: StatusCode,
    body: String,
}

// The request carries a `Content-Length`, as an HTTP client sending a JSON
// body does.
async fn send(
    app: &Router,
    uri: &str,
    host: &str,
    authorization: Option<&str>,
    body: Value,
) -> Sent {
    let body = body.to_string();
    let mut request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", host)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("content-length", body.len());
    if let Some(value) = authorization {
        request = request.header("authorization", value);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    Sent {
        status,
        body: String::from_utf8(bytes.to_vec()).unwrap(),
    }
}

fn tools_list() -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} })
}

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

#[tokio::test]
async fn tools_list_matches_expected_tools() {
    let (app, _db) = mcp_app(TEST_MCP_TOKEN).await;
    let sent = send(
        &app,
        "/mcp",
        "localhost",
        Some(&bearer(TEST_MCP_TOKEN)),
        tools_list(),
    )
    .await;
    assert_eq!(sent.status, StatusCode::OK, "{}", sent.body);
    let response: Value = serde_json::from_str(&sent.body).unwrap();
    let mut names: Vec<&str> = response["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("no tools in {response}"))
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    let mut expected = EXPECTED_TOOLS.to_vec();
    expected.sort_unstable();
    assert_eq!(names, expected);
}

#[tokio::test]
async fn a_request_without_a_token_is_401() {
    let (app, _db) = mcp_app(TEST_MCP_TOKEN).await;
    let sent = send(&app, "/mcp", "localhost", None, tools_list()).await;
    assert_eq!(sent.status, StatusCode::UNAUTHORIZED);
    let body: Value = serde_json::from_str(&sent.body).unwrap();
    assert!(body["error"].is_string(), "{body}");
}

#[tokio::test]
async fn a_request_with_a_wrong_token_is_401() {
    let (app, _db) = mcp_app(TEST_MCP_TOKEN).await;
    // A well-formed token, so the refusal comes from the digest comparison.
    let wrong = kammerz::auth::mcp_token::generate();
    assert_eq!(wrong.len(), TEST_MCP_TOKEN.len());
    assert_ne!(wrong, TEST_MCP_TOKEN);
    let sent = send(
        &app,
        "/mcp",
        "localhost",
        Some(&bearer(&wrong)),
        tools_list(),
    )
    .await;
    assert_eq!(sent.status, StatusCode::UNAUTHORIZED);
    let body: Value = serde_json::from_str(&sent.body).unwrap();
    assert!(body["error"].is_string(), "{body}");
}

#[tokio::test]
async fn a_token_in_the_query_string_is_401() {
    let (app, _db) = mcp_app(TEST_MCP_TOKEN).await;
    for param in ["token", "access_token"] {
        let uri = format!("/mcp?{param}={TEST_MCP_TOKEN}");
        let sent = send(&app, &uri, "localhost", None, tools_list()).await;
        assert_eq!(sent.status, StatusCode::UNAUTHORIZED, "?{param}=");
    }
}

#[tokio::test]
async fn a_request_with_an_unlisted_host_is_403() {
    let (app, _db) = mcp_app(TEST_MCP_TOKEN).await;
    let sent = send(
        &app,
        "/mcp",
        "evil.example",
        Some(&bearer(TEST_MCP_TOKEN)),
        tools_list(),
    )
    .await;
    assert_eq!(sent.status, StatusCode::FORBIDDEN, "{}", sent.body);
}

// The token check runs before rmcp's Host check, so a caller without a token
// learns nothing about the host policy.
#[tokio::test]
async fn an_unauthenticated_request_with_an_unlisted_host_is_401() {
    let (app, _db) = mcp_app(TEST_MCP_TOKEN).await;
    let sent = send(&app, "/mcp", "evil.example", None, tools_list()).await;
    assert_eq!(sent.status, StatusCode::UNAUTHORIZED, "{}", sent.body);
}

#[tokio::test]
async fn an_oversized_request_body_is_413() {
    let (app, _db) = mcp_app(TEST_MCP_TOKEN).await;
    let padding = "x".repeat(1024 * 1024 + 1);
    let call = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "server_info", "arguments": {}, "padding": padding }
    });
    let sent = send(
        &app,
        "/mcp",
        "localhost",
        Some(&bearer(TEST_MCP_TOKEN)),
        call,
    )
    .await;
    assert_eq!(sent.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn an_extra_allowed_host_is_accepted() {
    let (app, _db) = mcp_app_with_hosts(TEST_MCP_TOKEN, Some("kammerz.local")).await;
    let sent = send(
        &app,
        "/mcp",
        "kammerz.local",
        Some(&bearer(TEST_MCP_TOKEN)),
        tools_list(),
    )
    .await;
    assert_eq!(sent.status, StatusCode::OK, "{}", sent.body);
}

#[tokio::test]
async fn mcp_is_absent_without_a_token_hash() {
    let db = kammerz_core::db::init("sqlite::memory:").await.unwrap();
    let config = AppConfig {
        mcp_token_hash: None,
        ..AppConfig::default()
    };
    let app = kammerz::mcp::mount(Router::new(), &db, &config);
    let sent = send(
        &app,
        "/mcp",
        "localhost",
        Some(&bearer(TEST_MCP_TOKEN)),
        tools_list(),
    )
    .await;
    assert_eq!(sent.status, StatusCode::NOT_FOUND);
}

// The server mounts `/mcp` on an app that already has a catch-all fallback for
// the SPA. The nested service must still receive `/mcp` requests.
#[tokio::test]
async fn mount_routes_mcp_ahead_of_the_app_fallback() {
    let db = kammerz_core::db::init("sqlite::memory:").await.unwrap();
    let config = AppConfig {
        mcp_token_hash: Some(common::test_mcp_token_hash()),
        ..AppConfig::default()
    };
    let app = Router::new().fallback(|| async { (StatusCode::IM_A_TEAPOT, "spa") });
    let app = kammerz::mcp::mount(app, &db, &config);

    let sent = send(&app, "/mcp", "localhost", None, tools_list()).await;
    assert_eq!(sent.status, StatusCode::UNAUTHORIZED);
    let sent = send(
        &app,
        "/mcp",
        "localhost",
        Some(&bearer(TEST_MCP_TOKEN)),
        tools_list(),
    )
    .await;
    assert_eq!(sent.status, StatusCode::OK, "{}", sent.body);
}

#[tokio::test]
async fn server_info_reports_today_with_its_weekday() {
    let (app, _db) = mcp_app(TEST_MCP_TOKEN).await;
    let info = mcp_call(&app, TEST_MCP_TOKEN, "server_info", json!({})).await;
    let today = Local::now().date_naive();
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(info["today"]["date"], today.format("%Y-%m-%d").to_string());
    assert_eq!(info["today"]["weekday"], today.format("%A").to_string());
}

#[tokio::test]
async fn server_info_refuses_an_unknown_argument() {
    let (app, _db) = mcp_app(TEST_MCP_TOKEN).await;
    let message =
        common::mcp_call_err(&app, TEST_MCP_TOKEN, "server_info", json!({ "bogus": 1 })).await;
    assert!(message.contains("server_info"), "{message}");
    assert!(message.contains("bogus"), "{message}");
}
