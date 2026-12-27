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
use kammerz_core::inputs::{CreateRoll, CreateShot};
use kammerz_core::services::{roll_service::RollService, shot_service::ShotService};
use sea_orm::{ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set};

// The tool list is pinned so that adding or renaming a tool is a deliberate
// edit here as well.
const EXPECTED_TOOLS: &[&str] = &[
    "archive_roll",
    "drop_off_at_lab",
    "finish_roll",
    "get_overview",
    "get_roll",
    "list_cameras",
    "list_film_stocks",
    "list_labs",
    "list_lenses",
    "load_roll",
    "log_shot",
    "record_lab_return",
    "record_post_processing",
    "record_scan",
    "search",
    "server_info",
    "update_shot",
];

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

const READ_TOOLS: &[&str] = &[
    "get_overview",
    "get_roll",
    "list_cameras",
    "list_film_stocks",
    "list_labs",
    "list_lenses",
    "search",
    "server_info",
];

#[tokio::test]
async fn tool_annotations_mark_only_update_shot_destructive() {
    let (app, _db) = mcp_app(TEST_MCP_TOKEN).await;
    let sent = send(
        &app,
        "/mcp",
        "localhost",
        Some(&bearer(TEST_MCP_TOKEN)),
        tools_list(),
    )
    .await;
    let response: Value = serde_json::from_str(&sent.body).unwrap();
    let tools = response["result"]["tools"].as_array().unwrap();
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let hints = &tool["annotations"];
        if READ_TOOLS.contains(&name) {
            assert_eq!(hints["readOnlyHint"], true, "{name}");
        } else {
            assert_ne!(hints["readOnlyHint"], true, "{name}");
            assert_eq!(hints["destructiveHint"], name == "update_shot", "{name}");
        }
    }
}

#[tokio::test]
async fn instructions_name_every_tool() {
    let (app, _db) = mcp_app(TEST_MCP_TOKEN).await;
    let initialize = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "0" }
        }
    });
    let sent = send(
        &app,
        "/mcp",
        "localhost",
        Some(&bearer(TEST_MCP_TOKEN)),
        initialize,
    )
    .await;
    assert_eq!(sent.status, StatusCode::OK, "{}", sent.body);
    let response: Value = serde_json::from_str(&sent.body).unwrap();
    let instructions = response["result"]["instructions"]
        .as_str()
        .unwrap_or_else(|| panic!("no instructions in {response}"));
    for tool in EXPECTED_TOOLS {
        assert!(
            instructions.contains(tool),
            "the instructions never mention `{tool}`"
        );
    }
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
    // The server's app has a catch-all fallback that serves the web app for
    // any page-like path. `/mcp` must not reach it.
    let app = Router::new().fallback(|| async { (StatusCode::OK, "spa") });
    let app = kammerz::mcp::mount(app, &db, &config);
    for path in ["/mcp", "/mcp/anything"] {
        let sent = send(
            &app,
            path,
            "localhost",
            Some(&bearer(TEST_MCP_TOKEN)),
            tools_list(),
        )
        .await;
        assert_eq!(sent.status, StatusCode::NOT_FOUND, "{path}");
    }
    let sent = send(&app, "/rolls", "localhost", None, tools_list()).await;
    assert_eq!(sent.status, StatusCode::OK);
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

// --- Read tools ---

async fn mount_id(db: &DatabaseConnection) -> i32 {
    entity::lens_mount::Entity::find()
        .one(db)
        .await
        .unwrap()
        .unwrap()
        .id
}

