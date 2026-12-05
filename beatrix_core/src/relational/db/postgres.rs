use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures::{Stream, StreamExt};
use sqlx::{postgres::PgPoolOptions, FromRow, PgPool};

use crate::relational::error::BeatrixError;
use crate::relational::pool::{PoolConfig, PoolMetrics, PoolMetricsSnapshot};
use crate::relational::query::QueryBuilder;
use crate::relational::transaction::{IsolationLevel, PostgresTransaction};

use super::{DBType, Database};

#[derive(Debug, Clone)]
pub struct Postgres {
    pub(crate) pool: PgPool,
    pub(crate) metrics: Arc<PoolMetrics>,
}

// PgPool is Sync, so Postgres is Sync
unsafe impl Sync for Postgres {}

impl Postgres {
    pub(crate) fn from_pool(pool: PgPool, metrics: Arc<PoolMetrics>) -> Self {
        Self { pool, metrics }
    }

    /// Creates a new `Postgres` connection pool using `PoolConfig`.
    pub async fn with_config(
        connection_string: &str,
        config: PoolConfig,
    ) -> Result<Self, BeatrixError> {
        let mut opts = PgPoolOptions::new()
            .min_connections(config.min_connections)
            .max_connections(config.max_connections)
            .acquire_timeout(config.acquire_timeout)
            .test_before_acquire(config.test_before_acquire);

        if let Some(idle) = config.idle_timeout {
            opts = opts.idle_timeout(idle);
        }
        if let Some(lifetime) = config.max_lifetime {
            opts = opts.max_lifetime(lifetime);
        }

        let pool = opts
            .connect(connection_string)
            .await
            .map_err(BeatrixError::from)?;
        Ok(Self {
            pool,
            metrics: Arc::new(PoolMetrics::default()),
        })
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Returns a tenant-isolated `TenantScope` enforcing `tenant_id` on queries.
    pub fn tenant<'a>(&'a self, tenant_id: &'a str) -> crate::relational::tenant::TenantScope<'a> {
        crate::relational::tenant::TenantScope::new(&self.pool, tenant_id)
    }

    pub fn metrics(&self) -> PoolMetricsSnapshot {
        let pool_size = self.pool.size();
        let idle = self.pool.num_idle();
        PoolMetricsSnapshot {
            pool_size,
            idle_connections: idle,
            active_connections: (pool_size as usize).saturating_sub(idle),
            total_queries: self
                .metrics
                .total_queries
                .load(std::sync::atomic::Ordering::Relaxed),
            failed_queries: self
                .metrics
                .failed_queries
                .load(std::sync::atomic::Ordering::Relaxed),
            health_checks: self
                .metrics
                .health_checks
                .load(std::sync::atomic::Ordering::Relaxed),
            acquire_errors: self
                .metrics
                .acquire_errors
                .load(std::sync::atomic::Ordering::Relaxed),
            is_closed: self.pool.is_closed(),
        }
    }

    pub async fn health_check(&self) -> Result<(), BeatrixError> {
        self.metrics
            .health_checks
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        sqlx::query("SELECT 1")
            .execute(&self.pool)
            .await
            .map_err(BeatrixError::from)?;
        Ok(())
    }

    pub fn query_builder<'a>(
        &self,
        query_builder: &'a QueryBuilder<sqlx::Postgres>,
    ) -> sqlx::QueryBuilder<'a, sqlx::Postgres> {
        build_sqlx_query(query_builder)
    }

    /// Streams rows asynchronously from a query.
    pub fn stream<'a, T>(
        &'a self,
        query_builder: &'a QueryBuilder<sqlx::Postgres>,
    ) -> Pin<Box<dyn Stream<Item = Result<T, BeatrixError>> + Send + 'a>>
    where
        T: Send + Unpin + for<'r> FromRow<'r, sqlx::postgres::PgRow> + 'a,
    {
        Box::pin(async_stream_query(&self.pool, query_builder))
    }

    /// Streams rows asynchronously from an owned `QueryBuilder`.
    pub fn stream_owned<'a, T>(
        &'a self,
        query_builder: QueryBuilder<sqlx::Postgres>,
    ) -> Pin<Box<dyn Stream<Item = Result<T, BeatrixError>> + Send + 'a>>
    where
        T: Send + Unpin + for<'r> FromRow<'r, sqlx::postgres::PgRow> + 'a,
    {
        let pool = &self.pool;
        let rows_future = async move {
            let mut qb = build_sqlx_query(&query_builder);
            qb.build_query_as::<T>()
                .fetch_all(pool)
                .await
                .map_err(BeatrixError::from)
        };
        Box::pin(
            futures::stream::once(rows_future).flat_map(|res| match res {
                Ok(items) => futures::stream::iter(items.into_iter().map(Ok)).boxed(),
                Err(e) => futures::stream::once(async move { Err(e) }).boxed(),
            }),
        )
    }

    /// Begins a new PostgreSQL transaction.
    pub async fn begin(&self) -> Result<PostgresTransaction, BeatrixError> {
        let tx = self.pool.begin().await.map_err(BeatrixError::from)?;
        Ok(PostgresTransaction::new(tx, self.metrics.clone()))
    }

    /// Begins a new PostgreSQL transaction with the specified isolation level.
    pub async fn begin_with_isolation(
        &self,
        level: IsolationLevel,
    ) -> Result<PostgresTransaction, BeatrixError> {
        let tx = self.begin().await?;
        tx.set_isolation_level(level).await?;
        Ok(tx)
    }

    /// Executes a closure inside a transaction, committing on `Ok` and rolling back on `Err`.
    pub async fn transaction<F, Fut, T>(&self, f: F) -> Result<T, BeatrixError>
    where
        F: FnOnce(PostgresTransaction) -> Fut,
        Fut: std::future::Future<Output = Result<T, BeatrixError>>,
    {
        let tx = self.begin().await?;
        match f(tx.clone()).await {
            Ok(val) => {
                tx.commit().await?;
                Ok(val)
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(err)
            }
        }
    }

    /// Executes a transactional closure with automatic retry on deadlock or serialization failure.
    pub async fn transaction_with_retry<F, Fut, T>(
        &self,
        max_retries: u32,
        mut f: F,
    ) -> Result<T, BeatrixError>
    where
        F: FnMut(PostgresTransaction) -> Fut,
        Fut: std::future::Future<Output = Result<T, BeatrixError>>,
    {
        let mut attempt = 0;
        loop {
            let tx = self.begin().await?;
            match f(tx.clone()).await {
                Ok(val) => match tx.commit().await {
                    Ok(()) => return Ok(val),
                    Err(err) if err.is_retryable() && attempt < max_retries => {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(25 * 2u64.pow(attempt.min(6))))
                            .await;
                        continue;
                    }
                    Err(err) => return Err(err),
                },
                Err(err) => {
                    let _ = tx.rollback().await;
                    if err.is_retryable() && attempt < max_retries {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(25 * 2u64.pow(attempt.min(6))))
                            .await;
                        continue;
                    }
                    return Err(err);
                }
            }
        }
    }

    /// Executes raw SQL directly on the pool (useful for DDL / migrations).
    pub async fn execute_raw(&self, sql: &str) -> Result<u64, BeatrixError> {
        let res = sqlx::raw_sql(sql).execute(&self.pool).await;
        self.metrics.record_query(res.is_ok());
        res.map(|r| r.rows_affected()).map_err(BeatrixError::from)
    }
}

