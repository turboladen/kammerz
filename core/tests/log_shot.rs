mod common;

use entity::{camera, lens, lens_mount};
use kammerz_core::error::DomainError;
use kammerz_core::inputs::{CreateRoll, CreateShot, LogShot};
use kammerz_core::patch::today_string;
use kammerz_core::services::{roll_service::RollService, shot_service::ShotService};
use sea_orm::{ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set};

async fn mount_named(db: &DatabaseConnection, name: &str) -> i32 {
    lens_mount::Entity::find()
        .filter(lens_mount::Column::Name.eq(name))
        .one(db)
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("no mount named {name}"))
        .id
}

async fn new_lens(db: &DatabaseConnection, model: &str, mount: i32) -> i32 {
    lens::ActiveModel {
        brand: Set("Test".to_string()),
        model: Set(Some(model.to_string())),
        lens_mount_id: Set(mount),
        created_at: Set("2026-12-21".to_string()),
        updated_at: Set("2026-12-21".to_string()),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
    .id
}

async fn new_camera(db: &DatabaseConnection, mount: i32, default_lens: Option<i32>) -> i32 {
    camera::ActiveModel {
        brand: Set("Test".to_string()),
        model: Set("Body".to_string()),
        format: Set(camera::CameraFormat::ThirtyFiveMm),
        lens_mount_id: Set(mount),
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

async fn new_roll(db: &DatabaseConnection, camera_id: Option<i32>, lens_id: Option<i32>) -> i32 {
    RollService::create_roll(
        db,
        CreateRoll {
            roll_id: "R1".to_string(),
            camera_id,
            lens_id,
            ..Default::default()
        },
    )
    .await
    .unwrap()
}

async fn add_shot(db: &DatabaseConnection, roll: i32, frame: &str, lens: Option<i32>) -> i32 {
    ShotService::create_shot(
        db,
        CreateShot {
            roll_id: roll,
            frame_number: frame.to_string(),
            aperture: None,
            shutter_speed: None,
            date: None,
            time: None,
            location: None,
            gps_lat: None,
            gps_lon: None,
            notes: None,
            lens_ids: lens.map(|l| vec![l]),
        },
    )
    .await
    .unwrap()
}

async fn add_frames(db: &DatabaseConnection, roll: i32, count: i32) {
    for n in 1..=count {
        add_shot(db, roll, &n.to_string(), None).await;
    }
}

fn reading(roll: i32, counter: i32) -> LogShot {
    LogShot {
        roll_id: roll,
        counter_reading: Some(counter),
        ..Default::default()
    }
}

fn validation(err: DomainError) -> String {
    match err {
        DomainError::Validation(message) => message,
        other => panic!("expected a validation error, got {other:?}"),
    }
}

#[tokio::test]
async fn counter_23_logs_frame_22_when_21_frames_exist() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None, None).await;
    add_frames(&db, roll, 21).await;
    let logged = ShotService::log_shot(&db, reading(roll, 23)).await.unwrap();
    assert_eq!(logged.frame_number, "22");
    assert_eq!(ShotService::count_for_roll(&db, roll).await.unwrap(), 22);
}

#[tokio::test]
async fn counter_23_is_refused_when_the_catalog_expects_21() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None, None).await;
    add_frames(&db, roll, 20).await;
    let message = validation(
        ShotService::log_shot(&db, reading(roll, 23))
            .await
            .unwrap_err(),
    );
    assert_eq!(
        message,
        "The counter implies frame 22, but the catalog expects frame 21. Nothing was logged. \
         Set confirm_gap to log frame 22 anyway."
    );
    assert_eq!(ShotService::count_for_roll(&db, roll).await.unwrap(), 20);
}

#[tokio::test]
async fn confirm_gap_logs_the_frame_anyway() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None, None).await;
    add_frames(&db, roll, 20).await;
    let mut input = reading(roll, 23);
    input.confirm_gap = true;
    let logged = ShotService::log_shot(&db, input).await.unwrap();
    assert_eq!(logged.frame_number, "22");
    assert_eq!(ShotService::count_for_roll(&db, roll).await.unwrap(), 21);
}

// Review focus 1: a duplicate is refused even when the gap is confirmed.
#[tokio::test]
async fn a_frame_already_logged_is_refused_even_with_confirm_gap() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None, None).await;
    add_frames(&db, roll, 5).await;
    let mut input = reading(roll, 4);
    input.confirm_gap = true;
    let message = validation(ShotService::log_shot(&db, input).await.unwrap_err());
    assert_eq!(
        message,
        "Frame 3 is already logged on this roll. Nothing was logged."
    );
    assert_eq!(ShotService::count_for_roll(&db, roll).await.unwrap(), 5);
}

// Review focus 2: a non-integer frame skips the gap check, not the duplicate check.
#[tokio::test]
async fn non_integer_frames_skip_the_gap_check_but_not_the_duplicate_check() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None, None).await;
    for frame in ["1", "2", "2A"] {
        add_shot(&db, roll, frame, None).await;
    }
    let logged = ShotService::log_shot(&db, reading(roll, 9)).await.unwrap();
    assert_eq!(logged.frame_number, "8");

    let message = validation(
        ShotService::log_shot(&db, reading(roll, 3))
            .await
            .unwrap_err(),
    );
    assert_eq!(
        message,
        "Frame 2 is already logged on this roll. Nothing was logged."
    );
    assert_eq!(ShotService::count_for_roll(&db, roll).await.unwrap(), 4);
}