async fn new_camera(
    db: &DatabaseConnection,
    brand: &str,
    model: &str,
    serial: Option<&str>,
    created: &str,
) -> i32 {
    entity::camera::ActiveModel {
        brand: Set(brand.into()),
        model: Set(model.into()),
        format: Set(entity::camera::CameraFormat::ThirtyFiveMm),
        lens_mount_id: Set(mount_id(db).await),
        serial_number: Set(serial.map(Into::into)),
        created_at: Set(created.into()),
        updated_at: Set(created.into()),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
    .id
}

async fn new_roll(db: &DatabaseConnection, label: &str, loaded: Option<&str>) -> i32 {
    RollService::create_roll(
        db,
        CreateRoll {
            roll_id: label.into(),
            date_loaded: loaded.map(Into::into),
            ..Default::default()
        },
    )
    .await
    .unwrap()
}

async fn new_shot(db: &DatabaseConnection, roll: i32, frame: &str) -> i32 {
    ShotService::create_shot(
        db,
        CreateShot {
            roll_id: roll,
            frame_number: frame.into(),
            aperture: None,
            shutter_speed: None,
            date: None,
            time: None,
            location: None,
            gps_lat: None,
            gps_lon: None,
            notes: None,
            lens_ids: None,
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn get_overview_lists_only_rolls_that_are_not_done() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    new_roll(&db, "OPEN-1", Some("2026-12-01")).await;
    // Archived with no location is "archive N/A": every activity resolved.
    let done = new_roll(&db, "DONE-1", Some("2026-01-01")).await;
    new_shot(&db, done, "1").await;
    let patch = kammerz_core::inputs::UpdateRoll {
        date_finished: Some(Some("2026-01-02".into())),
        date_scanned: Some(Some("2026-01-03".into())),
        date_post_processed: Some(Some("2026-01-04".into())),
        archive_na: Some(true),
        ..Default::default()
    };
    RollService::update_roll(&db, done, patch).await.unwrap();
    kammerz_core::services::development_service::DevelopmentService::add_lab_dev(
        &db,
        kammerz_core::inputs::CreateLabDev {
            roll_id: done,
            date_received: Some("2026-01-02".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let overview = mcp_call(&app, TEST_MCP_TOKEN, "get_overview", json!({})).await;
    let labels: Vec<&str> = overview["rolls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["roll"].as_str().unwrap())
        .collect();
    assert!(labels.contains(&"OPEN-1"), "{overview}");
    assert!(!labels.contains(&"DONE-1"), "{overview}");
    assert_eq!(
        overview["today"]["date"],
        Local::now().date_naive().format("%Y-%m-%d").to_string()
    );
}

#[tokio::test]
async fn get_overview_reports_shot_count_and_last_frame() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let roll = new_roll(&db, "CNT-1", Some("2026-12-01")).await;
    for frame in ["10", "2", "9"] {
        new_shot(&db, roll, frame).await;
    }
    new_roll(&db, "CNT-2", Some("2026-12-02")).await;

    let overview = mcp_call(&app, TEST_MCP_TOKEN, "get_overview", json!({})).await;
    let rolls = overview["rolls"].as_array().unwrap();
    let find = |label: &str| rolls.iter().find(|r| r["roll"] == label).unwrap();
    assert_eq!(find("CNT-1")["shot_count"], 3);
    assert_eq!(find("CNT-1")["last_frame"], "10");
    assert_eq!(find("CNT-2")["shot_count"], 0);
    assert!(find("CNT-2")["last_frame"].is_null());
}

#[tokio::test]
async fn get_roll_unknown_label_writes_nothing_and_lists_open_rolls() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    new_roll(&db, "KNOWN-1", Some("2026-12-01")).await;
    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "get_roll",
        json!({ "roll": "missing" }),
    )
    .await;
    assert!(
        message.starts_with("No roll is labeled \"missing\". Rolls not yet done:"),
        "{message}"
    );
    assert!(message.contains("KNOWN-1"), "{message}");
}

#[tokio::test]
async fn get_roll_shows_dates_with_weekdays() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let roll = new_roll(&db, "DAY-1", Some("2026-12-21")).await;
    new_shot(&db, roll, "1").await;

    let detail = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "get_roll",
        json!({ "roll": " day-1 " }),
    )
    .await;
    assert_eq!(detail["roll"]["roll"], "DAY-1");
    assert_eq!(detail["roll"]["loaded"]["date"], "2026-12-21");
    assert_eq!(detail["roll"]["loaded"]["weekday"], "Monday");
    assert_eq!(detail["shots"][0]["frame"], "1");
    assert!(detail["development"].is_null());
}

#[tokio::test]
async fn list_cameras_disambiguates_duplicates() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    new_camera(&db, "Zeiss", "Ikon Dup", Some("A1"), "2026-01-01").await;
    new_camera(&db, "Zeiss", "Ikon Dup", None, "2026-01-02").await;

    let cameras = mcp_call(&app, TEST_MCP_TOKEN, "list_cameras", json!({})).await;
    let labels: Vec<&str> = cameras
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["label"].as_str().unwrap())
        .collect();
    assert!(labels.contains(&"Zeiss Ikon Dup (S/N A1)"), "{labels:?}");
    assert!(labels.contains(&"Zeiss Ikon Dup (Copy 1)"), "{labels:?}");
    assert_eq!(cameras[0]["sold"], false);
}

#[tokio::test]
async fn the_simple_lists_and_search_answer() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    new_roll(&db, "FIND-ME-1", Some("2026-12-01")).await;
    for tool in ["list_lenses", "list_film_stocks", "list_labs"] {
        let list = mcp_call(&app, TEST_MCP_TOKEN, tool, json!({})).await;
        assert!(list.is_array(), "{tool}: {list}");
    }
    let found = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "search",
        json!({ "query": "FIND-ME" }),
    )
    .await;
    assert_eq!(found["rolls"][0]["roll"], "FIND-ME-1");
    assert!(found["rolls"][0]["badge"].is_string());
}

#[tokio::test]
async fn get_overview_orders_by_phase_then_most_recent() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    // Creation order is the reverse of the expected order, so an unsorted list
    // (newest created first) cannot pass.
    let newer = new_roll(&db, "ORD-NEWER", Some("2026-12-02")).await;
    let older = new_roll(&db, "ORD-OLDER", Some("2026-12-01")).await;
    // A later phase: it has shots and a finish date.
    let later = new_roll(&db, "ORD-LATER", Some("2026-01-01")).await;
    new_shot(&db, later, "1").await;
    let patch = kammerz_core::inputs::UpdateRoll {
        date_finished: Some(Some("2026-01-02".into())),
        ..Default::default()
    };
    RollService::update_roll(&db, later, patch).await.unwrap();
    // Timestamps have one-second resolution, so set them explicitly. The list is
    // newest-created first, so creation times run opposite to the expected order.
    for (id, created, updated) in [
        (newer, "2026-12-01 10:00:00", "2026-12-11 10:00:00"),
        (older, "2026-12-02 10:00:00", "2026-12-10 10:00:00"),
        (later, "2026-12-03 10:00:00", "2026-12-12 10:00:00"),
    ] {
        entity::roll::ActiveModel {
            id: Set(id),
            created_at: Set(created.into()),
            updated_at: Set(updated.into()),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
    }

    let overview = mcp_call(&app, TEST_MCP_TOKEN, "get_overview", json!({})).await;
    let order: Vec<&str> = overview["rolls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["roll"].as_str().unwrap())
        .filter(|label| label.starts_with("ORD-"))
        .collect();
    assert_eq!(order, ["ORD-NEWER", "ORD-OLDER", "ORD-LATER"]);
    let keys: Vec<i64> = overview["rolls"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["roll"].as_str().unwrap().starts_with("ORD-"))
        .map(|r| r["group_key"].as_i64().unwrap())
        .collect();
    assert!(keys[0] == 0 && keys[1] == 0 && keys[2] > 0, "{keys:?}");
}

// --- log_shot ---

async fn new_roll_on(
    db: &DatabaseConnection,
    label: &str,
    camera: i32,
    loaded: &str,
    finished: Option<&str>,
) -> i32 {
    RollService::create_roll(
        db,
        CreateRoll {
            roll_id: label.into(),
            camera_id: Some(camera),
            date_loaded: Some(loaded.into()),
            date_finished: finished.map(Into::into),
            ..Default::default()
        },
    )
    .await
    .unwrap()
}

async fn shot_count(db: &DatabaseConnection, roll: i32) -> u64 {
    ShotService::count_for_roll(db, roll).await.unwrap()
}

#[tokio::test]
async fn log_shot_by_camera_finds_the_one_loaded_roll() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let other = new_camera(&db, "Canon", "AE-1", None, "2026-01-02").await;
    let loaded = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;
    let elsewhere = new_roll_on(&db, "B-2", other, "2026-12-01", None).await;

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "log_shot",
        json!({ "camera": "Nikon F3", "counter_reading": 1, "confirm_gap": true }),
    )
    .await;
    assert_eq!(reply["roll"], "A-1");
    assert_eq!(reply["frame"], "0");
    assert_eq!(shot_count(&db, loaded).await, 1);
    assert_eq!(shot_count(&db, elsewhere).await, 0);
}

