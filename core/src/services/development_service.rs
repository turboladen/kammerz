use sea_orm::*;
use serde::Serialize;

use ::entity::dev_stage::{self, Entity as DevStage};
use ::entity::development_lab::{self, Entity as DevelopmentLab};
use ::entity::development_self::{self, Entity as DevelopmentSelf};
use ::entity::film_stock::FilmStockType;

use crate::activity::{ActivitySignals, derive};
use crate::error::{DomainError, DomainResult, OptionExt};
use crate::friendly::{Op, friendly_txn_err};
use crate::inputs::{CreateLabDev, UpdateLabDev};
use crate::patch::{now_string, trim_opt};
use crate::services::roll_event_service::RollEventService;
use crate::services::roll_service::SetOutcome;
use crate::validate::{require_date, validate_date_opt, validate_non_negative_f64};
use ::entity::roll_event::{RefKind, RollEventType};

/// What dropping a roll off at a lab records.
#[derive(Debug, Default)]
pub struct DropOff {
    pub roll_id: i32,
    pub lab_id: i32,
    pub date_dropped_off: String,
    pub date_expected: Option<String>,
}

/// What the lab's return of a roll records. Each field that is `None` is left
/// as it is.
#[derive(Debug, Default)]
pub struct LabReturn {
    /// The day the lab returned the roll. When `None`, the stored received date
    /// is kept, or today is recorded if the record has none.
    pub date_received: Option<String>,
    pub cost: Option<f64>,
    pub date_negatives_picked_up: Option<String>,
}

/// The server-derived activity summary (`badge`, `group_key`) for a dev-list row
/// (ADR-0013), so the developments UI renders the same phase Badge as every other
/// roll list. A dev record always exists here, so the roll is at least in
/// development; the derivation picks the exact phase from the tail dates.
fn dev_roll_activity(
    is_lab_dev: bool,
    dev_completion: Option<String>,
    roll_tail: ActivitySignals,
) -> (String, i32) {
    // `roll_tail` carries every derivation-relevant roll column (the *_started
    // fields and archive_na were once defaulted, making this list's badge/
    // group_key disagree with the canonical roll list — e.g. a mid-scan roll
    // read "To scan" here and "Scanning" there, and an archive-N/A roll read
    // "To archive" instead of "Done"). Shooting's shot_count/date_loaded/
    // date_finished stay defaulted: a dev record exists on every row, so
    // shooting is implicitly done and those fields cannot affect the output.
    let activity = derive(&ActivitySignals {
        has_dev: true,
        is_lab_dev,
        dev_completion,
        ..roll_tail
    });
    (activity.badge, activity.group_key)
}

/// A self-development list item with its ordered stages merged in.
/// Returned by the `list_all_self_developments` endpoint.
#[derive(Debug, Serialize)]
pub struct SelfDevWithStages {
    #[serde(flatten)]
    pub item: SelfDevListItem,
    pub stages: Vec<dev_stage::Model>,
}

/// Flat struct for self-developments joined with roll, film stock, and camera data.
#[derive(Debug, Serialize, FromQueryResult)]
pub struct SelfDevListItem {
    pub dev_id: i32,
    pub roll_pk: i32,
    pub roll_id: String,
    // Server-derived activity summary, computed in Rust after the query
    // (placeholders in SQL). Renders the roll's phase Badge (ADR-0013).
    pub badge: String,
    pub group_key: i32,
    // Roll tail dates for the derivation — not part of the wire contract.
    #[serde(skip)]
    pub roll_date_scanned: Option<String>,
    #[serde(skip)]
    pub roll_date_post_processed: Option<String>,
    #[serde(skip)]
    pub roll_date_archived: Option<String>,
    #[serde(skip)]
    pub roll_scan_started: Option<String>,
    #[serde(skip)]
    pub roll_post_processing_started: Option<String>,
    #[serde(skip)]
    pub roll_archive_na: bool,
    pub film_stock_brand: Option<String>,
    pub film_stock_name: Option<String>,
    pub film_stock_iso: Option<i32>,
    pub film_stock_type: Option<FilmStockType>,
    pub camera_brand: Option<String>,
    pub camera_model: Option<String>,
    pub date_processed: Option<String>,
    pub developer: Option<String>,
    pub developer_dilution: Option<String>,
    pub fixer: Option<String>,
    pub fixer_dilution: Option<String>,
    pub stop_bath: Option<String>,
    pub wetting_agent: Option<String>,
    pub clearing_agent: Option<String>,
    pub temperature: Option<String>,
    pub agitation_notes: Option<String>,
    pub notes: Option<String>,
    pub dev_date: Option<String>,
    pub created_at: String,
}

