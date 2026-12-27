use sea_orm::*;
use serde::Serialize;

use crate::activity::{ActivitySignals, RollActivity, SHOOTING_GROUP_KEY, derive};
use crate::error::{DomainError, DomainResult, OptionExt};
use crate::friendly::{Op, friendly_txn_err};
use crate::inputs::{CreateRoll, LoadRoll, LoadedRoll, UpdateRoll};
use crate::patch::{now_string, today_string, trim_opt};
use crate::services::camera_service::CameraService;
use crate::services::film_stock_service::FilmStockService;
use crate::services::roll_event_service::RollEventService;
use crate::services::shot_service::ShotService;
use crate::validate::{
    require_date, require_nonempty, validate_date_opt, validate_non_negative_i32,
};
use ::entity::film_stock::FilmFormat;
use ::entity::lens_mount::Entity as LensMount;
use ::entity::roll::{self, Entity as Roll, PushPull};
use ::entity::roll_event::RollEventType;
use ::entity::{development_lab, development_self, shot};

/// Flat struct for rolls joined with camera and film stock data.
/// Mirrors the frontend's `RollWithDetails` TypeScript interface.
///
/// There is no stored `status` (ADR-0013): the lifecycle is derived from date
/// presence by [`crate::activity`]. The `self_dev_*` / `lab_dev_id` /
/// `negatives_date_received` join columns are the derivation's dev signals; the
/// handler wraps this row in a `RollView` that flattens in the derived
/// `activities`/`badge`/`group_key`/`done` fields.
#[derive(Debug, Serialize, FromQueryResult)]
pub struct RollWithDetails {
    // Roll fields
    pub id: i32,
    pub roll_id: String,
    pub camera_id: Option<i32>,
    pub film_stock_id: Option<i32>,
    pub lens_id: Option<i32>,
    pub frame_count: Option<i32>,
    pub date_loaded: Option<String>,
    pub date_finished: Option<String>,
    pub scan_started: Option<String>,
    pub date_scanned: Option<String>,
    pub post_processing_started: Option<String>,
    pub date_post_processed: Option<String>,
    pub date_archived: Option<String>,
    pub archive_location: Option<String>,
    pub archive_na: bool,
    pub archive_na_reason: Option<String>,
    pub push_pull: Option<PushPull>,
    pub notes: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    // Joined camera fields
    pub camera_brand: Option<String>,
    pub camera_model: Option<String>,
    // Joined film stock fields
    pub film_stock_brand: Option<String>,
    pub film_stock_name: Option<String>,
    pub film_stock_format: Option<FilmFormat>,
    pub film_stock_iso: Option<i32>,
    // Joined lens fields
    pub lens_brand: Option<String>,
    pub lens_name: Option<String>,
    // Aggregate: number of shots logged on this roll (for the frame counter)
    pub shot_count: i64,
    // Negatives-pickup ingredients (LEFT JOINed from the roll's lab dev + its lab).
    // All Option because a roll may have no lab dev. `negatives_deadline` is
    // date_received + retention (default 30), computed in SQL; the frontend
    // derives the live countdown/state from it. Dates are always full `YYYY-MM-DD`
    // (validate_date_opt rejects partials — ADR-0011), but the query keeps a
    // `length >= 10` guard as defense in depth: SQLite's date() yields garbage/NULL
    // for a bare `YYYY`/`YYYY-MM`, so a legacy partial shows no countdown, not a bogus one.
    pub lab_dev_id: Option<i32>,
    pub lab_name: Option<String>,
    pub negatives_date_received: Option<String>,
    pub negatives_deadline: Option<String>,
    pub date_negatives_picked_up: Option<String>,
    pub negatives_not_collecting: Option<bool>,
    // Self-dev signals for activity derivation (internal — not part of the wire
    // contract). `negatives_date_received` doubles as the lab dev's completion date.
    #[serde(skip)]
    pub self_dev_id: Option<i32>,
    #[serde(skip)]
    pub self_dev_date_processed: Option<String>,
}

