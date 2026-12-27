mod common;

use entity::development_self;
use entity::roll_event::{self, RollEventType};
use kammerz_core::error::DomainError;
use kammerz_core::inputs::{CreateLabDev, CreateRoll, UpdateLabDev};
use kammerz_core::services::development_service::{DevelopmentService, DropOff, LabReturn};
use kammerz_core::services::roll_service::{RollService, SetOutcome};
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

fn drop_off_input(roll_id: i32, lab_id: i32) -> DropOff {
    DropOff {
        roll_id,
        lab_id,
        date_dropped_off: "2026-12-21".to_string(),
        date_expected: Some("2026-12-28".to_string()),
    }
}

async fn new_lab(db: &DatabaseConnection) -> i32 {
    entity::lab::ActiveModel {
        name: Set("Horn Photo".to_string()),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
    .id
}

async fn lab_record(db: &DatabaseConnection, roll: i32) -> entity::development_lab::Model {
    DevelopmentService::get_lab_dev_for_roll(db, roll)
        .await
        .unwrap()
        .unwrap()
}

fn message(err: DomainError) -> String {
    match err {
        DomainError::Validation(msg) => msg,
        other => panic!("expected Validation, got {other:?}"),
    }
}

#[tokio::test]
async fn drop_off_creates_the_record_with_the_expected_date() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let lab = new_lab(&db).await;

    DevelopmentService::drop_off(&db, drop_off_input(roll, lab))
        .await
        .unwrap();

    let record = lab_record(&db, roll).await;
    assert_eq!(record.lab_id, Some(lab));
    assert_eq!(record.date_dropped_off.as_deref(), Some("2026-12-21"));
    assert_eq!(record.date_expected.as_deref(), Some("2026-12-28"));
    assert_eq!(group_key(&db, roll).await, 1);
}

#[tokio::test]
async fn drop_off_twice_is_refused() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let lab = new_lab(&db).await;
    DevelopmentService::drop_off(&db, drop_off_input(roll, lab))
        .await
        .unwrap();

    let err = DevelopmentService::drop_off(&db, drop_off_input(roll, lab))
        .await
        .unwrap_err();
    assert_eq!(
        message(err),
        "This roll already has a lab development record."
    );
}

#[tokio::test]
async fn drop_off_on_a_roll_with_a_self_dev_is_refused() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let lab = new_lab(&db).await;
    development_self::ActiveModel {
        roll_id: Set(roll),
        created_at: Set("2026-12-21".to_string()),
        updated_at: Set("2026-12-21".to_string()),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();

    let err = DevelopmentService::drop_off(&db, drop_off_input(roll, lab))
        .await
        .unwrap_err();
    assert_eq!(
        message(err),
        "This roll already has a self development record. Change that in the app."
    );
    assert!(
        DevelopmentService::get_lab_dev_for_roll(&db, roll)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn drop_off_with_a_bad_expected_date_writes_nothing() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let lab = new_lab(&db).await;
    let input = DropOff {
        date_expected: Some("next week".to_string()),
        ..drop_off_input(roll, lab)
    };

    let err = DevelopmentService::drop_off(&db, input).await.unwrap_err();
    assert!(matches!(err, DomainError::Validation(_)), "{err:?}");
    assert!(
        DevelopmentService::get_lab_dev_for_roll(&db, roll)
            .await
            .unwrap()
            .is_none()
    );
}

fn lab_return(date: &str) -> LabReturn {
    LabReturn {
        date_received: Some(date.to_string()),
        ..Default::default()
    }
}

async fn dropped_off_roll(db: &DatabaseConnection) -> i32 {
    let roll = new_roll(db).await;
    let lab = new_lab(db).await;
    DevelopmentService::drop_off(db, drop_off_input(roll, lab))
        .await
        .unwrap();
    roll
}

#[tokio::test]
async fn record_return_without_a_drop_off_is_refused() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;

    let err = DevelopmentService::record_return(&db, roll, lab_return("2026-12-28"))
        .await
        .unwrap_err();
    assert_eq!(
        message(err),
        "This roll has no lab development record. Record the drop-off first."
    );
}

