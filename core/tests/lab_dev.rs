mod common;

use entity::development_self;
use entity::roll_event::{self, RollEventType};
use kammerz_core::error::DomainError;
use kammerz_core::inputs::{CreateLabDev, CreateRoll, UpdateLabDev};
use kammerz_core::services::development_service::DevelopmentService;
use kammerz_core::services::roll_service::RollService;
use sea_orm::{ActiveModelTrait, DatabaseConnection, EntityTrait, Set};

async fn new_roll(db: &DatabaseConnection) -> i32 {
    let input = CreateRoll {
        roll_id: "R1".to_string(),
        ..Default::default()
    };
    RollService::create_roll(db, input).await.unwrap()
}

fn new_lab_dev(roll_id: i32) -> CreateLabDev {
    CreateLabDev {
        roll_id,
        ..Default::default()
    }
}

async fn group_key(db: &DatabaseConnection, roll_id: i32) -> i32 {
    RollService::get_with_details(db, roll_id)
        .await
        .unwrap()
        .unwrap()
        .activity()
        .group_key
}

#[tokio::test]
async fn add_lab_dev_refuses_a_roll_with_a_self_dev() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    development_self::ActiveModel {
        roll_id: Set(roll),
        created_at: Set("2026-12-21".to_string()),
        updated_at: Set("2026-12-21".to_string()),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();

    let err = DevelopmentService::add_lab_dev(&db, new_lab_dev(roll))
        .await
        .unwrap_err();
    match err {
        DomainError::Validation(msg) => assert_eq!(
            msg,
            "This roll already has a self development record — delete it first."
        ),
        other => panic!("expected Validation, got {other:?}"),
    }
}

#[tokio::test]
async fn add_lab_dev_rejects_negative_cost() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let input = CreateLabDev {
        cost: Some(-1.0),
        ..new_lab_dev(roll)
    };
    let err = DevelopmentService::add_lab_dev(&db, input)
        .await
        .unwrap_err();
    assert!(matches!(err, DomainError::Validation(_)), "{err:?}");
}

#[tokio::test]
async fn add_lab_dev_moves_the_roll_to_development() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let input = CreateLabDev {
        date_dropped_off: Some("2026-12-21".to_string()),
        ..new_lab_dev(roll)
    };
    DevelopmentService::add_lab_dev(&db, input).await.unwrap();
    assert_eq!(group_key(&db, roll).await, 1);
}

#[tokio::test]
async fn edit_lab_dev_received_date_completes_development() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let input = CreateLabDev {
        date_dropped_off: Some("2026-12-21".to_string()),
        ..new_lab_dev(roll)
    };
    let id = DevelopmentService::add_lab_dev(&db, input).await.unwrap();

    let update = UpdateLabDev {
        date_received: Some(Some("2026-12-28".to_string())),
        ..Default::default()
    };
    DevelopmentService::edit_lab_dev(&db, id, update)
        .await
        .unwrap();
    assert_eq!(group_key(&db, roll).await, 2);
}

#[tokio::test]
async fn edit_lab_dev_first_pickup_records_negatives_picked_up_event() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let id = DevelopmentService::add_lab_dev(&db, new_lab_dev(roll))
        .await
        .unwrap();

    let update = UpdateLabDev {
        date_negatives_picked_up: Some(Some("2026-12-29".to_string())),
        ..Default::default()
    };
    DevelopmentService::edit_lab_dev(&db, id, update)
        .await
        .unwrap();

    let events = roll_event::Entity::find().all(&db).await.unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.event_type == RollEventType::NegativesPickedUp),
        "{events:?}"
    );
}

#[tokio::test]
async fn add_lab_dev_stores_the_expected_date() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let input = CreateLabDev {
        date_expected: Some("2026-12-28".to_string()),
        ..new_lab_dev(roll)
    };
    let id = DevelopmentService::add_lab_dev(&db, input).await.unwrap();

    let stored = DevelopmentService::get_lab_dev_by_id(&db, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.date_expected.as_deref(), Some("2026-12-28"));

    // Clearing with an explicit null removes it.
    let update = UpdateLabDev {
        date_expected: Some(None),
        ..Default::default()
    };
    DevelopmentService::edit_lab_dev(&db, id, update)
        .await
        .unwrap();
    let stored = DevelopmentService::get_lab_dev_by_id(&db, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.date_expected, None);
}

#[tokio::test]
async fn add_lab_dev_rejects_a_bad_expected_date() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let input = CreateLabDev {
        date_expected: Some("next week".to_string()),
        ..new_lab_dev(roll)
    };
    let err = DevelopmentService::add_lab_dev(&db, input)
        .await
        .unwrap_err();
    assert!(matches!(err, DomainError::Validation(_)), "{err:?}");
}

#[tokio::test]
async fn expected_date_does_not_change_the_phase() {
    let db = common::test_db().await;
    let plain = new_roll(&db).await;
    let other = RollService::create_roll(
        &db,
        CreateRoll {
            roll_id: "R2".to_string(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    DevelopmentService::add_lab_dev(&db, new_lab_dev(plain))
        .await
        .unwrap();
    let input = CreateLabDev {
        date_expected: Some("2026-12-28".to_string()),
        ..new_lab_dev(other)
    };
    DevelopmentService::add_lab_dev(&db, input).await.unwrap();

    assert_eq!(group_key(&db, plain).await, 1);
    assert_eq!(group_key(&db, other).await, 1);
}

#[tokio::test]
async fn edit_lab_dev_rejects_a_bad_expected_date() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let input = CreateLabDev {
        date_expected: Some("2026-12-28".to_string()),
        ..new_lab_dev(roll)
    };
    let id = DevelopmentService::add_lab_dev(&db, input).await.unwrap();

    let update = UpdateLabDev {
        date_expected: Some(Some("next week".to_string())),
        ..Default::default()
    };
    let err = DevelopmentService::edit_lab_dev(&db, id, update)
        .await
        .unwrap_err();
    assert!(matches!(err, DomainError::Validation(_)), "{err:?}");

    let stored = DevelopmentService::get_lab_dev_by_id(&db, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.date_expected.as_deref(), Some("2026-12-28"));
}
