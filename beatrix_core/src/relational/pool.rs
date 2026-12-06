use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use sqlx::postgres::{PgPoolOptions, PgRow};
use sqlx::{Decode, FromRow, PgPool, Type};

use super::db::postgres::Postgres;
use super::error::BeatrixError;
use super::migrations::{Migration, MigrationRecord, MigrationRunner};
use super::raw::{
    exec_raw, fetch_all_raw, fetch_one_raw, fetch_optional_raw, fetch_scalar_optional_raw,
    fetch_scalar_raw, IntoRawQuery,
};
use super::transaction::{
    run_transaction_on_pool, run_transaction_with_retry_on_pool, IsolationLevel,
    PostgresTransaction,
};

/// Configuration for the PostgreSQL connection pool.
#[derive(Debug, Clone)]
pub struct PoolConfig {
    pub min_connections: u32,
    pub max_connections: u32,
    pub acquire_timeout: Duration,
    pub idle_timeout: Option<Duration>,
    pub max_lifetime: Option<Duration>,
    pub test_before_acquire: bool,
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            min_connections: 1,
            max_connections: 10,
            acquire_timeout: Duration::from_secs(30),
            idle_timeout: Some(Duration::from_secs(600)),
            max_lifetime: Some(Duration::from_secs(1800)),
            test_before_acquire: true,
        }
    }
}

impl PoolConfig {
    pub fn min_connections(mut self, min: u32) -> Self {
        self.min_connections = min;
        self
    }

    pub fn max_connections(mut self, max: u32) -> Self {
        self.max_connections = max;
        self
    }

    pub fn acquire_timeout(mut self, timeout: Duration) -> Self {
        self.acquire_timeout = timeout;
        self
    }

    pub fn idle_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.idle_timeout = timeout;
        self
    }

    pub fn max_lifetime(mut self, lifetime: Option<Duration>) -> Self {
        self.max_lifetime = lifetime;
        self
    }

    pub fn test_before_acquire(mut self, enabled: bool) -> Self {
        self.test_before_acquire = enabled;
        self
    }
}

/// Atomic counters for pool observability.
#[derive(Debug, Default)]
pub struct PoolMetrics {
    pub total_queries: AtomicU64,
    pub failed_queries: AtomicU64,
    pub health_checks: AtomicU64,
    pub acquire_errors: AtomicU64,
}

