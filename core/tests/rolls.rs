mod common;

use entity::roll_event::{self, RollEventType};
use entity::{camera, film_stock, lens, lens_mount, roll};
use kammerz_core::error::DomainError;
use kammerz_core::inputs::{CreateRoll, LoadRoll, UpdateRoll};
use kammerz_core::services::roll_service::{LifecycleDate, RollService, SetOutcome};
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, Set};

fn new_roll(label: &str) -> CreateRoll {
    CreateRoll {
        roll_id: label.to_string(),
        ..Default::default()
    }
}

#[tokio::test]
async fn create_roll_rejects_a_blank_label() {
    let db = common::test_db().await;
    let err = RollService::create_roll(&db, new_roll("  "))
        .await
        .unwrap_err();
    assert!(matches!(err, DomainError::Validation(_)), "{err:?}");
}

#[tokio::test]
async fn create_roll_rejects_a_bad_date() {
    let db = common::test_db().await;
    let mut input = new_roll("R1");
    input.date_loaded = Some("12/21/2026".to_string());
    let err = RollService::create_roll(&db, input).await.unwrap_err();
    assert!(matches!(err, DomainError::Validation(_)), "{err:?}");
}

#[tokio::test]
async fn create_roll_archive_date_clears_na() {
    let db = common::test_db().await;
    let mut input = new_roll("R1");
    input.date_archived = Some("2026-12-01".to_string());
    input.archive_na = Some(true);
    let id = RollService::create_roll(&db, input).await.unwrap();
    let row = roll::Entity::find_by_id(id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(!row.archive_na);
    assert_eq!(row.date_archived.as_deref(), Some("2026-12-01"));
}

#[tokio::test]
async fn update_roll_setting_na_clears_archive_date() {
    let db = common::test_db().await;
    let mut input = new_roll("R1");
    input.date_archived = Some("2026-12-01".to_string());
    let id = RollService::create_roll(&db, input).await.unwrap();
    let update = UpdateRoll {
        archive_na: Some(true),
        ..Default::default()
    };
    RollService::update_roll(&db, id, update).await.unwrap();
    let row = roll::Entity::find_by_id(id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(row.archive_na);
    assert_eq!(row.date_archived, None);
}

#[tokio::test]
async fn update_roll_missing_id_is_not_found() {
    let db = common::test_db().await;
    let err = RollService::update_roll(&db, 9999, UpdateRoll::default())
        .await
        .unwrap_err();
    assert!(
        matches!(&err, DomainError::NotFound(m) if m == "Roll 9999 not found"),
        "{err:?}"
    );
}

#[tokio::test]
async fn create_roll_records_a_roll_loaded_event() {
    let db = common::test_db().await;
    let id = RollService::create_roll(&db, new_roll("R1")).await.unwrap();
    let events = roll_event::Entity::find().all(&db).await.unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].roll_id, id);
    assert!(matches!(events[0].event_type, RollEventType::RollLoaded));
}

// --- set_lifecycle_date ---

async fn roll_row(db: &sea_orm::DatabaseConnection, id: i32) -> roll::Model {
    roll::Entity::find_by_id(id).one(db).await.unwrap().unwrap()
}

async fn group_key(db: &sea_orm::DatabaseConnection, id: i32) -> i32 {
    RollService::get_with_details(db, id)
        .await
        .unwrap()
        .unwrap()
        .activity()
        .group_key
}

fn validation_message(err: DomainError) -> String {
    match err {
        DomainError::Validation(m) => m,
        other => panic!("expected a validation error, got {other:?}"),
    }
}

async fn shot_roll(db: &sea_orm::DatabaseConnection, label: &str) -> i32 {
    let mut input = new_roll(label);
    input.date_loaded = Some("2026-11-01".to_string());
    RollService::create_roll(db, input).await.unwrap()
}

#[tokio::test]
async fn set_finished_writes_the_date_and_moves_the_phase() {
    let db = common::test_db().await;
    let id = shot_roll(&db, "2026-014").await;
    assert_eq!(group_key(&db, id).await, 0);

    let outcome =
        RollService::set_lifecycle_date(&db, id, LifecycleDate::Finished, "2026-12-01", None)
            .await
            .unwrap();

    assert_eq!(outcome, SetOutcome::Written);
    assert_eq!(
        roll_row(&db, id).await.date_finished.as_deref(),
        Some("2026-12-01")
    );
    assert_eq!(group_key(&db, id).await, 1);
}

