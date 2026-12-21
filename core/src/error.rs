pub type DomainResult<T> = Result<T, DomainError>;

/// An error raised by domain code, independent of any transport.
#[derive(Debug)]
pub enum DomainError {
    /// A rule rejected the input. The message is shown to the user as written.
    Validation(String),
    NotFound(String),
    Database(sea_orm::DbErr),
}

impl std::fmt::Display for DomainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DomainError::Validation(m) | DomainError::NotFound(m) => f.write_str(m),
            DomainError::Database(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for DomainError {}

impl From<sea_orm::DbErr> for DomainError {
    fn from(e: sea_orm::DbErr) -> Self {
        DomainError::Database(e)
    }
}

/// Turn a successful-but-empty lookup (`Option::None`) into a `NotFound` error.
pub trait OptionExt<T> {
    fn or_not_found(self, label: &str, id: i32) -> DomainResult<T>;
}

impl<T> OptionExt<T> for Option<T> {
    fn or_not_found(self, label: &str, id: i32) -> DomainResult<T> {
        self.ok_or_else(|| DomainError::NotFound(format!("{label} {id} not found")))
    }
}

/// `or_not_found` for use inside a transaction closure, whose error channel is
/// typed to `DbErr`. Produces `DbErr::RecordNotFound` with the same message
/// format so [`crate::friendly::friendly_txn_err`] can classify it as
/// `NotFound` instead of a friendly validation error.
pub trait DbOptionExt<T> {
    fn or_404_db(self, label: &str, id: i32) -> Result<T, sea_orm::DbErr>;
}

impl<T> DbOptionExt<T> for Option<T> {
    fn or_404_db(self, label: &str, id: i32) -> Result<T, sea_orm::DbErr> {
        self.ok_or_else(|| sea_orm::DbErr::RecordNotFound(format!("{label} {id} not found")))
    }
}
