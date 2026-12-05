use sqlx::postgres::PgRow;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use super::delete::Delete;
use super::error::BeatrixError;
use super::filters::{FilterType, LogicalOperator};
use super::query::QueryBuilder;
use super::select::Select;
use super::table::Table;
use super::update::Update;

struct TenantFilter {
    table_name: String,
    column_name: &'static str,
    tenant_id: String,
}

impl FilterType<sqlx::Postgres> for TenantFilter {
    fn add_to_query(&self, query_builder: &mut QueryBuilder<sqlx::Postgres>) {
        query_builder.push(
            &format!("\"{}\".\"{}\" = ", self.table_name, self.column_name),
            Some(self.tenant_id.clone()),
        );
    }

    fn and(
        self: Box<Self>,
        and: Box<dyn FilterType<sqlx::Postgres>>,
    ) -> Box<dyn FilterType<sqlx::Postgres>> {
        Box::new(LogicalOperator::And(vec![self, and]))
    }

    fn or(
        self: Box<Self>,
        or: Box<dyn FilterType<sqlx::Postgres>>,
    ) -> Box<dyn FilterType<sqlx::Postgres>> {
        Box::new(LogicalOperator::Or(vec![self, or]))
    }
}

/// Trait for lightweight models used with `TenantScope` convenience helpers.
pub trait BeatrixModel: for<'r> FromRow<'r, PgRow> + Send + Unpin {
    fn table_name() -> &'static str;
}

/// Tenant-isolated query execution scope.
/// Automatically binds `tenant_id` on every query so cross-tenant data leaks are prevented by construction.
#[derive(Debug, Clone)]
pub struct TenantScope<'a> {
    pool: &'a PgPool,
    tenant_id: &'a str,
    tenant_column: &'static str,
}

impl<'a> TenantScope<'a> {
    pub fn new(pool: &'a PgPool, tenant_id: &'a str) -> Self {
        Self {
            pool,
            tenant_id,
            tenant_column: "tenant_id",
        }
    }

    /// Overrides the default `"tenant_id"` column name (e.g., `"org_id"`).
    pub fn with_tenant_column(mut self, column: &'static str) -> Self {
        self.tenant_column = column;
        self
    }

    pub fn tenant_id(&self) -> &str {
        self.tenant_id
    }

    pub fn tenant_column(&self) -> &'static str {
        self.tenant_column
    }

    pub fn pool(&self) -> &PgPool {
        self.pool
    }

    /// Starts a typed `Select<T, Postgres>` pre-filtered by `tenant_id = self.tenant_id`.
    pub fn select<T: Table + Send + Sync>(&self) -> Select<T, sqlx::Postgres> {
        let details = T::table_details();
        T::select::<sqlx::Postgres>().filter(Box::new(TenantFilter {
            table_name: details.table_name(),
            column_name: self.tenant_column,
            tenant_id: self.tenant_id.to_string(),
        }))
    }

    /// Starts a typed `Update<T, Postgres>` pre-filtered by `tenant_id = self.tenant_id`.
    pub fn update<T: Table + Send + Sync>(&self) -> Update<T, sqlx::Postgres> {
        let details = T::table_details();
        let f: Box<dyn FilterType<sqlx::Postgres>> = Box::new(TenantFilter {
            table_name: details.table_name(),
            column_name: self.tenant_column,
            tenant_id: self.tenant_id.to_string(),
        });
        T::update::<sqlx::Postgres>().where_clause(f)
    }

    /// Starts a typed `Delete<T, Postgres>` pre-filtered by `tenant_id = self.tenant_id`.
    pub fn delete<T: Table + Send + Sync>(&self) -> Delete<T, sqlx::Postgres> {
        let details = T::table_details();
        let f: Box<dyn FilterType<sqlx::Postgres>> = Box::new(TenantFilter {
            table_name: details.table_name(),
            column_name: self.tenant_column,
            tenant_id: self.tenant_id.to_string(),
        });
        T::delete::<sqlx::Postgres>().where_clause(f)
    }

    /// Fetches all rows for `M` scoped to this tenant, ordered by `order_clause`.
    pub async fn list<M: BeatrixModel>(
        &self,
        order_clause: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<M>, BeatrixError> {
        let sql = format!(
            "SELECT * FROM \"{}\" WHERE \"{}\" = $1 ORDER BY {} LIMIT $2 OFFSET $3",
            M::table_name(),
            self.tenant_column,
            order_clause
        );
        sqlx::query_as::<_, M>(&sql)
            .bind(self.tenant_id)
            .bind(limit)
            .bind(offset)
            .fetch_all(self.pool)
            .await
            .map_err(BeatrixError::from)
    }

    /// Fetches a single row by UUID `id` scoped to this tenant.
    pub async fn find_by_uuid<M: BeatrixModel>(&self, id: Uuid) -> Result<M, BeatrixError> {
        let sql = format!(
            "SELECT * FROM \"{}\" WHERE \"{}\" = $1 AND \"id\" = $2",
            M::table_name(),
            self.tenant_column
        );
        sqlx::query_as::<_, M>(&sql)
            .bind(self.tenant_id)
            .bind(id)
            .fetch_optional(self.pool)
            .await
            .map_err(BeatrixError::from)?
            .ok_or(BeatrixError::RowNotFound)
    }

    /// Deletes a single row by UUID `id` scoped to this tenant.
    pub async fn delete_by_uuid<M: BeatrixModel>(&self, id: Uuid) -> Result<bool, BeatrixError> {
        let sql = format!(
            "DELETE FROM \"{}\" WHERE \"id\" = $1 AND \"{}\" = $2",
            M::table_name(),
            self.tenant_column
        );
        let res = sqlx::query(&sql)
            .bind(id)
            .bind(self.tenant_id)
            .execute(self.pool)
            .await
            .map_err(BeatrixError::from)?;
        Ok(res.rows_affected() > 0)
    }

    /// Counts rows for `M` scoped to this tenant.
    pub async fn count<M: BeatrixModel>(&self) -> Result<i64, BeatrixError> {
        let sql = format!(
            "SELECT COUNT(*) FROM \"{}\" WHERE \"{}\" = $1",
            M::table_name(),
            self.tenant_column
        );
        sqlx::query_scalar(&sql)
            .bind(self.tenant_id)
            .fetch_one(self.pool)
            .await
            .map_err(BeatrixError::from)
    }
}
