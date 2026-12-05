use super::db::Database;
use super::filters::FilterType;
use super::helpers::escape_ident;
use super::query::QueryBuilder;
use super::sql::SqlTable;
use super::table::TableDetails;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinType {
    Inner,
    Left,
    Right,
    FullOuter,
    Cross,
}

impl JoinType {
    pub fn as_sql(&self) -> &'static str {
        match self {
            JoinType::Inner => "INNER JOIN",
            JoinType::Left => "LEFT JOIN",
            JoinType::Right => "RIGHT JOIN",
            JoinType::FullOuter => "FULL OUTER JOIN",
            JoinType::Cross => "CROSS JOIN",
        }
    }
}

/// Represents a SQL `JOIN` clause with target table and optional `ON` condition.
pub struct JoinClause<DB: sqlx::Database> {
    pub join_type: JoinType,
    pub table: TableDetails,
    pub on: Option<Box<dyn FilterType<DB>>>,
}

impl<DB: sqlx::Database> JoinClause<DB> {
    pub fn new(
        join_type: JoinType,
        table: TableDetails,
        on: Option<Box<dyn FilterType<DB>>>,
    ) -> Self {
        match join_type {
            JoinType::Cross => assert!(on.is_none(), "CROSS JOIN cannot have an ON condition"),
            _ => assert!(
                on.is_some(),
                "{} requires an ON condition",
                join_type.as_sql()
            ),
        }
        Self {
            join_type,
            table,
            on,
        }
    }

    pub fn add_to_query<Db: Database<Backend = DB>>(
        &self,
        db: &Db,
        query_builder: &mut QueryBuilder<DB>,
    ) {
        self.add_to_query_with_quotes(db.backtick_open(), db.backtick_close(), query_builder);
    }

    pub fn add_to_query_with_quotes(
        &self,
        open: &str,
        close: &str,
        query_builder: &mut QueryBuilder<DB>,
    ) {
        let table_sql = format!(
            "{}{}{} as {}{}{}",
            open,
            escape_ident(&self.table.table_name()),
            close,
            open,
            escape_ident(&self.table.alias()),
            close
        );
        query_builder.push_sql(&format!(" {} {}", self.join_type.as_sql(), table_sql));
        if let Some(on_filter) = &self.on {
            query_builder.push_sql(" ON ");
            on_filter.add_to_query(query_builder);
        }
    }
}

/// Helper to keep `SqlTable` imported when used by callers.
pub fn table_sql<Db: Database>(table: &TableDetails, db: &Db) -> String {
    table.to_sql(db)
}
