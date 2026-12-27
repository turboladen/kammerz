//! The tools that record a roll going to a lab and coming back.

use kammerz_core::error::{DomainError, DomainResult, OptionExt};
use kammerz_core::patch::today_string;
use kammerz_core::services::development_service::{DevelopmentService, DropOff, LabReturn};
use kammerz_core::services::lab_service::LabService;
use kammerz_core::services::roll_service::{RollService, SetOutcome};
use rmcp::{ErrorData as McpError, model::CallToolResult, tool, tool_router};
use sea_orm::DatabaseConnection;
use serde_json::{Value, json};

use super::{KammerzMcp, Parameters, domain_result};
use crate::mcp::{
    resolve,
    schemas::{DropOffArgs, LabReturnArgs},
    view::{day_opt, saved_reply},
};

#[tool_router(router = lab_router, vis = "pub(super)")]
impl KammerzMcp {
    #[tool(
        name = "drop_off_at_lab",
        description = "Record that a roll was dropped off at a lab. Name the roll and the lab. \
                       Without a date it uses today. `expected_ready` is when the lab expects \
                       the negatives to be ready. A roll that already has a lab or a self \
                       development record is refused and nothing changes.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn drop_off_at_lab(
        &self,
        params: Parameters<DropOffArgs>,
    ) -> Result<CallToolResult, McpError> {
        let args = tool_input!(params, "drop_off_at_lab");
        domain_result(drop_off(&self.db, args).await)
    }

    #[tool(
        name = "record_lab_return",
        description = "Record that the lab returned a roll, with the cost and the date the \
                       negatives were picked up if known. Leave the date out to keep the \
                       recorded return date, or to record today when none is recorded yet. The \
                       roll must already have a lab development record. A date, cost or pickup date \
                       that differs from one already recorded is refused and nothing changes; \
                       the same values again are reported as already set.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn record_lab_return(
        &self,
        params: Parameters<LabReturnArgs>,
    ) -> Result<CallToolResult, McpError> {
        let args = tool_input!(params, "record_lab_return");
        domain_result(record_return(&self.db, args).await)
    }
}

async fn drop_off(db: &DatabaseConnection, args: DropOffArgs) -> DomainResult<Value> {
    let roll = resolve::roll_by_label(db, &args.roll).await?;
    let lab = resolve::lab(db, &args.lab).await?;
    let date = args.date.unwrap_or_else(today_string);

    DevelopmentService::drop_off(
        db,
        DropOff {
            roll_id: roll.id,
            lab_id: lab.id,
            date_dropped_off: date,
            date_expected: args.expected_ready,
        },
    )
    .await?;

    let described = async {
        let after = reload(db, roll.id).await?;
        let record = stored_record(db, roll.id).await?;
        Ok(json!({
            "roll": after.roll_id,
            "lab": lab.name,
            "dropped_off": day_opt(record.date_dropped_off.as_deref()),
            "expected_ready": day_opt(record.date_expected.as_deref()),
            "badge": after.activity().badge,
        }))
    }
    .await;
    saved_reply(&roll.roll_id, described)
}

async fn record_return(db: &DatabaseConnection, args: LabReturnArgs) -> DomainResult<Value> {
    let roll = resolve::roll_by_label(db, &args.roll).await?;

    let outcome = DevelopmentService::record_return(
        db,
        roll.id,
        LabReturn {
            date_received: args.date,
            cost: args.cost,
            date_negatives_picked_up: args.negatives_picked_up,
        },
    )
    .await?;

    let described = async {
        let after = reload(db, roll.id).await?;
        let record = stored_record(db, roll.id).await?;
        let lab = match record.lab_id {
            Some(id) => LabService::get_by_id(db, id).await?.map(|l| l.name),
            None => None,
        };
        Ok(json!({
            "roll": after.roll_id,
            "lab": lab,
            "received": day_opt(record.date_received.as_deref()),
            "cost": record.cost,
            "negatives_picked_up": day_opt(record.date_negatives_picked_up.as_deref()),
            "already_set": outcome == SetOutcome::AlreadySet,
            "badge": after.activity().badge,
        }))
    }
    .await;
    saved_reply(&roll.roll_id, described)
}

async fn stored_record(
    db: &DatabaseConnection,
    roll_id: i32,
) -> DomainResult<::entity::development_lab::Model> {
    DevelopmentService::get_lab_dev_for_roll(db, roll_id)
        .await?
        .ok_or_else(|| {
            DomainError::Validation("This roll has no lab development record.".to_string())
        })
}

async fn reload(
    db: &DatabaseConnection,
    id: i32,
) -> DomainResult<kammerz_core::services::roll_service::RollWithDetails> {
    RollService::get_with_details(db, id)
        .await?
        .or_not_found("Roll", id)
}