#[tokio::test]
async fn log_shot_by_camera_with_no_loaded_roll_writes_nothing() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let finished = new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-11-20")).await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "log_shot",
        json!({ "camera": "Nikon F3" }),
    )
    .await;
    assert_eq!(
        message,
        "No roll in the shooting phase is loaded in Nikon F3."
    );
    assert_eq!(shot_count(&db, finished).await, 0);
}

#[tokio::test]
async fn log_shot_by_camera_with_two_loaded_rolls_lists_both() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let a = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;
    let b = new_roll_on(&db, "B-2", camera, "2026-12-02", None).await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "log_shot",
        json!({ "camera": "Nikon F3" }),
    )
    .await;
    assert_eq!(
        message,
        "Nikon F3 has more than one roll in the shooting phase: A-1, B-2. Say which."
    );
    assert_eq!(shot_count(&db, a).await + shot_count(&db, b).await, 0);
}

#[tokio::test]
async fn log_shot_needs_exactly_one_of_roll_and_camera() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;

    let both = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "log_shot",
        json!({ "roll": "A-1", "camera": "Nikon F3" }),
    )
    .await;
    assert_eq!(both, "Give roll or camera, not both.");
    let neither = common::mcp_call_err(&app, TEST_MCP_TOKEN, "log_shot", json!({})).await;
    assert_eq!(neither, "Give a roll or a camera.");
    assert_eq!(shot_count(&db, roll).await, 0);
}

#[tokio::test]
async fn log_shot_with_an_unknown_lens_writes_nothing() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "log_shot",
        json!({ "roll": "A-1", "lens": "Zeiss Otus" }),
    )
    .await;
    assert!(message.contains("No lens matches"), "{message}");
    assert_eq!(shot_count(&db, roll).await, 0);
}

#[tokio::test]
async fn log_shot_strips_f_slash_and_trailing_s() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;

    mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "log_shot",
        json!({ "roll": "A-1", "aperture": "f/2.8", "shutter_speed": "1/125s" }),
    )
    .await;
    let shots = ShotService::list_for_roll(&db, roll).await.unwrap();
    assert_eq!(shots.len(), 1);
    assert_eq!(shots[0].aperture.as_deref(), Some("2.8"));
    assert_eq!(shots[0].shutter_speed.as_deref(), Some("1/125"));
}

#[tokio::test]
async fn log_shot_rejects_an_unknown_argument() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "log_shot",
        json!({ "roll": "A-1", "frame_number": 5 }),
    )
    .await;
    assert!(message.contains("log_shot"), "{message}");
    assert!(message.contains("frame_number"), "{message}");
    assert_eq!(shot_count(&db, roll).await, 0);
}

#[tokio::test]
async fn log_shot_reply_carries_the_date_with_its_weekday_and_the_badge() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    // With no load date and no shots the roll has not started shooting, so the
    // first shot changes its badge.
    new_roll_on(&db, "A-1", camera, "", None).await;
    let before = mcp_call(&app, TEST_MCP_TOKEN, "get_roll", json!({ "roll": "A-1" })).await;

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "log_shot",
        json!({ "roll": "a-1", "date": "2026-12-21" }),
    )
    .await;
    assert_eq!(reply["date"]["date"], "2026-12-21");
    assert_eq!(reply["date"]["weekday"], "Monday");
    assert_eq!(reply["lens"], Value::Null);
    let detail = mcp_call(&app, TEST_MCP_TOKEN, "get_roll", json!({ "roll": "A-1" })).await;
    assert_eq!(reply["badge"], detail["roll"]["badge"]);
    assert_eq!(reply["badge"], "Shooting");
    assert_ne!(before["roll"]["badge"], "Shooting", "{before}");
}

#[tokio::test]
async fn get_roll_shows_the_archive_date_and_location() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;
    mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "archive_roll",
        json!({ "roll": "A-1", "date": "2026-12-07", "location": "Binder 3" }),
    )
    .await;

    let detail = mcp_call(&app, TEST_MCP_TOKEN, "get_roll", json!({ "roll": "A-1" })).await;
    assert_eq!(detail["roll"]["archived"]["date"], "2026-12-07");
    assert_eq!(detail["roll"]["archive_location"], "Binder 3");
    assert_eq!(detail["roll"]["finished"]["date"], "2026-12-01");
}

#[tokio::test]
async fn log_shot_takes_a_lens_by_label_and_stores_time_location_and_notes() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;
    entity::lens::ActiveModel {
        brand: Set("Nikkor".into()),
        model: Set(Some("50mm f/1.8".into())),
        lens_mount_id: Set(mount_id(&db).await),
        created_at: Set("2026-01-01".into()),
        updated_at: Set("2026-01-01".into()),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();
    let lenses = mcp_call(&app, TEST_MCP_TOKEN, "list_lenses", json!({})).await;
    let label = lenses[0]["label"].as_str().unwrap().to_string();

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "log_shot",
        json!({
            "roll": "A-1", "lens": label, "time": "14:05",
            "location": "Harbor", "notes": "Backlit"
        }),
    )
    .await;
    assert_eq!(reply["lens"], label.as_str());
    let shots = ShotService::list_for_roll(&db, roll).await.unwrap();
    assert_eq!(shots[0].time.as_deref(), Some("14:05"));
    assert_eq!(shots[0].location.as_deref(), Some("Harbor"));
    assert_eq!(shots[0].notes.as_deref(), Some("Backlit"));
}

