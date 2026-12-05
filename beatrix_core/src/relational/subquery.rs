use super::column::Column;
use super::filters::{FilterType, LogicalOperator};
use super::helpers::{escape_ident, format_name};
use super::query::QueryBuilder;

/// Type-erased compiled subquery (`SELECT ...`) with its bound parameters.
#[derive(Clone)]
pub struct Subquery<DB: sqlx::Database> {
    pub query: QueryBuilder<DB>,
}

impl<DB: sqlx::Database> Subquery<DB> {
    pub fn from_query_builder(query: QueryBuilder<DB>) -> Self {
        Self { query }
    }

    pub fn append_to(&self, target: &mut QueryBuilder<DB>) {
        target.append_query_builder(&self.query);
    }
}

/// Trait implemented by `Select<T, DB>` so subqueries can be passed directly to `.in_query()`, `exists()`, `.with_cte()`, etc.
pub trait IntoSubquery<DB: sqlx::Database> {
    fn into_subquery(self) -> Subquery<DB>;
}

/// `col IN (SELECT ...)` or `col NOT IN (SELECT ...)` filter.
pub struct InSubqueryFilter<T, DB: sqlx::Database> {
    pub column: Column<T>,
    pub subquery: Subquery<DB>,
    pub not: bool,
}

impl<T, DB> FilterType<DB> for InSubqueryFilter<T, DB>
where
    T: Send + Sync + 'static,
    DB: sqlx::Database,
{
    fn add_to_query(&self, query_builder: &mut QueryBuilder<DB>) {
        let op = if self.not { "NOT IN" } else { "IN" };
        let tbl = format_name(self.column.table_name());
        query_builder.push_sql(&format!(
            "\"{}\".\"{}\" {} (",
            tbl,
            self.column.column_name(),
            op
        ));
        self.subquery.append_to(query_builder);
        query_builder.push_sql(")");
    }

    fn and(self: Box<Self>, and: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::And(vec![self, and]))
    }

    fn or(self: Box<Self>, or: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::Or(vec![self, or]))
    }
}

impl<T, DB> From<InSubqueryFilter<T, DB>> for Box<dyn FilterType<DB>>
where
    T: Send + Sync + 'static,
    DB: sqlx::Database,
{
    fn from(f: InSubqueryFilter<T, DB>) -> Self {
        Box::new(f)
    }
}

/// `EXISTS (SELECT ...)` or `NOT EXISTS (SELECT ...)` filter.
pub struct ExistsFilter<DB: sqlx::Database> {
    pub subquery: Subquery<DB>,
    pub not: bool,
}

impl<DB: sqlx::Database> FilterType<DB> for ExistsFilter<DB> {
    fn add_to_query(&self, query_builder: &mut QueryBuilder<DB>) {
        let op = if self.not { "NOT EXISTS" } else { "EXISTS" };
        query_builder.push_sql(&format!("{} (", op));
        self.subquery.append_to(query_builder);
        query_builder.push_sql(")");
    }

    fn and(self: Box<Self>, and: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::And(vec![self, and]))
    }

    fn or(self: Box<Self>, or: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::Or(vec![self, or]))
    }
}

impl<DB> From<ExistsFilter<DB>> for Box<dyn FilterType<DB>>
where
    DB: sqlx::Database,
{
    fn from(f: ExistsFilter<DB>) -> Self {
        Box::new(f)
    }
}

/// Creates an `EXISTS (SELECT ...)` filter.
pub fn exists<DB: sqlx::Database>(subquery: impl IntoSubquery<DB>) -> Box<dyn FilterType<DB>> {
    Box::new(ExistsFilter {
        subquery: subquery.into_subquery(),
        not: false,
    })
}

/// Creates a `NOT EXISTS (SELECT ...)` filter.
pub fn not_exists<DB: sqlx::Database>(subquery: impl IntoSubquery<DB>) -> Box<dyn FilterType<DB>> {
    Box::new(ExistsFilter {
        subquery: subquery.into_subquery(),
        not: true,
    })
}

/// Scalar subquery projection in a `SELECT` list: `(SELECT ...) AS "alias"`.
#[derive(Clone)]
pub struct ScalarSubquery<DB: sqlx::Database> {
    pub subquery: Subquery<DB>,
    pub alias: String,
}

impl<DB: sqlx::Database> ScalarSubquery<DB> {
    pub fn new(subquery: impl IntoSubquery<DB>, alias: impl Into<String>) -> Self {
        Self {
            subquery: subquery.into_subquery(),
            alias: alias.into(),
        }
    }

    pub fn append_to(&self, qb: &mut QueryBuilder<DB>) {
        qb.push_sql("(");
        self.subquery.append_to(qb);
        qb.push_sql(&format!(") AS \"{}\"", escape_ident(&self.alias)));
    }
}

/// Common Table Expression (`WITH name AS (...)` or `WITH RECURSIVE name AS (... UNION ALL ...)`).
#[derive(Clone)]
pub struct CteClause<DB: sqlx::Database> {
    pub name: String,
    pub recursive: bool,
    pub base: Subquery<DB>,
    pub recursive_part: Option<Subquery<DB>>,
}

impl<DB: sqlx::Database> CteClause<DB> {
    pub fn new(name: impl Into<String>, query: impl IntoSubquery<DB>) -> Self {
        Self {
            name: name.into(),
            recursive: false,
            base: query.into_subquery(),
            recursive_part: None,
        }
    }

    pub fn new_recursive(
        name: impl Into<String>,
        base: impl IntoSubquery<DB>,
        recursive_part: impl IntoSubquery<DB>,
    ) -> Self {
        Self {
            name: name.into(),
            recursive: true,
            base: base.into_subquery(),
            recursive_part: Some(recursive_part.into_subquery()),
        }
    }

    pub fn append_to(&self, qb: &mut QueryBuilder<DB>) {
        qb.push_sql(&format!("\"{}\" AS (", escape_ident(&self.name)));
        self.base.append_to(qb);
        if let Some(rec) = &self.recursive_part {
            qb.push_sql(" UNION ALL ");
            rec.append_to(qb);
        }
        qb.push_sql(")");
    }
}
