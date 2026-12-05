use thiserror::Error;

pub type Result<T> = std::result::Result<T, BeatrixError>;
pub type Error = BeatrixError;

/// Structured relational database error with PostgreSQL SQLSTATE diagnostics.
#[derive(Debug, Error)]
pub enum BeatrixError {
    #[error("Unique constraint violation on table {table:?}, column {column:?} (constraint: {constraint:?})")]
    UniqueConstraint {
        constraint: Option<String>,
        table: Option<String>,
        column: Option<String>,
        value: Option<String>,
        detail: Option<String>,
    },

    #[error("Foreign key constraint violation (constraint: {constraint:?}, table: {table:?})")]
    ForeignKeyViolation {
        constraint: Option<String>,
        table: Option<String>,
        detail: Option<String>,
    },

    #[error("NOT NULL constraint violation on table {table:?}, column {column:?}")]
    NotNullViolation {
        column: Option<String>,
        table: Option<String>,
    },

    #[error("CHECK constraint violation (constraint: {constraint:?}, table: {table:?})")]
    CheckViolation {
        constraint: Option<String>,
        table: Option<String>,
    },

    #[error("Transaction serialization failure: {message}")]
    SerializationFailure { message: String },

    #[error("Deadlock detected: {message}")]
    DeadlockDetected { message: String },

    #[error("No row found for query")]
    RowNotFound,

    #[error("Expected at most one row, but multiple rows were returned")]
    MultipleRowsFound,

    #[error("Database connection error: {message}")]
    ConnectionError {
        message: String,
        #[source]
        source: Option<Box<dyn std::error::Error + Send + Sync>>,
    },

    #[error("Connection pool acquire timed out: {0}")]
    PoolTimeout(String),

    #[error("Connection pool is closed")]
    PoolClosed,

    #[error("Migration error: {0}")]
    MigrationError(String),

    #[error("Validation error: {0}")]
    ValidationError(String),

    #[error("Query error (code {code:?}): {message}")]
    QueryError {
        code: Option<String>,
        message: String,
        detail: Option<String>,
        hint: Option<String>,
    },

    #[error("Database error: {0}")]
    Sqlx(sqlx::Error),
}

impl BeatrixError {
    /// Returns `true` if this error is transient and safe to retry (e.g., deadlock or serialization failure).
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            BeatrixError::DeadlockDetected { .. }
                | BeatrixError::SerializationFailure { .. }
                | BeatrixError::PoolTimeout(_)
        )
    }

    /// Returns the PostgreSQL SQLSTATE code if available.
    pub fn sqlstate(&self) -> Option<&str> {
        match self {
            BeatrixError::UniqueConstraint { .. } => Some("23505"),
            BeatrixError::ForeignKeyViolation { .. } => Some("23503"),
            BeatrixError::NotNullViolation { .. } => Some("23502"),
            BeatrixError::CheckViolation { .. } => Some("23514"),
            BeatrixError::SerializationFailure { .. } => Some("40001"),
            BeatrixError::DeadlockDetected { .. } => Some("40P01"),
            BeatrixError::QueryError { code, .. } => code.as_deref(),
            _ => None,
        }
    }

    /// Returns a human-readable diagnostic suggestion for resolving the error.
    pub fn diagnostic_hint(&self) -> Option<String> {
        match self {
            BeatrixError::UniqueConstraint {
                table,
                column,
                value,
                ..
            } => Some(format!(
                "A record with {} = {} already exists in table {}.",
                column.as_deref().unwrap_or("<unknown>"),
                value.as_deref().unwrap_or("<value>"),
                table.as_deref().unwrap_or("<unknown>"),
            )),
            BeatrixError::ForeignKeyViolation {
                constraint,
                detail,
                ..
            } => Some(format!(
                "Ensure referenced record exists before inserting/updating or deleting dependent rows (constraint: {}, detail: {}).",
                constraint.as_deref().unwrap_or("<unknown>"),
                detail.as_deref().unwrap_or("none"),
            )),
            BeatrixError::NotNullViolation { table, column } => Some(format!(
                "Provide a non-null value for column '{}' in table '{}'.",
                column.as_deref().unwrap_or("<unknown>"),
                table.as_deref().unwrap_or("<unknown>"),
            )),
            BeatrixError::DeadlockDetected { .. } | BeatrixError::SerializationFailure { .. } => {
                Some("Retry the transaction using `db.transaction_with_retry(...)`.".to_string())
            }
            BeatrixError::QueryError { hint, .. } => hint.clone(),
            _ => None,
        }
    }
}

