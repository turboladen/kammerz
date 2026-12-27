use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use sea_orm::DatabaseConnection;

use crate::AppState;
use crate::auth::middleware::RequireAuth;
use crate::error::AppResult;
use crate::extract::{Json, Path};
use entity::shot;
use kammerz_core::inputs::{CreateShot, UpdateShot};
use kammerz_core::services::shot_service::ShotService;

// --- Router ---

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", post(create))
        .route("/for-roll/{roll_id}", get(list_for_roll))
        .route("/for-roll/{roll_id}/lenses", get(lenses_for_roll_shots))
        .route("/for-roll/{roll_id}/count", get(count_for_roll))
        .route("/for-roll/{roll_id}/next-frame", get(suggest_next_frame))
        .route("/{id}", get(get_one).put(update).delete(delete_one))
        .route("/{id}/lenses", get(lenses_for_shot))
}

// --- Handlers ---

async fn list_for_roll(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Path(roll_id): Path<i32>,
) -> AppResult<Json<Vec<shot::Model>>> {
    Ok(Json(ShotService::list_for_roll(&db, roll_id).await?))
}

async fn get_one(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Path(id): Path<i32>,
) -> AppResult<Json<Option<shot::Model>>> {
    Ok(Json(ShotService::get_by_id(&db, id).await?))
}

async fn create(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Json(data): Json<CreateShot>,
) -> AppResult<(StatusCode, Json<i32>)> {
    Ok((
        StatusCode::CREATED,
        Json(ShotService::create_shot(&db, data).await?),
    ))
}

async fn update(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Path(id): Path<i32>,
    Json(data): Json<UpdateShot>,
) -> AppResult<StatusCode> {
    ShotService::update_shot(&db, id, data).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_one(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Path(id): Path<i32>,
) -> AppResult<StatusCode> {
    ShotService::delete_shot(&db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn lenses_for_shot(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Path(shot_id): Path<i32>,
) -> AppResult<Json<Vec<i32>>> {
    Ok(Json(ShotService::get_lenses_for_shot(&db, shot_id).await?))
}

async fn lenses_for_roll_shots(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Path(roll_id): Path<i32>,
) -> AppResult<Json<Vec<(i32, i32)>>> {
    Ok(Json(
        ShotService::get_lenses_for_roll_shots(&db, roll_id).await?,
    ))
}

async fn suggest_next_frame(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Path(roll_id): Path<i32>,
) -> AppResult<Json<String>> {
    Ok(Json(ShotService::suggest_next_frame(&db, roll_id).await?))
}

async fn count_for_roll(
    _: RequireAuth,
    State(db): State<DatabaseConnection>,
    Path(roll_id): Path<i32>,
) -> AppResult<Json<u64>> {
    Ok(Json(ShotService::count_for_roll(&db, roll_id).await?))
}