#[tokio::test]
async fn record_return_completes_development_and_keeps_the_rest() {
    let db = common::test_db().await;
    let roll = dropped_off_roll(&db).await;
    let before = lab_record(&db, roll).await;

    let outcome = DevelopmentService::record_return(&db, roll, lab_return("2026-12-27"))
        .await
        .unwrap();

    assert_eq!(outcome, SetOutcome::Written);
    assert_eq!(group_key(&db, roll).await, 2);
    let after = lab_record(&db, roll).await;
    assert_eq!(after.date_received.as_deref(), Some("2026-12-27"));
    assert_eq!(after.date_expected, before.date_expected);
    assert_eq!(after.date_dropped_off, before.date_dropped_off);
    assert_eq!(after.lab_id, before.lab_id);
    assert_eq!(after.cost, None);
    assert_eq!(after.notes, before.notes);
}

#[tokio::test]
async fn record_return_with_a_different_date_is_refused_and_the_same_date_is_already_set() {
    let db = common::test_db().await;
    let roll = dropped_off_roll(&db).await;
    DevelopmentService::record_return(&db, roll, lab_return("2026-12-27"))
        .await
        .unwrap();

    let same = DevelopmentService::record_return(&db, roll, lab_return("2026-12-27"))
        .await
        .unwrap();
    assert_eq!(same, SetOutcome::AlreadySet);

    let err = DevelopmentService::record_return(&db, roll, lab_return("2026-12-30"))
        .await
        .unwrap_err();
    assert_eq!(
        message(err),
        "This roll was already received from the lab on 2026-12-27. Change it in the app."
    );
    assert_eq!(
        lab_record(&db, roll).await.date_received.as_deref(),
        Some("2026-12-27")
    );
}

#[tokio::test]
async fn record_return_with_the_same_date_and_a_first_cost_is_written() {
    let db = common::test_db().await;
    let roll = dropped_off_roll(&db).await;
    DevelopmentService::record_return(&db, roll, lab_return("2026-12-27"))
        .await
        .unwrap();

    let outcome = DevelopmentService::record_return(
        &db,
        roll,
        LabReturn {
            cost: Some(14.5),
            ..lab_return("2026-12-27")
        },
    )
    .await
    .unwrap();

    assert_eq!(outcome, SetOutcome::Written);
    assert_eq!(lab_record(&db, roll).await.cost, Some(14.5));
}

#[tokio::test]
async fn record_return_with_a_different_cost_is_refused_and_changes_nothing() {
    let db = common::test_db().await;
    let roll = dropped_off_roll(&db).await;
    DevelopmentService::record_return(
        &db,
        roll,
        LabReturn {
            cost: Some(14.5),
            ..lab_return("2026-12-27")
        },
    )
    .await
    .unwrap();

    let err = DevelopmentService::record_return(
        &db,
        roll,
        LabReturn {
            cost: Some(20.0),
            date_negatives_picked_up: Some("2026-12-29".to_string()),
            ..lab_return("2026-12-27")
        },
    )
    .await
    .unwrap_err();

    assert_eq!(
        message(err),
        "This roll's lab cost is already recorded as 14.5. Change it in the app."
    );
    let record = lab_record(&db, roll).await;
    assert_eq!(record.cost, Some(14.5));
    assert_eq!(record.date_negatives_picked_up, None);
}