impl RollWithDetails {
    /// The activity-derivation signals for this roll (ADR-0013).
    pub fn signals(&self) -> ActivitySignals {
        ActivitySignals {
            shot_count: self.shot_count,
            date_loaded: self.date_loaded.clone(),
            date_finished: self.date_finished.clone(),
            scan_started: self.scan_started.clone(),
            date_scanned: self.date_scanned.clone(),
            post_processing_started: self.post_processing_started.clone(),
            date_post_processed: self.date_post_processed.clone(),
            date_archived: self.date_archived.clone(),
            archive_na: self.archive_na,
            ..Default::default()
        }
        .with_dev(
            self.lab_dev_id,
            self.negatives_date_received.clone(),
            self.self_dev_id,
            self.self_dev_date_processed.clone(),
        )
    }

    /// The derived activity view (per-activity states, badge, group key).
    pub fn activity(&self) -> RollActivity {
        derive(&self.signals())
    }
}

const ROLLS_WITH_DETAILS_SQL: &str = "\
    SELECT r.id, r.roll_id, r.camera_id, r.film_stock_id, r.lens_id, \
           r.frame_count, r.date_loaded, r.date_finished, \
           r.scan_started, r.date_scanned, r.post_processing_started, \
           r.date_post_processed, r.date_archived, \
           r.archive_location, r.archive_na, r.archive_na_reason, \
           r.push_pull, r.notes, r.created_at, r.updated_at, \
           c.brand AS camera_brand, c.model AS camera_model, \
           fs.brand AS film_stock_brand, fs.name AS film_stock_name, \
           fs.format AS film_stock_format, fs.iso AS film_stock_iso, \
           l.brand AS lens_brand, \
           COALESCE(l.model, l.focal_length) AS lens_name, \
           (SELECT COUNT(*) FROM shots s WHERE s.roll_id = r.id) AS shot_count, \
           dl.id AS lab_dev_id, \
           lab.name AS lab_name, \
           dl.date_received AS negatives_date_received, \
           CASE WHEN dl.date_received IS NOT NULL AND length(dl.date_received) >= 10 \
                THEN date(dl.date_received, '+' || COALESCE(lab.negative_retention_days, 30) || ' days') \
                ELSE NULL END AS negatives_deadline, \
           dl.date_negatives_picked_up AS date_negatives_picked_up, \
           dl.negatives_not_collecting AS negatives_not_collecting, \
           ds.id AS self_dev_id, \
           ds.date_processed AS self_dev_date_processed \
    FROM rolls r \
    LEFT JOIN cameras c ON r.camera_id = c.id \
    LEFT JOIN film_stocks fs ON r.film_stock_id = fs.id \
    LEFT JOIN lenses l ON r.lens_id = l.id \
    LEFT JOIN development_labs dl ON dl.roll_id = r.id \
    LEFT JOIN labs lab ON dl.lab_id = lab.id \
    LEFT JOIN development_selves ds ON ds.roll_id = r.id";

/// A development record to synthesize during import so a dev-stage legacy status
/// derives its intended activity state (kammerz-gsj6). Lab vs self mirrors the
/// legacy status the paper note used; the completion date is an honest
/// lower-bound borrow (never fabricated) and is `None` when nothing recorded
/// exists to borrow — in which case the roll derives "Developing" rather than
/// done. Terminal statuses create no record (development derives implicitly-done
/// from a tail date — see `activity.rs`).
#[derive(Debug, PartialEq)]
pub enum ImportDevRecord {
    Lab { date_received: Option<String> },
    SelfDev { date_processed: Option<String> },
}

/// Data for a single shot during roll import.
pub struct ImportShotEntry {
    pub frame_number: String,
    pub aperture: Option<String>,
    pub shutter_speed: Option<String>,
    pub date: Option<String>,
    pub time: Option<String>,
    pub location: Option<String>,
    pub notes: Option<String>,
    pub lens_ids: Option<Vec<i32>>,
}

/// One of the dates a roll records as it moves through the lifecycle after
/// shooting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleDate {
    Finished,
    ScanStarted,
    Scanned,
    PostProcessingStarted,
    PostProcessed,
    Archived,
}

