use std::collections::HashMap;

use sea_orm::*;

use crate::error::{DbOptionExt, DomainError, DomainResult, OptionExt};
use crate::friendly::{Op, friendly_txn_err};
use crate::inputs::{CreateShot, LogShot, LoggedShot, ShotCorrection, UpdateShot};
use crate::patch::{now_string, today_string, trim, trim_opt};
use crate::services::camera_service::{CameraService, FIXED_LENS_MOUNT};
use crate::services::roll_event_service::RollEventService;
use crate::services::roll_service::{RollService, RollWithDetails};
use crate::validate::{
    require_date, require_nonempty, validate_date_opt, validate_lat, validate_lon, validate_time,
};
use ::entity::camera::{self, Entity as Camera};
use ::entity::lens_mount::{self, Entity as LensMount};
use ::entity::roll_event::{RefKind, RollEventType};
use ::entity::shot::{self, Entity as Shot};
use ::entity::shot_lens::{self, Entity as ShotLens};

pub struct ShotService;

impl ShotService {
    /// Logs a shot, links its lenses and records a `ShotLogged` event on the
    /// roll, returning the new shot id.
    ///
    /// # Errors
    ///
    /// `DomainError::Validation` for a bad field, an unknown roll or lens, or a
    /// constraint violation. `DomainError::Database` for any other failure.
    pub async fn create_shot(db: &DatabaseConnection, input: CreateShot) -> DomainResult<i32> {
        validate_date_opt("date", &input.date)?;
        validate_time("time", &input.time)?;
        require_nonempty("frame_number", &input.frame_number)?;
        validate_lat("gps_lat", input.gps_lat)?;
        validate_lon("gps_lon", input.gps_lon)?;

        let now = now_string();
        let id = db
            .transaction::<_, i32, DbErr>(|txn| {
                Box::pin(async move {
                    let model = shot::ActiveModel {
                        roll_id: Set(input.roll_id),
                        frame_number: trim(input.frame_number),
                        aperture: trim_opt(input.aperture),
                        shutter_speed: trim_opt(input.shutter_speed),
                        date: trim_opt(input.date),
                        time: trim_opt(input.time),
                        location: trim_opt(input.location),
                        gps_lat: Set(input.gps_lat),
                        gps_lon: Set(input.gps_lon),
                        notes: trim_opt(input.notes),
                        created_at: Set(now.clone()),
                        updated_at: Set(now),
                        ..Default::default()
                    };
                    let result = ShotService::create(txn, model).await?;

                    if let Some(lens_ids) = input.lens_ids
                        && !lens_ids.is_empty()
                    {
                        ShotService::set_lenses_for_shot(txn, result.id, lens_ids).await?;
                    }

                    // The Shooting activity derives from shot presence (ADR-0013),
                    // so there is no stored status to advance.
                    RollEventService::record(
                        txn,
                        input.roll_id,
                        RollEventType::ShotLogged,
                        Some(RefKind::Shot),
                        Some(result.id),
                        format!("Frame {} logged", result.frame_number),
                    )
                    .await?;

                    Ok(result.id)
                })
            })
            .await
            .map_err(|e| friendly_txn_err("shot", Op::Write, e))?;
        Ok(id)
    }

