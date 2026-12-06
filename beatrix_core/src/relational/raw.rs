use sqlx::postgres::{PgArguments, PgRow};
use sqlx::{Arguments, Decode, Encode, FromRow, PgExecutor, Postgres, Type};

use super::error::BeatrixError;
use super::pool::PoolMetrics;
use super::query::QueryBuilder;

/// A parameterized raw PostgreSQL query owning its SQL string and `PgArguments`.
#[derive(Default)]
pub struct RawQuery {
    pub(crate) sql: String,
    pub(crate) args: PgArguments,
}

impl RawQuery {
    /// Creates a new `RawQuery` from a SQL string (using `$1`, `$2`, ... placeholders).
    pub fn new(sql: impl Into<String>) -> Self {
        Self {
            sql: sql.into(),
            args: PgArguments::default(),
        }
    }

    /// Creates a `RawQuery` from a SQL string and pre-built `PgArguments`.
    pub fn with_args(sql: impl Into<String>, args: PgArguments) -> Self {
        Self {
            sql: sql.into(),
            args,
        }
    }

    /// Appends a bound parameter to this query.
    pub fn bind<T>(mut self, value: T) -> Self
    where
        T: for<'q> Encode<'q, Postgres> + Type<Postgres> + Send + 'static,
    {
        let _ = self.args.add(value);
        self
    }

    /// Returns the SQL string.
    pub fn sql(&self) -> &str {
        &self.sql
    }

    /// Consumes the query and returns `(sql, args)`.
    pub fn into_parts(self) -> (String, PgArguments) {
        (self.sql, self.args)
    }
}

/// Conversion trait allowing `execute`, `query_one`, etc. to accept `&str`, `String`,
/// `RawQuery`, `(&str, PgArguments)`, or `&QueryBuilder<sqlx::Postgres>`.
pub trait IntoRawQuery {
    fn into_raw_query(self) -> RawQuery;
}

impl IntoRawQuery for RawQuery {
    fn into_raw_query(self) -> RawQuery {
        self
    }
}

impl IntoRawQuery for &str {
    fn into_raw_query(self) -> RawQuery {
        RawQuery::new(self)
    }
}

impl IntoRawQuery for String {
    fn into_raw_query(self) -> RawQuery {
        RawQuery::new(self)
    }
}

impl IntoRawQuery for &String {
    fn into_raw_query(self) -> RawQuery {
        RawQuery::new(self.clone())
    }
}

impl IntoRawQuery for (&str, PgArguments) {
    fn into_raw_query(self) -> RawQuery {
        RawQuery::with_args(self.0, self.1)
    }
}

impl IntoRawQuery for (String, PgArguments) {
    fn into_raw_query(self) -> RawQuery {
        RawQuery::with_args(self.0, self.1)
    }
}

impl IntoRawQuery for &QueryBuilder<Postgres> {
    fn into_raw_query(self) -> RawQuery {
        let (sql, args) = self.to_sql_and_args();
        RawQuery::with_args(sql, args)
    }
}

/// Builds `sqlx::postgres::PgArguments` from a list of bind values:
/// `params![val1, val2, ...]`.
#[macro_export]
macro_rules! params {
    ($($val:expr),* $(,)?) => {{
        #[allow(unused_mut)]
        let mut args = $crate::sqlx::postgres::PgArguments::default();
        $(
            let _ = $crate::sqlx::Arguments::add(&mut args, $val);
        )*
        args
    }};
}

pub(crate) async fn exec_raw<'e, E>(
    executor: E,
    metrics: &PoolMetrics,
    query: impl IntoRawQuery,
) -> Result<u64, BeatrixError>
where
    E: PgExecutor<'e>,
{
    let (sql, args) = query.into_raw_query().into_parts();
    tracing::debug!(sql = %sql, "Executing raw SQL");
    let res = sqlx::query_with(&sql, args).execute(executor).await;
    metrics.record_query(res.is_ok());
    res.map(|r| r.rows_affected()).map_err(BeatrixError::from)
}

pub(crate) async fn fetch_one_raw<'e, E, T>(
    executor: E,
    metrics: &PoolMetrics,
    query: impl IntoRawQuery,
) -> Result<T, BeatrixError>
where
    E: PgExecutor<'e>,
    T: Send + Unpin + for<'r> FromRow<'r, PgRow>,
{
    let (sql, args) = query.into_raw_query().into_parts();
    tracing::debug!(sql = %sql, "Querying one row");
    let res = sqlx::query_as_with::<_, T, _>(&sql, args)
        .fetch_one(executor)
        .await;
    metrics.record_query(res.is_ok());
    res.map_err(BeatrixError::from)
}

pub(crate) async fn fetch_optional_raw<'e, E, T>(
    executor: E,
    metrics: &PoolMetrics,
    query: impl IntoRawQuery,
) -> Result<Option<T>, BeatrixError>
where
    E: PgExecutor<'e>,
    T: Send + Unpin + for<'r> FromRow<'r, PgRow>,
{
    let (sql, args) = query.into_raw_query().into_parts();
    tracing::debug!(sql = %sql, "Querying optional row");
    let res = sqlx::query_as_with::<_, T, _>(&sql, args)
        .fetch_optional(executor)
        .await;
    metrics.record_query(res.is_ok());
    res.map_err(BeatrixError::from)
}

pub(crate) async fn fetch_all_raw<'e, E, T>(
    executor: E,
    metrics: &PoolMetrics,
    query: impl IntoRawQuery,
) -> Result<Vec<T>, BeatrixError>
where
    E: PgExecutor<'e>,
    T: Send + Unpin + for<'r> FromRow<'r, PgRow>,
{
    let (sql, args) = query.into_raw_query().into_parts();
    tracing::debug!(sql = %sql, "Querying all rows");
    let res = sqlx::query_as_with::<_, T, _>(&sql, args)
        .fetch_all(executor)
        .await;
    metrics.record_query(res.is_ok());
    res.map_err(BeatrixError::from)
}

pub(crate) async fn fetch_scalar_raw<'e, E, S>(
    executor: E,
    metrics: &PoolMetrics,
    query: impl IntoRawQuery,
) -> Result<S, BeatrixError>
where
    E: PgExecutor<'e>,
    S: Send + Unpin + for<'r> Decode<'r, Postgres> + Type<Postgres>,
{
    let (sql, args) = query.into_raw_query().into_parts();
    tracing::debug!(sql = %sql, "Querying scalar");
    let res = sqlx::query_scalar_with::<_, S, _>(&sql, args)
        .fetch_one(executor)
        .await;
    metrics.record_query(res.is_ok());
    res.map_err(BeatrixError::from)
}

pub(crate) async fn fetch_scalar_optional_raw<'e, E, S>(
    executor: E,
    metrics: &PoolMetrics,
    query: impl IntoRawQuery,
) -> Result<Option<S>, BeatrixError>
where
    E: PgExecutor<'e>,
    S: Send + Unpin + for<'r> Decode<'r, Postgres> + Type<Postgres>,
{
    let (sql, args) = query.into_raw_query().into_parts();
    tracing::debug!(sql = %sql, "Querying optional scalar");
    let res = sqlx::query_scalar_with::<_, S, _>(&sql, args)
        .fetch_optional(executor)
        .await;
    metrics.record_query(res.is_ok());
    res.map_err(BeatrixError::from)
}
