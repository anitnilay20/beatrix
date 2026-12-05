use std::marker::PhantomData;

use super::{
    aggregation::{AggregateExpr, AggregateFunc},
    db::Database,
    filters::{ColumnComparisonFilter, Expression, Filters, InFilter, NullFilter},
    helpers::{escape_ident, escape_like, format_name},
    order::{OrderBy, OrderDirection},
    subquery::{InSubqueryFilter, IntoSubquery},
};
use crate::relational::sql::SqlColumn;
use crate::{impl_column_for_characters, impl_comparison_for_column};

pub trait ColumnType: Sync + Send {
    fn table_name(&self) -> &'static str;
    fn column_name(&self) -> &'static str;
    fn alias(&self) -> String;
}

impl<T: ?Sized + ColumnType, DB: Database> SqlColumn<DB> for T {
    fn to_sql(&self, db: &DB) -> String {
        let tbl = format_name(self.table_name());
        format!(
            "{}{}{}.{}{}{} as {}{}{}",
            db.backtick_open(),
            tbl,
            db.backtick_close(),
            db.backtick_open(),
            self.column_name(),
            db.backtick_close(),
            db.backtick_open(),
            escape_ident(&self.alias()),
            db.backtick_close()
        )
    }
}

impl<DB: Database> SqlColumn<DB> for Box<dyn ColumnType> {
    fn to_sql(&self, db: &DB) -> String {
        let tbl = format_name(self.table_name());
        format!(
            "{}{}{}.{}{}{} as {}{}{}",
            db.backtick_open(),
            tbl,
            db.backtick_close(),
            db.backtick_open(),
            self.column_name(),
            db.backtick_close(),
            db.backtick_open(),
            escape_ident(&self.alias()),
            db.backtick_close()
        )
    }
}

impl<DB: Database> SqlColumn<DB> for Vec<Box<dyn ColumnType>> {
    fn to_sql(&self, db: &DB) -> String {
        self.iter()
            .map(|f| f.to_sql(db))
            .collect::<Vec<String>>()
            .join(", ")
    }
}

impl<T: ColumnType + 'static, DB: Database> SqlColumn<DB> for Vec<Box<T>> {
    fn to_sql(&self, db: &DB) -> String {
        self.iter()
            .map(|f| f.to_sql(db))
            .collect::<Vec<String>>()
            .join(", ")
    }
}

#[derive(Clone)]
pub struct Column<T> {
    pub table_name: &'static str,
    pub column_name: &'static str,
    pub alias: Option<String>,
    pub _marker: PhantomData<T>,
}

impl<T> Column<T> {
    pub fn new(table_name: &'static str, column_name: &'static str, alias: Option<String>) -> Self {
        Self {
            table_name,
            column_name,
            alias,
            _marker: PhantomData,
        }
    }

    pub fn column_name(&self) -> &str {
        self.column_name
    }

    pub fn table_name(&self) -> &str {
        self.table_name
    }

    pub fn alias(&self) -> &str {
        if let Some(alias) = &self.alias {
            alias
        } else {
            self.column_name()
        }
    }

