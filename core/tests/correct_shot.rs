mod common;

use entity::{camera, lens, lens_mount};
use kammerz_core::error::DomainError;
use kammerz_core::inputs::{CreateRoll, CreateShot, ShotCorrection};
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

async fn new_roll(db: &DatabaseConnection, camera_id: Option<i32>) -> i32 {
    RollService::create_roll(
        db,
        CreateRoll {
            roll_id: "R1".to_string(),
            camera_id,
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
            aperture: Some("2.8".to_string()),
            shutter_speed: Some("1/125".to_string()),
            date: Some("2026-12-01".to_string()),
            time: Some("10:00".to_string()),
            location: Some("Harbor".to_string()),
            gps_lat: None,
            gps_lon: None,
            notes: Some("Backlit".to_string()),
            lens_ids: lens.map(|l| vec![l]),
        },
    )
    .await
    .unwrap()
}

fn refusal(err: DomainError) -> String {
    match err {
        DomainError::Validation(m) | DomainError::NotFound(m) => m,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn only_the_given_fields_change() {
    let db = common::test_db().await;
    let mount = mount_named(&db, "Nikon F").await;
    let lens = new_lens(&db, "50", mount).await;
    let roll = new_roll(&db, None).await;
    let id = add_shot(&db, roll, "12", Some(lens)).await;

    let got = ShotService::correct_shot(
        &db,
        roll,
        "12",
        ShotCorrection {
            aperture: Some("8".to_string()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(got, id);

    let shot = ShotService::get_by_id(&db, id).await.unwrap().unwrap();
    assert_eq!(shot.aperture.as_deref(), Some("8"));
    assert_eq!(shot.frame_number, "12");
    assert_eq!(shot.shutter_speed.as_deref(), Some("1/125"));
    assert_eq!(shot.date.as_deref(), Some("2026-12-01"));
    assert_eq!(shot.time.as_deref(), Some("10:00"));
    assert_eq!(shot.location.as_deref(), Some("Harbor"));
    assert_eq!(shot.notes.as_deref(), Some("Backlit"));
    // An omitted lens leaves the existing link as it is.
    assert_eq!(
        ShotService::get_lenses_for_shot(&db, id).await.unwrap(),
        vec![lens]
    );
}

#[tokio::test]
async fn a_given_lens_replaces_the_links() {
    let db = common::test_db().await;
    let mount = mount_named(&db, "Nikon F").await;
    let old = new_lens(&db, "50", mount).await;
    let new = new_lens(&db, "85", mount).await;
    let roll = new_roll(&db, None).await;
    let id = add_shot(&db, roll, "1", Some(old)).await;
    ShotService::correct_shot(
        &db,
        roll,
        "1",
        ShotCorrection {
            lens_id: Some(new),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        ShotService::get_lenses_for_shot(&db, id).await.unwrap(),
        vec![new]
    );
}

#[tokio::test]
async fn no_fields_is_refused_and_blank_strings_count_as_omitted() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None).await;
    let id = add_shot(&db, roll, "1", None).await;
    let message = refusal(
        ShotService::correct_shot(
            &db,
            roll,
            "1",
            ShotCorrection {
                notes: Some("   ".to_string()),
                location: Some(String::new()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(message, "Nothing to change.");
    let shot = ShotService::get_by_id(&db, id).await.unwrap().unwrap();
    assert_eq!(shot.notes.as_deref(), Some("Backlit"));
    assert_eq!(shot.location.as_deref(), Some("Harbor"));
}

#[tokio::test]
async fn an_unknown_frame_is_refused() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None).await;
    add_shot(&db, roll, "1", None).await;
    let message = refusal(
        ShotService::correct_shot(
            &db,
            roll,
            "9",
            ShotCorrection {
                aperture: Some("8".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(message, "Roll R1 has no frame 9.");
}

#[tokio::test]
async fn a_new_frame_held_by_another_shot_is_refused_and_nothing_is_written() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None).await;
    let first = add_shot(&db, roll, "1", None).await;
    add_shot(&db, roll, "02", None).await;
    let message = refusal(
        ShotService::correct_shot(
            &db,
            roll,
            "1",
            ShotCorrection {
                new_frame: Some("2".to_string()),
                aperture: Some("8".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(message, "Frame 2 is already logged on this roll.");
    let shot = ShotService::get_by_id(&db, first).await.unwrap().unwrap();
    assert_eq!(shot.frame_number, "1");
    assert_eq!(shot.aperture.as_deref(), Some("2.8"));
}

#[tokio::test]
async fn a_new_frame_equal_to_the_current_frame_is_not_a_collision() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None).await;
    let id = add_shot(&db, roll, "5", None).await;
    ShotService::correct_shot(
        &db,
        roll,
        "5",
        ShotCorrection {
            new_frame: Some("5".to_string()),
            notes: Some("Fixed".to_string()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let shot = ShotService::get_by_id(&db, id).await.unwrap().unwrap();
    assert_eq!(shot.notes.as_deref(), Some("Fixed"));
}

#[tokio::test]
async fn a_frame_with_a_leading_zero_is_found_by_its_integer() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None).await;
    let id = add_shot(&db, roll, "05", None).await;
    let got = ShotService::correct_shot(
        &db,
        roll,
        "5",
        ShotCorrection {
            new_frame: Some("6".to_string()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(got, id);
    let shot = ShotService::get_by_id(&db, id).await.unwrap().unwrap();
    assert_eq!(shot.frame_number, "6");
}

#[tokio::test]
async fn two_shots_matching_the_frame_are_refused() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None).await;
    add_shot(&db, roll, "5", None).await;
    add_shot(&db, roll, "05", None).await;
    let message = refusal(
        ShotService::correct_shot(
            &db,
            roll,
            "5",
            ShotCorrection {
                aperture: Some("8".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(
        message,
        "Roll R1 has more than one frame 5. Correct it in the app."
    );
}

#[tokio::test]
async fn a_fixed_lens_camera_refuses_a_different_lens_and_writes_nothing() {
    let db = common::test_db().await;
    let fixed_mount = mount_named(&db, "Fixed Lens").await;
    let built_in = new_lens(&db, "Built in", fixed_mount).await;
    let stranger = new_lens(&db, "Stranger", fixed_mount).await;
    let camera = new_camera(&db, fixed_mount, Some(built_in)).await;
    let roll = new_roll(&db, Some(camera)).await;
    let id = add_shot(&db, roll, "1", Some(built_in)).await;

    let message = refusal(
        ShotService::correct_shot(
            &db,
            roll,
            "1",
            ShotCorrection {
                lens_id: Some(stranger),
                aperture: Some("8".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(
        message,
        "This camera has a fixed lens; it cannot use another lens."
    );
    let shot = ShotService::get_by_id(&db, id).await.unwrap().unwrap();
    assert_eq!(shot.aperture.as_deref(), Some("2.8"));
    assert_eq!(
        ShotService::get_lenses_for_shot(&db, id).await.unwrap(),
        vec![built_in]
    );

    // Naming the fixed lens itself is accepted.
    ShotService::correct_shot(
        &db,
        roll,
        "1",
        ShotCorrection {
            lens_id: Some(built_in),
            aperture: Some("8".to_string()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_lens_correction_on_a_shot_with_two_lenses_is_refused() {
    let db = common::test_db().await;
    let mount = entity::lens_mount::Entity::find()
        .filter(entity::lens_mount::Column::Name.ne("Fixed Lens"))
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .id;
    let first = new_lens(&db, "First", mount).await;
    let second = new_lens(&db, "Second", mount).await;
    let third = new_lens(&db, "Third", mount).await;
    let roll = new_roll(&db, None).await;
    let id = add_shot(&db, roll, "1", Some(first)).await;
    ShotService::set_lenses_for_shot(&db, id, vec![first, second])
        .await
        .unwrap();

    let message = refusal(
        ShotService::correct_shot(
            &db,
            roll,
            "1",
            ShotCorrection {
                lens_id: Some(third),
                ..Default::default()
            },
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(
        message,
        "This shot has more than one lens. Change its lenses in the app."
    );
    let mut links = ShotService::get_lenses_for_shot(&db, id).await.unwrap();
    links.sort_unstable();
    assert_eq!(links, vec![first, second]);

    // A correction that names no lens leaves both links alone.
    ShotService::correct_shot(
        &db,
        roll,
        "1",
        ShotCorrection {
            aperture: Some("8".to_string()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        ShotService::get_lenses_for_shot(&db, id)
            .await
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn renumbering_onto_a_frame_inside_a_range_is_refused() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None).await;
    let id = add_shot(&db, roll, "20", None).await;
    add_shot(&db, roll, "21-24", None).await;

    let message = refusal(
        ShotService::correct_shot(
            &db,
            roll,
            "20",
            ShotCorrection {
                new_frame: Some("22".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(
        message,
        "Frame 22 is covered by the entry 21-24 on this roll."
    );
    let shot = ShotService::get_by_id(&db, id).await.unwrap().unwrap();
    assert_eq!(shot.frame_number, "20");
}

#[tokio::test]
async fn a_frame_covered_by_two_entries_is_refused() {
    let db = common::test_db().await;
    let roll = new_roll(&db, None).await;
    add_shot(&db, roll, "21-24", None).await;
    let id = add_shot(&db, roll, "22", None).await;

    let message = refusal(
        ShotService::correct_shot(
            &db,
            roll,
            "22",
            ShotCorrection {
                aperture: Some("8".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err(),
    );
    assert!(
        message.contains("two entries that cover frame 22: 22 and 21-24"),
        "{message}"
    );
    let shot = ShotService::get_by_id(&db, id).await.unwrap().unwrap();
    assert_eq!(shot.aperture.as_deref(), Some("2.8"));
}