impl LifecycleDate {
    /// The phrase the refusal for a conflicting date uses.
    fn field_label(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::ScanStarted => "scan started",
            Self::Scanned => "scanned",
            Self::PostProcessingStarted => "post-processing started",
            Self::PostProcessed => "post-processed",
            Self::Archived => "archived",
        }
    }

    /// The date the roll already holds for this event.
    fn existing(self, row: &roll::Model) -> Option<&str> {
        match self {
            Self::Finished => row.date_finished.as_deref(),
            Self::ScanStarted => row.scan_started.as_deref(),
            Self::Scanned => row.date_scanned.as_deref(),
            Self::PostProcessingStarted => row.post_processing_started.as_deref(),
            Self::PostProcessed => row.date_post_processed.as_deref(),
            Self::Archived => row.date_archived.as_deref(),
        }
    }

    /// An update that sets only this event's date.
    fn into_update(self, date: String) -> UpdateRoll {
        let mut update = UpdateRoll::default();
        let slot = Some(Some(date));
        match self {
            Self::Finished => update.date_finished = slot,
            Self::ScanStarted => update.scan_started = slot,
            Self::Scanned => update.date_scanned = slot,
            Self::PostProcessingStarted => update.post_processing_started = slot,
            Self::PostProcessed => update.date_post_processed = slot,
            Self::Archived => update.date_archived = slot,
        }
        update
    }
}

/// What [`RollService::set_lifecycle_date`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum SetOutcome {
    Written,
    AlreadySet,
}

pub struct RollService;

impl RollService {
    pub async fn list_all_with_details(
        db: &DatabaseConnection,
    ) -> Result<Vec<RollWithDetails>, DbErr> {
        let sql = format!("{ROLLS_WITH_DETAILS_SQL} ORDER BY r.created_at DESC");
        RollWithDetails::find_by_statement(Statement::from_string(db.get_database_backend(), sql))
            .all(db)
            .await
    }

    pub async fn get_with_details(
        db: &DatabaseConnection,
        id: i32,
    ) -> Result<Option<RollWithDetails>, DbErr> {
        let sql = format!("{ROLLS_WITH_DETAILS_SQL} WHERE r.id = $1");
        RollWithDetails::find_by_statement(Statement::from_sql_and_values(
            db.get_database_backend(),
            &sql,
            [id.into()],
        ))
        .one(db)
        .await
    }

    pub async fn create(
        db: &impl ConnectionTrait,
        model: roll::ActiveModel,
    ) -> Result<roll::Model, DbErr> {
        model.insert(db).await
    }

    pub async fn update(
        db: &impl ConnectionTrait,
        model: roll::ActiveModel,
    ) -> Result<roll::Model, DbErr> {
        model.update(db).await
    }

    pub async fn delete(db: &DatabaseConnection, id: i32) -> Result<(), DbErr> {
        let res = Roll::delete_by_id(id).exec(db).await?;
        if res.rows_affected == 0 {
            return Err(DbErr::RecordNotFound(format!("Roll {id} not found")));
        }
        Ok(())
    }

    pub async fn list_for_camera(
        db: &DatabaseConnection,
        camera_id: i32,
    ) -> Result<Vec<RollWithDetails>, DbErr> {
        let sql =
            format!("{ROLLS_WITH_DETAILS_SQL} WHERE r.camera_id = $1 ORDER BY r.created_at DESC");
        RollWithDetails::find_by_statement(Statement::from_sql_and_values(
            db.get_database_backend(),
            &sql,
            [camera_id.into()],
        ))
        .all(db)
        .await
    }

    /// Refuses `label` when a roll already has it, ignoring case and
    /// surrounding whitespace.
    async fn refuse_label_in_use(db: &DatabaseConnection, label: &str) -> DomainResult<()> {
        // A roll is looked up by label ignoring case, so two labels that differ
        // only in case would leave both rolls unreachable by name. The unique
        // index compares exactly and does not catch that.
        let wanted = label.trim().to_lowercase();
        let labels: Vec<String> = Roll::find()
            .select_only()
            .column(roll::Column::RollId)
            .into_tuple()
            .all(db)
            .await?;
        match labels.iter().find(|l| l.trim().to_lowercase() == wanted) {
            Some(taken) => Err(DomainError::Validation(format!(
                "A roll is already labeled \"{taken}\". Choose another label."
            ))),
            None => Ok(()),
        }
    }