// --- update_shot ---

async fn new_lens(db: &DatabaseConnection, brand: &str, model: &str) -> i32 {
    entity::lens::ActiveModel {
        brand: Set(brand.into()),
        model: Set(Some(model.into())),
        lens_mount_id: Set(mount_id(db).await),
        created_at: Set("2026-01-01".into()),
        updated_at: Set("2026-01-01".into()),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
    .id
}

async fn logged_shot(db: &DatabaseConnection, roll: i32, frame: &str) -> i32 {
    ShotService::create_shot(
        db,
        CreateShot {
            roll_id: roll,
            frame_number: frame.into(),
            aperture: Some("2.8".into()),
            shutter_speed: Some("1/125".into()),
            date: Some("2026-12-01".into()),
            time: Some("10:00".into()),
            location: Some("Harbor".into()),
            gps_lat: None,
            gps_lon: None,
            notes: Some("Backlit".into()),
            lens_ids: None,
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn update_shot_changes_only_the_given_fields() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;
    let id = logged_shot(&db, roll, "12").await;
    let lens = new_lens(&db, "Nikkor", "50mm f/1.8").await;
    ShotService::set_lenses_for_shot(&db, id, vec![lens])
        .await
        .unwrap();

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "update_shot",
        json!({ "roll": "a-1", "frame": "12", "aperture": "f/8", "shutter_speed": "1/250s" }),
    )
    .await;
    assert_eq!(reply["roll"], "A-1");
    assert_eq!(reply["frame"], "12");
    assert_eq!(reply["aperture"], "8");
    assert_eq!(reply["shutter_speed"], "1/250");
    assert_eq!(reply["date"]["date"], "2026-12-01");
    assert_eq!(reply["date"]["weekday"], "Tuesday");
    assert_eq!(reply["time"], "10:00");
    assert_eq!(reply["location"], "Harbor");
    assert_eq!(reply["notes"], "Backlit");
    assert!(reply["lens"].as_str().unwrap().contains("50mm"), "{reply}");
    assert_eq!(reply["changed"], json!(["aperture", "shutter_speed"]));
    assert_eq!(reply["badge"], "Shooting");

    let shot = ShotService::get_by_id(&db, id).await.unwrap().unwrap();
    assert_eq!(shot.aperture.as_deref(), Some("8"));
    assert_eq!(shot.shutter_speed.as_deref(), Some("1/250"));
    assert_eq!(shot.frame_number, "12");
    assert_eq!(shot.date.as_deref(), Some("2026-12-01"));
    assert_eq!(shot.time.as_deref(), Some("10:00"));
    assert_eq!(shot.location.as_deref(), Some("Harbor"));
    assert_eq!(shot.notes.as_deref(), Some("Backlit"));
    assert_eq!(
        ShotService::get_lenses_for_shot(&db, id).await.unwrap(),
        vec![lens]
    );
}

#[tokio::test]
async fn update_shot_replaces_the_lens() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;
    let id = logged_shot(&db, roll, "3").await;
    let old = new_lens(&db, "Nikkor", "50mm f/1.8").await;
    let new = new_lens(&db, "Zeta", "Unique 85").await;
    ShotService::set_lenses_for_shot(&db, id, vec![old])
        .await
        .unwrap();
    let lenses = mcp_call(&app, TEST_MCP_TOKEN, "list_lenses", json!({})).await;
    let label = lenses
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["label"].as_str().unwrap().contains("Unique 85"))
        .unwrap()["label"]
        .as_str()
        .unwrap()
        .to_string();

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "update_shot",
        json!({ "roll": "A-1", "frame": "3", "lens": label }),
    )
    .await;
    assert_eq!(reply["lens"], label.as_str());
    assert!(
        reply["changed"]
            .as_array()
            .unwrap()
            .contains(&json!("lens"))
    );
    assert_eq!(
        ShotService::get_lenses_for_shot(&db, id).await.unwrap(),
        vec![new]
    );
}

#[tokio::test]
async fn update_shot_unknown_frame_writes_nothing() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;
    let id = logged_shot(&db, roll, "1").await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "update_shot",
        json!({ "roll": "A-1", "frame": "9", "aperture": "8" }),
    )
    .await;
    assert_eq!(message, "Roll A-1 has no frame 9.");
    let shot = ShotService::get_by_id(&db, id).await.unwrap().unwrap();
    assert_eq!(shot.aperture.as_deref(), Some("2.8"));
}

#[tokio::test]
async fn update_shot_new_frame_collision_is_refused() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;
    let first = logged_shot(&db, roll, "1").await;
    logged_shot(&db, roll, "2").await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "update_shot",
        json!({ "roll": "A-1", "frame": "1", "new_frame": "2" }),
    )
    .await;
    assert_eq!(message, "Frame 2 is already logged on this roll.");
    let shot = ShotService::get_by_id(&db, first).await.unwrap().unwrap();
    assert_eq!(shot.frame_number, "1");
}

#[tokio::test]
async fn update_shot_with_no_fields_is_refused() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;
    logged_shot(&db, roll, "1").await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "update_shot",
        json!({ "roll": "A-1", "frame": "1" }),
    )
    .await;
    assert_eq!(message, "Nothing to change.");
}

#[tokio::test]
async fn update_shot_with_an_unknown_lens_writes_nothing() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;
    let id = logged_shot(&db, roll, "1").await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "update_shot",
        json!({ "roll": "A-1", "frame": "1", "lens": "Zeiss Otus", "aperture": "8" }),
    )
    .await;
    assert!(message.contains("No lens matches"), "{message}");
    let shot = ShotService::get_by_id(&db, id).await.unwrap().unwrap();
    assert_eq!(shot.aperture.as_deref(), Some("2.8"));
}

