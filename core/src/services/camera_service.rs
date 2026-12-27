use sea_orm::*;

use ::entity::camera::{self, Entity as Camera};
use ::entity::camera_lens::{self, Entity as CameraLens};
use ::entity::camera_maintenance::{self, Entity as CameraMaintenance};
use ::entity::lens_mount;

use crate::error::{DomainError, DomainResult};

/// The name of the lens mount that marks a camera whose lens cannot be removed.
pub const FIXED_LENS_MOUNT: &str = "Fixed Lens";

/// The refusal for naming a lens other than a fixed-lens camera's own.
pub const FIXED_LENS_REFUSAL: &str = "This camera has a fixed lens; it cannot use another lens.";

/// The refusal for naming a lens on a fixed-lens camera that records no lens.
pub const FIXED_LENS_UNRECORDED: &str = "This camera has a fixed lens, but the catalog does not record which one. \
     Set the camera's lens in the app.";

pub struct CameraService;

impl CameraService {
    /// The id of the lens built into `camera`, when `mount` (its lens mount) is
    /// the fixed-lens mount and the camera names a default lens.
    pub fn fixed_lens_id(camera: &camera::Model, mount: &lens_mount::Model) -> Option<i32> {
        if mount.name == FIXED_LENS_MOUNT {
            camera.default_lens_id
        } else {
            None
        }
    }

    /// Checks the lens `named` for a write against `camera`, whose lens mount
    /// is `mount`, and returns the camera's fixed lens when it has one.
    ///
    /// # Errors
    ///
    /// `DomainError::Validation` when the camera has a fixed lens and `named`
    /// is another lens, or when the mount is the fixed-lens mount, the camera
    /// records no lens, and any lens is named.
    pub fn check_named_lens(
        camera: &camera::Model,
        mount: &lens_mount::Model,
        named: Option<i32>,
    ) -> DomainResult<Option<i32>> {
        if mount.name != FIXED_LENS_MOUNT {
            return Ok(None);
        }
        match (camera.default_lens_id, named) {
            (Some(fixed), Some(named)) if fixed != named => {
                Err(DomainError::Validation(FIXED_LENS_REFUSAL.to_string()))
            }
            (None, Some(_)) => Err(DomainError::Validation(FIXED_LENS_UNRECORDED.to_string())),
            (fixed, _) => Ok(fixed),
        }
    }

    pub async fn list_all(db: &DatabaseConnection) -> Result<Vec<camera::Model>, DbErr> {
        Camera::find()
            .order_by_asc(camera::Column::Brand)
            .order_by_asc(camera::Column::Model)
            .all(db)
            .await
    }

    pub async fn get_by_id(
        db: &DatabaseConnection,
        id: i32,
    ) -> Result<Option<camera::Model>, DbErr> {
        Camera::find_by_id(id).one(db).await
    }

    pub async fn create(
        db: &impl ConnectionTrait,
        model: camera::ActiveModel,
    ) -> Result<camera::Model, DbErr> {
        model.insert(db).await
    }

    pub async fn update(
        db: &impl ConnectionTrait,
        model: camera::ActiveModel,
    ) -> Result<camera::Model, DbErr> {
        model.update(db).await
    }

    pub async fn delete(db: &DatabaseConnection, id: i32) -> Result<(), DbErr> {
        let res = Camera::delete_by_id(id).exec(db).await?;
        if res.rows_affected == 0 {
            return Err(DbErr::RecordNotFound(format!("Camera {id} not found")));
        }
        Ok(())
    }

    // --- Maintenance ---

    pub async fn list_maintenance(
        db: &DatabaseConnection,
        camera_id: i32,
    ) -> Result<Vec<camera_maintenance::Model>, DbErr> {
        CameraMaintenance::find()
            .filter(camera_maintenance::Column::CameraId.eq(camera_id))
            .order_by_desc(camera_maintenance::Column::DateDone)
            .all(db)
            .await
    }