    /// The rolls loaded in the camera that are still in the shooting phase,
    /// ordered by label.
    pub async fn shooting_rolls_for_camera(
        db: &DatabaseConnection,
        camera_id: i32,
    ) -> DomainResult<Vec<RollWithDetails>> {
        let mut rolls: Vec<RollWithDetails> = Self::list_for_camera(db, camera_id)
            .await?
            .into_iter()
            .filter(|r| r.activity().group_key == SHOOTING_GROUP_KEY)
            .collect();
        rolls.sort_by(|a, b| a.roll_id.cmp(&b.roll_id));
        Ok(rolls)
    }

    /// Import a roll with its shots in a single transaction. An optional
    /// [`ImportDevRecord`] (for dev-stage legacy statuses) is inserted in the same
    /// transaction so the imported roll derives the right activity state
    /// (kammerz-gsj6).
    pub async fn import_roll(
        db: &DatabaseConnection,
        roll_model: roll::ActiveModel,
        shot_entries: Vec<ImportShotEntry>,
        dev: Option<ImportDevRecord>,
    ) -> Result<i32, TransactionError<DbErr>> {
        db.transaction::<_, i32, DbErr>(|txn| {
            Box::pin(async move {
                let roll_result = roll_model.insert(txn).await?;
                let new_roll_id = roll_result.id;

                // Bulk import emits only the founding roll_loaded event — per-shot
                // events are intentionally NOT logged, so an imported timeline has a
                // sensible start without dozens of shot entries.
                RollEventService::record(
                    txn,
                    new_roll_id,
                    RollEventType::RollLoaded,
                    None,
                    None,
                    "Roll loaded".to_string(),
                )
                .await?;

                let now = now_string();

                // Synthesize the dev record for a dev-stage import inside the same
                // transaction (rest defaulted, mirroring routes/development.rs — the
                // DB default handles negatives_not_collecting).
                match dev {
                    Some(ImportDevRecord::Lab { date_received }) => {
                        development_lab::ActiveModel {
                            roll_id: Set(new_roll_id),
                            date_received: Set(date_received),
                            created_at: Set(now.clone()),
                            updated_at: Set(now.clone()),
                            ..Default::default()
                        }
                        .insert(txn)
                        .await?;
                    }
                    Some(ImportDevRecord::SelfDev { date_processed }) => {
                        development_self::ActiveModel {
                            roll_id: Set(new_roll_id),
                            date_processed: Set(date_processed),
                            created_at: Set(now.clone()),
                            updated_at: Set(now.clone()),
                            ..Default::default()
                        }
                        .insert(txn)
                        .await?;
                    }
                    None => {}
                }

                for entry in shot_entries {
                    let shot_model = shot::ActiveModel {
                        roll_id: Set(new_roll_id),
                        frame_number: Set(entry.frame_number),
                        aperture: Set(entry.aperture),
                        shutter_speed: Set(entry.shutter_speed),
                        date: Set(entry.date),
                        time: Set(entry.time),
                        location: Set(entry.location),
                        notes: Set(entry.notes),
                        created_at: Set(now.clone()),
                        updated_at: Set(now.clone()),
                        ..Default::default()
                    };
                    let shot_result = shot_model.insert(txn).await?;

                    if let Some(lens_ids) = entry.lens_ids
                        && !lens_ids.is_empty()
                    {
                        ShotService::set_lenses_for_shot(txn, shot_result.id, lens_ids).await?;
                    }
                }

                Ok(new_roll_id)
            })
        })
        .await
    }