#[tokio::test]
async fn list_cameras_shows_a_fixed_lens_only_on_a_fixed_lens_camera() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let fixed_mount = entity::lens_mount::Entity::find()
        .filter(entity::lens_mount::Column::Name.eq("Fixed Lens"))
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .id;
    let built_in = entity::lens::ActiveModel {
        brand: Set("Zeiss".into()),
        model: Set(Some("Tessar".into())),
        lens_mount_id: Set(fixed_mount),
        created_at: Set("2026-01-01".into()),
        updated_at: Set("2026-01-01".into()),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap()
    .id;
    entity::camera::ActiveModel {
        brand: Set("Contax".into()),
        model: Set("T2".into()),
        format: Set(entity::camera::CameraFormat::ThirtyFiveMm),
        lens_mount_id: Set(fixed_mount),
        default_lens_id: Set(Some(built_in)),
        created_at: Set("2026-01-01".into()),
        updated_at: Set("2026-01-01".into()),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();
    // An interchangeable-lens camera with a default lens has no fixed lens.
    let nikon = new_camera(&db, "Nikon", "F3", None, "2026-01-02").await;
    let mut with_default: entity::camera::ActiveModel = entity::camera::Entity::find_by_id(nikon)
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .into();
    with_default.default_lens_id = Set(Some(built_in));
    with_default.update(&db).await.unwrap();

    let cameras = mcp_call(&app, TEST_MCP_TOKEN, "list_cameras", json!({})).await;
    let by_label = |label: &str| {
        cameras
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["label"] == label)
            .unwrap_or_else(|| panic!("no camera {label}: {cameras}"))
    };
    assert_eq!(by_label("Contax T2")["mount"], "Fixed Lens");
    assert_eq!(by_label("Contax T2")["fixed_lens"], "Zeiss Tessar");
    assert_eq!(by_label("Nikon F3")["fixed_lens"], Value::Null);
}

// --- roll lifecycle ---

async fn new_stock(db: &DatabaseConnection, name: &str, exposures: Option<i32>) -> String {
    entity::film_stock::ActiveModel {
        brand: Set("Testfilm".into()),
        name: Set(name.into()),
        format: Set(entity::film_stock::FilmFormat::F135),
        exposure_count: Set(exposures),
        stock_type: Set(entity::film_stock::FilmStockType::ColorNegative),
        created_at: Set("2026-01-01".into()),
        updated_at: Set("2026-01-01".into()),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    format!("Testfilm {name} (135)")
}

async fn roll_count(db: &DatabaseConnection) -> usize {
    RollService::list_all_with_details(db).await.unwrap().len()
}

async fn roll_columns(db: &DatabaseConnection, id: i32) -> entity::roll::Model {
    entity::roll::Entity::find_by_id(id)
        .one(db)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn load_roll_suggests_a_label_and_fills_frame_count_from_the_film_stock() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let stock = new_stock(&db, "Fine 36", Some(36)).await;

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "load_roll",
        json!({ "camera": "Nikon F3", "film_stock": stock, "date": "2026-12-21" }),
    )
    .await;

    let label = RollService::list_all_with_details(&db).await.unwrap()[0]
        .roll_id
        .clone();
    assert_eq!(reply["roll"], label.as_str());
    assert_eq!(reply["camera"], "Nikon F3");
    assert_eq!(reply["film_stock"], stock.as_str());
    assert_eq!(reply["frame_count"], 36);
    assert_eq!(reply["lens"], Value::Null);
    assert_eq!(reply["date"]["date"], "2026-12-21");
    assert_eq!(reply["date"]["weekday"], "Monday");
    assert!(reply["badge"].is_string(), "{reply}");
}

#[tokio::test]
async fn load_roll_with_an_ambiguous_camera_creates_nothing() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    new_camera(&db, "Nikon", "F3", None, "2026-01-02").await;
    let stock = new_stock(&db, "Fine 36", Some(36)).await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "load_roll",
        json!({ "camera": "Nikon F3", "film_stock": stock }),
    )
    .await;

    assert!(message.contains("more than one camera"), "{message}");
    assert_eq!(roll_count(&db).await, 0);
}

#[tokio::test]
async fn load_roll_names_a_lens_other_than_the_fixed_one_and_is_refused() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let fixed_mount = entity::lens_mount::Entity::find()
        .filter(entity::lens_mount::Column::Name.eq("Fixed Lens"))
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .id;
    let lens = |mount: i32, model: &str| entity::lens::ActiveModel {
        brand: Set("Zeiss".into()),
        model: Set(Some(model.into())),
        lens_mount_id: Set(mount),
        created_at: Set("2026-01-01".into()),
        updated_at: Set("2026-01-01".into()),
        ..Default::default()
    };
    let built_in = lens(fixed_mount, "Tessar").insert(&db).await.unwrap().id;
    lens(mount_id(&db).await, "Otus").insert(&db).await.unwrap();
    entity::camera::ActiveModel {
        brand: Set("Contax".into()),
        model: Set("T2".into()),
        format: Set(entity::camera::CameraFormat::ThirtyFiveMm),
        lens_mount_id: Set(fixed_mount),
        default_lens_id: Set(Some(built_in)),
        created_at: Set("2026-01-01".into()),
        updated_at: Set("2026-01-01".into()),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();
    let stock = new_stock(&db, "Fine 36", Some(36)).await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "load_roll",
        json!({ "camera": "Contax T2", "film_stock": stock, "lens": "Zeiss Otus" }),
    )
    .await;
    assert!(
        message.contains("This camera has a fixed lens; it cannot use another lens."),
        "{message}"
    );
    assert_eq!(roll_count(&db).await, 0);

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "load_roll",
        json!({ "camera": "Contax T2", "film_stock": stock }),
    )
    .await;
    assert_eq!(reply["lens"], "Zeiss Tessar");
}