    /// Applies a partial update to the shot with `id`, replaces its lens links
    /// when `lens_ids` is given, and records a `ShotEdited` event on its roll.
    ///
    /// # Errors
    ///
    /// `DomainError::NotFound` when no shot has `id`. `DomainError::Validation`
    /// for a bad field, an unknown lens, or a constraint violation.
    /// `DomainError::Database` for any other failure.
    pub async fn update_shot(
        db: &DatabaseConnection,
        id: i32,
        input: UpdateShot,
    ) -> DomainResult<()> {
        let existing = Shot::find_by_id(id)
            .one(db)
            .await?
            .or_not_found("Shot", id)?;
        let roll_id = existing.roll_id;

        if let Some(v) = &input.date {
            validate_date_opt("date", v)?;
        }
        if let Some(v) = &input.time {
            validate_time("time", v)?;
        }
        if let Some(v) = &input.frame_number {
            require_nonempty("frame_number", v)?;
        }
        if let Some(v) = input.gps_lat {
            validate_lat("gps_lat", v)?;
        }
        if let Some(v) = input.gps_lon {
            validate_lon("gps_lon", v)?;
        }

        let now = now_string();
        db.transaction::<_, (), DbErr>(|txn| {
            Box::pin(async move {
                let mut model: shot::ActiveModel = existing.into();

                if let Some(v) = input.frame_number {
                    model.frame_number = trim(v);
                }
                if let Some(v) = input.aperture {
                    model.aperture = trim_opt(v);
                }
                if let Some(v) = input.shutter_speed {
                    model.shutter_speed = trim_opt(v);
                }
                if let Some(v) = input.date {
                    model.date = trim_opt(v);
                }
                if let Some(v) = input.time {
                    model.time = trim_opt(v);
                }
                if let Some(v) = input.location {
                    model.location = trim_opt(v);
                }
                if let Some(v) = input.gps_lat {
                    model.gps_lat = Set(v);
                }
                if let Some(v) = input.gps_lon {
                    model.gps_lon = Set(v);
                }
                if let Some(v) = input.notes {
                    model.notes = trim_opt(v);
                }
                model.updated_at = Set(now);

                ShotService::update(txn, model).await?;

                if let Some(lens_ids) = input.lens_ids {
                    ShotService::set_lenses_for_shot(txn, id, lens_ids).await?;
                }

                RollEventService::record(
                    txn,
                    roll_id,
                    RollEventType::ShotEdited,
                    Some(RefKind::Shot),
                    Some(id),
                    "Shot edited".to_string(),
                )
                .await?;

                Ok(())
            })
        })
        .await
        .map_err(|e| friendly_txn_err("shot", Op::Write, e))?;
        Ok(())
    }

    /// Deletes the shot with `id`, along with its lens links, and records a
    /// `ShotDeleted` event on its roll.
    ///
    /// # Errors
    ///
    /// `DomainError::NotFound` when no shot has `id`. `DomainError::Validation`
    /// when a constraint blocks the delete. `DomainError::Database` for any
    /// other failure.
    pub async fn delete_shot(db: &DatabaseConnection, id: i32) -> DomainResult<()> {
        db.transaction::<_, (), DbErr>(|txn| {
            Box::pin(async move {
                // The roll id is read first because the event outlives the shot.
                let shot_record = Shot::find_by_id(id).one(txn).await?.or_404_db("Shot", id)?;
                let roll_id = shot_record.roll_id;

                // The lens links cascade by foreign key. The Shooting activity
                // re-derives from the remaining shots (ADR-0013).
                Shot::delete_by_id(id).exec(txn).await?;

                RollEventService::record(
                    txn,
                    roll_id,
                    RollEventType::ShotDeleted,
                    None,
                    None,
                    format!("Frame {} deleted", shot_record.frame_number),
                )
                .await?;

                Ok(())
            })
        })
        .await
        .map_err(|e| friendly_txn_err("shot", Op::Delete, e))?;
        Ok(())
    }
    pub async fn list_for_roll(
        db: &DatabaseConnection,
        roll_id: i32,
    ) -> Result<Vec<shot::Model>, DbErr> {
        shot::Model::find_by_statement(Statement::from_sql_and_values(
            db.get_database_backend(),
            r#"SELECT * FROM shots WHERE roll_id = $1
               ORDER BY CAST(frame_number AS INTEGER), frame_number, id"#,
            vec![roll_id.into()],
        ))
        .all(db)
        .await
    }

    /// The frame number of each roll's last shot, keyed by roll id, in the order
    /// [`Self::list_for_roll`] uses. A roll without shots has no entry.
    pub async fn last_frame_by_roll(
        db: &DatabaseConnection,
    ) -> Result<HashMap<i32, String>, DbErr> {
        #[derive(Debug, FromQueryResult)]
        struct FrameRow {
            roll_id: i32,
            frame_number: String,
        }
        let rows = FrameRow::find_by_statement(Statement::from_string(
            db.get_database_backend(),
            "SELECT roll_id, frame_number FROM shots \
             ORDER BY roll_id, CAST(frame_number AS INTEGER), frame_number, id",
        ))
        .all(db)
        .await?;
        // Later rows overwrite earlier ones, which leaves the last shot of each roll.
        Ok(rows
            .into_iter()
            .map(|r| (r.roll_id, r.frame_number))
            .collect())
    }

