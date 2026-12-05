//! # Beatrix
//!
//! Beatrix is an async, type-safe Rust ORM and query builder for PostgreSQL.
//!
//! ## Features
//! - `postgres` (default): PostgreSQL backend via `sqlx` with connection pooling (`PostgresPool`),
//!   transactions & savepoints (`PostgresTransaction`), fluent `SELECT`/`INSERT`/`UPDATE`/`DELETE`
//!   builders, `JOIN`s, aggregations & window functions, subqueries & CTEs, migrations, and
//!   multi-tenant isolation (`TenantScope`).
//! - `chrono`: Date and time column filter support (`NaiveDate`, `NaiveDateTime`, `DateTime<Utc>`).
//!
//! ## Quick Example
//! ```rust,no_run
//! use beatrix::relational::db::Database;
//! use beatrix::relational::table::Table;
//! use beatrix::relational::Postgres;
//! use beatrix_macro::RelationalModel;
//!
//! #[derive(Debug, Clone, RelationalModel)]
//! #[table_name = "user"]
//! struct User {
//!     #[auto_increment]
//!     id: i32,
//!     name: String,
//!     email: String,
//! }
//!
//! # async fn example() -> Result<(), beatrix::relational::BeatrixError> {
//! let db = Postgres::new("postgres://postgres:asdqwe@localhost:5432/beatrix", Some(5)).await?;
//! let users: Vec<User> = User::select()
//!     .filter(User::name().ilike("%alice%").into())
//!     .order_by(User::id().asc())
//!     .limit(10)
//!     .fetch_all(&db)
//!     .await?;
//! # Ok(())
//! # }
//! ```

pub use beatrix_core::*;
pub use beatrix_helpers as helpers;
pub use beatrix_macro;