#[tokio::test]
async fn every_lifecycle_date_writes_its_own_column() {
    let db = common::test_db().await;
    let id = shot_roll(&db, "R1").await;
    for (which, date) in [
        (LifecycleDate::Finished, "2026-12-01"),
        (LifecycleDate::ScanStarted, "2026-12-02"),
        (LifecycleDate::Scanned, "2026-12-03"),
        (LifecycleDate::PostProcessingStarted, "2026-12-04"),
        (LifecycleDate::PostProcessed, "2026-12-05"),
        (LifecycleDate::Archived, "2026-12-06"),
    ] {
        RollService::set_lifecycle_date(&db, id, which, date, None)
            .await
            .unwrap();
    }
    let row = roll_row(&db, id).await;
    assert_eq!(row.date_finished.as_deref(), Some("2026-12-01"));
    assert_eq!(row.scan_started.as_deref(), Some("2026-12-02"));
    assert_eq!(row.date_scanned.as_deref(), Some("2026-12-03"));
    assert_eq!(row.post_processing_started.as_deref(), Some("2026-12-04"));
    assert_eq!(row.date_post_processed.as_deref(), Some("2026-12-05"));
    assert_eq!(row.date_archived.as_deref(), Some("2026-12-06"));
}

#[tokio::test]
async fn the_same_date_again_is_already_set_and_does_not_touch_updated_at() {
    let db = common::test_db().await;
    let id = shot_roll(&db, "R1").await;
    RollService::set_lifecycle_date(&db, id, LifecycleDate::Finished, "2026-12-01", None)
        .await
        .unwrap();
    // Backdate updated_at so a second write would visibly change it.
    let mut row: roll::ActiveModel = roll_row(&db, id).await.into();
    row.updated_at = sea_orm::Set("2000-01-01 00:00:00".to_string());
    sea_orm::ActiveModelTrait::update(row, &db).await.unwrap();

    let outcome =
        RollService::set_lifecycle_date(&db, id, LifecycleDate::Finished, "2026-12-01", None)
            .await
            .unwrap();

    assert_eq!(outcome, SetOutcome::AlreadySet);
    assert_eq!(roll_row(&db, id).await.updated_at, "2000-01-01 00:00:00");
}

#[tokio::test]
async fn a_different_date_is_refused_and_names_the_existing_one() {
    let db = common::test_db().await;
    let id = shot_roll(&db, "2026-014").await;
    RollService::set_lifecycle_date(&db, id, LifecycleDate::Finished, "2026-12-01", None)
        .await
        .unwrap();

    let err = RollService::set_lifecycle_date(&db, id, LifecycleDate::Finished, "2026-12-09", None)
        .await
        .unwrap_err();

    assert_eq!(
        validation_message(err),
        "Roll 2026-014 already has finished 2026-12-01. Change it in the app."
    );
    assert_eq!(
        roll_row(&db, id).await.date_finished.as_deref(),
        Some("2026-12-01")
    );
}

#[tokio::test]
async fn archiving_a_roll_marked_na_is_refused() {
    let db = common::test_db().await;
    let mut input = new_roll("2026-014");
    input.archive_na = Some(true);
    let id = RollService::create_roll(&db, input).await.unwrap();

    let err = RollService::set_lifecycle_date(&db, id, LifecycleDate::Archived, "2026-12-01", None)
        .await
        .unwrap_err();

    assert_eq!(
        validation_message(err),
        "Roll 2026-014 is marked as not being archived. Change that in the app."
    );
    let row = roll_row(&db, id).await;
    assert!(row.archive_na);
    assert_eq!(row.date_archived, None);
}

#[tokio::test]
async fn archived_writes_the_location_only_when_none_is_set() {
    let db = common::test_db().await;
    let first = shot_roll(&db, "R1").await;
    RollService::set_lifecycle_date(
        &db,
        first,
        LifecycleDate::Archived,
        "2026-12-01",
        Some("Binder 3".to_string()),
    )
    .await
    .unwrap();
    assert_eq!(
        roll_row(&db, first).await.archive_location.as_deref(),
        Some("Binder 3")
    );

    let mut input = new_roll("R2");
    input.archive_location = Some("Shelf A".to_string());
    let second = RollService::create_roll(&db, input).await.unwrap();
    RollService::set_lifecycle_date(&db, second, LifecycleDate::Archived, "2026-12-01", None)
        .await
        .unwrap();
    let row = roll_row(&db, second).await;
    assert_eq!(row.archive_location.as_deref(), Some("Shelf A"));
    assert_eq!(row.date_archived.as_deref(), Some("2026-12-01"));
}

