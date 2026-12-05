use crate::relational::column::Column;
use crate::relational::filters::{FilterType, LogicalOperator};
use crate::relational::helpers::format_name;
use crate::relational::query::QueryBuilder;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayOp {
    Contains,    // @>
    ContainedBy, // <@
    Overlaps,    // &&
}

impl ArrayOp {
    fn as_sql(&self) -> &'static str {
        match self {
            ArrayOp::Contains => "@>",
            ArrayOp::ContainedBy => "<@",
            ArrayOp::Overlaps => "&&",
        }
    }
}

/// Filter for PostgreSQL array operators (`@>`, `<@`, `&&`).
pub struct ArrayFilter<T> {
    pub column: Column<Vec<T>>,
    pub values: Vec<T>,
    pub op: ArrayOp,
}

impl<T, DB> FilterType<DB> for ArrayFilter<T>
where
    T: Clone + Send + Sync + 'static,
    DB: sqlx::Database,
    Vec<T>: for<'q> sqlx::Encode<'q, DB> + sqlx::Type<DB>,
{
    fn add_to_query(&self, query_builder: &mut QueryBuilder<DB>) {
        let tbl = format_name(self.column.table_name);
        query_builder.push(
            &format!(
                "\"{}\".\"{}\" {} ",
                tbl,
                self.column.column_name,
                self.op.as_sql()
            ),
            Some(self.values.clone()),
        );
    }

    fn and(self: Box<Self>, and: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::And(vec![self, and]))
    }

    fn or(self: Box<Self>, or: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(LogicalOperator::Or(vec![self, or]))
    }
}

impl<T, DB> From<ArrayFilter<T>> for Box<dyn FilterType<DB>>
where
    T: Clone + Send + Sync + 'static,
    DB: sqlx::Database,
    Vec<T>: for<'q> sqlx::Encode<'q, DB> + sqlx::Type<DB>,
{
    fn from(f: ArrayFilter<T>) -> Self {
        Box::new(f)
    }
}

impl<T> Column<Vec<T>> {
    /// PostgreSQL array contains operator (`col @> $1`).
    pub fn array_contains(self, values: Vec<T>) -> ArrayFilter<T> {
        ArrayFilter {
            column: self,
            values,
            op: ArrayOp::Contains,
        }
    }

    /// PostgreSQL array contained-by operator (`col <@ $1`).
    pub fn array_contained_by(self, values: Vec<T>) -> ArrayFilter<T> {
        ArrayFilter {
            column: self,
            values,
            op: ArrayOp::ContainedBy,
        }
    }

    /// PostgreSQL array overlap operator (`col && $1`).
    pub fn array_overlaps(self, values: Vec<T>) -> ArrayFilter<T> {
        ArrayFilter {
            column: self,
            values,
            op: ArrayOp::Overlaps,
        }
    }
}