#[tokio::test]
async fn finish_roll_defaults_to_today_and_reports_the_new_badge() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-12-01", None).await;
    let before = mcp_call(&app, TEST_MCP_TOKEN, "get_roll", json!({ "roll": "A-1" })).await;

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "finish_roll",
        json!({ "roll": "a-1" }),
    )
    .await;

    let today = Local::now().date_naive();
    assert_eq!(reply["roll"], "A-1");
    assert_eq!(reply["date"]["date"], today.format("%Y-%m-%d").to_string());
    assert_eq!(reply["date"]["weekday"], today.format("%A").to_string());
    assert_eq!(reply["already_set"], false);
    assert_eq!(reply["done"], false);
    assert_eq!(before["roll"]["badge"], "Shooting", "{before}");
    assert_eq!(reply["badge"], "To develop", "{reply}");
    assert_eq!(
        roll_columns(&db, roll).await.date_finished,
        Some(today.format("%Y-%m-%d").to_string())
    );
}

#[tokio::test]
async fn a_second_finish_roll_with_another_date_is_refused_and_keeps_the_first() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-11-01", None).await;
    mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "finish_roll",
        json!({ "roll": "A-1", "date": "2026-12-01" }),
    )
    .await;

    let again = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "finish_roll",
        json!({ "roll": "A-1", "date": "2026-12-01" }),
    )
    .await;
    assert_eq!(again["already_set"], true);

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "finish_roll",
        json!({ "roll": "A-1", "date": "2026-12-09" }),
    )
    .await;
    assert!(
        message.contains("Roll A-1 already has finished 2026-12-01. Change it in the app."),
        "{message}"
    );
    assert_eq!(
        roll_columns(&db, roll).await.date_finished.as_deref(),
        Some("2026-12-01")
    );
}

#[tokio::test]
async fn record_scan_requires_an_event() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;

    for args in [
        json!({ "roll": "A-1" }),
        json!({ "roll": "A-1", "event": "begun" }),
    ] {
        let message = common::mcp_call_err(&app, TEST_MCP_TOKEN, "record_scan", args).await;
        assert!(message.contains("record_scan"), "{message}");
        assert!(message.contains("event"), "{message}");
    }
    let row = roll_columns(&db, roll).await;
    assert_eq!(row.scan_started, None);
    assert_eq!(row.date_scanned, None);
}

#[tokio::test]
async fn record_scan_started_then_completed_sets_both_columns() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;

    mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "record_scan",
        json!({ "roll": "A-1", "event": "started", "date": "2026-12-05" }),
    )
    .await;
    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "record_scan",
        json!({ "roll": "A-1", "event": "completed", "date": "2026-12-06" }),
    )
    .await;

    assert_eq!(reply["date"]["date"], "2026-12-06");
    let row = roll_columns(&db, roll).await;
    assert_eq!(row.scan_started.as_deref(), Some("2026-12-05"));
    assert_eq!(row.date_scanned.as_deref(), Some("2026-12-06"));
}

#[tokio::test]
async fn record_post_processing_started_then_completed_sets_both_columns() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;

    for (event, date) in [("started", "2026-12-07"), ("completed", "2026-12-08")] {
        mcp_call(
            &app,
            TEST_MCP_TOKEN,
            "record_post_processing",
            json!({ "roll": "A-1", "event": event, "date": date }),
        )
        .await;
    }

    let row = roll_columns(&db, roll).await;
    assert_eq!(row.post_processing_started.as_deref(), Some("2026-12-07"));
    assert_eq!(row.date_post_processed.as_deref(), Some("2026-12-08"));
}

#[tokio::test]
async fn archive_roll_reports_done_in_the_badge_fields() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;
    for (tool, event, date) in [
        ("record_scan", "completed", "2026-12-05"),
        ("record_post_processing", "completed", "2026-12-06"),
    ] {
        mcp_call(
            &app,
            TEST_MCP_TOKEN,
            tool,
            json!({ "roll": "A-1", "event": event, "date": date }),
        )
        .await;
    }

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "archive_roll",
        json!({ "roll": "A-1", "date": "2026-12-07", "location": "Binder 3" }),
    )
    .await;

    assert_eq!(reply["done"], true, "{reply}");
    assert_eq!(reply["already_set"], false);
    assert_eq!(reply["date"]["date"], "2026-12-07");
    let row = roll_columns(&db, roll).await;
    assert_eq!(row.date_archived.as_deref(), Some("2026-12-07"));
    assert_eq!(row.archive_location.as_deref(), Some("Binder 3"));
}

#[tokio::test]
async fn archive_roll_refuses_a_location_that_differs_from_the_stored_one() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;
    mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "archive_roll",
        json!({ "roll": "A-1", "date": "2026-12-07", "location": "Binder A" }),
    )
    .await;

    let refusal = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "archive_roll",
        json!({ "roll": "A-1", "date": "2026-12-07", "location": "Binder B" }),
    )
    .await;
    assert!(
        refusal.contains("already has archive location Binder A"),
        "{refusal}"
    );
    assert_eq!(
        roll_columns(&db, roll).await.archive_location.as_deref(),
        Some("Binder A")
    );

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "archive_roll",
        json!({ "roll": "A-1", "date": "2026-12-07", "location": "Binder A" }),
    )
    .await;
    assert_eq!(reply["already_set"], true);
    assert_eq!(reply["archive_location"], "Binder A");
}

