use std::ops::Not;

use crate::relational::{column::Column, helpers::format_name, query::QueryBuilder};

use super::sql::Sql;

pub trait FilterType<DB: sqlx::Database>: Sync + Send {
    fn add_to_query(&self, query_builder: &mut QueryBuilder<DB>);
    fn and(self: Box<Self>, and: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>>;
    fn or(self: Box<Self>, or: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>>;
}

// --- Expressions ---
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expression {
    Eq,
    Neq,
    Gt,
    Gte,
    Lt,
    Lte,
    Like,
    NotLike,
    Ilike,
    NotIlike,
    Between,
}

impl Sql for Expression {
    fn to_sql(&self) -> String {
        match self {
            Expression::Eq => "=".to_string(),
            Expression::Neq => "!=".to_string(),
            Expression::Gt => ">".to_string(),
            Expression::Gte => ">=".to_string(),
            Expression::Lt => "<".to_string(),
            Expression::Lte => "<=".to_string(),
            Expression::Like => "LIKE".to_string(),
            Expression::NotLike => "NOT LIKE".to_string(),
            Expression::Ilike => "ILIKE".to_string(),
            Expression::NotIlike => "NOT ILIKE".to_string(),
            Expression::Between => "BETWEEN".to_string(),
        }
    }
}

// --- Leaf Node (Column op Value) ---
pub struct Filters<T, V> {
    pub column: Column<T>,
    pub expression: Expression,
    pub value: V,
    pub not: bool,
}

impl<T, V, DB> FilterType<DB> for Filters<T, V>
where
    T: Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
    DB: sqlx::Database,
    V: for<'q> sqlx::Encode<'q, DB> + sqlx::Type<DB>,
{
    fn and(self: Box<Self>, and: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::And(vec![
            self as Box<dyn FilterType<DB>>,
            and,
        ]))
    }

    fn or(self: Box<Self>, or: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::Or(vec![
            self as Box<dyn FilterType<DB>>,
            or,
        ]))
    }

    fn add_to_query(&self, query_builder: &mut QueryBuilder<DB>) {
        let not_str = if self.not { "NOT " } else { "" };
        let tbl = format_name(self.column.table_name);
        let col = self.column.column_name;
        query_builder.push(
            &format!(
                "{}\"{}\".\"{}\" {} ",
                not_str,
                tbl,
                col,
                self.expression.to_sql()
            ),
            Some(self.value.clone()),
        );
    }
}

