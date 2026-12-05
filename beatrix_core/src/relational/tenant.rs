use sqlx::postgres::PgRow;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use super::column::ColumnType;
use super::db::Database;
use super::delete::Delete;
use super::error::BeatrixError;
use super::filters::{FilterType, LogicalOperator};
use super::helpers::escape_ident;
use super::order::OrderBy;
use super::query::QueryBuilder;
use super::select::Select;
use super::table::Table;
use super::update::Update;

/// Trait for lightweight models used with `TenantScope` convenience helpers.
pub trait BeatrixModel: for<'r> FromRow<'r, PgRow> + Send + Unpin {
    fn table_name() -> &'static str;
}

struct TenantFilter {
    table_name: String,
    column_name: &'static str,
    tenant_id: String,
}

impl FilterType<sqlx::Postgres> for TenantFilter {
    fn add_to_query(&self, query_builder: &mut QueryBuilder<sqlx::Postgres>) {
        query_builder.push(
            &format!(
                "\"{}\".\"{}\" = ",
                escape_ident(&self.table_name),
                escape_ident(self.column_name)
            ),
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

/// Validates and normalizes an `ORDER BY` clause for `TenantScope::list`, rejecting
/// any non-identifier tokens, subqueries, or SQL injection vectors.
fn sanitize_order_clause(order_clause: &str) -> Result<String, BeatrixError> {
    let trimmed = order_clause.trim();
    if trimmed.is_empty() {
        return Err(BeatrixError::ValidationError(
            "ORDER BY clause cannot be empty".into(),
        ));
    }

    let mut rendered = Vec::new();
    for segment in trimmed.split(',') {
        let tokens: Vec<&str> = segment.split_whitespace().collect();
        if tokens.is_empty() {
            return Err(BeatrixError::ValidationError(
                "Empty segment in ORDER BY clause".into(),
            ));
        }

        let col = tokens[0];
        if !col.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(BeatrixError::ValidationError(format!(
                "Invalid column identifier '{}' in ORDER BY clause",
                col
            )));
        }

        let mut dir = "ASC";
        let mut nulls = "";
        let mut idx = 1;
        if idx < tokens.len() {
            match tokens[idx].to_ascii_uppercase().as_str() {
                "ASC" => {
                    dir = "ASC";
                    idx += 1;
                }
                "DESC" => {
                    dir = "DESC";
                    idx += 1;
                }
                _ => {}
            }
        }
        if idx + 1 < tokens.len() && tokens[idx].eq_ignore_ascii_case("NULLS") {
            match tokens[idx + 1].to_ascii_uppercase().as_str() {
                "FIRST" => {
                    nulls = " NULLS FIRST";
                    idx += 2;
                }
                "LAST" => {
                    nulls = " NULLS LAST";
                    idx += 2;
                }
                _ => {
                    return Err(BeatrixError::ValidationError(format!(
                        "Invalid NULLS ordering in '{}'",
                        order_clause
                    )));
                }
            }
        }
        if idx != tokens.len() {
            return Err(BeatrixError::ValidationError(format!(
                "Unsupported tokens in ORDER BY clause: '{}'",
                order_clause
            )));
        }
        rendered.push(format!("\"{}\" {}{}", col, dir, nulls));
    }

    Ok(rendered.join(", "))
}

/// Tenant-isolated `SELECT` builder that enforces `tenant_id` on the base table and
/// requires joined relations to also be tenant-scoped (via `join_scoped`) or explicitly global (via `join_global`).
pub struct TenantSelect<T: Table + Send + Sync> {
    inner: Select<T, sqlx::Postgres>,
    tenant_id: String,
    tenant_column: &'static str,
}

impl<T: Table + Send + Sync> TenantSelect<T> {
    pub fn select_only(mut self, cols: Vec<Box<dyn ColumnType>>) -> Self {
        self.inner = self.inner.select_only(cols);
        self
    }

    pub fn distinct(mut self) -> Self {
        self.inner = self.inner.distinct();
        self
    }

    pub fn filter(mut self, filter: Box<dyn FilterType<sqlx::Postgres>>) -> Self {
        self.inner = self.inner.filter(filter);
        self
    }

    pub fn where_clause(mut self, filter: impl Into<Box<dyn FilterType<sqlx::Postgres>>>) -> Self {
        self.inner = self.inner.where_clause(filter);
        self
    }

    /// Joins another tenant-owned table `Other`, automatically adding `Other.<tenant_column> = tenant_id`.
    pub fn join_scoped<Other: Table>(
        mut self,
        on_expr: impl Into<Box<dyn FilterType<sqlx::Postgres>>>,
    ) -> Self {
        let other_tbl = Other::table_details().table_name();
        let tenant_pred = Box::new(TenantFilter {
            table_name: other_tbl,
            column_name: self.tenant_column,
            tenant_id: self.tenant_id.clone(),
        });
        self.inner = self.inner.join::<Other>(on_expr).filter(tenant_pred);
        self
    }

    /// Joins an explicitly global (non-tenant-scoped) lookup table `Other`.
    pub fn join_global<Other: Table>(
        mut self,
        on_expr: impl Into<Box<dyn FilterType<sqlx::Postgres>>>,
    ) -> Self {
        self.inner = self.inner.join::<Other>(on_expr);
        self
    }

    pub fn order_by(mut self, order: OrderBy) -> Self {
        self.inner = self.inner.order_by(order);
        self
    }

    pub fn limit(mut self, n: i64) -> Self {
        self.inner = self.inner.limit(n);
        self
    }

    pub fn offset(mut self, n: i64) -> Self {
        self.inner = self.inner.offset(n);
        self
    }

    pub async fn fetch_all<A, DB>(&self, db: &DB) -> Result<Vec<A>, BeatrixError>
    where
        A: Send + Unpin + for<'r> FromRow<'r, PgRow>,
        DB: Database<Backend = sqlx::Postgres> + Sync,
    {
        self.inner.fetch_all(db).await
    }

    pub async fn fetch_one<A, DB>(&self, db: &DB) -> Result<A, BeatrixError>
    where
        A: Send + Unpin + for<'r> FromRow<'r, PgRow>,
        DB: Database<Backend = sqlx::Postgres> + Sync,
    {
        self.inner.fetch_one(db).await
    }

    pub async fn fetch_optional<A, DB>(&self, db: &DB) -> Result<Option<A>, BeatrixError>
    where
        A: Send + Unpin + for<'r> FromRow<'r, PgRow>,
        DB: Database<Backend = sqlx::Postgres> + Sync,
    {
        self.inner.fetch_optional(db).await
    }

    pub async fn count_all<DB>(&self, db: &DB) -> Result<i64, BeatrixError>
    where
        DB: Database<Backend = sqlx::Postgres> + Sync,
    {
        self.inner.count_all(db).await
    }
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

    /// Starts a tenant-isolated `TenantSelect<T>` pre-filtered by `tenant_id = self.tenant_id`.
    pub fn select<T: Table + Send + Sync>(&self) -> TenantSelect<T> {
        let details = T::table_details();
        let inner = T::select::<sqlx::Postgres>().filter(Box::new(TenantFilter {
            table_name: details.table_name(),
            column_name: self.tenant_column,
            tenant_id: self.tenant_id.to_string(),
        }));
        TenantSelect {
            inner,
            tenant_id: self.tenant_id.to_string(),
            tenant_column: self.tenant_column,
        }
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

    /// Fetches all rows for `M` scoped to this tenant, ordered by a validated `order_clause`.
    pub async fn list<M: BeatrixModel>(
        &self,
        order_clause: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<M>, BeatrixError> {
        let safe_order = sanitize_order_clause(order_clause)?;
        let sql = format!(
            "SELECT * FROM \"{}\" WHERE \"{}\" = $1 ORDER BY {} LIMIT $2 OFFSET $3",
            escape_ident(M::table_name()),
            escape_ident(self.tenant_column),
            safe_order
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
            escape_ident(M::table_name()),
            escape_ident(self.tenant_column)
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
            escape_ident(M::table_name()),
            escape_ident(self.tenant_column)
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
            escape_ident(M::table_name()),
            escape_ident(self.tenant_column)
        );
        sqlx::query_scalar(&sql)
            .bind(self.tenant_id)
            .fetch_one(self.pool)
            .await
            .map_err(BeatrixError::from)
    }
}
