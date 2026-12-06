//! Relational (PostgreSQL) query builders, connection pooling, transactions, migrations, and types.

/// Aggregate and window function expressions (`COUNT`, `SUM`, `AVG`, `MIN`, `MAX`, `ROW_NUMBER`, etc.).
pub mod aggregation;
/// Strongly-typed column representations and filter/order/aggregate constructors.
pub mod column;
/// Database type bindings and `chrono` integration.
pub mod data_type;
/// Database connection trait (`Database`) and PostgreSQL backend (`Postgres`).
pub mod db;
/// Fluent `DELETE` and soft-delete query builder.
pub mod delete;
/// Structured PostgreSQL error diagnostics (`BeatrixError`).
pub mod error;
/// Composable `WHERE` and `HAVING` filter AST nodes (`AND`, `OR`, `NOT`, `BETWEEN`, `IN`, etc.).
pub mod filters;
mod helpers;
/// Fluent `INSERT` query builder with batching, `ON CONFLICT`, and `RETURNING`.
pub mod insert;
/// SQL `JOIN` clause builders (`INNER`, `LEFT`, `RIGHT`, `FULL OUTER`, `CROSS`).
pub mod join;
/// Column comparison and character pattern-matching macros.
pub mod macros;
/// Schema migration builders and `MigrationRunner`.
pub mod migrations;
/// `ORDER BY` and cursor pagination types.
pub mod order;
/// Managed PostgreSQL connection pool (`PostgresPool`, `PoolConfig`, `PoolMetricsSnapshot`).
pub mod pool;
/// Parameterized `QueryBuilder` accumulating SQL fragments and bound values.
pub mod query;
/// Parameterized raw SQL execution helpers (`RawQuery`, `IntoRawQuery`).
pub mod raw;
/// Fluent `SELECT` query builder.
pub mod select;
/// SQL rendering traits.
pub mod sql;
/// Subquery (`IN`, `EXISTS`, scalar) and Common Table Expression (`WITH`, `WITH RECURSIVE`) builders.
pub mod subquery;
/// `Table` trait and `TableDetails` metadata.
pub mod table;
/// Multi-tenant query isolation (`TenantScope`, `BeatrixModel`).
pub mod tenant;
/// PostgreSQL transaction and savepoint management (`PostgresTransaction`, `IsolationLevel`).
pub mod transaction;
/// PostgreSQL-specific data types (`Jsonb`, `Json`, `Uuid`, `PgPoint`, `PgBox`, `PgCircle`, arrays).
pub mod types;
/// Fluent `UPDATE` query builder.
pub mod update;

pub use db::postgres::Postgres;
pub use error::{BeatrixError, Result};
pub use filters::not;
pub use pool::PostgresPool as BeatrixPool;
pub use pool::{PoolConfig, PoolMetricsSnapshot, PostgresPool};
pub use raw::{IntoRawQuery, RawQuery};
pub use subquery::{exists, not_exists};
pub use tenant::{BeatrixModel, TenantScope, TenantSelect};
pub use transaction::PostgresTransaction as BeatrixTx;
pub use transaction::{IsolationLevel, PostgresTransaction, Savepoint};