#[tokio::test]
async fn an_omitted_reading_takes_the_next_expected_frame() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None, None).await;
    let first = ShotService::log_shot(
        &db,
        LogShot {
            roll_id: roll,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(first.frame_number, "1");
    add_frames_from(&db, roll, 2, 4).await;
    let next = ShotService::log_shot(
        &db,
        LogShot {
            roll_id: roll,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(next.frame_number, "5");
}

async fn add_frames_from(db: &DatabaseConnection, roll: i32, from: i32, to: i32) {
    for n in from..=to {
        add_shot(db, roll, &n.to_string(), None).await;
    }
}

#[tokio::test]
async fn counter_zero_is_refused() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None, None).await;
    let message = validation(
        ShotService::log_shot(&db, reading(roll, 0))
            .await
            .unwrap_err(),
    );
    assert_eq!(message, "counter_reading must be 1 or more.");
    assert_eq!(ShotService::count_for_roll(&db, roll).await.unwrap(), 0);
}

#[tokio::test]
async fn an_omitted_date_is_today() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None, None).await;
    let logged = ShotService::log_shot(
        &db,
        LogShot {
            roll_id: roll,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(logged.date, today_string());
    let shot = ShotService::get_by_id(&db, logged.shot_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(shot.date.as_deref(), Some(today_string().as_str()));
}

#[tokio::test]
async fn an_omitted_lens_takes_the_last_used_lens_on_the_roll() {
    let db = common::test_db().await;
    let other_mount = lens_mount::Entity::find()
        .filter(lens_mount::Column::Name.ne("Fixed Lens"))
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .id;
    let a = new_lens(&db, "A", other_mount).await;
    let b = new_lens(&db, "B", other_mount).await;
    let roll_default = new_lens(&db, "Roll default", other_mount).await;
    let camera = new_camera(&db, other_mount, None).await;
    let roll = new_roll(&db, Some(camera), Some(roll_default)).await;
    add_shot(&db, roll, "1", Some(a)).await;
    add_shot(&db, roll, "2", Some(b)).await;
    // The newest shot has no lens, so the newest shot that has one decides.
    add_shot(&db, roll, "3", None).await;
    let logged = ShotService::log_shot(&db, reading(roll, 5)).await.unwrap();
    assert_eq!(logged.lens_id, Some(b));
    assert_eq!(
        ShotService::get_lenses_for_shot(&db, logged.shot_id)
            .await
            .unwrap(),
        vec![b]
    );
}

#[tokio::test]
async fn with_no_shots_the_roll_default_lens_is_used_then_the_camera_default() {
    let db = common::test_db().await;
    let mount = lens_mount::Entity::find()
        .filter(lens_mount::Column::Name.ne("Fixed Lens"))
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .id;
    let roll_default = new_lens(&db, "Roll default", mount).await;
    let camera_default = new_lens(&db, "Camera default", mount).await;
    let camera = new_camera(&db, mount, Some(camera_default)).await;

    let roll = new_roll(&db, Some(camera), Some(roll_default)).await;
    assert_eq!(
        ShotService::default_lens_for_roll(&db, roll).await.unwrap(),
        Some(roll_default)
    );

    let bare = RollService::create_roll(
        &db,
        CreateRoll {
            roll_id: "R2".to_string(),
            camera_id: Some(camera),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        ShotService::default_lens_for_roll(&db, bare).await.unwrap(),
        Some(camera_default)
    );
    let logged = ShotService::log_shot(
        &db,
        LogShot {
            roll_id: bare,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(logged.lens_id, Some(camera_default));

    let nothing = RollService::create_roll(
        &db,
        CreateRoll {
            roll_id: "R3".to_string(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        ShotService::default_lens_for_roll(&db, nothing)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn a_fixed_lens_camera_uses_its_lens_and_refuses_another() {
    let db = common::test_db().await;
    let fixed_mount = mount_named(&db, "Fixed Lens").await;
    let built_in = new_lens(&db, "Built in", fixed_mount).await;
    let stranger = new_lens(&db, "Stranger", fixed_mount).await;
    let camera = new_camera(&db, fixed_mount, Some(built_in)).await;
    let roll = new_roll(&db, Some(camera), Some(stranger)).await;

    assert_eq!(
        ShotService::fixed_lens_for_roll(&db, roll).await.unwrap(),
        Some(built_in)
    );
    let logged = ShotService::log_shot(
        &db,
        LogShot {
            roll_id: roll,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(logged.lens_id, Some(built_in));

    let message = validation(
        ShotService::log_shot(
            &db,
            LogShot {
                roll_id: roll,
                lens_id: Some(stranger),
                ..Default::default()
            },
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(
        message,
        "This camera has a fixed lens; a shot on it cannot use another lens."
    );
    assert_eq!(ShotService::count_for_roll(&db, roll).await.unwrap(), 1);

    // Naming the fixed lens itself is accepted.
    let again = ShotService::log_shot(
        &db,
        LogShot {
            roll_id: roll,
            lens_id: Some(built_in),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(again.lens_id, Some(built_in));
}