/// Parses PostgreSQL `DETAIL: Key (col)=(val) already exists.` strings to extract column and value.
fn parse_unique_detail(detail: &str) -> (Option<String>, Option<String>) {
    // Example: "Key (email)=(john@example.com) already exists."
    // or "Key (tag)=(a)b) already exists."
    if let Some(after_key) = detail.strip_prefix("Key (") {
        if let Some((col_part, rest)) = after_key.split_once(")=(") {
            let val_part = rest
                .strip_suffix(") already exists.")
                .or_else(|| rest.rsplit_once(')').map(|(v, _)| v));
            if let Some(val) = val_part {
                return (Some(col_part.to_string()), Some(val.to_string()));
            }
        }
    }
    (None, None)
}

impl From<sqlx::Error> for BeatrixError {
    fn from(err: sqlx::Error) -> Self {
        match err {
            sqlx::Error::RowNotFound => BeatrixError::RowNotFound,
            sqlx::Error::PoolTimedOut => {
                BeatrixError::PoolTimeout("Timed out waiting for a connection from the pool".into())
            }
            sqlx::Error::PoolClosed => BeatrixError::PoolClosed,
            sqlx::Error::Io(e) => BeatrixError::ConnectionError {
                message: e.to_string(),
                source: Some(Box::new(e)),
            },
            sqlx::Error::Tls(e) => BeatrixError::ConnectionError {
                message: e.to_string(),
                source: Some(e),
            },
            sqlx::Error::Database(db_err) => {
                let code = db_err.code().map(|c| c.to_string());
                let table = db_err.table().map(|t| t.to_string());
                let constraint = db_err.constraint().map(|c| c.to_string());
                let message = db_err.message().to_string();

                let (column, detail, hint) = if let Some(pg_err) =
                    db_err.try_downcast_ref::<sqlx::postgres::PgDatabaseError>()
                {
                    (
                        pg_err.column().map(|c| c.to_string()),
                        pg_err.detail().map(|d| d.to_string()),
                        pg_err.hint().map(|h| h.to_string()),
                    )
                } else {
                    (None, None, None)
                };

                match code.as_deref() {
                    Some("23505") => {
                        let (parsed_col, parsed_val) = detail
                            .as_deref()
                            .map(parse_unique_detail)
                            .unwrap_or((None, None));
                        BeatrixError::UniqueConstraint {
                            constraint,
                            table,
                            column: column.or(parsed_col),
                            value: parsed_val,
                            detail,
                        }
                    }
                    Some("23503") => BeatrixError::ForeignKeyViolation {
                        constraint,
                        table,
                        detail,
                    },
                    Some("23502") => BeatrixError::NotNullViolation { column, table },
                    Some("23514") => BeatrixError::CheckViolation { constraint, table },
                    Some("40001") => BeatrixError::SerializationFailure { message },
                    Some("40P01") => BeatrixError::DeadlockDetected { message },
                    _ => BeatrixError::QueryError {
                        code,
                        message,
                        detail,
                        hint,
                    },
                }
            }
            other => BeatrixError::Sqlx(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_unique_detail() {
        let (col, val) = parse_unique_detail("Key (email)=(john@example.com) already exists.");
        assert_eq!(col.as_deref(), Some("email"));
        assert_eq!(val.as_deref(), Some("john@example.com"));

        let (col2, val2) = parse_unique_detail("Key (tag)=(a)b) already exists.");
        assert_eq!(col2.as_deref(), Some("tag"));
        assert_eq!(val2.as_deref(), Some("a)b"));
    }

    #[test]
    fn test_error_retryable_and_sqlstate() {
        let deadlock = BeatrixError::DeadlockDetected {
            message: "deadlock detected".into(),
        };
        assert!(deadlock.is_retryable());
        assert_eq!(deadlock.sqlstate(), Some("40P01"));

        let unique = BeatrixError::UniqueConstraint {
            constraint: Some("users_email_key".into()),
            table: Some("users".into()),
            column: Some("email".into()),
            value: Some("a@b.com".into()),
            detail: None,
        };
        assert!(!unique.is_retryable());
        assert_eq!(unique.sqlstate(), Some("23505"));
        assert!(unique.diagnostic_hint().unwrap().contains("a@b.com"));
    }
}
