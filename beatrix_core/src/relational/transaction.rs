use std::sync::Arc;
use std::time::Duration;

use sqlx::postgres::PgRow;
use sqlx::{Decode, FromRow, PgPool, Postgres, Type};
use tokio::sync::Mutex;

use super::db::postgres::build_sqlx_query;
use super::db::{DBType, Database};
use super::error::BeatrixError;
use super::pool::PoolMetrics;
use super::query::QueryBuilder;
use super::raw::{
    exec_raw, fetch_all_raw, fetch_one_raw, fetch_optional_raw, fetch_scalar_optional_raw,
    fetch_scalar_raw, IntoRawQuery,
};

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

#[derive(Debug, Clone)]
enum TxState {
    Active,
    Committed,
    RolledBack,
    Failed(String),
}

/// Active PostgreSQL transaction supporting nested savepoints and `Database` trait operations.
#[derive(Clone)]
pub struct PostgresTransaction {
    inner: Arc<Mutex<Option<sqlx::Transaction<'static, sqlx::Postgres>>>>,
    state: Arc<Mutex<TxState>>,
    metrics: Arc<PoolMetrics>,
}

impl PostgresTransaction {
    pub(crate) fn new(
        tx: sqlx::Transaction<'static, sqlx::Postgres>,
        metrics: Arc<PoolMetrics>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Some(tx))),
            state: Arc::new(Mutex::new(TxState::Active)),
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

    /// Executes a parameterized SQL statement inside this transaction and returns affected rows.
    pub async fn execute(&self, query: impl IntoRawQuery) -> Result<u64, BeatrixError> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| BeatrixError::ValidationError("Transaction already completed".into()))?;
        exec_raw(&mut **tx, &self.metrics, query).await
    }

    /// Executes a parameterized query (including `RETURNING`) inside this transaction and returns one row.
    pub async fn query_one<T>(&self, query: impl IntoRawQuery) -> Result<T, BeatrixError>
    where
        T: Send + Unpin + for<'r> FromRow<'r, PgRow>,
    {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| BeatrixError::ValidationError("Transaction already completed".into()))?;
        fetch_one_raw(&mut **tx, &self.metrics, query).await
    }

    /// Executes a parameterized query inside this transaction and returns an optional row.
    pub async fn query_optional<T>(
        &self,
        query: impl IntoRawQuery,
    ) -> Result<Option<T>, BeatrixError>
    where
        T: Send + Unpin + for<'r> FromRow<'r, PgRow>,
    {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| BeatrixError::ValidationError("Transaction already completed".into()))?;
        fetch_optional_raw(&mut **tx, &self.metrics, query).await
    }

    /// Executes a parameterized query inside this transaction and returns all matching rows.
    pub async fn query_all<T>(&self, query: impl IntoRawQuery) -> Result<Vec<T>, BeatrixError>
    where
        T: Send + Unpin + for<'r> FromRow<'r, PgRow>,
    {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| BeatrixError::ValidationError("Transaction already completed".into()))?;
        fetch_all_raw(&mut **tx, &self.metrics, query).await
    }

    /// Executes a parameterized query inside this transaction and returns a single scalar value.
    pub async fn query_scalar<S>(&self, query: impl IntoRawQuery) -> Result<S, BeatrixError>
    where
        S: Send + Unpin + for<'r> Decode<'r, Postgres> + Type<Postgres>,
    {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| BeatrixError::ValidationError("Transaction already completed".into()))?;
        fetch_scalar_raw(&mut **tx, &self.metrics, query).await
    }

    /// Executes a parameterized query inside this transaction and returns an optional scalar value.
    pub async fn query_scalar_optional<S>(
        &self,
        query: impl IntoRawQuery,
    ) -> Result<Option<S>, BeatrixError>
    where
        S: Send + Unpin + for<'r> Decode<'r, Postgres> + Type<Postgres>,
    {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| BeatrixError::ValidationError("Transaction already completed".into()))?;
        fetch_scalar_optional_raw(&mut **tx, &self.metrics, query).await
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

    /// Returns `true` if `commit` or `rollback` has completed on this transaction.
    /// Waits for any in-flight commit or rollback to finish before returning.
    pub async fn is_completed(&self) -> bool {
        self.inner.lock().await.is_none()
    }

    /// Commits the transaction, holding the transaction lock until completion so
    /// any concurrent `is_completed()` or wrapper finalizer observes the final outcome.
    pub async fn commit(self) -> Result<(), BeatrixError> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .take()
            .ok_or_else(|| BeatrixError::ValidationError("Transaction already completed".into()))?;
        match tx.commit().await.map_err(BeatrixError::from) {
            Ok(()) => {
                *self.state.lock().await = TxState::Committed;
                Ok(())
            }
            Err(err) => {
                *self.state.lock().await = TxState::Failed(err.to_string());
                Err(err)
            }
        }
    }

    /// Explicitly rolls back the transaction.
    pub async fn rollback(self) -> Result<(), BeatrixError> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .take()
            .ok_or_else(|| BeatrixError::ValidationError("Transaction already completed".into()))?;
        match tx.rollback().await.map_err(BeatrixError::from) {
            Ok(()) => {
                *self.state.lock().await = TxState::RolledBack;
                Ok(())
            }
            Err(err) => {
                *self.state.lock().await = TxState::Failed(err.to_string());
                Err(err)
            }
        }
    }

    async fn finish_commit(self) -> Result<(), BeatrixError> {
        let mut guard = self.inner.lock().await;
        if let Some(tx) = guard.take() {
            return match tx.commit().await.map_err(BeatrixError::from) {
                Ok(()) => {
                    *self.state.lock().await = TxState::Committed;
                    Ok(())
                }
                Err(err) => {
                    *self.state.lock().await = TxState::Failed(err.to_string());
                    Err(err)
                }
            };
        }
        match self.state.lock().await.clone() {
            TxState::Committed | TxState::Active => Ok(()),
            TxState::RolledBack => Err(BeatrixError::ValidationError(
                "Transaction was rolled back by callback".into(),
            )),
            TxState::Failed(msg) => Err(BeatrixError::ValidationError(msg)),
        }
    }

    async fn finish_rollback(self) {
        let mut guard = self.inner.lock().await;
        if let Some(tx) = guard.take() {
            let res = tx.rollback().await.map_err(BeatrixError::from);
            *self.state.lock().await = match res {
                Ok(()) => TxState::RolledBack,
                Err(e) => TxState::Failed(e.to_string()),
            };
        }
    }
}