pub(crate) fn build_sqlx_query<'a>(
    query_builder: &'a QueryBuilder<sqlx::Postgres>,
) -> sqlx::QueryBuilder<'a, sqlx::Postgres> {
    let mut qb: sqlx::QueryBuilder<sqlx::Postgres> = sqlx::QueryBuilder::new(query_builder.query());

    for (sql, arg) in query_builder.build().iter() {
        qb.push(sql);

        if let Some(bindable) = arg {
            bindable.bind_to(&mut qb);
        }
    }

    tracing::debug!(sql = %qb.sql(), "Built SQL Query");
    qb
}

fn async_stream_query<'a, T>(
    pool: &'a PgPool,
    query_builder: &'a QueryBuilder<sqlx::Postgres>,
) -> impl Stream<Item = Result<T, BeatrixError>> + Send + 'a
where
    T: Send + Unpin + for<'r> FromRow<'r, sqlx::postgres::PgRow> + 'a,
{
    let rows_future = async move {
        let mut qb = build_sqlx_query(query_builder);
        qb.build_query_as::<T>()
            .fetch_all(pool)
            .await
            .map_err(BeatrixError::from)
    };

    futures::stream::once(rows_future).flat_map(|res| match res {
        Ok(items) => futures::stream::iter(items.into_iter().map(Ok)).boxed(),
        Err(e) => futures::stream::once(async move { Err(e) }).boxed(),
    })
}