/// Flat struct for lab-developments joined with roll, film stock, camera, and
/// lab data. Lab devs have no stages, so unlike [`SelfDevListItem`] this is
/// returned directly (no stage merge).
#[derive(Debug, Serialize, FromQueryResult)]
pub struct LabDevListItem {
    pub dev_id: i32,
    pub roll_pk: i32,
    pub roll_id: String,
    // Server-derived activity summary, computed in Rust after the query
    // (placeholders in SQL). Renders the roll's phase Badge (ADR-0013).
    pub badge: String,
    pub group_key: i32,
    // Roll tail dates for the derivation — not part of the wire contract.
    #[serde(skip)]
    pub roll_date_scanned: Option<String>,
    #[serde(skip)]
    pub roll_date_post_processed: Option<String>,
    #[serde(skip)]
    pub roll_date_archived: Option<String>,
    #[serde(skip)]
    pub roll_scan_started: Option<String>,
    #[serde(skip)]
    pub roll_post_processing_started: Option<String>,
    #[serde(skip)]
    pub roll_archive_na: bool,
    pub film_stock_brand: Option<String>,
    pub film_stock_name: Option<String>,
    pub film_stock_iso: Option<i32>,
    pub film_stock_type: Option<FilmStockType>,
    pub camera_brand: Option<String>,
    pub camera_model: Option<String>,
    pub lab_name: Option<String>,
    pub date_dropped_off: Option<String>,
    pub date_received: Option<String>,
    pub date_expected: Option<String>,
    pub cost: Option<f64>,
    pub notes: Option<String>,
    pub dev_date: Option<String>,
    pub created_at: String,
}

const LIST_LAB_DEVS_SQL: &str = "\
    SELECT \
        dl.id AS dev_id, \
        r.id AS roll_pk, \
        r.roll_id, \
        '' AS badge, \
        0 AS group_key, \
        r.date_scanned AS roll_date_scanned, \
        r.date_post_processed AS roll_date_post_processed, \
        r.date_archived AS roll_date_archived, \
        r.scan_started AS roll_scan_started, \
        r.post_processing_started AS roll_post_processing_started, \
        r.archive_na AS roll_archive_na, \
        fs.brand AS film_stock_brand, \
        fs.name AS film_stock_name, \
        fs.iso AS film_stock_iso, \
        fs.stock_type AS film_stock_type, \
        c.brand AS camera_brand, \
        c.model AS camera_model, \
        l.name AS lab_name, \
        dl.date_dropped_off, \
        dl.date_received, \
        dl.date_expected, \
        dl.cost, \
        dl.notes, \
        COALESCE(dl.date_received, dl.date_dropped_off, dl.created_at) AS dev_date, \
        dl.created_at \
    FROM development_labs dl \
    JOIN rolls r ON dl.roll_id = r.id \
    LEFT JOIN film_stocks fs ON r.film_stock_id = fs.id \
    LEFT JOIN cameras c ON r.camera_id = c.id \
    LEFT JOIN labs l ON dl.lab_id = l.id \
    ORDER BY dev_date DESC, dl.created_at DESC";

const LIST_SELF_DEVS_SQL: &str = "\
    SELECT \
        ds.id AS dev_id, \
        r.id AS roll_pk, \
        r.roll_id, \
        '' AS badge, \
        0 AS group_key, \
        r.date_scanned AS roll_date_scanned, \
        r.date_post_processed AS roll_date_post_processed, \
        r.date_archived AS roll_date_archived, \
        r.scan_started AS roll_scan_started, \
        r.post_processing_started AS roll_post_processing_started, \
        r.archive_na AS roll_archive_na, \
        fs.brand AS film_stock_brand, \
        fs.name AS film_stock_name, \
        fs.iso AS film_stock_iso, \
        fs.stock_type AS film_stock_type, \
        c.brand AS camera_brand, \
        c.model AS camera_model, \
        ds.date_processed, \
        ds.developer, \
        ds.developer_dilution, \
        ds.fixer, \
        ds.fixer_dilution, \
        ds.stop_bath, \
        ds.wetting_agent, \
        ds.clearing_agent, \
        ds.temperature, \
        ds.agitation_notes, \
        ds.notes, \
        COALESCE(ds.date_processed, ds.created_at) AS dev_date, \
        ds.created_at \
    FROM development_selves ds \
    JOIN rolls r ON ds.roll_id = r.id \
    LEFT JOIN film_stocks fs ON r.film_stock_id = fs.id \
    LEFT JOIN cameras c ON r.camera_id = c.id \
    ORDER BY dev_date DESC, ds.created_at DESC";