    pub async fn create_maintenance(
        db: &DatabaseConnection,
        model: camera_maintenance::ActiveModel,
    ) -> Result<camera_maintenance::Model, DbErr> {
        model.insert(db).await
    }

    pub async fn update_maintenance(
        db: &DatabaseConnection,
        model: camera_maintenance::ActiveModel,
    ) -> Result<camera_maintenance::Model, DbErr> {
        model.update(db).await
    }

    pub async fn delete_maintenance(db: &DatabaseConnection, id: i32) -> Result<(), DbErr> {
        let res = CameraMaintenance::delete_by_id(id).exec(db).await?;
        if res.rows_affected == 0 {
            return Err(DbErr::RecordNotFound(format!(
                "Maintenance record {id} not found"
            )));
        }
        Ok(())
    }

    // --- Camera-Lens associations ---

    pub async fn get_lenses_for_camera(
        db: &DatabaseConnection,
        camera_id: i32,
    ) -> Result<Vec<i32>, DbErr> {
        let rows = CameraLens::find()
            .filter(camera_lens::Column::CameraId.eq(camera_id))
            .all(db)
            .await?;
        Ok(rows.into_iter().map(|r| r.lens_id).collect())
    }

    pub async fn link_lens(
        db: &impl ConnectionTrait,
        camera_id: i32,
        lens_id: i32,
    ) -> Result<(), DbErr> {
        // INSERT OR IGNORE equivalent
        let existing = CameraLens::find()
            .filter(camera_lens::Column::CameraId.eq(camera_id))
            .filter(camera_lens::Column::LensId.eq(lens_id))
            .one(db)
            .await?;

        if existing.is_none() {
            let model = camera_lens::ActiveModel {
                camera_id: Set(camera_id),
                lens_id: Set(lens_id),
            };
            model.insert(db).await?;
        }
        Ok(())
    }

    pub async fn unlink_lens(
        db: &DatabaseConnection,
        camera_id: i32,
        lens_id: i32,
    ) -> Result<(), DbErr> {
        CameraLens::delete_many()
            .filter(camera_lens::Column::CameraId.eq(camera_id))
            .filter(camera_lens::Column::LensId.eq(lens_id))
            .exec(db)
            .await?;
        Ok(())
    }

    // --- Distinct value helpers ---

    pub async fn distinct_brands(db: &DatabaseConnection) -> Result<Vec<String>, DbErr> {
        #[derive(Debug, FromQueryResult)]
        struct BrandRow {
            brand: String,
        }
        let rows = BrandRow::find_by_statement(Statement::from_string(
            db.get_database_backend(),
            "SELECT DISTINCT brand FROM cameras ORDER BY brand".to_string(),
        ))
        .all(db)
        .await?;
        Ok(rows.into_iter().map(|r| r.brand).collect())
    }

    pub async fn distinct_vendors(db: &DatabaseConnection) -> Result<Vec<String>, DbErr> {
        #[derive(Debug, FromQueryResult)]
        struct VendorRow {
            purchased_from: String,
        }
        let rows = VendorRow::find_by_statement(Statement::from_string(
            db.get_database_backend(),
            "SELECT DISTINCT purchased_from FROM cameras WHERE purchased_from IS NOT NULL \
             UNION \
             SELECT DISTINCT purchased_from FROM lenses WHERE purchased_from IS NOT NULL \
             ORDER BY 1"
                .to_string(),
        ))
        .all(db)
        .await?;
        Ok(rows.into_iter().map(|r| r.purchased_from).collect())
    }

    pub async fn distinct_maint_providers(db: &DatabaseConnection) -> Result<Vec<String>, DbErr> {
        #[derive(Debug, FromQueryResult)]
        struct ProviderRow {
            done_by: String,
        }
        let rows = ProviderRow::find_by_statement(Statement::from_string(
            db.get_database_backend(),
            "SELECT DISTINCT done_by FROM camera_maintenances WHERE done_by IS NOT NULL ORDER BY done_by"
                .to_string(),
        ))
        .all(db)
        .await?;
        Ok(rows.into_iter().map(|r| r.done_by).collect())
    }
}
