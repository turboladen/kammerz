//! Shared test helpers for integration tests.
//!
//! `mod common;` is compiled independently into each test binary, so any helper
//! a given test file doesn't use shows as dead code there. Allow it module-wide.
#![allow(dead_code)]

use axum::body::Body;
use axum::http::Request;
use axum::response::Response;
use http_body_util::BodyExt;
use serde::Serialize;
use serde::de::DeserializeOwned;

use kammerz::AppState;
use kammerz::config::AppConfig;

/// Build an app in OPEN auth mode (no password) backed by a fresh in-memory DB.
/// In open mode `RequireAuth` passes without a session, so no session layer is needed.
pub async fn open_app() -> axum::Router {
    open_app_with_url("sqlite::memory:").await
}

/// Like [`open_app`] but against an explicit `DATABASE_URL`. Used by tests that
/// need a file-backed DB (e.g. the backup endpoint: through sqlx, `VACUUM INTO`
/// on an in-memory database silently produces no output file, whereas a real
/// deployment is always file-backed).
pub async fn open_app_with_url(db_url: &str) -> axum::Router {
    let db = kammerz_core::db::init(db_url).await.unwrap();
    let config = AppConfig {
        password_hash: None,
        ..AppConfig::default()
    };
    kammerz::routes::create_router(AppState {
        db,
        config,
        // The backup endpoint opens a separate snapshot connection to this URL
        // (kammerz-vlyu.16), so file-backed tests must carry the real path.
        db_url: db_url.to_string(),
    })
}

/// Like [`open_app`] but also returns the DB connection, for tests that must
/// seed state the API no longer allows (e.g. legacy rows that predate newer
/// invariants such as the lab/self dev mutual-exclusion guard).
pub async fn open_app_with_db() -> (axum::Router, sea_orm::DatabaseConnection) {
    let db = kammerz_core::db::init("sqlite::memory:").await.unwrap();
    let config = AppConfig {
        password_hash: None,
        ..AppConfig::default()
    };
    let app = kammerz::routes::create_router(AppState {
        db: db.clone(),
        config,
        // NOTE: the backup endpoint opens a SEPARATE connection to this URL
        // (kammerz-vlyu.16), and `sqlite::memory:` resolves to a fresh EMPTY DB —
        // not the served one. A `/api/backup` test must use `open_app_with_url`
        // with a file path (see tests/backup.rs), never this helper.
        db_url: "sqlite::memory:".to_string(),
    });
    (app, db)
}

/// Build an app with a single password configured, backed by a fresh in-memory
/// DB and a `tower-sessions` session layer (required because `RequireAuth`
/// consults the session when a password hash is set). `min_connections(1)` keeps
/// the in-memory session DB alive for the life of the pool.
pub async fn app_with_password(pw: &str) -> axum::Router {
    let db = kammerz_core::db::init("sqlite::memory:").await.unwrap();
    let config = AppConfig {
        password_hash: Some(kammerz::auth::password::hash_password(pw).unwrap()),
        ..AppConfig::default()
    };
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .min_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let store = tower_sessions_sqlx_store::SqliteStore::new(pool);
    store.migrate().await.unwrap();
    let layer = tower_sessions::SessionManagerLayer::new(store);
    kammerz::routes::create_router(AppState {
        db,
        config,
        // In-memory URL — not usable for a `/api/backup` test (see the note in
        // `open_app_with_db`).
        db_url: "sqlite::memory:".to_string(),
    })
    .layer(layer)
}

/// Build a GET request with an empty body.
pub fn get(path: &str) -> Request<Body> {
    Request::builder().uri(path).body(Body::empty()).unwrap()
}

/// Build a DELETE request (no body).
pub fn delete(path: &str) -> Request<Body> {
    Request::builder()
        .method("DELETE")
        .uri(path)
        .body(Body::empty())
        .unwrap()
}

/// Build a POST request with a JSON body.
pub fn post_json<T: Serialize>(path: &str, value: &T) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(value).unwrap()))
        .unwrap()
}

/// Build a PUT request with a JSON body.
pub fn put_json<T: Serialize>(path: &str, value: &T) -> Request<Body> {
    Request::builder()
        .method("PUT")
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(value).unwrap()))
        .unwrap()
}

/// Deserialize a response body as JSON.
pub async fn json_body<T: DeserializeOwned>(response: Response) -> T {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

/// The bearer token the MCP tests present.
pub const TEST_MCP_TOKEN: &str = "kammerz-test-mcp-token";

// argon2 is slow on purpose, so the test token is hashed once per test binary.
static TEST_MCP_TOKEN_HASH: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| kammerz::auth::mcp_token::hash(TEST_MCP_TOKEN).unwrap());

/// The argon2 hash of [`TEST_MCP_TOKEN`].
pub fn test_mcp_token_hash() -> String {
    TEST_MCP_TOKEN_HASH.clone()
}

/// The MCP router nested at `/mcp`, guarded by `token`, over a fresh in-memory
/// DB. Also returns the DB so a test can seed rows.
pub async fn mcp_app(token: &str) -> (axum::Router, sea_orm::DatabaseConnection) {
    mcp_app_with_hosts(token, None).await
}

/// Like [`mcp_app`], also accepting the comma-separated `extra_hosts`.
pub async fn mcp_app_with_hosts(
    token: &str,
    extra_hosts: Option<&str>,
) -> (axum::Router, sea_orm::DatabaseConnection) {
    let db = kammerz_core::db::init("sqlite::memory:").await.unwrap();
    let hash = if token == TEST_MCP_TOKEN {
        test_mcp_token_hash()
    } else {
        kammerz::auth::mcp_token::hash(token).unwrap()
    };
    let router =
        axum::Router::new().nest("/mcp", kammerz::mcp::router(db.clone(), hash, extra_hosts));
    (router, db)
}

// Sends a `tools/call` and returns whether the tool reported an error, and the
// text of its first content block.
async fn mcp_call_raw(
    app: &axum::Router,
    token: &str,
    tool: &str,
    args: serde_json::Value,
) -> (bool, String) {
    use tower::ServiceExt;

    let body = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": tool, "arguments": args }
    });
    let request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("host", "localhost")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    assert!(status.is_success(), "{tool}: HTTP {status}: {text}");
    let response: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{tool}: {e}: {text}"));
    let result = &response["result"];
    assert!(result.is_object(), "{tool}: no result in {response}");
    (
        result["isError"].as_bool().unwrap_or(false),
        result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    )
}

/// Calls an MCP tool that must succeed and returns its answer parsed as JSON.
pub async fn mcp_call(
    app: &axum::Router,
    token: &str,
    tool: &str,
    args: serde_json::Value,
) -> serde_json::Value {
    let (is_error, text) = mcp_call_raw(app, token, tool, args).await;
    assert!(!is_error, "{tool} reported an error: {text}");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{tool}: {e}: {text}"))
}

/// Calls an MCP tool that must refuse and returns the message it reported.
pub async fn mcp_call_err(
    app: &axum::Router,
    token: &str,
    tool: &str,
    args: serde_json::Value,
) -> String {
    let (is_error, text) = mcp_call_raw(app, token, tool, args).await;
    assert!(
        is_error,
        "{tool} succeeded where a refusal was expected: {text}"
    );
    text
}
