use sea_orm::ActiveValue;
use serde::{Deserialize, Deserializer};

/// Current UTC timestamp formatted for SQLite TEXT columns (`created_at` / `updated_at`).
pub fn now_string() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// The server's local date as `YYYY-MM-DD`, the date an omitted date stands for.
pub fn today_string() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Deserializes a field as `Option<Option<T>>` to distinguish between:
/// - Field absent from JSON → `None` (don't update; requires `#[serde(default)]` on struct)
/// - Field present as `null` → `Some(None)` (set to NULL in DB)
/// - Field present with value → `Some(Some(value))` (set to value)
///
/// Use on nullable entity fields in Update DTOs:
/// ```ignore
/// #[serde(deserialize_with = "double_option")]
/// pub notes: Option<Option<String>>,
/// ```
pub fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Some(Option::deserialize(deserializer)?))
}

/// Trim a required string and wrap in `Set()` for ActiveModel assignment.
pub fn trim(s: String) -> ActiveValue<String> {
    ActiveValue::Set(s.trim().to_string())
}

/// Trim an optional string and wrap in `Set()` for ActiveModel assignment.
/// Whitespace-only values collapse to `None` (NULL in DB).
pub fn trim_opt(s: Option<String>) -> ActiveValue<Option<String>> {
    ActiveValue::Set(s.and_then(|v| {
        let trimmed = v.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }))
}
