//! Shared helpers for the core integration tests.
#![allow(dead_code)]

use sea_orm::DatabaseConnection;

/// A fresh in-memory database with every migration applied.
pub async fn test_db() -> DatabaseConnection {
    kammerz_core::db::init("sqlite::memory:").await.unwrap()
}