pub struct DevelopmentService;

/// Input for creating/replacing dev stages (used by set_stages).
pub struct StageInput {
    pub stage_name: String,
    pub duration_seconds: Option<i32>,
    pub notes: Option<String>,
    pub sort_order: i32,
}

impl DevelopmentService {
    // --- Lab Development ---

    pub async fn get_lab_dev_for_roll(
        db: &DatabaseConnection,
        roll_id: i32,
    ) -> Result<Option<development_lab::Model>, DbErr> {
        DevelopmentLab::find()
            .filter(development_lab::Column::RollId.eq(roll_id))
            .one(db)
            .await
    }

    pub async fn get_lab_dev_by_id(
        db: &DatabaseConnection,
        id: i32,
    ) -> Result<Option<development_lab::Model>, DbErr> {
        DevelopmentLab::find_by_id(id).one(db).await
    }

    pub async fn create_lab_dev(
        db: &DatabaseConnection,
        model: development_lab::ActiveModel,
    ) -> Result<development_lab::Model, DbErr> {
        model.insert(db).await
    }

    pub async fn update_lab_dev(
        db: &impl ConnectionTrait,
        model: development_lab::ActiveModel,
    ) -> Result<development_lab::Model, DbErr> {
        model.update(db).await
    }

    /// Records a lab development for a roll and a `LabDevAdded` event, returning
    /// the new record id.
    ///
    /// # Errors
    ///
    /// `DomainError::Validation` for a bad date or cost, an unknown roll or lab,
    /// a constraint violation, or a roll that already has a self development.
    /// `DomainError::Database` for any other failure.
    pub async fn add_lab_dev(db: &DatabaseConnection, input: CreateLabDev) -> DomainResult<i32> {
        validate_date_opt("date_dropped_off", &input.date_dropped_off)?;
        validate_date_opt("date_received", &input.date_received)?;
        validate_date_opt("date_expected", &input.date_expected)?;
        validate_non_negative_f64("cost", input.cost)?;

        let now = now_string();
        let id = db
            .transaction::<_, i32, DbErr>(|txn| {
                Box::pin(async move {
                    // Lab and self development are mutually exclusive. The check
                    // runs inside the transaction so it and the insert are atomic;
                    // DbErr::Custom carries the message through friendly_txn_err
                    // as a validation error.
                    let has_self_dev = DevelopmentSelf::find()
                        .filter(development_self::Column::RollId.eq(input.roll_id))
                        .count(txn)
                        .await?
                        > 0;
                    if has_self_dev {
                        return Err(DbErr::Custom(
                            "This roll already has a self development record — delete it first."
                                .to_string(),
                        ));
                    }

                    let model = development_lab::ActiveModel {
                        roll_id: Set(input.roll_id),
                        lab_id: Set(input.lab_id),
                        date_dropped_off: trim_opt(input.date_dropped_off),
                        date_received: trim_opt(input.date_received),
                        date_expected: trim_opt(input.date_expected),
                        cost: Set(input.cost),
                        notes: trim_opt(input.notes),
                        created_at: Set(now.clone()),
                        updated_at: Set(now),
                        ..Default::default()
                    };
                    let result = model.insert(txn).await?;

                    // The Development activity derives from this record's dates,
                    // so there is no stored status to advance.
                    RollEventService::record(
                        txn,
                        input.roll_id,
                        RollEventType::LabDevAdded,
                        Some(RefKind::LabDev),
                        Some(result.id),
                        "Lab development added".to_string(),
                    )
                    .await?;

                    Ok(result.id)
                })
            })
            .await
            .map_err(|e| friendly_txn_err("lab development", Op::Write, e))?;
        Ok(id)
    }