pub(crate) async fn run_transaction_on_pool<F, Fut, T>(
    pool: &PgPool,
    metrics: &Arc<PoolMetrics>,
    f: F,
) -> Result<T, BeatrixError>
where
    F: FnOnce(PostgresTransaction) -> Fut,
    Fut: std::future::Future<Output = Result<T, BeatrixError>>,
{
    let raw_tx = pool.begin().await.map_err(BeatrixError::from)?;
    let tx = PostgresTransaction::new(raw_tx, metrics.clone());
    match f(tx.clone()).await {
        Ok(val) => {
            tx.finish_commit().await?;
            Ok(val)
        }
        Err(err) => {
            tx.finish_rollback().await;
            Err(err)
        }
    }
}

pub(crate) async fn run_transaction_with_retry_on_pool<F, Fut, T>(
    pool: &PgPool,
    metrics: &Arc<PoolMetrics>,
    max_retries: u32,
    mut f: F,
) -> Result<T, BeatrixError>
where
    F: FnMut(PostgresTransaction) -> Fut,
    Fut: std::future::Future<Output = Result<T, BeatrixError>>,
{
    let mut attempt = 0;
    loop {
        let raw_tx = pool.begin().await.map_err(BeatrixError::from)?;
        let tx = PostgresTransaction::new(raw_tx, metrics.clone());
        match f(tx.clone()).await {
            Ok(val) => match tx.finish_commit().await {
                Ok(()) => return Ok(val),
                Err(err) if err.is_retryable() && attempt < max_retries => {
                    attempt += 1;
                    tokio::time::sleep(Duration::from_millis(25 * 2u64.pow(attempt.min(6)))).await;
                    continue;
                }
                Err(err) => return Err(err),
            },
            Err(err) => {
                tx.finish_rollback().await;
                if err.is_retryable() && attempt < max_retries {
                    attempt += 1;
                    tokio::time::sleep(Duration::from_millis(25 * 2u64.pow(attempt.min(6)))).await;
                    continue;
                }
                return Err(err);
            }
        }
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