impl<T, V> Filters<T, V>
where
    T: Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
{
    pub fn boxed<DB>(self) -> Box<dyn FilterType<DB>>
    where
        DB: sqlx::Database,
        V: for<'q> sqlx::Encode<'q, DB> + sqlx::Type<DB>,
    {
        Box::new(self)
    }

    pub fn and<DB>(self, and: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>>
    where
        DB: sqlx::Database,
        V: for<'q> sqlx::Encode<'q, DB> + sqlx::Type<DB>,
    {
        Box::new(self).and(and)
    }

    pub fn or<DB>(self, or: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>>
    where
        DB: sqlx::Database,
        V: for<'q> sqlx::Encode<'q, DB> + sqlx::Type<DB>,
    {
        Box::new(self).or(or)
    }
}

impl<T, V, DB> From<Filters<T, V>> for Box<dyn FilterType<DB>>
where
    T: Send + Sync + 'static,
    V: Clone + Send + Sync + 'static + for<'q> sqlx::Encode<'q, DB> + sqlx::Type<DB>,
    DB: sqlx::Database,
{
    fn from(f: Filters<T, V>) -> Self {
        Box::new(f)
    }
}

impl<T: Send + Sync, V> Not for Filters<T, V> {
    type Output = Self;

    fn not(mut self) -> Self::Output {
        self.not = !self.not;
        self
    }
}

// --- Logical Combinators (AND / OR / NOT) ---
pub enum LogicalOperator<DB: sqlx::Database> {
    And(Vec<Box<dyn FilterType<DB>>>),
    Or(Vec<Box<dyn FilterType<DB>>>),
}

impl<DB: sqlx::Database> FilterType<DB> for LogicalOperator<DB> {
    fn add_to_query(&self, builder: &mut QueryBuilder<DB>) {
        match self {
            LogicalOperator::And(filters) => {
                if filters.is_empty() {
                    builder.push_sql("TRUE");
                    return;
                }
                builder.push_sql("(");
                for (i, filter) in filters.iter().enumerate() {
                    if i > 0 {
                        builder.push_sql(" AND ");
                    }
                    filter.add_to_query(builder);
                }
                builder.push_sql(")");
            }
            LogicalOperator::Or(filters) => {
                if filters.is_empty() {
                    builder.push_sql("FALSE");
                    return;
                }
                builder.push_sql("(");
                for (i, filter) in filters.iter().enumerate() {
                    if i > 0 {
                        builder.push_sql(" OR ");
                    }
                    filter.add_to_query(builder);
                }
                builder.push_sql(")");
            }
        }
    }

    fn and(mut self: Box<Self>, and: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        if let LogicalOperator::And(ref mut filters) = *self {
            filters.push(and);
            self
        } else {
            Box::new(LogicalOperator::And(vec![
                self as Box<dyn FilterType<DB>>,
                and,
            ]))
        }
    }

    fn or(mut self: Box<Self>, or: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        if let LogicalOperator::Or(ref mut filters) = *self {
            filters.push(or);
            self
        } else {
            Box::new(LogicalOperator::Or(vec![
                self as Box<dyn FilterType<DB>>,
                or,
            ]))
        }
    }
}

/// Negates any boxed filter expression: `NOT (<expr>)`.
pub struct NotFilter<DB: sqlx::Database> {
    pub inner: Box<dyn FilterType<DB>>,
}

impl<DB: sqlx::Database> FilterType<DB> for NotFilter<DB> {
    fn add_to_query(&self, query_builder: &mut QueryBuilder<DB>) {
        query_builder.push_sql("NOT (");
        self.inner.add_to_query(query_builder);
        query_builder.push_sql(")");
    }

    fn and(self: Box<Self>, and: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::And(vec![self, and]))
    }

    fn or(self: Box<Self>, or: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::Or(vec![self, or]))
    }
}

/// Negates a filter expression: `not(User::active().eq(true).into())`.
pub fn not<DB: sqlx::Database>(expr: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
    Box::new(NotFilter { inner: expr })
}

// --- BETWEEN Filter ---
pub struct BetweenFilter<T, V> {
    pub column: Column<T>,
    pub lower: V,
    pub upper: V,
    pub not: bool,
}

impl<T, V, DB> FilterType<DB> for BetweenFilter<T, V>
where
    T: Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
    DB: sqlx::Database,
    V: for<'q> sqlx::Encode<'q, DB> + sqlx::Type<DB>,
{
    fn and(self: Box<Self>, and: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::And(vec![
            self as Box<dyn FilterType<DB>>,
            and,
        ]))
    }

    fn or(self: Box<Self>, or: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::Or(vec![
            self as Box<dyn FilterType<DB>>,
            or,
        ]))
    }

    fn add_to_query(&self, query_builder: &mut QueryBuilder<DB>) {
        let not_str = if self.not { " NOT" } else { "" };
        let tbl = format_name(self.column.table_name);
        let col = self.column.column_name;
        query_builder.push(
            &format!("\"{}\".\"{}\"{} BETWEEN ", tbl, col, not_str),
            Some(self.lower.clone()),
        );
        query_builder.push(" AND ", Some(self.upper.clone()));
    }
}

impl<T, V, DB> From<BetweenFilter<T, V>> for Box<dyn FilterType<DB>>
where
    T: Send + Sync + 'static,
    V: Clone + Send + Sync + 'static + for<'q> sqlx::Encode<'q, DB> + sqlx::Type<DB>,
    DB: sqlx::Database,
{
    fn from(f: BetweenFilter<T, V>) -> Self {
        Box::new(f)
    }
}

impl<T, V> Not for BetweenFilter<T, V> {
    type Output = Self;

    fn not(mut self) -> Self::Output {
        self.not = !self.not;
        self
    }
}

