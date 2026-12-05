use std::pin::Pin;

use futures::Stream;

use crate::relational::{
    aggregation::{AggregateExpr, AggregateFunc},
    column::{Column, ColumnType},
    db::{postgres::Postgres, Database},
    error::BeatrixError,
    filters::{FilterType, LogicalOperator},
    helpers::format_name,
    join::{JoinClause, JoinType},
    order::{OrderBy, OrderDirection},
    query::QueryBuilder,
    sql::{SqlSelect, SqlTable},
    subquery::{CteClause, IntoSubquery, ScalarSubquery, Subquery},
    table::{Table, TableDetails},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockMode {
    ForUpdate,
    ForNoKeyUpdate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockWait {
    SkipLocked,
    Nowait,
}

#[async_trait::async_trait]
pub trait SelectType<Backend: sqlx::Database>: Send + Sync {
    fn new(columns: Vec<Box<dyn ColumnType>>, from: Vec<TableDetails>) -> Self
    where
        Self: Sized;
    fn columns(self, columns: Vec<Box<dyn ColumnType>>) -> Self;
    fn from(self, from: Vec<TableDetails>) -> Self;
    fn filter(self, filters: Box<dyn FilterType<Backend>>) -> Self;

    async fn fetch_all<A, DB>(&self, db: &DB) -> Result<Vec<A>, BeatrixError>
    where
        A: Send + Unpin,
        DB: Database<Backend = Backend> + Sync,
        A: for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>;

    async fn fetch_one<A, DB>(&self, db: &DB) -> Result<A, BeatrixError>
    where
        A: Send + Unpin,
        DB: Database<Backend = Backend> + Sync,
        A: for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>;

    async fn fetch_optional<A, DB>(&self, db: &DB) -> Result<Option<A>, BeatrixError>
    where
        A: Send + Unpin,
        DB: Database<Backend = Backend> + Sync,
        A: for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>;
}

pub struct Select<T, Backend: sqlx::Database> {
    pub(crate) columns: Vec<Box<dyn ColumnType>>,
    pub(crate) custom_columns: bool,
    pub(crate) aggregates: Vec<AggregateExpr>,
    pub(crate) scalar_subqueries: Vec<ScalarSubquery<Backend>>,
    pub(crate) from: Vec<TableDetails>,
    pub(crate) joins: Vec<JoinClause<Backend>>,
    pub(crate) filter: Option<Box<dyn FilterType<Backend>>>,
    pub(crate) group_by: Vec<(String, String)>,
    pub(crate) having: Option<Box<dyn FilterType<Backend>>>,
    pub(crate) order_by: Vec<OrderBy>,
    pub(crate) limit: Option<i64>,
    pub(crate) offset: Option<i64>,
    pub(crate) distinct: bool,
    pub(crate) distinct_on: Vec<(String, String)>,
    pub(crate) lock_mode: Option<LockMode>,
    pub(crate) lock_wait: Option<LockWait>,
    pub(crate) ctes: Vec<CteClause<Backend>>,
    _marker: std::marker::PhantomData<T>,
}

impl<T: Table + Send + Sync, Backend: sqlx::Database> Select<T, Backend> {
    /// Convenience method to start an `INSERT` builder for model `T`.
    pub fn insert() -> crate::relational::insert::Insert<T, Backend> {
        T::insert::<Backend>()
    }
}

impl<T: Send + Sync, Backend: sqlx::Database> Select<T, Backend> {
    /// Selects only the specified columns instead of all model columns.
    pub fn select_only(mut self, cols: Vec<Box<dyn ColumnType>>) -> Self {
        self.columns = cols;
        self.custom_columns = true;
        self
    }

    /// Selects a single column (useful for subqueries like `Order::select().select_field(Order::user_id())`).
    pub fn select_field<C: Send + Sync + 'static>(mut self, col: Column<C>) -> Self {
        self.columns = vec![Box::new(col)];
        self.custom_columns = true;
        self
    }

    /// Adds a column to the projection list.
    pub fn add_select<C: Send + Sync + 'static>(mut self, col: Column<C>) -> Self {
        if !self.custom_columns {
            self.columns.clear();
            self.custom_columns = true;
        }
        self.columns.push(Box::new(col));
        self
    }

    /// Enables `SELECT DISTINCT`.
    pub fn distinct(mut self) -> Self {
        self.distinct = true;
        self
    }

    /// Enables PostgreSQL `SELECT DISTINCT ON (col1, ...)`.
    pub fn distinct_on(mut self, cols: Vec<Box<dyn ColumnType>>) -> Self {
        self.distinct_on = cols
            .into_iter()
            .map(|c| (format_name(c.table_name()), c.column_name().to_string()))
            .collect();
        self
    }

    /// Adds an aggregate or window expression to the `SELECT` clause.
    pub fn select_agg(mut self, expr: AggregateExpr) -> Self {
        self.aggregates.push(expr);
        self
    }

    /// Adds `COUNT(col)` to the `SELECT` clause.
    pub fn count<C>(self, col: Column<C>) -> Self {
        self.select_agg(col.count().r#as("count"))
    }

    /// Adds `SUM(col)` to the `SELECT` clause.
    pub fn sum<C>(self, col: Column<C>) -> Self {
        self.select_agg(col.sum().r#as("sum"))
    }

    /// Adds `AVG(col)` to the `SELECT` clause.
    pub fn avg<C>(self, col: Column<C>) -> Self {
        self.select_agg(col.avg().r#as("avg"))
    }

    /// Adds `MIN(col)` to the `SELECT` clause.
    pub fn min<C>(self, col: Column<C>) -> Self {
        self.select_agg(col.min().r#as("min"))
    }

    /// Adds `MAX(col)` to the `SELECT` clause.
    pub fn max<C>(self, col: Column<C>) -> Self {
        self.select_agg(col.max().r#as("max"))
    }

    /// Adds a scalar subquery `(SELECT ...) AS "alias"` to the `SELECT` list.
    pub fn select_subquery(
        mut self,
        subquery: impl IntoSubquery<Backend>,
        alias: impl Into<String>,
    ) -> Self {
        self.scalar_subqueries
            .push(ScalarSubquery::new(subquery, alias));
        self
    }

    /// Alias for `.filter()`, combining multiple calls with `AND`.
    pub fn where_clause(self, filter: impl Into<Box<dyn FilterType<Backend>>>) -> Self {
        <Self as SelectType<Backend>>::filter(self, filter.into())
    }

    /// Adds a `WHERE` filter (combining multiple calls with `AND`).
    pub fn filter(self, filter: Box<dyn FilterType<Backend>>) -> Self {
        <Self as SelectType<Backend>>::filter(self, filter)
    }

    /// Fetches all matching rows.
    pub async fn fetch_all<A, DB>(&self, db: &DB) -> Result<Vec<A>, BeatrixError>
    where
        A: Send + Unpin + for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>,
        DB: Database<Backend = Backend> + Sync,
    {
        <Self as SelectType<Backend>>::fetch_all(self, db).await
    }

    /// Fetches one matching row (errors if 0 rows).
    pub async fn fetch_one<A, DB>(&self, db: &DB) -> Result<A, BeatrixError>
    where
        A: Send + Unpin + for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>,
        DB: Database<Backend = Backend> + Sync,
    {
        <Self as SelectType<Backend>>::fetch_one(self, db).await
    }

    /// Fetches an optional matching row.
    pub async fn fetch_optional<A, DB>(&self, db: &DB) -> Result<Option<A>, BeatrixError>
    where
        A: Send + Unpin + for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>,
        DB: Database<Backend = Backend> + Sync,
    {
        <Self as SelectType<Backend>>::fetch_optional(self, db).await
    }

    /// Adds an `INNER JOIN` with model `Other`.
    pub fn join<Other: Table>(mut self, on_expr: impl Into<Box<dyn FilterType<Backend>>>) -> Self {
        self.joins.push(JoinClause::new(
            JoinType::Inner,
            Other::table_details(),
            Some(on_expr.into()),
        ));
        self
    }

    /// Adds a `LEFT JOIN` with model `Other`.
    pub fn left_join<Other: Table>(
        mut self,
        on_expr: impl Into<Box<dyn FilterType<Backend>>>,
    ) -> Self {
        self.joins.push(JoinClause::new(
            JoinType::Left,
            Other::table_details(),
            Some(on_expr.into()),
        ));
        self
    }

    /// Adds a `RIGHT JOIN` with model `Other`.
    pub fn right_join<Other: Table>(
        mut self,
        on_expr: impl Into<Box<dyn FilterType<Backend>>>,
    ) -> Self {
        self.joins.push(JoinClause::new(
            JoinType::Right,
            Other::table_details(),
            Some(on_expr.into()),
        ));
        self
    }

    /// Adds a `FULL OUTER JOIN` with model `Other`.
    pub fn full_join<Other: Table>(
        mut self,
        on_expr: impl Into<Box<dyn FilterType<Backend>>>,
    ) -> Self {
        self.joins.push(JoinClause::new(
            JoinType::FullOuter,
            Other::table_details(),
            Some(on_expr.into()),
        ));
        self
    }

    /// Adds a `CROSS JOIN` with model `Other`.
    pub fn cross_join<Other: Table>(mut self) -> Self {
        self.joins.push(JoinClause::new(
            JoinType::Cross,
            Other::table_details(),
            None,
        ));
        self
    }

    /// Adds a join against an explicit `TableDetails` (useful for aliased self-joins).
    pub fn join_table(
        mut self,
        join_type: JoinType,
        table: TableDetails,
        on_expr: Option<Box<dyn FilterType<Backend>>>,
    ) -> Self {
        self.joins.push(JoinClause::new(join_type, table, on_expr));
        self
    }

    /// Adds a `GROUP BY` column.
    pub fn group_by<C>(mut self, col: Column<C>) -> Self {
        self.group_by
            .push((format_name(col.table_name), col.column_name.to_string()));
        self
    }

    /// Adds a `HAVING` filter expression (combining multiple calls with `AND`).
    pub fn having(mut self, filter: impl Into<Box<dyn FilterType<Backend>>>) -> Self {
        let f = filter.into();
        self.having = Some(match self.having {
            Some(existing) => Box::new(LogicalOperator::And(vec![existing, f])),
            None => f,
        });
        self
    }

    /// Appends `ORDER BY` clause.
    pub fn order_by(mut self, order: OrderBy) -> Self {
        self.order_by.push(order);
        self
    }

    /// Sets `LIMIT n`.
    pub fn limit(mut self, n: i64) -> Self {
        self.limit = Some(n);
        self
    }

    /// Sets `OFFSET n`.
    pub fn offset(mut self, n: i64) -> Self {
        self.offset = Some(n);
        self
    }

    /// Cursor-based pagination: `col > cursor` ordered ascending.
    pub fn after_cursor<C>(self, col: Column<C>, cursor: C) -> Self
    where
        C: Send + Sync + Clone + 'static + for<'q> sqlx::Encode<'q, Backend> + sqlx::Type<Backend>,
    {
        let order = OrderBy::new(col.table_name, col.column_name, OrderDirection::Asc);
        let filter = super::filters::Filters {
            column: col,
            expression: super::filters::Expression::Gt,
            value: cursor,
            not: false,
        };
        self.filter(Box::new(filter)).order_by(order)
    }

    /// Cursor-based pagination: `col < cursor` ordered descending.
    pub fn before_cursor<C>(self, col: Column<C>, cursor: C) -> Self
    where
        C: Send + Sync + Clone + 'static + for<'q> sqlx::Encode<'q, Backend> + sqlx::Type<Backend>,
    {
        let order = OrderBy::new(col.table_name, col.column_name, OrderDirection::Desc);
        let filter = super::filters::Filters {
            column: col,
            expression: super::filters::Expression::Lt,
            value: cursor,
            not: false,
        };
        self.filter(Box::new(filter)).order_by(order)
    }

    /// Appends `FOR UPDATE` row-level lock.
    pub fn for_update(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForUpdate);
        self
    }

    /// Appends `FOR NO KEY UPDATE` row-level lock.
    pub fn for_no_key_update(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForNoKeyUpdate);
        self
    }

    /// Appends `SKIP LOCKED` modifier to row-level lock.
    pub fn skip_locked(mut self) -> Self {
        self.lock_wait = Some(LockWait::SkipLocked);
        self
    }

    /// Appends `NOWAIT` modifier to row-level lock.
    pub fn nowait(mut self) -> Self {
        self.lock_wait = Some(LockWait::Nowait);
        self
    }

    /// Adds a Common Table Expression (`WITH name AS (...)`).
    pub fn with_cte(mut self, name: impl Into<String>, query: impl IntoSubquery<Backend>) -> Self {
        self.ctes.push(CteClause::new(name, query));
        self
    }

    /// Adds a recursive Common Table Expression (`WITH RECURSIVE name AS (base UNION ALL rec)`).
    pub fn with_recursive_cte(
        mut self,
        name: impl Into<String>,
        base: impl IntoSubquery<Backend>,
        recursive: impl IntoSubquery<Backend>,
    ) -> Self {
        self.ctes
            .push(CteClause::new_recursive(name, base, recursive));
        self
    }

    /// Builds the `QueryBuilder` using explicit identifier quote strings.
    pub fn build_query(&self, open: &str, close: &str) -> QueryBuilder<Backend> {
        let mut qb = QueryBuilder::new(String::new());

        // 1. CTEs
        if !self.ctes.is_empty() {
            let has_recursive = self.ctes.iter().any(|c| c.recursive);
            qb.push_sql(if has_recursive {
                "WITH RECURSIVE "
            } else {
                "WITH "
            });
            for (i, cte) in self.ctes.iter().enumerate() {
                if i > 0 {
                    qb.push_sql(", ");
                }
                cte.append_to(&mut qb);
            }
            qb.push_sql(" ");
        }

        // 2. SELECT + DISTINCT / DISTINCT ON
        qb.push_sql("SELECT ");
        if !self.distinct_on.is_empty() {
            let cols: Vec<String> = self
                .distinct_on
                .iter()
                .map(|(t, c)| format!("{}{}{}.{}{}{}", open, t, close, open, c, close))
                .collect();
            qb.push_sql(&format!("DISTINCT ON ({}) ", cols.join(", ")));
        } else if self.distinct {
            qb.push_sql("DISTINCT ");
        }

        // 3. Projection list
        let mut need_comma = false;
        let include_model_cols = self.custom_columns
            || (self.aggregates.is_empty() && self.scalar_subqueries.is_empty());

        if include_model_cols {
            if self.columns.is_empty() {
                qb.push_sql("*");
            } else {
                let col_sql: Vec<String> = self
                    .columns
                    .iter()
                    .map(|c| {
                        let tbl = format_name(c.table_name());
                        format!(
                            "{}{}{}.{}{}{} as {}{}{}",
                            open,
                            tbl,
                            close,
                            open,
                            c.column_name(),
                            close,
                            open,
                            c.alias(),
                            close
                        )
                    })
                    .collect();
                qb.push_sql(&col_sql.join(", "));
            }
            need_comma = true;
        } else if !self.group_by.is_empty() {
            // When aggregating with GROUP BY and no explicit select_only, project group_by columns automatically
            let gb_cols: Vec<String> = self
                .group_by
                .iter()
                .map(|(t, c)| format!("{}{}{}.{}{}{}", open, t, close, open, c, close))
                .collect();
            qb.push_sql(&gb_cols.join(", "));
            need_comma = true;
        }

        for agg in &self.aggregates {
            if need_comma {
                qb.push_sql(", ");
            }
            let agg_sql = match agg.func {
                AggregateFunc::RowNumber | AggregateFunc::Rank | AggregateFunc::DenseRank => {
                    let base = format!("{}()", agg.func.sql_name());
                    if let Some(win) = &agg.window {
                        let mut parts = Vec::new();
                        if !win.partition_by.is_empty() {
                            let pcols: Vec<String> = win
                                .partition_by
                                .iter()
                                .map(|(t, c)| {
                                    format!("{}{}{}.{}{}{}", open, t, close, open, c, close)
                                })
                                .collect();
                            parts.push(format!("PARTITION BY {}", pcols.join(", ")));
                        }
                        if !win.order_by.is_empty() {
                            let ocols: Vec<String> = win
                                .order_by
                                .iter()
                                .map(|o| format_order_by(o, open, close))
                                .collect();
                            parts.push(format!("ORDER BY {}", ocols.join(", ")));
                        }
                        format!("{} OVER ({})", base, parts.join(" "))
                    } else {
                        base
                    }
                }
                AggregateFunc::CountDistinct => {
                    format!(
                        "COUNT(DISTINCT {}{}{}.{}{}{})",
                        open, agg.table_name, close, open, agg.column_name, close
                    )
                }
                _ => {
                    if let Some(custom) = &agg.custom_sql {
                        custom.clone()
                    } else if agg.column_name == "*" {
                        format!("{}(*)", agg.func.sql_name())
                    } else {
                        format!(
                            "{}({}{}{}.{}{}{})",
                            agg.func.sql_name(),
                            open,
                            agg.table_name,
                            close,
                            open,
                            agg.column_name,
                            close
                        )
                    }
                }
            };
            if let Some(alias) = &agg.alias {
                qb.push_sql(&format!("{} AS {}{}{}", agg_sql, open, alias, close));
            } else {
                qb.push_sql(&agg_sql);
            }
            need_comma = true;
        }

        for sub in &self.scalar_subqueries {
            if need_comma {
                qb.push_sql(", ");
            }
            sub.append_to(&mut qb);
            need_comma = true;
        }

        // 4. FROM
        let from_sql: Vec<String> = self
            .from
            .iter()
            .map(|t| {
                format!(
                    "{}{}{} as {}{}{}",
                    open,
                    t.table_name(),
                    close,
                    open,
                    t.alias(),
                    close
                )
            })
            .collect();
        qb.push_sql(&format!(" FROM {}", from_sql.join(", ")));

        // 5. JOINs
        for join in &self.joins {
            join.add_to_query_with_quotes(open, close, &mut qb);
        }

        // 6. WHERE
        if let Some(filter) = &self.filter {
            qb.push_sql(" WHERE ");
            filter.add_to_query(&mut qb);
        }

        // 7. GROUP BY
        if !self.group_by.is_empty() {
            let gb: Vec<String> = self
                .group_by
                .iter()
                .map(|(t, c)| format!("{}{}{}.{}{}{}", open, t, close, open, c, close))
                .collect();
            qb.push_sql(&format!(" GROUP BY {}", gb.join(", ")));
        }

        // 8. HAVING
        if let Some(having) = &self.having {
            qb.push_sql(" HAVING ");
            having.add_to_query(&mut qb);
        }

        // 9. ORDER BY
        if !self.order_by.is_empty() {
            let orders: Vec<String> = self
                .order_by
                .iter()
                .map(|o| format_order_by(o, open, close))
                .collect();
            qb.push_sql(&format!(" ORDER BY {}", orders.join(", ")));
        }

        // 10. LIMIT & OFFSET
        if let Some(limit) = self.limit {
            qb.push_sql(&format!(" LIMIT {}", limit));
        }
        if let Some(offset) = self.offset {
            qb.push_sql(&format!(" OFFSET {}", offset));
        }

        // 11. Locking
        if let Some(lock_mode) = self.lock_mode {
            let mode_sql = match lock_mode {
                LockMode::ForUpdate => " FOR UPDATE",
                LockMode::ForNoKeyUpdate => " FOR NO KEY UPDATE",
            };
            qb.push_sql(mode_sql);
            if let Some(wait) = self.lock_wait {
                qb.push_sql(match wait {
                    LockWait::SkipLocked => " SKIP LOCKED",
                    LockWait::Nowait => " NOWAIT",
                });
            }
        }

        qb
    }
}

fn format_order_by(order: &OrderBy, open: &str, close: &str) -> String {
    let dir = match order.direction {
        OrderDirection::Asc => "ASC",
        OrderDirection::Desc => "DESC",
    };
    let nulls = match order.nulls {
        Some(super::order::NullsOrder::First) => " NULLS FIRST",
        Some(super::order::NullsOrder::Last) => " NULLS LAST",
        None => "",
    };
    format!(
        "{}{}{}.{}{}{} {}{}",
        open, order.table_name, close, open, order.column_name, close, dir, nulls
    )
}

impl<T: Send + Sync> Select<T, sqlx::Postgres> {
    /// Streams rows asynchronously from PostgreSQL.
    pub fn stream<'a, A>(
        &self,
        db: &'a Postgres,
    ) -> Pin<Box<dyn Stream<Item = Result<A, BeatrixError>> + Send + 'a>>
    where
        A: Send + Unpin + for<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> + 'a,
    {
        db.stream_owned(self.to_sql(db))
    }

    /// Executes `SELECT COUNT(*)` for the current query's `FROM` / `JOIN` / `WHERE`.
    pub async fn count_all<DB>(&self, db: &DB) -> Result<i64, BeatrixError>
    where
        DB: Database<Backend = sqlx::Postgres> + Sync,
    {
        let mut qb = QueryBuilder::new(format!("SELECT COUNT(*) FROM {}", self.from.to_sql(db)));
        for join in &self.joins {
            join.add_to_query(db, &mut qb);
        }
        if let Some(filter) = &self.filter {
            qb.push_sql(" WHERE ");
            filter.add_to_query(&mut qb);
        }
        let row: (i64,) = db.fetch_one(&qb).await?;
        Ok(row.0)
    }
}

impl<T: Send + Sync, Backend: sqlx::Database> IntoSubquery<Backend> for Select<T, Backend> {
    fn into_subquery(self) -> Subquery<Backend> {
        Subquery::from_query_builder(self.build_query("\"", "\""))
    }
}

impl<T: Send + Sync, Db: Database> SqlSelect<Db> for Select<T, Db::Backend>
where
    Db::Backend: sqlx::Database,
{
    fn to_sql(&self, db: &Db) -> QueryBuilder<Db::Backend> {
        self.build_query(db.backtick_open(), db.backtick_close())
    }
}

#[async_trait::async_trait]
impl<T: Send + Sync, Backend: sqlx::Database> SelectType<Backend> for Select<T, Backend> {
    fn new(columns: Vec<Box<dyn ColumnType>>, from: Vec<TableDetails>) -> Self
    where
        Self: Sized,
    {
        Self {
            columns,
            custom_columns: false,
            aggregates: Vec::new(),
            scalar_subqueries: Vec::new(),
            from,
            joins: Vec::new(),
            filter: None,
            group_by: Vec::new(),
            having: None,
            order_by: Vec::new(),
            limit: None,
            offset: None,
            distinct: false,
            distinct_on: Vec::new(),
            lock_mode: None,
            lock_wait: None,
            ctes: Vec::new(),
            _marker: std::marker::PhantomData,
        }
    }

    fn columns(mut self, columns: Vec<Box<dyn ColumnType>>) -> Self {
        self.columns = columns;
        self.custom_columns = true;
        self
    }

    fn from(mut self, from: Vec<TableDetails>) -> Self {
        self.from = from;
        self
    }

    fn filter(mut self, filter: Box<dyn FilterType<Backend>>) -> Self {
        self.filter = Some(match self.filter {
            Some(existing) => Box::new(LogicalOperator::And(vec![existing, filter])),
            None => filter,
        });
        self
    }

    async fn fetch_all<A, DB>(&self, db: &DB) -> Result<Vec<A>, BeatrixError>
    where
        A: Send + Unpin,
        DB: Database<Backend = Backend> + Sync,
        A: for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>,
    {
        db.fetch_all::<A>(&self.to_sql(db)).await
    }

    async fn fetch_one<A, DB>(&self, db: &DB) -> Result<A, BeatrixError>
    where
        A: Send + Unpin,
        DB: Database<Backend = Backend> + Sync,
        A: for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>,
    {
        db.fetch_one::<A>(&self.to_sql(db)).await
    }

    async fn fetch_optional<A, DB>(&self, db: &DB) -> Result<Option<A>, BeatrixError>
    where
        A: Send + Unpin,
        DB: Database<Backend = Backend> + Sync,
        A: for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>,
    {
        db.fetch_optional::<A>(&self.to_sql(db)).await
    }
}
