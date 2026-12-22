//! The tool that logs a shot.

use kammerz_core::error::{DomainError, DomainResult};
use kammerz_core::inputs::LogShot;
use kammerz_core::services::{
    roll_service::{RollService, RollWithDetails},
    shot_service::ShotService,
};
use rmcp::{ErrorData as McpError, model::CallToolResult, tool, tool_router};
use sea_orm::DatabaseConnection;
use serde_json::{Value, json};

use super::{KammerzMcp, Parameters, domain_result};
use crate::mcp::{
    normalize::{bare_aperture, bare_shutter},
    resolve,
    schemas::LogShotArgs,
    view::{Day, Labels},
};

#[tool_router(router = shots_router, vis = "pub(super)")]
impl KammerzMcp {
    #[tool(
        name = "log_shot",
        description = "Log one shot on a roll from the frame counter. Pass the number the counter \
                       shows after the shot as `counter_reading`, exactly as the owner said it: \
                       the tool subtracts one itself. Name the roll by its label, or name the \
                       camera when exactly one roll in the shooting phase is loaded in it. A \
                       frame that is already logged, or that skips ahead of the next expected \
                       frame, is refused and nothing is logged; set `confirm_gap` only after the \
                       owner agrees to the gap. Without a lens the tool uses the camera's fixed \
                       lens, else the roll's last-used lens, else the roll's or camera's \
                       default. Without a date it uses today. Aperture and shutter speed are \
                       stored bare, so `f/2.8` and `1/125s` become `2.8` and `1/125`.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn log_shot(&self, params: Parameters<LogShotArgs>) -> Result<CallToolResult, McpError> {
        let args = tool_input!(params, "log_shot");
        domain_result(log_shot(&self.db, args).await)
    }
}

async fn log_shot(db: &DatabaseConnection, args: LogShotArgs) -> DomainResult<Value> {
    let roll = match (&args.roll, &args.camera) {
        (Some(_), Some(_)) => {
            return Err(DomainError::Validation(
                "Give roll or camera, not both.".to_string(),
            ));
        }
        (None, None) => {
            return Err(DomainError::Validation(
                "Give a roll or a camera.".to_string(),
            ));
        }
        (Some(label), None) => resolve::roll_by_label(db, label).await?,
        (None, Some(name)) => shooting_roll_in_camera(db, name).await?,
    };
    let lens_id = match &args.lens {
        Some(name) => Some(resolve::lens(db, name).await?.id),
        None => None,
    };

    let logged = ShotService::log_shot(
        db,
        LogShot {
            roll_id: roll.id,
            counter_reading: args.counter_reading,
            confirm_gap: args.confirm_gap,
            lens_id,
            aperture: args.aperture.as_deref().map(bare_aperture),
            shutter_speed: args.shutter_speed.as_deref().map(bare_shutter),
            date: args.date,
            time: args.time,
            location: args.location,
            notes: args.notes,
        },
    )
    .await?;

    let labels = Labels::load(db).await?;
    // The badge is read after the write, because the first shot moves a roll
    // into the shooting phase.
    let badge = RollService::get_with_details(db, roll.id)
        .await?
        .map(|r| r.activity().badge);
    Ok(json!({
        "roll": roll.roll_id,
        "frame": logged.frame_number,
        "date": Day::parse(&logged.date),
        "lens": logged.lens_id.and_then(|id| labels.lens(id)),
        "badge": badge,
    }))
}

/// The one roll in the shooting phase that is loaded in the camera `name`
/// refers to.
async fn shooting_roll_in_camera(
    db: &DatabaseConnection,
    name: &str,
) -> DomainResult<RollWithDetails> {
    let camera = resolve::camera(db, name).await?;
    let labels = Labels::load(db).await?;
    let camera_label = labels
        .camera(camera.id)
        .unwrap_or_else(|| format!("{} {}", camera.brand, camera.model));
    let mut loaded: Vec<_> = RollService::list_all_with_details(db)
        .await?
        .into_iter()
        .filter(|r| r.camera_id == Some(camera.id) && r.activity().group_key == 0)
        .collect();
    loaded.sort_by(|a, b| a.roll_id.cmp(&b.roll_id));
    match loaded.len() {
        0 => Err(DomainError::Validation(format!(
            "No roll in the shooting phase is loaded in {camera_label}."
        ))),
        1 => Ok(loaded.remove(0)),
        _ => {
            let labels: Vec<&str> = loaded.iter().map(|r| r.roll_id.as_str()).collect();
            Err(DomainError::Validation(format!(
                "{camera_label} has more than one roll in the shooting phase: {}. Say which.",
                labels.join(", ")
            )))
        }
    }
}