    /// Suggest a roll ID in YYMMDD-N format.
    pub async fn suggest_id(db: &DatabaseConnection) -> Result<String, DbErr> {
        let now = chrono::Local::now();
        let prefix = now.format("%y%m%d").to_string();

        #[derive(Debug, FromQueryResult)]
        struct MaxRow {
            max_suffix: i64,
        }

        // Derive the next suffix from the largest existing one, not a row count:
        // deleting a non-last same-day roll shrinks the count, so a count-based
        // suffix would re-suggest a surviving roll's id and fail the UNIQUE
        // constraint on roll_id (kammerz-cg1). substr strips the "YYMMDD-"
        // prefix; SQLite CAST reads a leading numeric prefix and ignores the
        // rest ("2-retry" -> 2), and a tail with no leading digits CASTs to 0 —
        // both harmless here.
        let stub = format!("{prefix}-");
        let pattern = format!("{prefix}-%");
        let row = MaxRow::find_by_statement(Statement::from_sql_and_values(
            db.get_database_backend(),
            "SELECT COALESCE(MAX(CAST(substr(roll_id, length($1) + 1) AS INTEGER)), 0) \
             AS max_suffix FROM rolls WHERE roll_id LIKE $2",
            [stub.into(), pattern.into()],
        ))
        .one(db)
        .await?;

        let next = row.map(|r| r.max_suffix).unwrap_or(0) + 1;
        Ok(format!("{prefix}-{next}"))
    }
}

impl RollService {
    /// Creates a roll and records its `RollLoaded` event, returning the new id.
    ///
    /// Validates the roll id, dates and frame count. A recorded archive date
    /// clears the archive N/A flag, since archiving is done or N/A, never both.
    ///
    /// # Errors
    ///
    /// `DomainError::Validation` for a bad field or a constraint violation.
    pub async fn create_roll(db: &DatabaseConnection, data: CreateRoll) -> DomainResult<i32> {
        validate_date_opt("date_loaded", &data.date_loaded)?;
        validate_date_opt("date_finished", &data.date_finished)?;
        validate_date_opt("scan_started", &data.scan_started)?;
        validate_date_opt("date_scanned", &data.date_scanned)?;
        validate_date_opt("post_processing_started", &data.post_processing_started)?;
        validate_date_opt("date_post_processed", &data.date_post_processed)?;
        validate_date_opt("date_archived", &data.date_archived)?;
        let roll_id = require_nonempty("roll_id", &data.roll_id)?;
        validate_non_negative_i32("frame_count", data.frame_count)?;

        // Archiving is done XOR N/A (ADR-0013): a recorded archive date wins and
        // clears the N/A flag.
        let has_archive_date = data
            .date_archived
            .as_ref()
            .is_some_and(|s| !s.trim().is_empty());
        let archive_na = data.archive_na.unwrap_or(false) && !has_archive_date;

        let now = now_string();
        let model = roll::ActiveModel {
            roll_id: Set(roll_id),
            camera_id: Set(data.camera_id),
            film_stock_id: Set(data.film_stock_id),
            lens_id: Set(data.lens_id),
            frame_count: Set(data.frame_count),
            date_loaded: trim_opt(data.date_loaded),
            date_finished: trim_opt(data.date_finished),
            scan_started: trim_opt(data.scan_started),
            date_scanned: trim_opt(data.date_scanned),
            post_processing_started: trim_opt(data.post_processing_started),
            date_post_processed: trim_opt(data.date_post_processed),
            date_archived: trim_opt(data.date_archived),
            archive_location: trim_opt(data.archive_location),
            archive_na: Set(archive_na),
            archive_na_reason: trim_opt(data.archive_na_reason),
            push_pull: Set(data.push_pull),
            notes: trim_opt(data.notes),
            created_at: Set(now.clone()),
            updated_at: Set(now),
            ..Default::default()
        };
        let created_id = db
            .transaction::<_, i32, DbErr>(|txn| {
                Box::pin(async move {
                    let result = RollService::create(txn, model).await?;
                    RollEventService::record(
                        txn,
                        result.id,
                        RollEventType::RollLoaded,
                        None,
                        None,
                        "Roll loaded".to_string(),
                    )
                    .await?;
                    Ok(result.id)
                })
            })
            .await
            .map_err(|e| friendly_txn_err("roll", Op::Write, e))?;
        Ok(created_id)
    }