    pub async fn get_by_id(db: &DatabaseConnection, id: i32) -> Result<Option<shot::Model>, DbErr> {
        Shot::find_by_id(id).one(db).await
    }

    pub async fn create(
        db: &impl ConnectionTrait,
        model: shot::ActiveModel,
    ) -> Result<shot::Model, DbErr> {
        model.insert(db).await
    }

    pub async fn update(
        db: &impl ConnectionTrait,
        model: shot::ActiveModel,
    ) -> Result<shot::Model, DbErr> {
        model.update(db).await
    }

    // --- Shot-Lens junction ---

    pub async fn get_lenses_for_shot(
        db: &DatabaseConnection,
        shot_id: i32,
    ) -> Result<Vec<i32>, DbErr> {
        let rows = ShotLens::find()
            .filter(shot_lens::Column::ShotId.eq(shot_id))
            .all(db)
            .await?;
        Ok(rows.into_iter().map(|r| r.lens_id).collect())
    }

    pub async fn set_lenses_for_shot(
        db: &impl ConnectionTrait,
        shot_id: i32,
        lens_ids: Vec<i32>,
    ) -> Result<(), DbErr> {
        // Delete all existing
        ShotLens::delete_many()
            .filter(shot_lens::Column::ShotId.eq(shot_id))
            .exec(db)
            .await?;

        // Bulk insert new
        if !lens_ids.is_empty() {
            let models: Vec<shot_lens::ActiveModel> = lens_ids
                .into_iter()
                .map(|lens_id| shot_lens::ActiveModel {
                    shot_id: Set(shot_id),
                    lens_id: Set(lens_id),
                })
                .collect();
            ShotLens::insert_many(models).exec(db).await?;
        }
        Ok(())
    }

    /// Batch-load all shot-lens associations for every shot in a roll (single
    /// query), ordered by shot and then by the order the lenses were linked.
    pub async fn get_lenses_for_roll_shots(
        db: &DatabaseConnection,
        roll_id: i32,
    ) -> Result<Vec<(i32, i32)>, DbErr> {
        #[derive(Debug, FromQueryResult)]
        struct ShotLensRow {
            shot_id: i32,
            lens_id: i32,
        }
        let rows = ShotLensRow::find_by_statement(Statement::from_sql_and_values(
            db.get_database_backend(),
            r#"SELECT sl.shot_id, sl.lens_id
               FROM shot_lenses sl
               JOIN shots s ON s.id = sl.shot_id
               WHERE s.roll_id = $1
               ORDER BY sl.shot_id, sl.rowid"#,
            vec![roll_id.into()],
        ))
        .all(db)
        .await?;
        Ok(rows.into_iter().map(|r| (r.shot_id, r.lens_id)).collect())
    }

    // --- Logging from a frame counter ---

    /// The lens a new shot on this roll gets when none is named: the camera's
    /// fixed lens, else the lens of the roll's most recently logged shot that
    /// has one, else the roll's default lens, else the camera's default lens.
    /// A shot with several lenses contributes its first linked lens.
    ///
    /// # Errors
    ///
    /// `DomainError::NotFound` when no roll has `roll_id`.
    pub async fn default_lens_for_roll(
        db: &DatabaseConnection,
        roll_id: i32,
    ) -> DomainResult<Option<i32>> {
        let roll = Self::roll(db, roll_id).await?;
        Self::default_lens_of(db, &roll).await
    }

    async fn default_lens_of(
        db: &DatabaseConnection,
        roll: &RollWithDetails,
    ) -> DomainResult<Option<i32>> {
        let roll_id = roll.id;
        // A fixed-lens camera never falls through to another lens. When the
        // catalog does not record its lens, the shot has none.
        if let Some((camera, mount)) = Self::camera_and_mount(db, roll).await?
            && mount.name == FIXED_LENS_MOUNT
        {
            return Ok(camera.default_lens_id);
        }
        let shots = Self::list_for_roll(db, roll_id).await?;
        let links = Self::get_lenses_for_roll_shots(db, roll_id).await?;
        // Only the last shot counts, as in the app's shot dialog: a last shot
        // without a lens falls through to the roll's default.
        let last_used = shots
            .last()
            .and_then(|s| links.iter().find(|(shot_id, _)| *shot_id == s.id))
            .map(|(_, lens_id)| *lens_id);
        if last_used.is_some() {
            return Ok(last_used);
        }
        if roll.lens_id.is_some() {
            return Ok(roll.lens_id);
        }
        match roll.camera_id {
            Some(camera_id) => Ok(CameraService::get_by_id(db, camera_id)
                .await?
                .and_then(|c| c.default_lens_id)),
            None => Ok(None),
        }
    }