impl PoolMetrics {
    pub fn record_query(&self, success: bool) {
        self.total_queries.fetch_add(1, Ordering::Relaxed);
        if !success {
            self.failed_queries.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Point-in-time snapshot of pool metrics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolMetricsSnapshot {
    pub pool_size: u32,
    pub idle_connections: usize,
    pub active_connections: usize,
    pub total_queries: u64,
    pub failed_queries: u64,
    pub health_checks: u64,
    pub acquire_errors: u64,
    pub is_closed: bool,
}

/// Managed PostgreSQL connection pool with health checks, recycling, and metrics.
#[derive(Debug, Clone)]
pub struct PostgresPool {
    pool: PgPool,
    config: PoolConfig,
    metrics: Arc<PoolMetrics>,
}

impl PostgresPool {
    /// Creates a new `PostgresPool` connected to `connection_string` with `config`.
    pub async fn new(connection_string: &str, config: PoolConfig) -> Result<Self, BeatrixError> {
        let opts = PgPoolOptions::new()
            .min_connections(config.min_connections)
            .max_connections(config.max_connections)
            .acquire_timeout(config.acquire_timeout)
            .test_before_acquire(config.test_before_acquire)
            .idle_timeout(config.idle_timeout)
            .max_lifetime(config.max_lifetime);

        let pool = opts
            .connect(connection_string)
            .await
            .map_err(BeatrixError::from)?;

        Ok(Self {
            pool,
            config,
            metrics: Arc::new(PoolMetrics::default()),
        })
    }

    /// Connects to PostgreSQL with `max_connections` using default `PoolConfig`.
    pub async fn connect(
        connection_string: &str,
        max_connections: u32,
    ) -> Result<Self, BeatrixError> {
        Self::new(
            connection_string,
            PoolConfig::default().max_connections(max_connections),
        )
        .await
    }

    /// Wraps an existing `sqlx::PgPool` in a `PostgresPool`, preserving its options.
    pub fn from_pool(pool: PgPool) -> Self {
        let opts = pool.options();
        let config = PoolConfig {
            min_connections: opts.get_min_connections(),
            max_connections: opts.get_max_connections(),
            acquire_timeout: opts.get_acquire_timeout(),
            idle_timeout: opts.get_idle_timeout(),
            max_lifetime: opts.get_max_lifetime(),
            test_before_acquire: opts.get_test_before_acquire(),
        };
        Self {
            pool,
            config,
            metrics: Arc::new(PoolMetrics::default()),
        }
    }

    /// Returns a tenant-isolated `TenantScope` enforcing `tenant_id` on queries.
    pub fn tenant<'a>(&'a self, tenant_id: &'a str) -> super::tenant::TenantScope<'a> {
        super::tenant::TenantScope::new(&self.pool, tenant_id)
    }

    /// Returns a `Postgres` database handle backed by this pool.
    pub async fn get(&self) -> Result<Postgres, BeatrixError> {
        if self.pool.is_closed() {
            return Err(BeatrixError::PoolClosed);
        }
        // Verify a connection can be acquired cleanly if test_before_acquire is enabled
        if self.config.test_before_acquire {
            let conn = self.pool.acquire().await.map_err(|e| {
                self.metrics.acquire_errors.fetch_add(1, Ordering::Relaxed);
                BeatrixError::from(e)
            })?;
            drop(conn);
        }
        Ok(Postgres::from_pool(self.pool.clone(), self.metrics.clone()))
    }

    /// Executes `SELECT 1` to verify database connectivity.
    pub async fn health_check(&self) -> Result<(), BeatrixError> {
        self.metrics.health_checks.fetch_add(1, Ordering::Relaxed);
        sqlx::query("SELECT 1")
            .execute(&self.pool)
            .await
            .map_err(BeatrixError::from)?;
        Ok(())
    }

    /// Returns a snapshot of current pool metrics.
    pub fn metrics(&self) -> PoolMetricsSnapshot {
        let pool_size = self.pool.size();
        let idle = self.pool.num_idle();
        let active = (pool_size as usize).saturating_sub(idle);
        PoolMetricsSnapshot {
            pool_size,
            idle_connections: idle,
            active_connections: active,
            total_queries: self.metrics.total_queries.load(Ordering::Relaxed),
            failed_queries: self.metrics.failed_queries.load(Ordering::Relaxed),
            health_checks: self.metrics.health_checks.load(Ordering::Relaxed),
            acquire_errors: self.metrics.acquire_errors.load(Ordering::Relaxed),
            is_closed: self.pool.is_closed(),
        }
    }

    /// Returns the underlying `sqlx::PgPool`.
    pub fn inner(&self) -> &PgPool {
        &self.pool
    }

    /// Returns the pool configuration.
    pub fn config(&self) -> &PoolConfig {
        &self.config
    }

    /// Gracefully closes the connection pool.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// Begins a new PostgreSQL transaction (`BeatrixTx`).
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
        run_transaction_on_pool(&self.pool, &self.metrics, f).await
    }

    /// Executes a transactional closure with automatic retry on deadlock or serialization failure.
    pub async fn transaction_with_retry<F, Fut, T>(
        &self,
        max_retries: u32,
        f: F,
    ) -> Result<T, BeatrixError>
    where
        F: FnMut(PostgresTransaction) -> Fut,
        Fut: std::future::Future<Output = Result<T, BeatrixError>>,
    {
        run_transaction_with_retry_on_pool(&self.pool, &self.metrics, max_retries, f).await
    }

    /// Executes a parameterized SQL statement against the pool and returns affected rows.
    pub async fn execute(&self, query: impl IntoRawQuery) -> Result<u64, BeatrixError> {
        exec_raw(&self.pool, &self.metrics, query).await
    }

    /// Executes a parameterized query (including `RETURNING`) and returns one row.
    pub async fn query_one<T>(&self, query: impl IntoRawQuery) -> Result<T, BeatrixError>
    where
        T: Send + Unpin + for<'r> FromRow<'r, PgRow>,
    {
        fetch_one_raw(&self.pool, &self.metrics, query).await
    }

    /// Executes a parameterized query and returns an optional row.
    pub async fn query_optional<T>(
        &self,
        query: impl IntoRawQuery,
    ) -> Result<Option<T>, BeatrixError>
    where
        T: Send + Unpin + for<'r> FromRow<'r, PgRow>,
    {
        fetch_optional_raw(&self.pool, &self.metrics, query).await
    }

    /// Executes a parameterized query and returns all matching rows.
    pub async fn query_all<T>(&self, query: impl IntoRawQuery) -> Result<Vec<T>, BeatrixError>
    where
        T: Send + Unpin + for<'r> FromRow<'r, PgRow>,
    {
        fetch_all_raw(&self.pool, &self.metrics, query).await
    }

    /// Executes a parameterized query and returns a single scalar value.
    pub async fn query_scalar<S>(&self, query: impl IntoRawQuery) -> Result<S, BeatrixError>
    where
        S: Send + Unpin + for<'r> Decode<'r, sqlx::Postgres> + Type<sqlx::Postgres>,
    {
        fetch_scalar_raw(&self.pool, &self.metrics, query).await
    }

    /// Executes a parameterized query and returns an optional scalar value.
    pub async fn query_scalar_optional<S>(
        &self,
        query: impl IntoRawQuery,
    ) -> Result<Option<S>, BeatrixError>
    where
        S: Send + Unpin + for<'r> Decode<'r, sqlx::Postgres> + Type<sqlx::Postgres>,
    {
        fetch_scalar_optional_raw(&self.pool, &self.metrics, query).await
    }

    /// Runs an embedded `sqlx::migrate::Migrator` (e.g., `sqlx::migrate!("./migrations")`) on this pool.
    pub async fn run_migrator(
        &self,
        migrator: &sqlx::migrate::Migrator,
    ) -> Result<(), BeatrixError> {
        migrator
            .run(&self.pool)
            .await
            .map_err(|e| BeatrixError::MigrationError(e.to_string()))
    }

    /// Applies Beatrix `Migration` definitions on this pool.
    pub async fn migrate(&self, migrations: &[Migration]) -> Result<Vec<i64>, BeatrixError> {
        let db = Postgres::from_pool(self.pool.clone(), self.metrics.clone());
        MigrationRunner::apply(&db, migrations).await
    }

    /// Loads `<version>_<name>.up.sql` files from `dir` and applies pending migrations.
    pub async fn migrate_dir(&self, dir: impl AsRef<Path>) -> Result<Vec<i64>, BeatrixError> {
        let migrations = MigrationRunner::load_from_dir(dir.as_ref())?;
        self.migrate(&migrations).await
    }

    /// Rolls back the most recently applied Beatrix migration on this pool.
    pub async fn rollback_last(
        &self,
        migrations: &[Migration],
    ) -> Result<Option<i64>, BeatrixError> {
        let db = Postgres::from_pool(self.pool.clone(), self.metrics.clone());
        MigrationRunner::rollback_last(&db, migrations).await
    }

    /// Lists all applied Beatrix migrations on this pool.
    pub async fn applied_migrations(&self) -> Result<Vec<MigrationRecord>, BeatrixError> {
        let db = Postgres::from_pool(self.pool.clone(), self.metrics.clone());
        MigrationRunner::applied_migrations(&db).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pool_config_builder() {
        let cfg = PoolConfig::default()
            .min_connections(2)
            .max_connections(20)
            .acquire_timeout(Duration::from_secs(5))
            .test_before_acquire(false);

        assert_eq!(cfg.min_connections, 2);
        assert_eq!(cfg.max_connections, 20);
        assert_eq!(cfg.acquire_timeout, Duration::from_secs(5));
        assert!(!cfg.test_before_acquire);
    }
}