// --- IS NULL / IS NOT NULL Filter ---
pub struct NullFilter<T> {
    pub column: Column<T>,
    pub is_null: bool,
}

impl<T, DB> FilterType<DB> for NullFilter<T>
where
    T: Send + Sync + 'static,
    DB: sqlx::Database,
{
    fn add_to_query(&self, query_builder: &mut QueryBuilder<DB>) {
        let tbl = format_name(self.column.table_name);
        let col = self.column.column_name;
        let op = if self.is_null {
            "IS NULL"
        } else {
            "IS NOT NULL"
        };
        query_builder.push_sql(&format!("\"{}\".\"{}\" {}", tbl, col, op));
    }

    fn and(self: Box<Self>, and: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::And(vec![self, and]))
    }

    fn or(self: Box<Self>, or: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::Or(vec![self, or]))
    }
}

impl<T, DB> From<NullFilter<T>> for Box<dyn FilterType<DB>>
where
    T: Send + Sync + 'static,
    DB: sqlx::Database,
{
    fn from(f: NullFilter<T>) -> Self {
        Box::new(f)
    }
}

// --- IN / NOT IN Filter ---
pub struct InFilter<T, V> {
    pub column: Column<T>,
    pub values: Vec<V>,
    pub not: bool,
}

impl<T, V, DB> FilterType<DB> for InFilter<T, V>
where
    T: Send + Sync + 'static,
    V: Clone + Send + Sync + 'static + for<'q> sqlx::Encode<'q, DB> + sqlx::Type<DB>,
    DB: sqlx::Database,
{
    fn add_to_query(&self, query_builder: &mut QueryBuilder<DB>) {
        if self.values.is_empty() {
            query_builder.push_sql(if self.not { "1 = 1" } else { "1 = 0" });
            return;
        }
        let tbl = format_name(self.column.table_name);
        let col = self.column.column_name;
        let op = if self.not { "NOT IN" } else { "IN" };
        query_builder.push_sql(&format!("\"{}\".\"{}\" {} (", tbl, col, op));
        for (i, val) in self.values.iter().enumerate() {
            let prefix = if i > 0 { ", " } else { "" };
            query_builder.push(prefix, Some(val.clone()));
        }
        query_builder.push_sql(")");
    }

    fn and(self: Box<Self>, and: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::And(vec![self, and]))
    }

    fn or(self: Box<Self>, or: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::Or(vec![self, or]))
    }
}

impl<T, V, DB> From<InFilter<T, V>> for Box<dyn FilterType<DB>>
where
    T: Send + Sync + 'static,
    V: Clone + Send + Sync + 'static + for<'q> sqlx::Encode<'q, DB> + sqlx::Type<DB>,
    DB: sqlx::Database,
{
    fn from(f: InFilter<T, V>) -> Self {
        Box::new(f)
    }
}

// --- Column-to-Column Comparison (for JOIN ON) ---
pub struct ColumnComparisonFilter<L, R> {
    pub left: Column<L>,
    pub right: Column<R>,
    pub expression: Expression,
}

impl<L, R, DB> FilterType<DB> for ColumnComparisonFilter<L, R>
where
    L: Send + Sync + 'static,
    R: Send + Sync + 'static,
    DB: sqlx::Database,
{
    fn add_to_query(&self, query_builder: &mut QueryBuilder<DB>) {
        let lt = format_name(self.left.table_name);
        let rt = format_name(self.right.table_name);
        query_builder.push_sql(&format!(
            "\"{}\".\"{}\" {} \"{}\".\"{}\"",
            lt,
            self.left.column_name,
            self.expression.to_sql(),
            rt,
            self.right.column_name
        ));
    }

    fn and(self: Box<Self>, and: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::And(vec![self, and]))
    }

    fn or(self: Box<Self>, or: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::Or(vec![self, or]))
    }
}

impl<L, R, DB> From<ColumnComparisonFilter<L, R>> for Box<dyn FilterType<DB>>
where
    L: Send + Sync + 'static,
    R: Send + Sync + 'static,
    DB: sqlx::Database,
{
    fn from(f: ColumnComparisonFilter<L, R>) -> Self {
        Box::new(f)
    }
}