#[tokio::test]
async fn the_location_is_ignored_for_every_date_but_archived() {
    let db = common::test_db().await;
    let id = shot_roll(&db, "R1").await;
    RollService::set_lifecycle_date(
        &db,
        id,
        LifecycleDate::Finished,
        "2026-12-01",
        Some("Binder 3".to_string()),
    )
    .await
    .unwrap();
    assert_eq!(roll_row(&db, id).await.archive_location, None);
}

#[tokio::test]
async fn an_invalid_date_is_a_validation_error_and_writes_nothing() {
    let db = common::test_db().await;
    let id = shot_roll(&db, "R1").await;
    for bad in ["tomorrow", "", "  "] {
        let err = RollService::set_lifecycle_date(&db, id, LifecycleDate::Finished, bad, None)
            .await
            .unwrap_err();
        assert!(matches!(err, DomainError::Validation(_)), "{bad}: {err:?}");
    }
    assert_eq!(roll_row(&db, id).await.date_finished, None);
}

#[tokio::test]
async fn an_unknown_roll_is_not_found() {
    let db = common::test_db().await;
    let err =
        RollService::set_lifecycle_date(&db, 9999, LifecycleDate::Finished, "2026-12-01", None)
            .await
            .unwrap_err();
    assert!(matches!(err, DomainError::NotFound(_)), "{err:?}");
}

// --- load_roll ---

async fn mount(db: &sea_orm::DatabaseConnection, fixed: bool) -> i32 {
    let query = lens_mount::Entity::find();
    let query = if fixed {
        query.filter(lens_mount::Column::Name.eq("Fixed Lens"))
    } else {
        query.filter(lens_mount::Column::Name.ne("Fixed Lens"))
    };
    query.one(db).await.unwrap().unwrap().id
}

