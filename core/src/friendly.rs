use sea_orm::{DbErr, TransactionError};

use crate::error::DomainError;

/// The operation that produced a DB error. It selects the wording of a FOREIGN KEY
/// violation, which reads differently for a write than for a delete.
// The same constraint ("FOREIGN KEY constraint failed") fires both when a
// create/update references a missing id and when a delete is blocked by
// referencing rows, and those need opposite messages (kammerz-956).
#[derive(Clone, Copy)]
pub enum Op {
    /// An insert or update — a FK violation means the referenced row is gone.
    Write,
    /// A delete — a FK violation means other records still reference this one.
    Delete,
}

/// Maps a DB error to a user-facing message for a create, update or link.
///
/// Recognizes UNIQUE, FOREIGN KEY and NOT NULL violations. Any other error yields
/// a generic message, and the raw text is only logged. A FOREIGN KEY violation is
/// worded as a missing reference; deletes use [`friendly_delete_err`] or
/// [`friendly_txn_err`] with [`Op::Delete`] instead. Accepts a `DbErr`, a
/// `TransactionError<DbErr>`, or any `Display` type.
///
/// `context` is a noun phrase such as "roll", "camera" or "film stock".
pub fn friendly_err(context: &str, e: impl std::fmt::Display) -> String {
    friendly_err_op(context, Op::Write, e)
}

/// Op-aware core of [`friendly_err`]. Only the FOREIGN KEY branch varies by op;
/// every other message is identical regardless of operation.
fn friendly_err_op(context: &str, op: Op, e: impl std::fmt::Display) -> String {
    let raw = e.to_string();

    // SeaORM wraps SQLite errors (e.g. "Execution Error: ... UNIQUE constraint
    // failed: table.col"), so we search with `contains()` + extract the tail.

    // UNIQUE constraint failed: table.column
    if let Some(pos) = raw.find("UNIQUE constraint failed: ") {
        let rest = &raw[pos + "UNIQUE constraint failed: ".len()..];
        // Strip any trailing quote/paren that SeaORM's wrapping may add
        let rest = rest.trim_end_matches(|c: char| c == '"' || c == ')' || c.is_whitespace());
        let col = rest
            .split('.')
            .next_back()
            .unwrap_or("value")
            .replace('_', " ");
        return format!("A {context} with that {col} already exists.");
    }
    if raw.contains("UNIQUE constraint failed") {
        return format!("A {context} with those values already exists.");
    }

    // FOREIGN KEY constraint failed — the message depends on the operation: a
    // create/update hit a missing reference; a delete is blocked by referrers.
    if raw.contains("FOREIGN KEY constraint failed") {
        return match op {
            Op::Write => format!("This {context} references a record that no longer exists."),
            Op::Delete => format!(
                "Cannot delete this {context} because it is still referenced by other records."
            ),
        };
    }

    // NOT NULL constraint failed: table.column
    if let Some(pos) = raw.find("NOT NULL constraint failed: ") {
        let rest = &raw[pos + "NOT NULL constraint failed: ".len()..];
        let rest = rest.trim_end_matches(|c: char| c == '"' || c == ')' || c.is_whitespace());
        let col = rest
            .split('.')
            .next_back()
            .unwrap_or("field")
            .replace('_', " ");
        return format!("The {col} field is required.");
    }

    // Unrecognized DB error: don't echo the raw SQLite/SeaORM text (it leaks
    // table and column names) to the client. Log it server-side for diagnosis
    // and return a generic message so the client-facing text and the logged cause
    // stay separate (kammerz-vlyu.3).
    tracing::error!("unclassified DB error saving {context}: {raw}");
    format!("Could not save {context}.")
}

/// Classifies the error of a failed transaction.
///
/// Returns `NotFound` for a `DbErr::RecordNotFound` raised inside the closure,
/// and `Validation` for everything else. A `DbErr::Custom` raised inside the
/// closure is an already-friendly rule rejection and passes through verbatim as
/// the `Validation` message. Other errors go through [`friendly_err`]'s wording,
/// with `op` selecting the FOREIGN KEY phrasing: pass [`Op::Write`] for a create
/// or update and [`Op::Delete`] for a delete.
pub fn friendly_txn_err(context: &str, op: Op, e: TransactionError<DbErr>) -> DomainError {
    // The inner messages are taken directly, not through `Display`, to avoid
    // SeaORM's "RecordNotFound Error: " and "Custom Error: " prefixes. Mapping
    // `RecordNotFound` to `NotFound` makes a double delete, or an update whose
    // target vanished between the pre-transaction fetch and the write, report
    // "not found" like the non-transactional paths do (kammerz-vlyu.3).
    match e {
        TransactionError::Transaction(DbErr::RecordNotFound(m)) => DomainError::NotFound(m),
        TransactionError::Transaction(DbErr::Custom(m)) => DomainError::Validation(m),
        other => DomainError::Validation(friendly_err_op(context, op, other)),
    }
}