    /// Creates the roll's lab development record and returns its id.
    ///
    /// # Errors
    ///
    /// `DomainError::Validation` for a roll that already has a lab development
    /// record or a self development record, for a bad date, and for an unknown
    /// roll or lab. `DomainError::Database` for any other failure.
    pub async fn drop_off(db: &DatabaseConnection, input: DropOff) -> DomainResult<i32> {
        let date_dropped_off = require_date("date", &input.date_dropped_off)?;
        let date_expected = match &input.date_expected {
            Some(date) => Some(require_date("expected_ready", date)?),
            None => None,
        };
        if Self::get_lab_dev_for_roll(db, input.roll_id)
            .await?
            .is_some()
        {
            return Err(DomainError::Validation(
                "This roll already has a lab development record.".to_string(),
            ));
        }
        if Self::get_self_dev_for_roll(db, input.roll_id)
            .await?
            .is_some()
        {
            return Err(DomainError::Validation(
                "This roll already has a self development record. Change that in the app."
                    .to_string(),
            ));
        }
        Self::add_lab_dev(
            db,
            CreateLabDev {
                roll_id: input.roll_id,
                lab_id: Some(input.lab_id),
                date_dropped_off: Some(date_dropped_off),
                date_expected,
                ..Default::default()
            },
        )
        .await
    }

    /// Records the lab's return on the roll's lab development record. The
    /// received date, the cost and the pickup date are each set once: a value
    /// that is already stored and differs from the one given refuses the whole
    /// call before anything is written. A value equal to the stored one needs
    /// no write. Nothing the caller left out is altered. An omitted received date
    /// keeps the stored one, or records today when the record has none.
    ///
    /// Returns [`SetOutcome::AlreadySet`] only when nothing needed writing.
    ///
    /// # Errors
    ///
    /// `DomainError::Validation` for a date that is not `YYYY-MM-DD`, a negative
    /// cost, a roll with no lab development record, and a value that conflicts
    /// with the stored one (the message names the stored value).
    /// `DomainError::Database` for any other failure.
    pub async fn record_return(
        db: &DatabaseConnection,
        roll_id: i32,
        input: LabReturn,
    ) -> DomainResult<SetOutcome> {
        // A given date, blank or not, is validated; only `None` means omitted.
        let given_received = match &input.date_received {
            Some(date) => Some(require_date("date", date)?),
            None => None,
        };
        // A blank pickup date counts as omitted.
        let pickup = input
            .date_negatives_picked_up
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty());
        validate_date_opt("negatives_picked_up", &pickup)?;
        validate_non_negative_f64("cost", input.cost)?;

        // The read, the comparisons and the write are separate statements, not
        // one transaction. This relies on the catalog having a single writer in
        // practice; a concurrent write between the checks and the update would
        // not be detected.
        let existing = Self::get_lab_dev_for_roll(db, roll_id)
            .await?
            .ok_or_else(|| {
                DomainError::Validation(
                    "This roll has no lab development record. Record the drop-off first."
                        .to_string(),
                )
            })?;

        let stored_received = existing.date_received.as_deref().filter(|d| !d.is_empty());
        if let (Some(stored), Some(given)) = (stored_received, given_received.as_deref())
            && stored != given
        {
            return Err(DomainError::Validation(format!(
                "This roll was already received from the lab on {stored}. Change it in the app."
            )));
        }
        if let (Some(stored), Some(given)) = (existing.cost, input.cost)
            && stored != given
        {
            return Err(DomainError::Validation(format!(
                "This roll's lab cost is already recorded as {stored}. Change it in the app."
            )));
        }
        if pickup.is_some() && existing.negatives_not_collecting {
            return Err(DomainError::Validation(
                "This roll's negatives are marked as not being collected. Change that in the app."
                    .to_string(),
            ));
        }
        let stored_pickup = existing
            .date_negatives_picked_up
            .as_deref()
            .filter(|d| !d.is_empty());
        if let (Some(stored), Some(given)) = (stored_pickup, pickup.as_deref())
            && stored != given
        {
            return Err(DomainError::Validation(format!(
                "This roll's negatives were already picked up on {stored}. Change it in the app."
            )));
        }

