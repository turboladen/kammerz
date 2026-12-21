mod common;

use entity::roll;
use entity::roll_event::{self, RollEventType};
use kammerz_core::error::DomainError;
use kammerz_core::inputs::{CreateRoll, UpdateRoll};
use kammerz_core::services::roll_service::RollService;
use sea_orm::EntityTrait;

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