    /// The fixed lens of the roll's camera, when the camera's mount is the
    /// fixed-lens mount. A roll without a camera has none.
    ///
    /// # Errors
    ///
    /// `DomainError::NotFound` when no roll has `roll_id`.
    pub async fn fixed_lens_for_roll(
        db: &DatabaseConnection,
        roll_id: i32,
    ) -> DomainResult<Option<i32>> {
        let roll = Self::roll(db, roll_id).await?;
        Self::fixed_lens_of(db, &roll).await
    }

    async fn roll(db: &DatabaseConnection, roll_id: i32) -> DomainResult<RollWithDetails> {
        RollService::get_with_details(db, roll_id)
            .await?
            .or_not_found("Roll", roll_id)
    }

    async fn fixed_lens_of(
        db: &DatabaseConnection,
        roll: &RollWithDetails,
    ) -> DomainResult<Option<i32>> {
        Ok(Self::camera_and_mount(db, roll)
            .await?
            .and_then(|(camera, mount)| CameraService::fixed_lens_id(&camera, &mount)))
    }

    /// Applies [`CameraService::check_named_lens`] to the roll's camera. A roll
    /// without a camera accepts any lens.
    async fn check_named_lens(
        db: &DatabaseConnection,
        roll: &RollWithDetails,
        named: Option<i32>,
    ) -> DomainResult<()> {
        if let Some((camera, mount)) = Self::camera_and_mount(db, roll).await? {
            CameraService::check_named_lens(&camera, &mount, named)?;
        }
        Ok(())
    }

    async fn camera_and_mount(
        db: &DatabaseConnection,
        roll: &RollWithDetails,
    ) -> DomainResult<Option<(camera::Model, lens_mount::Model)>> {
        let Some(camera_id) = roll.camera_id else {
            return Ok(None);
        };
        let Some(camera) = Camera::find_by_id(camera_id).one(db).await? else {
            return Ok(None);
        };
        let mount = LensMount::find_by_id(camera.lens_mount_id).one(db).await?;
        Ok(mount.map(|mount| (camera, mount)))
    }

