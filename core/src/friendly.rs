use sea_orm::{DbErr, TransactionError};

use crate::error::DomainError;

/// The operation that produced a DB error, used to word a FOREIGN KEY violation
/// correctly. The same constraint ("FOREIGN KEY constraint failed") fires both
/// when a create/update references a missing/stale id and when a delete is
/// blocked by referencing rows — but those need opposite messages (kammerz-956).
#[derive(Clone, Copy)]
pub enum Op {
    /// An insert or update — a FK violation means the referenced row is gone.
    Write,
    /// A delete — a FK violation means other records still reference this one.
    Delete,
}

/// Map a DB error to a user-friendly message. Recognizes common SQLite constraint
/// errors and produces actionable text; for an unrecognized error it returns a
/// generic message and logs the raw text server-side (never echoing it to the
/// client — kammerz-vlyu.3). Accepts DbErr, TransactionError<DbErr>, or any
/// Display type.
///
/// This is the create/update/link helper — FK violations are worded as a missing
/// reference. Delete handlers route through [`friendly_delete_err`] /
/// [`friendly_txn_err`] with [`Op::Delete`] for the "still referenced" wording.
///
/// The `context` should be a noun phrase (e.g. "roll", "camera", "film stock").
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
    // and return a generic message, mirroring how `AppError::Internal` separates
    // the client-facing message from the logged cause (kammerz-vlyu.3).
    tracing::error!("unclassified DB error saving {context}: {raw}");
    format!("Could not save {context}.")
}

/// Classify a transaction error into the right HTTP status. A not-found lookup
/// inside the closure — `DbErr::RecordNotFound`, produced by
/// [`crate::error::DbOptionExt::or_404_db`] — becomes a 404; a `DbErr::Custom`
/// (an already-friendly business-rule rejection raised inside the closure, e.g.
/// the lab/self dev mutual-exclusion guard) passes through verbatim as a 422;
/// every other error stays a friendly 422. The transactional handlers — creates
/// (lab/self dev), updates (roll, lab/self dev), and deletes (shots, lab/self
/// dev) — use this; a double-delete or a TOCTOU-deleted update target returns
/// NOT_FOUND, matching the non-transactional handlers' `or_404`. `op` selects the
/// FK wording (see [`Op`]): a transactional create/update passes [`Op::Write`], a
/// delete passes [`Op::Delete`]. The inner
/// messages are taken directly (not via `Display`) to avoid SeaORM's
/// "RecordNotFound Error: " / "Custom Error: " prefixes.
pub fn friendly_txn_err(context: &str, op: Op, e: TransactionError<DbErr>) -> DomainError {
    match e {
        TransactionError::Transaction(DbErr::RecordNotFound(m)) => DomainError::NotFound(m),
        TransactionError::Transaction(DbErr::Custom(m)) => DomainError::Validation(m),
        other => DomainError::Validation(friendly_err_op(context, op, other)),
    }
}

/// Classify a non-transactional delete error. The `delete` services signal an
/// already-deleted id by returning `DbErr::RecordNotFound` (when
/// `rows_affected == 0`); map that to a 404 so a stale-tab / double-tap delete
/// surfaces "already deleted" instead of a no-op 204, matching the transactional
/// delete handlers via [`friendly_txn_err`]. Every other `DbErr` (e.g. an FK
/// constraint) stays a friendly 422. The message is taken directly to avoid
/// SeaORM's "RecordNotFound Error: " prefix.
///
/// Delete-only by design: the FK wording is hardcoded to [`Op::Delete`] ("still
/// referenced by other records"). A create/update handler must NOT reuse this —
/// route writes through [`friendly_err`] (Op::Write) so an FK violation reads as
/// a missing reference, not a delete the user never performed (kammerz-956).
pub fn friendly_delete_err(context: &str, e: DbErr) -> DomainError {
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
            panic!("FK violation on delete should be a 422, got: {err:?}");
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
            panic!("expected 422");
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
            panic!("expected 422");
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
    // non-transactional handlers' `or_404` — not a 422 with raw text. This is the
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