    /// Applies a partial update to the roll with `id`.
    ///
    /// Setting an archive date clears the archive N/A flag, and setting the
    /// flag clears the date. When both are set, the date wins.
    ///
    /// # Errors
    ///
    /// `DomainError::NotFound` when no roll has `id`, and
    /// `DomainError::Validation` for a bad field or a constraint violation.
    pub async fn update_roll(
        db: &DatabaseConnection,
        id: i32,
        data: UpdateRoll,
    ) -> DomainResult<()> {
        let existing = roll::Entity::find_by_id(id)
            .one(db)
            .await?
            .or_not_found("Roll", id)?;

        if let Some(v) = &data.date_loaded {
            validate_date_opt("date_loaded", v)?;
        }
        if let Some(v) = &data.date_finished {
            validate_date_opt("date_finished", v)?;
        }
        if let Some(v) = &data.scan_started {
            validate_date_opt("scan_started", v)?;
        }
        if let Some(v) = &data.date_scanned {
            validate_date_opt("date_scanned", v)?;
        }
        if let Some(v) = &data.post_processing_started {
            validate_date_opt("post_processing_started", v)?;
        }
        if let Some(v) = &data.date_post_processed {
            validate_date_opt("date_post_processed", v)?;
        }
        if let Some(v) = &data.date_archived {
            validate_date_opt("date_archived", v)?;
        }
        if let Some(v) = data.frame_count {
            validate_non_negative_i32("frame_count", v)?;
        }

        let now = now_string();
        let mut model: roll::ActiveModel = existing.into();

        if let Some(v) = data.roll_id {
            model.roll_id = Set(require_nonempty("roll_id", &v)?);
        }
        if let Some(v) = data.camera_id {
            model.camera_id = Set(v);
        }
        if let Some(v) = data.film_stock_id {
            model.film_stock_id = Set(v);
        }
        if let Some(v) = data.lens_id {
            model.lens_id = Set(v);
        }
        if let Some(v) = data.frame_count {
            model.frame_count = Set(v);
        }
        if let Some(v) = data.date_loaded {
            model.date_loaded = trim_opt(v);
        }
        if let Some(v) = data.date_finished {
            model.date_finished = trim_opt(v);
        }
        if let Some(v) = data.scan_started {
            model.scan_started = trim_opt(v);
        }
        if let Some(v) = data.date_scanned {
            model.date_scanned = trim_opt(v);
        }
        if let Some(v) = data.post_processing_started {
            model.post_processing_started = trim_opt(v);
        }
        if let Some(v) = data.date_post_processed {
            model.date_post_processed = trim_opt(v);
        }
        if let Some(v) = data.date_archived {
            model.date_archived = trim_opt(v);
        }
        if let Some(v) = data.archive_location {
            model.archive_location = trim_opt(v);
        }
        if let Some(v) = data.archive_na {
            model.archive_na = Set(v);
        }
        if let Some(v) = data.archive_na_reason {
            model.archive_na_reason = trim_opt(v);
        }
        if let Some(v) = data.push_pull {
            model.push_pull = Set(v);
        }
        if let Some(v) = data.notes {
            model.notes = trim_opt(v);
        }

        // Archiving is done XOR N/A (ADR-0013): whichever this update sets wins and
        // clears the other. A recorded archive date takes priority.
        let sets_archive_date =
            matches!(&model.date_archived, Set(Some(s)) if !s.trim().is_empty());
        if sets_archive_date {
            model.archive_na = Set(false);
        } else if matches!(&model.archive_na, Set(true)) {
            model.date_archived = Set(None);
        }

        model.updated_at = Set(now);

        db.transaction::<_, (), DbErr>(|txn| {
            Box::pin(async move {
                RollService::update(txn, model).await?;
                Ok(())
            })
        })
        .await
        .map_err(|e| friendly_txn_err("roll", Op::Write, e))?;
        Ok(())
    }