async fn new_lab(db: &DatabaseConnection, name: &str) -> i32 {
    entity::lab::ActiveModel {
        name: Set(name.into()),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
    .id
}

async fn lab_record(db: &DatabaseConnection, roll: i32) -> entity::development_lab::Model {
    kammerz_core::services::development_service::DevelopmentService::get_lab_dev_for_roll(db, roll)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn drop_off_at_lab_moves_the_badge_to_developing() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;
    let lab = new_lab(&db, "Horn Photo").await;
    new_lab(&db, "Other Lab").await;

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "drop_off_at_lab",
        json!({
            "roll": "A-1",
            "lab": "horn photo",
            "date": "2026-12-21",
            "expected_ready": "2026-12-28",
        }),
    )
    .await;

    assert_eq!(reply["roll"], "A-1");
    assert_eq!(reply["lab"], "Horn Photo");
    assert_eq!(reply["dropped_off"]["date"], "2026-12-21");
    assert_eq!(reply["dropped_off"]["weekday"], "Monday");
    assert_eq!(reply["expected_ready"]["date"], "2026-12-28");
    assert_eq!(reply["expected_ready"]["weekday"], "Monday");
    assert_eq!(reply["badge"], "Developing");
    let record = lab_record(&db, roll).await;
    assert_eq!(record.lab_id, Some(lab));
    assert_eq!(record.date_dropped_off.as_deref(), Some("2026-12-21"));
    assert_eq!(record.date_expected.as_deref(), Some("2026-12-28"));
}

#[tokio::test]
async fn drop_off_at_lab_defaults_the_date_to_today_and_leaves_expected_out() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;
    new_lab(&db, "Horn Photo").await;

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "drop_off_at_lab",
        json!({ "roll": "A-1", "lab": "Horn Photo" }),
    )
    .await;

    let today = Local::now().date_naive().format("%Y-%m-%d").to_string();
    assert_eq!(reply["dropped_off"]["date"], today.as_str());
    assert!(reply["expected_ready"].is_null(), "{reply}");
}

#[tokio::test]
async fn drop_off_at_lab_with_an_unknown_lab_lists_the_labs_and_writes_nothing() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;
    new_lab(&db, "Horn Photo").await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "drop_off_at_lab",
        json!({ "roll": "A-1", "lab": "Nowhere" }),
    )
    .await;

    assert!(message.contains("Horn Photo"), "{message}");
    assert!(
        kammerz_core::services::development_service::DevelopmentService::get_lab_dev_for_roll(
            &db, roll
        )
        .await
        .unwrap()
        .is_none()
    );
}

#[tokio::test]
async fn drop_off_at_lab_with_an_ambiguous_lab_lists_both_and_writes_nothing() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;
    new_lab(&db, "Horn Photo").await;
    new_lab(&db, "Horn Imaging").await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "drop_off_at_lab",
        json!({ "roll": "A-1", "lab": "horn" }),
    )
    .await;

    assert!(message.contains("Horn Photo"), "{message}");
    assert!(message.contains("Horn Imaging"), "{message}");
    assert!(
        kammerz_core::services::development_service::DevelopmentService::get_lab_dev_for_roll(
            &db, roll
        )
        .await
        .unwrap()
        .is_none()
    );
}

#[tokio::test]
async fn drop_off_at_lab_twice_is_refused() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;
    new_lab(&db, "Horn Photo").await;
    let args = json!({ "roll": "A-1", "lab": "Horn Photo", "date": "2026-12-21" });
    mcp_call(&app, TEST_MCP_TOKEN, "drop_off_at_lab", args.clone()).await;

    let message = common::mcp_call_err(&app, TEST_MCP_TOKEN, "drop_off_at_lab", args).await;

    assert!(
        message.contains("This roll already has a lab development record."),
        "{message}"
    );
}

#[tokio::test]
async fn record_lab_return_moves_the_badge_to_to_scan() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;
    new_lab(&db, "Horn Photo").await;
    mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "drop_off_at_lab",
        json!({ "roll": "A-1", "lab": "Horn Photo", "date": "2026-12-21", "expected_ready": "2026-12-28" }),
    )
    .await;

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "record_lab_return",
        json!({ "roll": "A-1", "date": "2026-12-27", "cost": 14.5 }),
    )
    .await;

    assert_eq!(reply["roll"], "A-1");
    assert_eq!(reply["lab"], "Horn Photo");
    assert_eq!(reply["received"]["date"], "2026-12-27");
    assert_eq!(reply["cost"], 14.5);
    assert!(reply["negatives_picked_up"].is_null(), "{reply}");
    assert_eq!(reply["already_set"], false);
    assert_eq!(reply["badge"], "To scan");
    let record = lab_record(&db, roll).await;
    assert_eq!(record.date_received.as_deref(), Some("2026-12-27"));
    assert_eq!(record.date_expected.as_deref(), Some("2026-12-28"));
    assert_eq!(record.cost, Some(14.5));

    let again = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "record_lab_return",
        json!({ "roll": "A-1", "date": "2026-12-27", "cost": 14.5 }),
    )
    .await;
    assert_eq!(again["already_set"], true);
}

#[tokio::test]
async fn record_lab_return_reports_what_is_stored_not_what_was_sent() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;
    new_lab(&db, "Horn Photo").await;
    mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "drop_off_at_lab",
        json!({ "roll": "A-1", "lab": "Horn Photo", "date": "2026-12-21" }),
    )
    .await;
    mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "record_lab_return",
        json!({ "roll": "A-1", "date": "2026-12-27", "cost": 10.0, "negatives_picked_up": "2026-12-29" }),
    )
    .await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "record_lab_return",
        json!({ "roll": "A-1", "date": "2026-12-27", "cost": 12.0 }),
    )
    .await;
    assert!(
        message.contains("This roll's lab cost is already recorded as 10. Change it in the app."),
        "{message}"
    );

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "record_lab_return",
        json!({ "roll": "A-1", "date": "2026-12-27" }),
    )
    .await;
    assert_eq!(reply["already_set"], true);
    assert_eq!(reply["cost"], 10.0);
    assert_eq!(reply["negatives_picked_up"]["date"], "2026-12-29");
}

#[tokio::test]
async fn record_lab_return_without_a_drop_off_is_refused() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "record_lab_return",
        json!({ "roll": "A-1", "date": "2026-12-27" }),
    )
    .await;

    assert!(
        message.contains("This roll has no lab development record. Record the drop-off first."),
        "{message}"
    );
}

