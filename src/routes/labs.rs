use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use sea_orm::Set;
use serde::Deserialize;

use crate::AppState;
use crate::auth::middleware::RequireAuth;
use crate::error::{AppError, AppResult, OptionExt};
use crate::extract::{Json, Path};
use entity::lab;
use kammerz_core::friendly::{friendly_delete_err, friendly_err};
use kammerz_core::patch::{double_option, now_string, trim_opt};
use kammerz_core::services::lab_service::LabService;
use kammerz_core::validate::{require_nonempty, validate_non_negative_i32};

// --- DTOs (moved verbatim from commands/labs.rs) ---

#[derive(Debug, Deserialize)]
pub struct CreateLabDto {
    pub name: String,
    pub location: Option<String>,
    pub website: Option<String>,
    pub notes: Option<String>,
    pub negative_retention_days: Option<i32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UpdateLabDto {
    pub name: Option<String>,
    #[serde(deserialize_with = "double_option")]
    pub location: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub website: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub notes: Option<Option<String>>,
    #[serde(deserialize_with = "double_option")]
    pub negative_retention_days: Option<Option<i32>>,
}

// --- Router ---

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/{id}", get(get_one).put(update).delete(delete_one))
}

// --- Handlers ---

async fn list(
    _: RequireAuth,
    State(db): State<sea_orm::DatabaseConnection>,
) -> AppResult<Json<Vec<lab::Model>>> {
    Ok(Json(LabService::list_all(&db).await?))
}

async fn get_one(
    _: RequireAuth,
    State(db): State<sea_orm::DatabaseConnection>,
    Path(id): Path<i32>,
) -> AppResult<Json<Option<lab::Model>>> {
    Ok(Json(LabService::get_by_id(&db, id).await?))
}

async fn create(
    _: RequireAuth,
    State(db): State<sea_orm::DatabaseConnection>,
    Json(data): Json<CreateLabDto>,
) -> AppResult<(StatusCode, Json<i32>)> {
    let name = require_nonempty("name", &data.name)?;
    validate_non_negative_i32("negative_retention_days", data.negative_retention_days)?;

    let now = now_string();
    let model = lab::ActiveModel {
        name: Set(name),
        location: trim_opt(data.location),
        website: trim_opt(data.website),
        notes: trim_opt(data.notes),
        negative_retention_days: Set(data.negative_retention_days),
        created_at: Set(now.clone()),
        updated_at: Set(now),
        ..Default::default()
    };
    let res = LabService::create(&db, model)
        .await
        .map_err(|e| AppError::UnprocessableEntity(friendly_err("lab", e)))?;
    Ok((StatusCode::CREATED, Json(res.id)))
}

async fn update(
    _: RequireAuth,
    State(db): State<sea_orm::DatabaseConnection>,
    Path(id): Path<i32>,
    Json(data): Json<UpdateLabDto>,
) -> AppResult<StatusCode> {
    let existing = LabService::get_by_id(&db, id).await?.or_404("Lab", id)?;
    let now = now_string();
    let mut model: lab::ActiveModel = existing.into();
    if let Some(v) = data.name {
        model.name = Set(require_nonempty("name", &v)?);
    }
    if let Some(v) = data.location {
        model.location = trim_opt(v);
    }
    if let Some(v) = data.website {
        model.website = trim_opt(v);
    }
    if let Some(v) = data.notes {
        model.notes = trim_opt(v);
    }
    if let Some(v) = data.negative_retention_days {
        validate_non_negative_i32("negative_retention_days", v)?;
        model.negative_retention_days = Set(v);
    }
    model.updated_at = Set(now);
    LabService::update(&db, model)
        .await
        .map_err(|e| AppError::UnprocessableEntity(friendly_err("lab", e)))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_one(
    _: RequireAuth,
    State(db): State<sea_orm::DatabaseConnection>,
    Path(id): Path<i32>,
) -> AppResult<StatusCode> {
    LabService::delete(&db, id)
        .await
        .map_err(|e| friendly_delete_err("lab", e))?;
    Ok(StatusCode::NO_CONTENT)
}