    pub fn r#as(mut self, alias: &str) -> Self {
        self.alias = Some(alias.to_string());
        self
    }

    /// Boxes this column into `Box<dyn ColumnType>` for `.select_only(...)`.
    pub fn boxed(self) -> Box<dyn ColumnType>
    where
        T: Send + Sync + 'static,
    {
        Box::new(self)
    }

    // --- Ordering ---
    pub fn asc(&self) -> OrderBy {
        OrderBy::new(self.table_name, self.column_name, OrderDirection::Asc)
    }

    pub fn desc(&self) -> OrderBy {
        OrderBy::new(self.table_name, self.column_name, OrderDirection::Desc)
    }

    // --- Aggregations ---
    pub fn count(&self) -> AggregateExpr {
        AggregateExpr::new(AggregateFunc::Count, self.table_name, self.column_name)
    }

    pub fn count_distinct(&self) -> AggregateExpr {
        AggregateExpr::new(
            AggregateFunc::CountDistinct,
            self.table_name,
            self.column_name,
        )
    }

    pub fn sum(&self) -> AggregateExpr {
        AggregateExpr::new(AggregateFunc::Sum, self.table_name, self.column_name)
    }

    pub fn avg(&self) -> AggregateExpr {
        AggregateExpr::new(AggregateFunc::Avg, self.table_name, self.column_name)
    }

    pub fn min(&self) -> AggregateExpr {
        AggregateExpr::new(AggregateFunc::Min, self.table_name, self.column_name)
    }

    pub fn max(&self) -> AggregateExpr {
        AggregateExpr::new(AggregateFunc::Max, self.table_name, self.column_name)
    }

    // --- Nullability ---
    pub fn is_null(self) -> NullFilter<T> {
        NullFilter {
            column: self,
            is_null: true,
        }
    }

    pub fn is_not_null(self) -> NullFilter<T> {
        NullFilter {
            column: self,
            is_null: false,
        }
    }

    // --- Column-to-Column Comparisons (JOIN ON) ---
    pub fn eq_col<R>(self, other: Column<R>) -> ColumnComparisonFilter<T, R> {
        ColumnComparisonFilter {
            left: self,
            right: other,
            expression: Expression::Eq,
        }
    }

    pub fn ne_col<R>(self, other: Column<R>) -> ColumnComparisonFilter<T, R> {
        ColumnComparisonFilter {
            left: self,
            right: other,
            expression: Expression::Neq,
        }
    }

    pub fn gt_col<R>(self, other: Column<R>) -> ColumnComparisonFilter<T, R> {
        ColumnComparisonFilter {
            left: self,
            right: other,
            expression: Expression::Gt,
        }
    }

    pub fn gte_col<R>(self, other: Column<R>) -> ColumnComparisonFilter<T, R> {
        ColumnComparisonFilter {
            left: self,
            right: other,
            expression: Expression::Gte,
        }
    }

    pub fn lt_col<R>(self, other: Column<R>) -> ColumnComparisonFilter<T, R> {
        ColumnComparisonFilter {
            left: self,
            right: other,
            expression: Expression::Lt,
        }
    }

    pub fn lte_col<R>(self, other: Column<R>) -> ColumnComparisonFilter<T, R> {
        ColumnComparisonFilter {
            left: self,
            right: other,
            expression: Expression::Lte,
        }
    }

    // --- Subquery IN / NOT IN ---
    pub fn in_query<DB: sqlx::Database>(
        self,
        subquery: impl IntoSubquery<DB>,
    ) -> InSubqueryFilter<T, DB> {
        InSubqueryFilter {
            column: self,
            subquery: subquery.into_subquery(),
            not: false,
        }
    }

    pub fn not_in_query<DB: sqlx::Database>(
        self,
        subquery: impl IntoSubquery<DB>,
    ) -> InSubqueryFilter<T, DB> {
        InSubqueryFilter {
            column: self,
            subquery: subquery.into_subquery(),
            not: true,
        }
    }
}

impl<T> ColumnType for Column<T>
where
    T: Sync + Send,
{
    fn table_name(&self) -> &'static str {
        self.table_name
    }

    fn column_name(&self) -> &'static str {
        self.column_name
    }

    fn alias(&self) -> String {
        if let Some(alias) = &self.alias {
            alias.clone()
        } else {
            self.column_name().to_string()
        }
    }
}

impl<T> Column<T>
where
    T: Send + Sync + 'static + Clone,
{
    pub fn eq(self, other: T) -> Filters<T, T> {
        Filters {
            column: self,
            not: false,
            value: other,
            expression: Expression::Eq,
        }
    }

    pub fn ne(self, other: T) -> Filters<T, T> {
        Filters {
            column: self,
            not: false,
            value: other,
            expression: Expression::Neq,
        }
    }

    pub fn neq(self, other: T) -> Filters<T, T> {
        self.ne(other)
    }

    pub fn is_in(self, values: Vec<T>) -> InFilter<T, T> {
        InFilter {
            column: self,
            values,
            not: false,
        }
    }

    pub fn is_not_in(self, values: Vec<T>) -> InFilter<T, T> {
        InFilter {
            column: self,
            values,
            not: true,
        }
    }
}

impl Column<String> {
    pub fn starts_with(self, prefix: &str) -> Filters<String, String> {
        self.like(format!("{}%", escape_like(prefix)))
    }

    pub fn ends_with(self, suffix: &str) -> Filters<String, String> {
        self.like(format!("%{}", escape_like(suffix)))
    }

    pub fn contains(self, substr: &str) -> Filters<String, String> {
        self.like(format!("%{}%", escape_like(substr)))
    }
}

impl_comparison_for_column!(i8, i16, i32, i64, f32, f64, uuid::Uuid);
impl_column_for_characters!(String);