    /// Logs a shot from a frame counter reading. The shot's frame is the
    /// reading minus one, or the next expected frame when there is no reading.
    /// Every check runs before the one write, so a refusal leaves the roll
    /// untouched.
    ///
    /// # Errors
    ///
    /// `DomainError::Validation` when the reading is below 1, the frame is
    /// already logged on the roll or lies inside a logged range such as `21-24`,
    /// the frame differs from the next expected one
    /// (ahead or behind it) without `confirm_gap`, or a lens other than the camera's fixed lens
    /// is named. The gap check applies only when a reading is given and every
    /// entry on the roll is a frame number or a range of them. `DomainError::NotFound` when no
    /// roll has the id. Any error [`Self::create_shot`] reports.
    pub async fn log_shot(db: &DatabaseConnection, input: LogShot) -> DomainResult<LoggedShot> {
        if input.counter_reading.is_some_and(|reading| reading < 1) {
            return Err(DomainError::Validation(
                "counter_reading must be 1 or more.".to_string(),
            ));
        }
        let roll = Self::roll(db, input.roll_id).await?;

        // The checks and the write are separate statements, not one
        // transaction. This relies on the catalog having a single writer in
        // practice; a concurrent write between the checks and the write would
        // not be detected. A duplicate frame from two simultaneous calls is
        // still refused, because the unique constraint on a roll's frame number
        // rejects the second insert.
        let existing = Self::list_for_roll(db, roll.id).await?;
        // An entry such as `21-24` stands for every frame in the range, so the
        // next frame follows the range and a frame inside it is taken.
        let after_ranges = existing
            .iter()
            .filter_map(|s| frame_span(&s.frame_number))
            .filter(|(first, last)| first != last)
            .map(|(_, last)| last.saturating_add(1))
            .max();
        let suggested = Self::suggest_next_frame(db, roll.id).await?;
        let expected = match (after_ranges, suggested.parse::<i64>()) {
            (Some(after), Ok(next)) => after.max(next).to_string(),
            _ => suggested,
        };
        let frame = match input.counter_reading {
            Some(reading) => (reading - 1).to_string(),
            None => expected.clone(),
        };

        if existing.iter().any(|s| same_frame(&s.frame_number, &frame)) {
            return Err(DomainError::Validation(format!(
                "Frame {frame} is already logged on this roll. Nothing was logged."
            )));
        }
        if let Some(entry) = overlapping_entry(&existing, &frame, None) {
            return Err(DomainError::Validation(format!(
                "Frame {frame} is covered by the entry {} on this roll. Nothing was logged.",
                entry.frame_number.trim()
            )));
        }

        let all_numbered = existing
            .iter()
            .all(|s| frame_span(&s.frame_number).is_some());
        if input.counter_reading.is_some()
            && all_numbered
            && frame != expected
            && !input.confirm_gap
        {
            return Err(DomainError::Validation(format!(
                "The counter implies frame {frame}, but the catalog expects frame {expected}. \
                 Nothing was logged. Ask the owner which frame is right, \
                 and set confirm_gap only once the owner confirms frame {frame}."
            )));
        }

        Self::check_named_lens(db, &roll, input.lens_id).await?;

        let lens_id = match input.lens_id {
            Some(id) => Some(id),
            None => Self::default_lens_of(db, &roll).await?,
        };
        let date = match &input.date {
            Some(date) => require_date("date", date)?,
            None => today_string(),
        };

        let shot_id = Self::create_shot(
            db,
            CreateShot {
                roll_id: roll.id,
                frame_number: frame.clone(),
                aperture: input.aperture,
                shutter_speed: input.shutter_speed,
                date: Some(date.clone()),
                time: input.time,
                location: input.location,
                gps_lat: None,
                gps_lon: None,
                notes: input.notes,
                lens_ids: lens_id.map(|id| vec![id]),
            },
        )
        .await?;
        Ok(LoggedShot {
            shot_id,
            frame_number: frame,
            date,
            lens_id,
        })
    }

    /// Corrects the shot on roll `roll_id` whose frame is `frame`, returning
    /// its id. A given field replaces the stored value and an omitted field is
    /// left alone; a field given as an empty or whitespace-only string counts
    /// as omitted. A given lens replaces the shot's lens links. Every check
    /// runs before the one write, so a refusal leaves the shot untouched.
    ///
    /// # Errors
    ///
    /// `DomainError::Validation` when nothing is given, `new_frame` is a
    /// different shot's frame, more than one shot on the roll has `frame`, or
    /// a lens other than the camera's fixed lens is named. `DomainError::NotFound`
    /// when no roll has the id or no shot on it has `frame`. Any error
    /// [`Self::update_shot`] reports.
    pub async fn correct_shot(
        db: &DatabaseConnection,
        roll_id: i32,
        frame: &str,
        correction: ShotCorrection,
    ) -> DomainResult<i32> {
        let given = |v: Option<String>| v.filter(|s| !s.trim().is_empty());
        let new_frame = given(correction.new_frame);
        let aperture = given(correction.aperture);
        let shutter_speed = given(correction.shutter_speed);
        let date = given(correction.date);
        let time = given(correction.time);
        let location = given(correction.location);
        let notes = given(correction.notes);
        if new_frame.is_none()
            && correction.lens_id.is_none()
            && aperture.is_none()
            && shutter_speed.is_none()
            && date.is_none()
            && time.is_none()
            && location.is_none()
            && notes.is_none()
        {
            return Err(DomainError::Validation("Nothing to change.".to_string()));
        }

        let roll = Self::roll(db, roll_id).await?;
        let shots = Self::list_for_roll(db, roll_id).await?;
        let matching: Vec<&shot::Model> = shots
            .iter()
            .filter(|s| same_frame(&s.frame_number, frame))
            .collect();
        let target = match matching.as_slice() {
            [] => {
                return Err(DomainError::NotFound(format!(
                    "Roll {} has no frame {frame}.",
                    roll.roll_id
                )));
            }
            [only] => *only,
            _ => {
                return Err(DomainError::Validation(format!(
                    "Roll {} has more than one frame {frame}. Correct it in the app.",
                    roll.roll_id
                )));
            }
        };
        if let Some(other) = overlapping_entry(&shots, &target.frame_number, Some(target.id)) {
            return Err(DomainError::Validation(format!(
                "Roll {} has two entries that cover frame {frame}: {} and {}. Correct it in the app.",
                roll.roll_id,
                target.frame_number.trim(),
                other.frame_number.trim()
            )));
        }

        if let Some(wanted) = &new_frame
            && shots
                .iter()
                .any(|s| s.id != target.id && same_frame(&s.frame_number, wanted))
        {
            return Err(DomainError::Validation(format!(
                "Frame {} is already logged on this roll.",
                wanted.trim()
            )));
        }
        if let Some(wanted) = &new_frame
            && let Some(entry) = overlapping_entry(&shots, wanted, Some(target.id))
        {
            return Err(DomainError::Validation(format!(
                "Frame {} is covered by the entry {} on this roll.",
                wanted.trim(),
                entry.frame_number.trim()
            )));
        }

        Self::check_named_lens(db, &roll, correction.lens_id).await?;
        // A correction names one lens, and writing it replaces every link.
        if correction.lens_id.is_some() && Self::get_lenses_for_shot(db, target.id).await?.len() > 1
        {
            return Err(DomainError::Validation(
                "This shot has more than one lens. Change its lenses in the app.".to_string(),
            ));
        }

        let id = target.id;
        // An omitted lens maps to `None`, which `update_shot` reads as "leave
        // the lens links alone".
        Self::update_shot(
            db,
            id,
            UpdateShot {
                frame_number: new_frame,
                aperture: aperture.map(Some),
                shutter_speed: shutter_speed.map(Some),
                date: date.map(Some),
                time: time.map(Some),
                location: location.map(Some),
                notes: notes.map(Some),
                lens_ids: correction.lens_id.map(|l| vec![l]),
                ..Default::default()
            },
        )
        .await?;
        Ok(id)
    }

