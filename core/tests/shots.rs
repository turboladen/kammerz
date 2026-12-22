mod common;

use entity::roll_event::{self, RollEventType};
use entity::{lens, lens_mount};
use kammerz_core::error::DomainError;
use kammerz_core::inputs::{CreateRoll, CreateShot, UpdateShot};
use kammerz_core::services::roll_service::RollService;
use kammerz_core::services::shot_service::ShotService;
use sea_orm::{ActiveModelTrait, DatabaseConnection, EntityTrait, QueryOrder, Set};

fn new_shot(roll_id: i32, frame: &str) -> CreateShot {
    CreateShot {
        roll_id,
        frame_number: frame.to_string(),
        aperture: None,
        shutter_speed: None,
        date: None,
        time: None,
        location: None,
        gps_lat: None,
        gps_lon: None,
        notes: None,
        lens_ids: None,
    }
}

async fn new_roll(db: &DatabaseConnection) -> i32 {
    let input = CreateRoll {
        roll_id: "R1".to_string(),
        ..Default::default()
    };
    RollService::create_roll(db, input).await.unwrap()
}

async fn new_lens(db: &DatabaseConnection) -> i32 {
    let mount = lens_mount::Entity::find().one(db).await.unwrap().unwrap();
    lens::ActiveModel {
        brand: Set("Test".to_string()),
        lens_mount_id: Set(mount.id),
        created_at: Set("2026-12-21".to_string()),
        updated_at: Set("2026-12-21".to_string()),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
    .id
}

#[tokio::test]
async fn create_shot_rejects_a_blank_frame_number() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let err = ShotService::create_shot(&db, new_shot(roll, "  "))
        .await
        .unwrap_err();
    assert!(matches!(err, DomainError::Validation(_)), "{err:?}");
}

#[tokio::test]
async fn create_shot_rejects_latitude_out_of_range() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let mut input = new_shot(roll, "1");
    input.gps_lat = Some(91.0);
    let err = ShotService::create_shot(&db, input).await.unwrap_err();
    assert!(matches!(err, DomainError::Validation(_)), "{err:?}");
}

#[tokio::test]
async fn create_shot_links_lenses_and_records_an_event() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let lens = new_lens(&db).await;
    let mut input = new_shot(roll, "5");
    input.lens_ids = Some(vec![lens]);
    let id = ShotService::create_shot(&db, input).await.unwrap();
    assert_eq!(
        ShotService::get_lenses_for_shot(&db, id).await.unwrap(),
        vec![lens]
    );
    let events = roll_event::Entity::find()
        .order_by_desc(roll_event::Column::Id)
        .all(&db)
        .await
        .unwrap();
    let logged: Vec<_> = events
        .iter()
        .filter(|e| matches!(e.event_type, RollEventType::ShotLogged))
        .collect();
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].summary, "Frame 5 logged");
}

#[tokio::test]
async fn create_shot_for_a_missing_roll_reads_as_a_missing_reference() {
    let db = common::test_db().await;
    let err = ShotService::create_shot(&db, new_shot(9999, "1"))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, DomainError::Validation(m)
            if m == "This shot references a record that no longer exists."),
        "{err:?}"
    );
}

#[tokio::test]
async fn update_shot_missing_id_is_not_found() {
    let db = common::test_db().await;
    let err = ShotService::update_shot(&db, 9999, UpdateShot::default())
        .await
        .unwrap_err();
    assert!(
        matches!(&err, DomainError::NotFound(m) if m == "Shot 9999 not found"),
        "{err:?}"
    );
}

#[tokio::test]
async fn delete_shot_missing_id_is_not_found() {
    let db = common::test_db().await;
    let err = ShotService::delete_shot(&db, 9999).await.unwrap_err();
    assert!(
        matches!(&err, DomainError::NotFound(m) if m == "Shot 9999 not found"),
        "{err:?}"
    );
}

#[tokio::test]
async fn last_frame_by_roll_uses_the_shot_list_order() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let empty = RollService::create_roll(
        &db,
        CreateRoll {
            roll_id: "R2".to_string(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    for frame in ["10", "2", "9"] {
        ShotService::create_shot(&db, new_shot(roll, frame))
            .await
            .unwrap();
    }
    let last = ShotService::last_frame_by_roll(&db).await.unwrap();
    // Frames order numerically, so "10" follows "9".
    assert_eq!(last.get(&roll).map(String::as_str), Some("10"));
    assert!(!last.contains_key(&empty));
}
