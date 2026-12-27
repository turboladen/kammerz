//! The tools that load a roll and record its lifecycle dates.

use kammerz_core::display::film_stock_label;
use kammerz_core::error::{DomainResult, OptionExt};
use kammerz_core::inputs::LoadRoll;
use kammerz_core::patch::today_string;
use kammerz_core::services::roll_service::{
    LifecycleDate, RollService, RollWithDetails, SetOutcome,
};
use rmcp::{ErrorData as McpError, model::CallToolResult, tool, tool_router};
use sea_orm::DatabaseConnection;
use serde_json::{Value, json};

use super::{KammerzMcp, Parameters, domain_result};
use crate::mcp::{
    resolve,
    schemas::{ArchiveRollArgs, Event, FinishRollArgs, LoadRollArgs, RecordEventArgs},
    view::{Day, Labels, saved_reply, with_badge},
};

#[tool_router(router = rolls_router, vis = "pub(super)")]
impl KammerzMcp {
    #[tool(
        name = "load_roll",
        description = "Load a new roll of film into a camera. Name the camera and the film stock. \
                       Without a label the tool uses the next suggested one, without a frame \
                       count it uses the film stock's exposure count, and without a date it uses \
                       today. A fixed-lens camera uses its built-in lens, and naming another \
                       lens is refused.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn load_roll(
        &self,
        params: Parameters<LoadRollArgs>,
    ) -> Result<CallToolResult, McpError> {
        let args = tool_input!(params, "load_roll");
        domain_result(load_roll(&self.db, args).await)
    }

    #[tool(
        name = "finish_roll",
        description = "Record that a roll is finished: the last frame has been shot. Without a \
                       date it uses today. A roll that already has a different finished date is \
                       refused and nothing changes; the same date again is reported as already \
                       set.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn finish_roll(
        &self,
        params: Parameters<FinishRollArgs>,
    ) -> Result<CallToolResult, McpError> {
        let args = tool_input!(params, "finish_roll");
        domain_result(
            record(
                &self.db,
                &args.roll,
                LifecycleDate::Finished,
                args.date,
                None,
            )
            .await,
        )
    }

    #[tool(
        name = "record_scan",
        description = "Record that scanning a roll started or completed. `event` is required. \
                       Without a date it uses today. A different date already recorded for the \
                       event is refused and nothing changes.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn record_scan(
        &self,
        params: Parameters<RecordEventArgs>,
    ) -> Result<CallToolResult, McpError> {
        let args = tool_input!(params, "record_scan");
        let which = match args.event {
            Event::Started => LifecycleDate::ScanStarted,
            Event::Completed => LifecycleDate::Scanned,
        };
        domain_result(record(&self.db, &args.roll, which, args.date, None).await)
    }

    #[tool(
        name = "record_post_processing",
        description = "Record that post-processing a roll started or completed. `event` is \
                       required. Without a date it uses today. A different date already recorded \
                       for the event is refused and nothing changes.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn record_post_processing(
        &self,
        params: Parameters<RecordEventArgs>,
    ) -> Result<CallToolResult, McpError> {
        let args = tool_input!(params, "record_post_processing");
        let which = match args.event {
            Event::Started => LifecycleDate::PostProcessingStarted,
            Event::Completed => LifecycleDate::PostProcessed,
        };
        domain_result(record(&self.db, &args.roll, which, args.date, None).await)
    }

    #[tool(
        name = "archive_roll",
        description = "Record that a roll is archived, with where it is stored. Without a date it \
                       uses today. The location is recorded when the roll has none. A roll \
                       marked as not being archived, or one that already has a different archive \
                       date or a different location, is refused and nothing changes. The reply \
                       returns the location stored on the roll.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn archive_roll(
        &self,
        params: Parameters<ArchiveRollArgs>,
    ) -> Result<CallToolResult, McpError> {
        let args = tool_input!(params, "archive_roll");
        domain_result(archive_roll(&self.db, args).await)
    }
}

async fn load_roll(db: &DatabaseConnection, args: LoadRollArgs) -> DomainResult<Value> {
    let camera = resolve::camera(db, &args.camera).await?;
    let stock = resolve::film_stock(db, &args.film_stock).await?;
    let lens_id = match &args.lens {
        Some(name) => Some(resolve::lens(db, name).await?.id),
        None => None,
    };

    // The labels are read before the write, and a failed badge read after it is
    // tolerated, so that a stored roll is never reported as an error. A caller
    // that retried would load a second roll.
    let labels = Labels::names(db).await?;
    let loaded = RollService::load_roll(
        db,
        LoadRoll {
            camera_id: camera.id,
            film_stock_id: stock.id,
            lens_id,
            date: args.date,
            label: args.label,
            frame_count: args.frame_count,
            notes: args.notes,
        },
    )
    .await?;

    let badge = reload(db, loaded.id)
        .await
        .map(|roll| roll.activity().badge);
    let reply = json!({
        "roll": loaded.label,
        "date": Day::parse(&loaded.date),
        "camera": labels.camera(camera.id),
        "film_stock": film_stock_label(&stock),
        "lens": loaded.lens_id.and_then(|lens| labels.lens(lens)),
        "frame_count": loaded.frame_count,
    });
    Ok(with_badge(reply, badge))
}

async fn archive_roll(db: &DatabaseConnection, args: ArchiveRollArgs) -> DomainResult<Value> {
    record(
        db,
        &args.roll,
        LifecycleDate::Archived,
        args.date,
        args.location,
    )
    .await
}

/// Records one lifecycle date on the roll `label` names and describes the roll
/// afterward.
async fn record(
    db: &DatabaseConnection,
    label: &str,
    which: LifecycleDate,
    date: Option<String>,
    location: Option<String>,
) -> DomainResult<Value> {
    let roll = resolve::roll_by_label(db, label).await?;
    let date = date.unwrap_or_else(today_string);
    let outcome = RollService::set_lifecycle_date(db, roll.id, which, &date, location).await?;

    let described = reload(db, roll.id).await.map(|after| {
        let activity = after.activity();
        let mut reply = json!({
            "roll": after.roll_id,
            "date": Day::parse(date.trim()),
            "already_set": outcome == SetOutcome::AlreadySet,
            "badge": activity.badge,
            "done": activity.done,
        });
        if which == LifecycleDate::Archived {
            reply["archive_location"] = json!(after.archive_location);
        }
        reply
    });
    saved_reply(&roll.roll_id, described)
}

async fn reload(db: &DatabaseConnection, id: i32) -> DomainResult<RollWithDetails> {
    RollService::get_with_details(db, id)
        .await?
        .or_not_found("Roll", id)
}