async fn new_lens(db: &sea_orm::DatabaseConnection, mount_id: i32) -> i32 {
    lens::ActiveModel {
        brand: Set("Test".to_string()),
        lens_mount_id: Set(mount_id),
        created_at: Set("2026-12-21".to_string()),
        updated_at: Set("2026-12-21".to_string()),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
    .id
}

async fn new_camera(
    db: &sea_orm::DatabaseConnection,
    mount_id: i32,
    default_lens: Option<i32>,
) -> i32 {
    camera::ActiveModel {
        brand: Set("Nikon".to_string()),
        model: Set("F3".to_string()),
        format: Set(camera::CameraFormat::ThirtyFiveMm),
        lens_mount_id: Set(mount_id),
        default_lens_id: Set(default_lens),
        created_at: Set("2026-12-21".to_string()),
        updated_at: Set("2026-12-21".to_string()),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
    .id
}

// The brand is not in the seed data, so every stock this makes is unique.
async fn new_stock(db: &sea_orm::DatabaseConnection, exposures: Option<i32>) -> i32 {
    let name = format!(
        "Test {}",
        film_stock::Entity::find().count(db).await.unwrap()
    );
    film_stock::ActiveModel {
        brand: Set("Testfilm".to_string()),
        name: Set(name),
        format: Set(film_stock::FilmFormat::F135),
        exposure_count: Set(exposures),
        stock_type: Set(film_stock::FilmStockType::ColorNegative),
        created_at: Set("2026-12-21".to_string()),
        updated_at: Set("2026-12-21".to_string()),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
    .id
}

fn load(camera_id: i32, film_stock_id: i32) -> LoadRoll {
    LoadRoll {
        camera_id,
        film_stock_id,
        ..Default::default()
    }
}

#[tokio::test]
async fn load_roll_suggests_a_label_and_defaults_the_date_and_frame_count() {
    let db = common::test_db().await;
    let camera = new_camera(&db, mount(&db, false).await, None).await;
    let stock = new_stock(&db, Some(36)).await;
    let suggested = RollService::suggest_id(&db).await.unwrap();

    let id = RollService::load_roll(&db, load(camera, stock))
        .await
        .unwrap()
        .id;

    let row = roll_row(&db, id).await;
    assert_eq!(row.roll_id, suggested);
    assert_eq!(row.camera_id, Some(camera));
    assert_eq!(row.film_stock_id, Some(stock));
    assert_eq!(row.frame_count, Some(36));
    assert_eq!(
        row.date_loaded.as_deref(),
        Some(kammerz_core::patch::today_string().as_str())
    );
}

#[tokio::test]
async fn load_roll_keeps_what_the_caller_gave() {
    let db = common::test_db().await;
    let camera = new_camera(&db, mount(&db, false).await, None).await;
    let stock = new_stock(&db, Some(36)).await;

    let id = RollService::load_roll(
        &db,
        LoadRoll {
            label: Some("MY-1".to_string()),
            date: Some("2026-12-01".to_string()),
            frame_count: Some(24),
            notes: Some("Pushed".to_string()),
            ..load(camera, stock)
        },
    )
    .await
    .unwrap()
    .id;

    let row = roll_row(&db, id).await;
    assert_eq!(row.roll_id, "MY-1");
    assert_eq!(row.date_loaded.as_deref(), Some("2026-12-01"));
    assert_eq!(row.frame_count, Some(24));
    assert_eq!(row.notes.as_deref(), Some("Pushed"));
}

#[tokio::test]
async fn load_roll_leaves_frame_count_empty_when_the_stock_has_no_usable_count() {
    let db = common::test_db().await;
    let camera = new_camera(&db, mount(&db, false).await, None).await;
    for exposures in [None, Some(1)] {
        let stock = new_stock(&db, exposures).await;
        let id = RollService::load_roll(&db, load(camera, stock))
            .await
            .unwrap()
            .id;
        assert_eq!(roll_row(&db, id).await.frame_count, None, "{exposures:?}");
    }
}

#[tokio::test]
async fn load_roll_takes_the_cameras_default_lens_when_none_is_named() {
    let db = common::test_db().await;
    let mount_id = mount(&db, false).await;
    let default_lens = new_lens(&db, mount_id).await;
    let camera = new_camera(&db, mount_id, Some(default_lens)).await;
    let stock = new_stock(&db, Some(36)).await;

    let id = RollService::load_roll(&db, load(camera, stock))
        .await
        .unwrap()
        .id;
    assert_eq!(roll_row(&db, id).await.lens_id, Some(default_lens));

    let named = new_lens(&db, mount_id).await;
    let id = RollService::load_roll(
        &db,
        LoadRoll {
            lens_id: Some(named),
            ..load(camera, stock)
        },
    )
    .await
    .unwrap()
    .id;
    assert_eq!(roll_row(&db, id).await.lens_id, Some(named));
}

#[tokio::test]
async fn load_roll_on_a_fixed_lens_camera_stores_the_fixed_lens() {
    let db = common::test_db().await;
    let mount_id = mount(&db, true).await;
    let built_in = new_lens(&db, mount_id).await;
    let camera = new_camera(&db, mount_id, Some(built_in)).await;
    let stock = new_stock(&db, Some(36)).await;

    let id = RollService::load_roll(&db, load(camera, stock))
        .await
        .unwrap()
        .id;
    assert_eq!(roll_row(&db, id).await.lens_id, Some(built_in));

    let id = RollService::load_roll(
        &db,
        LoadRoll {
            lens_id: Some(built_in),
            ..load(camera, stock)
        },
    )
    .await
    .unwrap()
    .id;
    assert_eq!(roll_row(&db, id).await.lens_id, Some(built_in));
}

#[tokio::test]
async fn load_roll_refuses_another_lens_on_a_fixed_lens_camera() {
    let db = common::test_db().await;
    let mount_id = mount(&db, true).await;
    let built_in = new_lens(&db, mount_id).await;
    let other = new_lens(&db, mount(&db, false).await).await;
    let camera = new_camera(&db, mount_id, Some(built_in)).await;
    let stock = new_stock(&db, Some(36)).await;

    let err = RollService::load_roll(
        &db,
        LoadRoll {
            lens_id: Some(other),
            ..load(camera, stock)
        },
    )
    .await
    .unwrap_err();

    assert_eq!(
        validation_message(err),
        "This camera has a fixed lens; it cannot use another lens."
    );
    assert_eq!(roll::Entity::find().count(&db).await.unwrap(), 0);
}

#[tokio::test]
async fn load_roll_refuses_a_label_that_differs_only_in_case() {
    let db = common::test_db().await;
    let camera = new_camera(&db, mount(&db, false).await, None).await;
    let stock = new_stock(&db, Some(36)).await;
    let labeled = |label: &str| LoadRoll {
        label: Some(label.to_string()),
        ..load(camera, stock)
    };
    RollService::load_roll(&db, labeled("A-1")).await.unwrap();

    let err = RollService::load_roll(&db, labeled(" a-1 "))
        .await
        .unwrap_err();

    assert_eq!(
        validation_message(err),
        "A roll is already labeled \"A-1\". Choose another label."
    );
    assert_eq!(roll::Entity::find().count(&db).await.unwrap(), 1);
}

#[tokio::test]
async fn load_roll_refuses_a_named_lens_when_the_fixed_lens_is_not_recorded() {
    let db = common::test_db().await;
    let mount_id = mount(&db, true).await;
    let other = new_lens(&db, mount(&db, false).await).await;
    let camera = new_camera(&db, mount_id, None).await;
    let stock = new_stock(&db, Some(36)).await;

    let err = RollService::load_roll(
        &db,
        LoadRoll {
            lens_id: Some(other),
            ..load(camera, stock)
        },
    )
    .await
    .unwrap_err();

    assert_eq!(
        validation_message(err),
        "This camera has a fixed lens, but the catalog does not record which one. \
         Set the camera's lens in the app."
    );
    assert_eq!(roll::Entity::find().count(&db).await.unwrap(), 0);

    let id = RollService::load_roll(&db, load(camera, stock))
        .await
        .unwrap()
        .id;
    assert_eq!(roll_row(&db, id).await.lens_id, None);
}

#[tokio::test]
async fn archived_again_with_the_same_date_records_a_first_location() {
    let db = common::test_db().await;
    let roll = shot_roll(&db, "R1").await;
    let archive = |location: Option<&str>| {
        RollService::set_lifecycle_date(
            &db,
            roll,
            LifecycleDate::Archived,
            "2026-12-07",
            location.map(str::to_string),
        )
    };
    assert_eq!(archive(None).await.unwrap(), SetOutcome::Written);

    assert_eq!(
        archive(Some("Binder 3")).await.unwrap(),
        SetOutcome::Written
    );
    let row = roll_row(&db, roll).await;
    assert_eq!(row.archive_location.as_deref(), Some("Binder 3"));
    assert_eq!(row.date_archived.as_deref(), Some("2026-12-07"));

    // The same location again has nothing left to record, and another is refused.
    assert_eq!(
        archive(Some("Binder 3")).await.unwrap(),
        SetOutcome::AlreadySet
    );
    assert!(archive(Some("Shelf A")).await.is_err());
    assert_eq!(
        roll_row(&db, roll).await.archive_location.as_deref(),
        Some("Binder 3")
    );
}

#[tokio::test]
async fn load_roll_refuses_a_blank_date() {
    let db = common::test_db().await;
    let camera = new_camera(&db, mount(&db, false).await, None).await;
    let stock = new_stock(&db, Some(36)).await;

    let err = RollService::load_roll(
        &db,
        LoadRoll {
            date: Some(" ".to_string()),
            ..load(camera, stock)
        },
    )
    .await
    .unwrap_err();

    assert_eq!(validation_message(err), "date: use YYYY-MM-DD");
    assert_eq!(roll::Entity::find().count(&db).await.unwrap(), 0);
}

#[tokio::test]
async fn archiving_with_a_location_that_differs_from_the_stored_one_is_refused() {
    let db = common::test_db().await;
    let mut input = new_roll("R1");
    input.archive_location = Some("Binder A".to_string());
    let roll = RollService::create_roll(&db, input).await.unwrap();
    let archive = |location: &str| {
        RollService::set_lifecycle_date(
            &db,
            roll,
            LifecycleDate::Archived,
            "2026-12-07",
            Some(location.to_string()),
        )
    };

    let err = archive("Binder B").await.unwrap_err();
    assert_eq!(
        validation_message(err),
        "Roll R1 already has archive location Binder A. Change it in the app."
    );
    assert_eq!(roll_row(&db, roll).await.date_archived, None);

    assert_eq!(archive(" Binder A ").await.unwrap(), SetOutcome::Written);
    let row = roll_row(&db, roll).await;
    assert_eq!(row.date_archived.as_deref(), Some("2026-12-07"));
    assert_eq!(row.archive_location.as_deref(), Some("Binder A"));
}

#[tokio::test]
async fn load_roll_returns_what_it_stored() {
    let db = common::test_db().await;
    let camera = new_camera(&db, mount(&db, false).await, None).await;
    let stock = new_stock(&db, Some(36)).await;

    let loaded = RollService::load_roll(
        &db,
        LoadRoll {
            label: Some(" MY-1 ".to_string()),
            date: Some("2026-12-01".to_string()),
            ..load(camera, stock)
        },
    )
    .await
    .unwrap();

    let row = roll_row(&db, loaded.id).await;
    assert_eq!(loaded.label, "MY-1");
    assert_eq!(row.roll_id, loaded.label);
    assert_eq!(row.date_loaded.as_deref(), Some(loaded.date.as_str()));
    assert_eq!(row.lens_id, loaded.lens_id);
    assert_eq!(row.frame_count, loaded.frame_count);
}