    // --- Helpers ---

    pub async fn suggest_next_frame(
        db: &DatabaseConnection,
        roll_id: i32,
    ) -> Result<String, DbErr> {
        #[derive(Debug, FromQueryResult)]
        struct MaxRow {
            max_frame: Option<i64>,
        }
        let row = MaxRow::find_by_statement(Statement::from_sql_and_values(
            db.get_database_backend(),
            "SELECT MAX(CAST(frame_number AS INTEGER)) AS max_frame FROM shots WHERE roll_id = $1",
            [roll_id.into()],
        ))
        .one(db)
        .await?;

        let max_num = row.and_then(|r| r.max_frame).unwrap_or(0);
        Ok(max_num.saturating_add(1).to_string())
    }

    pub async fn count_for_roll(db: &DatabaseConnection, roll_id: i32) -> Result<u64, DbErr> {
        Shot::find()
            .filter(shot::Column::RollId.eq(roll_id))
            .count(db)
            .await
    }
}

/// The first and last frame a label covers: a frame number covers itself, and
/// a range such as `21-24` covers each frame in it, whichever dash separates
/// it. Any other label is `None`.
fn frame_span(label: &str) -> Option<(i64, i64)> {
    let label = label.trim();
    if let Ok(frame) = label.parse::<i64>() {
        return Some((frame, frame));
    }
    // An en dash or em dash separates a range as well as a hyphen does.
    let (first, last) = label.split_once(['-', '\u{2013}', '\u{2014}'])?;
    let first = first.trim().parse::<i64>().ok()?;
    let last = last.trim().parse::<i64>().ok()?;
    (first <= last).then_some((first, last))
}

/// The entry among `shots`, other than the shot `except`, whose frames overlap
/// those of `frame`. Two entries for the same single frame are not reported
/// here; [`same_frame`] finds those.
fn overlapping_entry<'a>(
    shots: &'a [shot::Model],
    frame: &str,
    except: Option<i32>,
) -> Option<&'a shot::Model> {
    let (first, last) = frame_span(frame)?;
    shots.iter().find(|s| {
        Some(s.id) != except
            && !same_frame(&s.frame_number, frame)
            && frame_span(&s.frame_number)
                .is_some_and(|(other_first, other_last)| first <= other_last && other_first <= last)
    })
}

/// Whether two frame numbers name the same frame. Integers compare as
/// integers, so a stored "05" is frame 5; anything else compares as trimmed
/// text.
fn same_frame(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    match (a.parse::<i64>(), b.parse::<i64>()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}
