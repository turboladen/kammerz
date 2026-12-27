//! The tools that log a shot and correct a logged one.

use kammerz_core::error::{DomainError, DomainResult};
use kammerz_core::inputs::{LogShot, ShotCorrection};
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
    schemas::{LogShotArgs, UpdateShotArgs},
    view::{Day, Labels, day_opt, saved_reply, with_badge},
};

#[tool_router(router = shots_router, vis = "pub(super)")]
impl KammerzMcp {
    #[tool(
        name = "log_shot",
        description = "Log one shot on a roll from the frame counter. Pass the number the counter \
                       shows after the shot as `counter_reading`, exactly as the owner said it: \
                       the tool subtracts one itself. Name the roll by its label, or name the \
                       camera when exactly one roll in the shooting phase is loaded in it. A \
                       frame that is already logged, or that is not the next expected frame \
                       (ahead or behind it), is refused and nothing is logged; set \
                       `confirm_gap` only after the owner confirms which frame is right. The \
                       expected-frame check is skipped on a roll with an entry that is neither \
                       a frame number nor a range such as `21-24`. Without a lens the tool uses the camera's fixed \
                       lens, else the roll's last-used lens, else the roll's or camera's \
                       default. Without a date it uses today. Aperture and shutter speed are \
                       stored bare, so `f/2.8` and `1/125s` become `2.8` and `1/125`.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn log_shot(&self, params: Parameters<LogShotArgs>) -> Result<CallToolResult, McpError> {
        let args = tool_input!(params, "log_shot");
        domain_result(log_shot(&self.db, args).await)
    }

    #[tool(
        name = "update_shot",
        description = "Correct a shot that is already logged, for example when the owner says \
                       frame 12 was actually f/8. Name the roll by its label and the shot by its \
                       current `frame`. Give only the fields that change: each one replaces the \
                       stored value, each one left out stays as it is, and no field can \
                       be cleared. `new_frame` renumbers the shot. A fixed-lens camera refuses a \
                       different lens. Aperture and shutter speed are stored bare, so `f/8` and \
                       `1/250s` become `8` and `1/250`.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn update_shot(
        &self,
        params: Parameters<UpdateShotArgs>,
    ) -> Result<CallToolResult, McpError> {
        let args = tool_input!(params, "update_shot");
        domain_result(update_shot(&self.db, args).await)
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

    // The labels are read before the write, and a failed badge read after it is
    // tolerated, so that a saved shot is never reported as an error. A caller
    // that retried would log the same exposure again as the next frame.
    let labels = Labels::names(db).await?;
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

    // The badge is read after the write, because the first shot moves a roll
    // into the shooting phase.
    let badge = RollService::get_with_details(db, roll.id)
        .await
        .map_err(DomainError::from)
        .and_then(|found| {
            found.ok_or_else(|| DomainError::NotFound(format!("Roll {} not found", roll.id)))
        })
        .map(|r| r.activity().badge);
    let reply = json!({
        "roll": roll.roll_id,
        "frame": logged.frame_number,
        "date": Day::parse(&logged.date),
        "lens": logged.lens_id.and_then(|id| labels.lens(id)),
    });
    Ok(with_badge(reply, badge))
}

/// The one roll in the shooting phase that is loaded in the camera `name`
/// refers to.
async fn shooting_roll_in_camera(
    db: &DatabaseConnection,
    name: &str,
) -> DomainResult<RollWithDetails> {
    let camera = resolve::camera(db, name).await?;
    let labels = Labels::names(db).await?;
    let camera_label = labels
        .camera(camera.id)
        .unwrap_or_else(|| format!("{} {}", camera.brand, camera.model));
    let mut loaded = RollService::shooting_rolls_for_camera(db, camera.id).await?;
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

async fn update_shot(db: &DatabaseConnection, args: UpdateShotArgs) -> DomainResult<Value> {
    let roll = resolve::roll_by_label(db, &args.roll).await?;
    // A blank field counts as omitted, here and in core.
    let given = |v: Option<String>| v.filter(|s| !s.trim().is_empty());
    let lens_name = given(args.lens);
    let lens_id = match &lens_name {
        Some(name) => Some(resolve::lens(db, name).await?.id),
        None => None,
    };
    let correction = ShotCorrection {
        new_frame: given(args.new_frame),
        lens_id,
        aperture: given(args.aperture).as_deref().map(bare_aperture),
        shutter_speed: given(args.shutter_speed).as_deref().map(bare_shutter),
        date: given(args.date),
        time: given(args.time),
        location: given(args.location),
        notes: given(args.notes),
    };
    let changed: Vec<&str> = [
        ("new_frame", correction.new_frame.is_some()),
        ("lens", correction.lens_id.is_some()),
        ("aperture", correction.aperture.is_some()),
        ("shutter_speed", correction.shutter_speed.is_some()),
        ("date", correction.date.is_some()),
        ("time", correction.time.is_some()),
        ("location", correction.location.is_some()),
        ("notes", correction.notes.is_some()),
    ]
    .into_iter()
    .filter_map(|(name, was_given)| was_given.then_some(name))
    .collect();

    let shot_id = ShotService::correct_shot(db, roll.id, &args.frame, correction).await?;

    let described = async {
        let shot = ShotService::get_by_id(db, shot_id)
            .await?
            .ok_or_else(|| DomainError::NotFound(format!("Shot {shot_id} not found")))?;
        let labels = Labels::names(db).await?;
        let lens = ShotService::get_lenses_for_shot(db, shot_id)
            .await?
            .first()
            .and_then(|id| labels.lens(*id));
        let badge = RollService::get_with_details(db, roll.id)
            .await?
            .map(|r| r.activity().badge);
        Ok(json!({
            "roll": roll.roll_id,
            "frame": shot.frame_number,
            "date": day_opt(shot.date.as_deref()),
            "lens": lens,
            "aperture": shot.aperture,
            "shutter_speed": shot.shutter_speed,
            "time": shot.time,
            "location": shot.location,
            "notes": shot.notes,
            "changed": changed,
            "badge": badge,
        }))
    }
    .await;
    saved_reply(&roll.roll_id, described)
}