#[async_trait::async_trait]
impl Database for Postgres {
    type Backend = sqlx::Postgres;

    /// Opening backtick character to surround identifiers, such as column and table names.
    const C_BACKTICK_OPEN: &'static str = "\"";
    /// Closing backtick character to surround identifiers, such as column and table names.
    const C_BACKTICK_CLOSE: &'static str = "\"";
    /// Wildcard character to be used in `LIKE` queries.
    const C_WILDCARD: &'static str = "%";

    async fn new(connection_string: &str, pool_size: Option<u32>) -> Result<Self, BeatrixError> {
        let mut pool = PgPoolOptions::new();
        if let Some(size) = pool_size {
            pool = pool.max_connections(size);
        } else {
            pool = pool.max_connections(5);
        }

        let pg_pool = pool
            .connect(connection_string)
            .await
            .map_err(BeatrixError::from)?;
        Ok(Self {
            pool: pg_pool,
            metrics: Arc::new(PoolMetrics::default()),
        })
    }

    fn client(&self) -> DBType<'_> {
        DBType::Postgres(&self.pool)
    }

    async fn fetch_all<T: Send + Unpin + for<'r> FromRow<'r, sqlx::postgres::PgRow>>(
        &self,
        query_builder: &QueryBuilder<sqlx::Postgres>,
    ) -> Result<Vec<T>, BeatrixError> {
        let res = self
            .query_builder(query_builder)
            .build_query_as::<T>()
            .fetch_all(&self.pool)
            .await;
        self.metrics.record_query(res.is_ok());
        res.map_err(BeatrixError::from)
    }

    async fn fetch_one<T: Send + Unpin + for<'r> FromRow<'r, sqlx::postgres::PgRow>>(
        &self,
        query_builder: &QueryBuilder<sqlx::Postgres>,
    ) -> Result<T, BeatrixError> {
        let res = self
            .query_builder(query_builder)
            .build_query_as::<T>()
            .fetch_one(&self.pool)
            .await;
        self.metrics.record_query(res.is_ok());
        res.map_err(BeatrixError::from)
    }

    async fn fetch_optional<T: Send + Unpin + for<'r> FromRow<'r, sqlx::postgres::PgRow>>(
        &self,
        query_builder: &QueryBuilder<sqlx::Postgres>,
    ) -> Result<Option<T>, BeatrixError> {
        let res = self
            .query_builder(query_builder)
            .build_query_as::<T>()
            .fetch_optional(&self.pool)
            .await;
        self.metrics.record_query(res.is_ok());
        res.map_err(BeatrixError::from)
    }

    async fn execute(
        &self,
        query_builder: &QueryBuilder<sqlx::Postgres>,
    ) -> Result<u64, BeatrixError> {
        let res = self
            .query_builder(query_builder)
            .build()
            .execute(&self.pool)
            .await;
        self.metrics.record_query(res.is_ok());
        res.map(|r| r.rows_affected()).map_err(BeatrixError::from)
    }
}