#[tokio::test]
async fn record_return_pickup_is_set_once() {
    let db = common::test_db().await;
    let roll = dropped_off_roll(&db).await;
    let pickup = |date: &str| LabReturn {
        date_negatives_picked_up: Some(date.to_string()),
        ..lab_return("2026-12-27")
    };
    DevelopmentService::record_return(&db, roll, pickup("2026-12-29"))
        .await
        .unwrap();

    let same = DevelopmentService::record_return(&db, roll, pickup("2026-12-29"))
        .await
        .unwrap();
    assert_eq!(same, SetOutcome::AlreadySet);

    let err = DevelopmentService::record_return(&db, roll, pickup("2026-12-30"))
        .await
        .unwrap_err();
    assert_eq!(
        message(err),
        "This roll's negatives were already picked up on 2026-12-29. Change it in the app."
    );
}

#[tokio::test]
async fn record_return_with_an_invalid_date_writes_nothing() {
    let db = common::test_db().await;
    let roll = dropped_off_roll(&db).await;

    for input in [
        lab_return("soon"),
        LabReturn {
            date_negatives_picked_up: Some("Friday".to_string()),
            ..lab_return("2026-12-27")
        },
    ] {
        let err = DevelopmentService::record_return(&db, roll, input)
            .await
            .unwrap_err();
        assert!(matches!(err, DomainError::Validation(_)), "{err:?}");
    }
    assert_eq!(lab_record(&db, roll).await.date_received, None);
}

#[tokio::test]
async fn record_return_refuses_a_pickup_on_a_waived_record_and_writes_nothing() {
    let db = common::test_db().await;
    let roll = dropped_off_roll(&db).await;
    let id = lab_record(&db, roll).await.id;
    DevelopmentService::edit_lab_dev(
        &db,
        id,
        UpdateLabDev {
            negatives_not_collecting: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let before = lab_record(&db, roll).await;

    let err = DevelopmentService::record_return(
        &db,
        roll,
        LabReturn {
            date_negatives_picked_up: Some("2026-12-29".to_string()),
            ..lab_return("2026-12-27")
        },
    )
    .await
    .unwrap_err();

    assert_eq!(
        message(err),
        "This roll's negatives are marked as not being collected. Change that in the app."
    );
    assert_eq!(lab_record(&db, roll).await, before);
}

#[tokio::test]
async fn record_return_refuses_a_blank_pickup_and_writes_nothing() {
    let db = common::test_db().await;
    let roll = dropped_off_roll(&db).await;
    DevelopmentService::record_return(&db, roll, lab_return("2026-12-27"))
        .await
        .unwrap();
    let before = lab_record(&db, roll).await;

    for blank in ["", "   "] {
        // A first cost in the same call is not saved either.
        let err = DevelopmentService::record_return(
            &db,
            roll,
            LabReturn {
                date_negatives_picked_up: Some(blank.to_string()),
                cost: Some(14.5),
                ..lab_return("2026-12-27")
            },
        )
        .await
        .unwrap_err();
        assert_eq!(message(err), "negatives_picked_up: use YYYY-MM-DD");
    }
    assert_eq!(lab_record(&db, roll).await, before);
}

#[tokio::test]
async fn record_return_with_a_negative_cost_is_refused_and_writes_nothing() {
    let db = common::test_db().await;
    let roll = dropped_off_roll(&db).await;

    let err = DevelopmentService::record_return(
        &db,
        roll,
        LabReturn {
            cost: Some(-1.0),
            ..lab_return("2026-12-27")
        },
    )
    .await
    .unwrap_err();

    assert!(matches!(err, DomainError::Validation(_)), "{err:?}");
    let record = lab_record(&db, roll).await;
    assert_eq!(record.date_received, None);
    assert_eq!(record.cost, None);
}

#[tokio::test]
async fn record_return_with_a_first_cost_and_a_conflicting_pickup_stores_neither() {
    let db = common::test_db().await;
    let roll = dropped_off_roll(&db).await;
    DevelopmentService::record_return(
        &db,
        roll,
        LabReturn {
            date_negatives_picked_up: Some("2026-12-29".to_string()),
            ..lab_return("2026-12-27")
        },
    )
    .await
    .unwrap();

    let err = DevelopmentService::record_return(
        &db,
        roll,
        LabReturn {
            cost: Some(9.0),
            date_negatives_picked_up: Some("2026-12-30".to_string()),
            ..lab_return("2026-12-27")
        },
    )
    .await
    .unwrap_err();

    assert!(matches!(err, DomainError::Validation(_)), "{err:?}");
    assert_eq!(lab_record(&db, roll).await.cost, None);
}

#[tokio::test]
async fn record_return_with_a_conflicting_cost_leaves_an_unset_received_date_unset() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    DevelopmentService::add_lab_dev(
        &db,
        CreateLabDev {
            cost: Some(10.0),
            ..new_lab_dev(roll)
        },
    )
    .await
    .unwrap();

    let err = DevelopmentService::record_return(
        &db,
        roll,
        LabReturn {
            cost: Some(12.0),
            ..lab_return("2026-12-27")
        },
    )
    .await
    .unwrap_err();

    assert!(matches!(err, DomainError::Validation(_)), "{err:?}");
    let record = lab_record(&db, roll).await;
    assert_eq!(record.date_received, None);
    assert_eq!(record.cost, Some(10.0));
}

#[tokio::test]
async fn drop_off_on_a_roll_that_is_not_finished_succeeds() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let lab = new_lab(&db).await;

    DevelopmentService::drop_off(&db, drop_off_input(roll, lab))
        .await
        .unwrap();

    assert!(lab_record(&db, roll).await.date_dropped_off.is_some());
}

