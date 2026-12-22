use std::collections::HashMap;

use sea_orm::*;

use crate::error::{DbOptionExt, DomainResult, OptionExt};
use crate::friendly::{Op, friendly_txn_err};
use crate::inputs::{CreateShot, UpdateShot};
use crate::patch::{now_string, trim, trim_opt};
use crate::services::roll_event_service::RollEventService;
use crate::validate::{
    require_nonempty, validate_date_opt, validate_lat, validate_lon, validate_time,
};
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

    /// Batch-load all shot-lens associations for every shot in a roll (single query).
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
               WHERE s.roll_id = $1"#,
            vec![roll_id.into()],
        ))
        .all(db)
        .await?;
        Ok(rows.into_iter().map(|r| (r.shot_id, r.lens_id)).collect())
    }

    // --- Helpers ---

    pub async fn suggest_next_frame(
        db: &DatabaseConnection,
        roll_id: i32,
    ) -> Result<String, DbErr> {
        #[derive(Debug, FromQueryResult)]
        struct MaxRow {
            max_frame: Option<i32>,
        }
        let row = MaxRow::find_by_statement(Statement::from_sql_and_values(
            db.get_database_backend(),
            "SELECT MAX(CAST(frame_number AS INTEGER)) AS max_frame FROM shots WHERE roll_id = $1",
            [roll_id.into()],
        ))
        .one(db)
        .await?;

        let max_num = row.and_then(|r| r.max_frame).unwrap_or(0);
        Ok((max_num + 1).to_string())
    }

    pub async fn count_for_roll(db: &DatabaseConnection, roll_id: i32) -> Result<u64, DbErr> {
        Shot::find()
            .filter(shot::Column::RollId.eq(roll_id))
            .count(db)
            .await
    }
}