#[tokio::test]
async fn drop_off_at_lab_with_an_invalid_expected_ready_is_refused_and_creates_no_record() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;
    new_lab(&db, "Horn Photo").await;

    common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "drop_off_at_lab",
        json!({ "roll": "A-1", "lab": "Horn Photo", "expected_ready": "next week" }),
    )
    .await;

    assert!(
        kammerz_core::services::development_service::DevelopmentService::get_lab_dev_for_roll(
            &db, roll
        )
        .await
        .unwrap()
        .is_none()
    );
}

#[tokio::test]
async fn record_lab_return_without_a_date_completes_a_later_pickup() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let camera = new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    let roll = new_roll_on(&db, "A-1", camera, "2026-11-01", Some("2026-12-01")).await;
    new_lab(&db, "Horn Photo").await;
    mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "drop_off_at_lab",
        json!({ "roll": "A-1", "lab": "Horn Photo", "date": "2026-12-21" }),
    )
    .await;
    mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "record_lab_return",
        json!({ "roll": "A-1", "date": "2026-12-01" }),
    )
    .await;

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "record_lab_return",
        json!({ "roll": "A-1", "negatives_picked_up": "2026-12-05" }),
    )
    .await;

    assert_eq!(reply["received"]["date"], "2026-12-01");
    assert_eq!(reply["negatives_picked_up"]["date"], "2026-12-05");
    assert_eq!(reply["already_set"], false);
    let record = lab_record(&db, roll).await;
    assert_eq!(record.date_received.as_deref(), Some("2026-12-01"));
    assert_eq!(
        record.date_negatives_picked_up.as_deref(),
        Some("2026-12-05")
    );
}

async fn roll_with_frames(db: &DatabaseConnection, label: &str, frames: i32) -> i32 {
    let roll = new_roll(db, label, Some("2026-12-01")).await;
    for frame in 1..=frames {
        new_shot(db, roll, &frame.to_string()).await;
    }
    roll
}

#[tokio::test]
async fn log_shot_with_the_matching_counter_reading_logs_the_next_frame() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let roll = roll_with_frames(&db, "F-1", 21).await;

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "log_shot",
        json!({ "roll": "F-1", "counter_reading": 23 }),
    )
    .await;

    assert_eq!(reply["frame"], "22");
    assert_eq!(shot_count(&db, roll).await, 22);
}

#[tokio::test]
async fn log_shot_with_a_gap_is_refused_until_confirmed() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let roll = roll_with_frames(&db, "F-1", 20).await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "log_shot",
        json!({ "roll": "F-1", "counter_reading": 23 }),
    )
    .await;
    assert!(message.contains("frame 22"), "{message}");
    assert!(message.contains("frame 21"), "{message}");
    assert_eq!(shot_count(&db, roll).await, 20);

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "log_shot",
        json!({ "roll": "F-1", "counter_reading": 23, "confirm_gap": true }),
    )
    .await;
    assert_eq!(reply["frame"], "22");
    assert_eq!(shot_count(&db, roll).await, 21);
}

#[tokio::test]
async fn log_shot_for_a_frame_already_logged_is_refused_even_when_confirmed() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    let roll = roll_with_frames(&db, "F-1", 21).await;

    let message = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "log_shot",
        json!({ "roll": "F-1", "counter_reading": 6, "confirm_gap": true }),
    )
    .await;

    assert!(message.contains("Frame 5 is already logged"), "{message}");
    assert_eq!(shot_count(&db, roll).await, 21);
}

#[tokio::test]
async fn a_roll_label_that_matches_two_rolls_is_refused() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    // The UNIQUE constraint on the label is case-sensitive, so both rolls exist.
    new_roll(&db, "A-1", Some("2026-12-01")).await;
    new_roll(&db, "a-1", Some("2026-12-02")).await;

    let message =
        common::mcp_call_err(&app, TEST_MCP_TOKEN, "get_roll", json!({ "roll": "A-1" })).await;

    assert!(
        message.contains("Several rolls are labeled \"A-1\". Correct that in the app."),
        "{message}"
    );
}

#[tokio::test]
async fn load_roll_tells_one_stock_in_two_formats_apart_by_format() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    new_camera(&db, "Nikon", "F3", None, "2026-01-01").await;
    new_stock(&db, "Twin 400", Some(36)).await;
    let medium = entity::film_stock::ActiveModel {
        brand: Set("Testfilm".into()),
        name: Set("Twin 400".into()),
        format: Set(entity::film_stock::FilmFormat::F120),
        stock_type: Set(entity::film_stock::FilmStockType::ColorNegative),
        created_at: Set("2026-01-01".into()),
        updated_at: Set("2026-01-01".into()),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();

    let refusal = common::mcp_call_err(
        &app,
        TEST_MCP_TOKEN,
        "load_roll",
        json!({ "camera": "Nikon F3", "film_stock": "Twin 400" }),
    )
    .await;
    assert!(refusal.contains("Testfilm Twin 400 (120)"), "{refusal}");
    assert!(refusal.contains("Testfilm Twin 400 (135)"), "{refusal}");
    assert_eq!(roll_count(&db).await, 0);

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "load_roll",
        json!({ "camera": "Nikon F3", "film_stock": "twin 400 120" }),
    )
    .await;
    assert_eq!(reply["film_stock"], "Testfilm Twin 400 (120)");
    let rolls = RollService::list_all_with_details(&db).await.unwrap();
    assert_eq!(rolls[0].film_stock_id, Some(medium.id));
}

#[tokio::test]
async fn search_names_a_film_stock_with_its_format() {
    let (app, db) = mcp_app(TEST_MCP_TOKEN).await;
    new_stock(&db, "Searchable 400", Some(36)).await;

    let reply = mcp_call(
        &app,
        TEST_MCP_TOKEN,
        "search",
        json!({ "query": "Searchable" }),
    )
    .await;

    assert!(
        reply.to_string().contains("Testfilm Searchable 400 (135)"),
        "{reply}"
    );
}