/// Classifies the error of a non-transactional delete.
///
/// Returns `NotFound` for a `DbErr::RecordNotFound` and `Validation` for every
/// other error, worded for a delete (a FOREIGN KEY violation reads "still
/// referenced by other records"). Do not use it for a create or update; use
/// [`friendly_err`] there.
pub fn friendly_delete_err(context: &str, e: DbErr) -> DomainError {
    // Delete services return `RecordNotFound` when no row was affected, so a
    // stale-tab or double delete reports "already deleted" instead of silently
    // succeeding. The message is taken directly to avoid SeaORM's
    // "RecordNotFound Error: " prefix. Reusing this on a write would word an FK
    // violation as a delete the user never performed (kammerz-956).
    match e {
        DbErr::RecordNotFound(m) => DomainError::NotFound(m),
        other => DomainError::Validation(friendly_err_op(context, Op::Delete, other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::RuntimeErr;

    // A FOREIGN KEY violation as SeaORM surfaces it: `DbErr::Exec` whose Display
    // is "Execution Error: <raw sqlite text>". We use this rather than
    // `DbErr::Custom` because `friendly_txn_err` intercepts `Custom` (treating it
    // as an already-friendly business message) before the FK branch is reached.
    fn fk_db_err() -> DbErr {
        DbErr::Exec(RuntimeErr::Internal(
            "error returned from database: (code: 787) FOREIGN KEY constraint failed".to_string(),
        ))
    }

    #[test]
    fn write_fk_violation_reads_as_missing_reference() {
        let msg = friendly_err("shot", fk_db_err());
        assert_eq!(msg, "This shot references a record that no longer exists.");
        assert!(!msg.to_lowercase().contains("delete"));
    }

    #[test]
    fn delete_fk_violation_keeps_referenced_wording() {
        let err = friendly_delete_err("film stock", fk_db_err());
        let DomainError::Validation(msg) = err else {
            panic!("FK violation on delete should be Validation, got: {err:?}");
        };
        assert_eq!(
            msg,
            "Cannot delete this film stock because it is still referenced by other records."
        );
    }

    #[test]
    fn txn_fk_wording_follows_op() {
        let write = friendly_txn_err(
            "lab development",
            Op::Write,
            TransactionError::Transaction(fk_db_err()),
        );
        let DomainError::Validation(write_msg) = write else {
            panic!("expected Validation");
        };
        assert_eq!(
            write_msg,
            "This lab development references a record that no longer exists."
        );

        let delete = friendly_txn_err(
            "shot",
            Op::Delete,
            TransactionError::Transaction(fk_db_err()),
        );
        let DomainError::Validation(delete_msg) = delete else {
            panic!("expected Validation");
        };
        assert_eq!(
            delete_msg,
            "Cannot delete this shot because it is still referenced by other records."
        );
    }

    // Facet A (kammerz-vlyu.3): a transactional UPDATE whose target row was deleted
    // between the pre-txn `or_404` fetch and the in-txn `.update()` surfaces as
    // `DbErr::RecordNotFound` inside the closure. Routing it through
    // `friendly_txn_err(_, Op::Write, _)` must classify that as a 404 — matching the
    // non-transactional handlers' `or_404` — not a Validation error with raw text. This is the
    // only place the TOCTOU path can be exercised (an integration test can't win the
    // delete race; the pre-txn fetch fires first).
    #[test]
    fn txn_write_record_not_found_maps_to_404() {
        let err = friendly_txn_err(
            "roll",
            Op::Write,
            TransactionError::Transaction(DbErr::RecordNotFound("roll 7 not found".to_string())),
        );
        let DomainError::NotFound(msg) = err else {
            panic!("RecordNotFound inside a txn update should be a 404, got: {err:?}");
        };
        assert_eq!(msg, "roll 7 not found");
    }

    // Facet B (kammerz-vlyu.3): an unclassified DB error (not UNIQUE/FK/NOT NULL)
    // must NOT echo the raw SQLite/SeaORM text — which leaks table/column names — to
    // the client. The fallback returns a generic message; the raw string is logged
    // server-side instead.
    #[test]
    fn unclassified_error_does_not_leak_raw_text() {
        let raw = "no such table: secret_tbl";
        let msg = friendly_err("roll", DbErr::Exec(RuntimeErr::Internal(raw.to_string())));
        assert_eq!(msg, "Could not save roll.");
        assert!(
            !msg.contains(raw) && !msg.contains("secret_tbl"),
            "fallback must not leak raw DB text, got: {msg}"
        );
    }
}
