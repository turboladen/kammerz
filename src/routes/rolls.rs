use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use sea_orm::DatabaseConnection;
use serde::Serialize;

use crate::AppState;
use crate::auth::middleware::RequireAuth;
use crate::error::{AppResult, OptionExt};
use crate::extract::{Json, Path};
use entity::{dev_stage, development_lab, development_self, shot};
use kammerz_core::activity::RollActivity;
use kammerz_core::friendly::friendly_delete_err;
use kammerz_core::inputs::{CreateRoll, UpdateRoll};
use kammerz_core::services::development_service::DevelopmentService;
use kammerz_core::services::roll_event_service::RollEventService;
use kammerz_core::services::roll_service::{RollService, RollWithDetails};
use kammerz_core::services::shot_service::ShotService;

// --- Response view: a roll row plus its server-derived activity fields ---

/// A roll list/detail row with the derived activity view flattened in
/// (`activities`, `badge`, `group_key`, `done`) so the frontend
/// never re-derives the lifecycle (ADR-0013).
#[derive(Debug, Serialize)]
pub struct RollView {
    #[serde(flatten)]
    pub roll: RollWithDetails,
    #[serde(flatten)]
    pub activity: RollActivity,
}

impl From<RollWithDetails> for RollView {
    fn from(roll: RollWithDetails) -> Self {
        let activity = roll.activity();
        RollView { roll, activity }
    }
}

// --- Composite roll detail (reduces round-trips) ---

#[derive(Debug, Serialize)]
pub struct RollDetail {
    pub roll: RollView,
    pub shots: Vec<shot::Model>,
    pub shot_lens_pairs: Vec<(i32, i32)>,
    pub lab_dev: Option<development_lab::Model>,
    pub self_dev: Option<development_self::Model>,
    pub dev_stages: Vec<dev_stage::Model>,
    pub events: Vec<entity::roll_event::Model>,
}

// --- Router ---

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/suggest-id", get(suggest_id))
        .route("/for-camera/{camera_id}", get(list_for_camera))
        .route("/{id}", get(get_one).put(update).delete(delete_one))
        .route("/{id}/detail", get(get_detail))
}

// --- Handlers ---

async fn list(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
) -> AppResult<Json<Vec<RollView>>> {
    let rolls = RollService::list_all_with_details(&db).await?;
    Ok(Json(rolls.into_iter().map(RollView::from).collect()))
}

async fn get_one(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Path(id): Path<i32>,
) -> AppResult<Json<Option<RollView>>> {
    let roll = RollService::get_with_details(&db, id).await?;
    Ok(Json(roll.map(RollView::from)))
}

async fn create(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Json(data): Json<CreateRoll>,
) -> AppResult<(StatusCode, Json<i32>)> {
    let id = RollService::create_roll(&db, data).await?;
    Ok((StatusCode::CREATED, Json(id)))
}

async fn update(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Path(id): Path<i32>,
    Json(data): Json<UpdateRoll>,
) -> AppResult<StatusCode> {
    RollService::update_roll(&db, id, data).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_one(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Path(id): Path<i32>,
) -> AppResult<StatusCode> {
    RollService::delete(&db, id)
        .await
        .map_err(|e| friendly_delete_err("roll", e))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_for_camera(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Path(camera_id): Path<i32>,
) -> AppResult<Json<Vec<RollView>>> {
    let rolls = RollService::list_for_camera(&db, camera_id).await?;
    Ok(Json(rolls.into_iter().map(RollView::from).collect()))
}

async fn suggest_id(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
) -> AppResult<Json<String>> {
    Ok(Json(RollService::suggest_id(&db).await?))
}

// --- Composite roll detail ---

async fn get_detail(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Path(id): Path<i32>,
) -> AppResult<Json<RollDetail>> {
    let roll = RollService::get_with_details(&db, id)
        .await?
        .or_404("Roll", id)?;

    let shots = ShotService::list_for_roll(&db, id).await?;

    let shot_lens_pairs = ShotService::get_lenses_for_roll_shots(&db, id).await?;

    let lab_dev = DevelopmentService::get_lab_dev_for_roll(&db, id).await?;

    let self_dev = DevelopmentService::get_self_dev_for_roll(&db, id).await?;

    let dev_stages = if let Some(ref sd) = self_dev {
        DevelopmentService::list_stages(&db, sd.id).await?
    } else {
        vec![]
    };

    let events = RollEventService::list_for_roll(&db, id).await?;

    Ok(Json(RollDetail {
        roll: RollView::from(roll),
        shots,
        shot_lens_pairs,
        lab_dev,
        self_dev,
        dev_stages,
        events,
    }))
}
