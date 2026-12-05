use std::sync::Arc;

use sqlx::FromRow;
use tokio::sync::Mutex;

use super::db::postgres::build_sqlx_query;
use super::db::{DBType, Database};
use super::error::BeatrixError;
use super::pool::PoolMetrics;
use super::query::QueryBuilder;

/// PostgreSQL transaction isolation levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationLevel {
    ReadUncommitted,
    ReadCommitted,
    RepeatableRead,
    Serializable,
}

impl IsolationLevel {
    pub fn as_sql(&self) -> &'static str {
        match self {
            IsolationLevel::ReadUncommitted => "READ UNCOMMITTED",
            IsolationLevel::ReadCommitted => "READ COMMITTED",
            IsolationLevel::RepeatableRead => "REPEATABLE READ",
            IsolationLevel::Serializable => "SERIALIZABLE",
        }
    }
}

/// Active PostgreSQL transaction supporting nested savepoints and `Database` trait operations.
#[derive(Clone)]
pub struct PostgresTransaction {
    inner: Arc<Mutex<Option<sqlx::Transaction<'static, sqlx::Postgres>>>>,
    metrics: Arc<PoolMetrics>,
}

impl PostgresTransaction {
    pub(crate) fn new(
        tx: sqlx::Transaction<'static, sqlx::Postgres>,
        metrics: Arc<PoolMetrics>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Some(tx))),
            metrics,
        }
    }

    /// Sets the isolation level for the current transaction (must be called before any query).
    pub async fn set_isolation_level(&self, level: IsolationLevel) -> Result<(), BeatrixError> {
        let sql = format!("SET TRANSACTION ISOLATION LEVEL {}", level.as_sql());
        self.execute_raw(&sql).await?;
        Ok(())
    }

    /// Executes raw SQL within this transaction.
    pub async fn execute_raw(&self, sql: &str) -> Result<u64, BeatrixError> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| BeatrixError::ValidationError("Transaction already completed".into()))?;
        let res = sqlx::raw_sql(sql).execute(&mut **tx).await;
        self.metrics.record_query(res.is_ok());
        res.map(|r| r.rows_affected()).map_err(BeatrixError::from)
    }

    /// Creates a named savepoint within the transaction for nested rollback.
    pub async fn savepoint(&self, name: &str) -> Result<Savepoint<'_>, BeatrixError> {
        let sanitized = sanitize_identifier(name)?;
        self.execute_raw(&format!("SAVEPOINT \"{}\"", sanitized))
            .await?;
        Ok(Savepoint {
            tx: self,
            name: sanitized,
        })
    }

    /// Returns `true` if `commit` or `rollback` has already been called on this transaction.
    pub async fn is_completed(&self) -> bool {
        self.inner.lock().await.is_none()
    }

    /// Commits the transaction.
    pub async fn commit(self) -> Result<(), BeatrixError> {
        let tx = {
            let mut guard = self.inner.lock().await;
            guard.take().ok_or_else(|| {
                BeatrixError::ValidationError("Transaction already completed".into())
            })?
        };
        tx.commit().await.map_err(BeatrixError::from)
    }

    /// Explicitly rolls back the transaction.
    pub async fn rollback(self) -> Result<(), BeatrixError> {
        let tx = {
            let mut guard = self.inner.lock().await;
            guard.take().ok_or_else(|| {
                BeatrixError::ValidationError("Transaction already completed".into())
            })?
        };
        tx.rollback().await.map_err(BeatrixError::from)
    }
}

/// Named savepoint inside a `PostgresTransaction`.
pub struct Savepoint<'a> {
    tx: &'a PostgresTransaction,
    name: String,
}

impl<'a> Savepoint<'a> {
    /// Releases (commits) this savepoint.
    pub async fn release(self) -> Result<(), BeatrixError> {
        self.tx
            .execute_raw(&format!("RELEASE SAVEPOINT \"{}\"", self.name))
            .await?;
        Ok(())
    }

    /// Rolls back to this savepoint without aborting the outer transaction.
    pub async fn rollback(self) -> Result<(), BeatrixError> {
        self.tx
            .execute_raw(&format!("ROLLBACK TO SAVEPOINT \"{}\"", self.name))
            .await?;
        Ok(())
    }
}

fn sanitize_identifier(name: &str) -> Result<String, BeatrixError> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(BeatrixError::ValidationError(format!(
            "Invalid savepoint identifier: '{}'",
            name
        )));
    }
    Ok(name.to_string())
}

#[async_trait::async_trait]
impl Database for PostgresTransaction {
    type Backend = sqlx::Postgres;

    const C_BACKTICK_OPEN: &'static str = "\"";
    const C_BACKTICK_CLOSE: &'static str = "\"";
    const C_WILDCARD: &'static str = "%";

    async fn new(_connection_string: &str, _pool_size: Option<u32>) -> Result<Self, BeatrixError> {
        Err(BeatrixError::ValidationError(
            "Cannot construct PostgresTransaction via Database::new; use Postgres::begin()".into(),
        ))
    }

    fn client(&self) -> DBType<'_> {
        panic!("PostgresTransaction does not expose a raw PgPool via client()")
    }

    async fn fetch_all<T: Send + Unpin + for<'r> FromRow<'r, sqlx::postgres::PgRow>>(
        &self,
        query_builder: &QueryBuilder<sqlx::Postgres>,
    ) -> Result<Vec<T>, BeatrixError> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| BeatrixError::ValidationError("Transaction already completed".into()))?;
        let mut qb = build_sqlx_query(query_builder);
        let res = qb.build_query_as::<T>().fetch_all(&mut **tx).await;
        self.metrics.record_query(res.is_ok());
        res.map_err(BeatrixError::from)
    }

    async fn fetch_one<T: Send + Unpin + for<'r> FromRow<'r, sqlx::postgres::PgRow>>(
        &self,
        query_builder: &QueryBuilder<sqlx::Postgres>,
    ) -> Result<T, BeatrixError> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| BeatrixError::ValidationError("Transaction already completed".into()))?;
        let mut qb = build_sqlx_query(query_builder);
        let res = qb.build_query_as::<T>().fetch_one(&mut **tx).await;
        self.metrics.record_query(res.is_ok());
        res.map_err(BeatrixError::from)
    }

    async fn fetch_optional<T: Send + Unpin + for<'r> FromRow<'r, sqlx::postgres::PgRow>>(
        &self,
        query_builder: &QueryBuilder<sqlx::Postgres>,
    ) -> Result<Option<T>, BeatrixError> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| BeatrixError::ValidationError("Transaction already completed".into()))?;
        let mut qb = build_sqlx_query(query_builder);
        let res = qb.build_query_as::<T>().fetch_optional(&mut **tx).await;
        self.metrics.record_query(res.is_ok());
        res.map_err(BeatrixError::from)
    }

    async fn execute(
        &self,
        query_builder: &QueryBuilder<sqlx::Postgres>,
    ) -> Result<u64, BeatrixError> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| BeatrixError::ValidationError("Transaction already completed".into()))?;
        let mut qb = build_sqlx_query(query_builder);
        let res = qb.build().execute(&mut **tx).await;
        self.metrics.record_query(res.is_ok());
        res.map(|r| r.rows_affected()).map_err(BeatrixError::from)
    }
}