#[tokio::test]
async fn record_return_without_a_date_keeps_the_stored_one_and_writes_a_pickup() {
    let db = common::test_db().await;
    let roll = dropped_off_roll(&db).await;
    DevelopmentService::record_return(&db, roll, lab_return("2026-12-01"))
        .await
        .unwrap();

    let outcome = DevelopmentService::record_return(
        &db,
        roll,
        LabReturn {
            date_negatives_picked_up: Some("2026-12-05".to_string()),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    assert_eq!(outcome, SetOutcome::Written);
    let after = lab_record(&db, roll).await;
    assert_eq!(after.date_received.as_deref(), Some("2026-12-01"));
    assert_eq!(
        after.date_negatives_picked_up.as_deref(),
        Some("2026-12-05")
    );
}

#[tokio::test]
async fn record_return_without_a_date_keeps_the_stored_one_and_writes_a_first_cost() {
    let db = common::test_db().await;
    let roll = dropped_off_roll(&db).await;
    DevelopmentService::record_return(&db, roll, lab_return("2026-12-01"))
        .await
        .unwrap();

    let outcome = DevelopmentService::record_return(
        &db,
        roll,
        LabReturn {
            cost: Some(14.5),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    assert_eq!(outcome, SetOutcome::Written);
    let after = lab_record(&db, roll).await;
    assert_eq!(after.date_received.as_deref(), Some("2026-12-01"));
    assert_eq!(after.cost, Some(14.5));
}

#[tokio::test]
async fn record_return_without_a_date_on_an_unreceived_record_records_today() {
    let db = common::test_db().await;
    let roll = dropped_off_roll(&db).await;

    let outcome = DevelopmentService::record_return(&db, roll, LabReturn::default())
        .await
        .unwrap();

    assert_eq!(outcome, SetOutcome::Written);
    assert_eq!(
        lab_record(&db, roll).await.date_received,
        Some(kammerz_core::patch::today_string())
    );
}

#[tokio::test]
async fn drop_off_with_a_blank_date_writes_nothing() {
    let db = common::test_db().await;
    let roll = new_roll(&db).await;
    let lab = new_lab(&db).await;
    let input = DropOff {
        date_dropped_off: " ".to_string(),
        ..drop_off_input(roll, lab)
    };

    let err = DevelopmentService::drop_off(&db, input).await.unwrap_err();
    assert_eq!(message(err), "date: use YYYY-MM-DD");
    assert!(
        DevelopmentService::get_lab_dev_for_roll(&db, roll)
            .await
            .unwrap()
            .is_none()
    );
}