        let mut update = UpdateLabDev::default();
        let mut write = false;
        if stored_received.is_none() {
            update.date_received = Some(Some(
                given_received.unwrap_or_else(crate::patch::today_string),
            ));
            write = true;
        }
        if existing.cost.is_none() && input.cost.is_some() {
            update.cost = Some(input.cost);
            write = true;
        }
        if stored_pickup.is_none() && pickup.is_some() {
            update.date_negatives_picked_up = Some(pickup);
            write = true;
        }
        if !write {
            return Ok(SetOutcome::AlreadySet);
        }
        Self::edit_lab_dev(db, existing.id, update).await?;
        Ok(SetOutcome::Written)
    }

    /// Applies a partial update to the lab development with `id` and records an
    /// event on its roll: `NegativesPickedUp` for a first pickup date,
    /// `NegativesWaived` for a first not-collecting flag, otherwise `LabDevEdited`.
    ///
    /// # Errors
    ///
    /// `DomainError::NotFound` when no lab development has `id`.
    /// `DomainError::Validation` for a bad date or cost, an unknown lab, or a
    /// constraint violation. `DomainError::Database` for any other failure.
    pub async fn edit_lab_dev(
        db: &DatabaseConnection,
        id: i32,
        input: UpdateLabDev,
    ) -> DomainResult<()> {
        let existing = Self::get_lab_dev_by_id(db, id)
            .await?
            .or_not_found("Lab development", id)?;

        if let Some(v) = &input.date_dropped_off {
            validate_date_opt("date_dropped_off", v)?;
        }
        if let Some(v) = &input.date_received {
            validate_date_opt("date_received", v)?;
        }
        if let Some(v) = &input.date_expected {
            validate_date_opt("date_expected", v)?;
        }
        if let Some(v) = input.cost {
            validate_non_negative_f64("cost", v)?;
        }
        if let Some(v) = &input.date_negatives_picked_up {
            validate_date_opt("date_negatives_picked_up", v)?;
        }

        let now = now_string();

        // The specialized negatives action this edit performs, captured before
        // `existing` is consumed. Pickup outranks waiving, which outranks a
        // plain edit, for the journal entry.
        let picking_up = matches!(&input.date_negatives_picked_up, Some(Some(s)) if !s.trim().is_empty())
            && existing.date_negatives_picked_up.is_none();
        let waiving =
            input.negatives_not_collecting == Some(true) && !existing.negatives_not_collecting;

        db.transaction::<_, (), DbErr>(|txn| {
            Box::pin(async move {
                let mut model: development_lab::ActiveModel = existing.into();

                if let Some(v) = input.lab_id {
                    model.lab_id = Set(v);
                }
                if let Some(v) = input.date_dropped_off {
                    model.date_dropped_off = trim_opt(v);
                }
                if let Some(v) = input.date_received {
                    model.date_received = trim_opt(v);
                }
                if let Some(v) = input.date_expected {
                    model.date_expected = trim_opt(v);
                }
                if let Some(v) = input.cost {
                    model.cost = Set(v);
                }
                if let Some(v) = input.notes {
                    model.notes = trim_opt(v);
                }
                if let Some(v) = input.date_negatives_picked_up {
                    model.date_negatives_picked_up = trim_opt(v);
                }
                if let Some(v) = input.negatives_not_collecting {
                    model.negatives_not_collecting = Set(v);
                }
                model.updated_at = Set(now);

                let result = DevelopmentService::update_lab_dev(txn, model).await?;

                let (event_type, summary) = if picking_up {
                    (RollEventType::NegativesPickedUp, "Negatives picked up")
                } else if waiving {
                    (
                        RollEventType::NegativesWaived,
                        "Negatives marked not for collection",
                    )
                } else {
                    (RollEventType::LabDevEdited, "Lab development edited")
                };
                RollEventService::record(
                    txn,
                    result.roll_id,
                    event_type,
                    Some(RefKind::LabDev),
                    Some(id),
                    summary.to_string(),
                )
                .await?;

                Ok(())
            })
        })
        .await
        .map_err(|e| friendly_txn_err("lab development", Op::Write, e))?;
        Ok(())
    }

    /// List every lab-development with its joined roll, film stock, camera, and
    /// lab context. Lab devs have no stages, so this returns the flat rows
    /// directly (no batch-merge step like the self-dev list).
    pub async fn list_all_lab_devs(db: &DatabaseConnection) -> Result<Vec<LabDevListItem>, DbErr> {
        let mut items = LabDevListItem::find_by_statement(Statement::from_string(
            db.get_database_backend(),
            LIST_LAB_DEVS_SQL.to_string(),
        ))
        .all(db)
        .await?;
        for item in &mut items {
            (item.badge, item.group_key) = dev_roll_activity(
                true,
                item.date_received.clone(),
                ActivitySignals {
                    scan_started: item.roll_scan_started.clone(),
                    date_scanned: item.roll_date_scanned.clone(),
                    post_processing_started: item.roll_post_processing_started.clone(),
                    date_post_processed: item.roll_date_post_processed.clone(),
                    date_archived: item.roll_date_archived.clone(),
                    archive_na: item.roll_archive_na,
                    ..Default::default()
                },
            );
        }
        Ok(items)
    }

    // --- Self Development ---

    pub async fn get_self_dev_for_roll(
        db: &DatabaseConnection,
        roll_id: i32,
    ) -> Result<Option<development_self::Model>, DbErr> {
        DevelopmentSelf::find()
            .filter(development_self::Column::RollId.eq(roll_id))
            .one(db)
            .await
    }

    pub async fn get_self_dev_by_id(
        db: &DatabaseConnection,
        id: i32,
    ) -> Result<Option<development_self::Model>, DbErr> {
        DevelopmentSelf::find_by_id(id).one(db).await
    }

    pub async fn create_self_dev(
        db: &impl ConnectionTrait,
        model: development_self::ActiveModel,
    ) -> Result<development_self::Model, DbErr> {
        model.insert(db).await
    }

    pub async fn update_self_dev(
        db: &impl ConnectionTrait,
        model: development_self::ActiveModel,
    ) -> Result<development_self::Model, DbErr> {
        model.update(db).await
    }

    // --- Dev Stages ---

    pub async fn list_stages(
        db: &DatabaseConnection,
        development_self_id: i32,
    ) -> Result<Vec<dev_stage::Model>, DbErr> {
        DevStage::find()
            .filter(dev_stage::Column::DevelopmentSelfId.eq(development_self_id))
            .order_by_asc(dev_stage::Column::SortOrder)
            .all(db)
            .await
    }

    /// Replace all stages for a self-development record (delete-all-then-insert).
    pub async fn set_stages(
        db: &impl ConnectionTrait,
        development_self_id: i32,
        stages: Vec<StageInput>,
    ) -> Result<(), DbErr> {
        // Delete existing stages
        DevStage::delete_many()
            .filter(dev_stage::Column::DevelopmentSelfId.eq(development_self_id))
            .exec(db)
            .await?;

        // Bulk insert new stages
        if !stages.is_empty() {
            let models: Vec<dev_stage::ActiveModel> = stages
                .into_iter()
                .map(|stage| dev_stage::ActiveModel {
                    development_self_id: Set(development_self_id),
                    stage_name: Set(stage.stage_name),
                    duration_seconds: Set(stage.duration_seconds),
                    notes: Set(stage.notes),
                    sort_order: Set(stage.sort_order),
                    ..Default::default()
                })
                .collect();
            DevStage::insert_many(models).exec(db).await?;
        }
        Ok(())
    }

    // --- List all self-developments (with joined context) ---

    pub async fn list_all_self_devs(
        db: &DatabaseConnection,
    ) -> Result<Vec<SelfDevListItem>, DbErr> {
        let mut items = SelfDevListItem::find_by_statement(Statement::from_string(
            db.get_database_backend(),
            LIST_SELF_DEVS_SQL.to_string(),
        ))
        .all(db)
        .await?;
        for item in &mut items {
            (item.badge, item.group_key) = dev_roll_activity(
                false,
                item.date_processed.clone(),
                ActivitySignals {
                    scan_started: item.roll_scan_started.clone(),
                    date_scanned: item.roll_date_scanned.clone(),
                    post_processing_started: item.roll_post_processing_started.clone(),
                    date_post_processed: item.roll_date_post_processed.clone(),
                    date_archived: item.roll_date_archived.clone(),
                    archive_na: item.roll_archive_na,
                    ..Default::default()
                },
            );
        }
        Ok(items)
    }

    pub async fn list_stages_for_dev_ids(
        db: &DatabaseConnection,
        ids: Vec<i32>,
    ) -> Result<Vec<dev_stage::Model>, DbErr> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        DevStage::find()
            .filter(dev_stage::Column::DevelopmentSelfId.is_in(ids))
            .order_by_asc(dev_stage::Column::DevelopmentSelfId)
            .order_by_asc(dev_stage::Column::SortOrder)
            .all(db)
            .await
    }
}