    /// Records one lifecycle date on a roll.
    ///
    /// The same date again is [`SetOutcome::AlreadySet`] and writes nothing.
    /// `archive_location` is used only with [`LifecycleDate::Archived`]. It is
    /// stored when the roll has no location yet, and with the same date again
    /// it is the one thing written. The order of the lifecycle is not enforced.
    ///
    /// # Errors
    ///
    /// `DomainError::Validation` for a date that is not `YYYY-MM-DD`, for a
    /// roll marked as not being archived, and for a roll that already has a
    /// different date for this event or a different archive location (the
    /// message names the stored value).
    /// `DomainError::NotFound` when no roll has `roll_id`.
    pub async fn set_lifecycle_date(
        db: &DatabaseConnection,
        roll_id: i32,
        which: LifecycleDate,
        date: &str,
        archive_location: Option<String>,
    ) -> DomainResult<SetOutcome> {
        let date = require_date("date", date)?;
        let date = date.as_str();

        // The read, the comparison and the write are separate statements, not
        // one transaction. This relies on the catalog having a single writer in
        // practice; a concurrent write between the check and the update would
        // not be detected.
        let row = roll::Entity::find_by_id(roll_id)
            .one(db)
            .await?
            .or_not_found("Roll", roll_id)?;
        if which == LifecycleDate::Archived && row.archive_na {
            return Err(DomainError::Validation(format!(
                "Roll {} is marked as not being archived. Change that in the app.",
                row.roll_id
            )));
        }
        // A location is a first fact only for an archived roll that has none.
        let has_location = row
            .archive_location
            .as_deref()
            .is_some_and(|l| !l.trim().is_empty());
        let given_location = archive_location
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty() && which == LifecycleDate::Archived);
        if let (Some(given), Some(stored)) = (&given_location, &row.archive_location)
            && has_location
            && stored.trim() != given
        {
            return Err(DomainError::Validation(format!(
                "Roll {} already has archive location {}. Change it in the app.",
                row.roll_id,
                stored.trim()
            )));
        }
        let new_location = given_location.filter(|_| !has_location);

        let mut update = match which.existing(&row).filter(|v| !v.trim().is_empty()) {
            None => which.into_update(date.to_string()),
            Some(existing) if existing != date => {
                return Err(DomainError::Validation(format!(
                    "Roll {} already has {} {existing}. Change it in the app.",
                    row.roll_id,
                    which.field_label()
                )));
            }
            Some(_) if new_location.is_none() => return Ok(SetOutcome::AlreadySet),
            Some(_) => UpdateRoll::default(),
        };
        update.archive_location = new_location.map(Some);
        Self::update_roll(db, roll_id, update).await?;
        Ok(SetOutcome::Written)
    }

    /// Loads a roll into a camera and returns what was stored.
    ///
    /// Omitted fields take the defaults described on [`LoadRoll`]. The roll's
    /// lens is the one named, which on a fixed-lens camera must be its own
    /// lens; with none named it is the camera's fixed lens, else the camera's
    /// default lens.
    ///
    /// # Errors
    ///
    /// `DomainError::NotFound` when the camera or the film stock does not
    /// exist. `DomainError::Validation` when the lens fails
    /// [`CameraService::check_named_lens`], when a roll already has the label
    /// (ignoring case and surrounding whitespace), and for the errors of
    /// [`RollService::create_roll`].
    pub async fn load_roll(db: &DatabaseConnection, input: LoadRoll) -> DomainResult<LoadedRoll> {
        let camera = CameraService::get_by_id(db, input.camera_id)
            .await?
            .or_not_found("Camera", input.camera_id)?;
        let stock = FilmStockService::get_by_id(db, input.film_stock_id)
            .await?
            .or_not_found("Film stock", input.film_stock_id)?;
        let mount = LensMount::find_by_id(camera.lens_mount_id).one(db).await?;
        let fixed_lens = match &mount {
            Some(mount) => CameraService::check_named_lens(&camera, mount, input.lens_id)?,
            None => None,
        };
        let lens_id = fixed_lens.or(input.lens_id).or(camera.default_lens_id);
        let frame_count = input
            .frame_count
            .or(stock.exposure_count.filter(|&count| count > 1));
        let date = match &input.date {
            Some(date) => require_date("date", date)?,
            None => today_string(),
        };
        let label = match input.label {
            Some(label) => {
                let label = require_nonempty("label", &label)?;
                Self::refuse_label_in_use(db, &label).await?;
                label
            }
            None => Self::suggest_id(db).await?,
        };

        let id = Self::create_roll(
            db,
            CreateRoll {
                roll_id: label.clone(),
                camera_id: Some(camera.id),
                film_stock_id: Some(stock.id),
                lens_id,
                frame_count,
                date_loaded: Some(date.clone()),
                notes: input.notes,
                ..Default::default()
            },
        )
        .await?;
        Ok(LoadedRoll {
            id,
            label,
            date,
            lens_id,
            frame_count,
        })
    }
}
