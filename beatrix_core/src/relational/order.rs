use super::db::Database;
use super::helpers::format_name;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderDirection {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NullsOrder {
    First,
    Last,
}

/// Represents a single `ORDER BY` clause element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderBy {
    pub table_name: String,
    pub column_name: String,
    pub direction: OrderDirection,
    pub nulls: Option<NullsOrder>,
}

impl OrderBy {
    pub fn new(table_name: &str, column_name: &str, direction: OrderDirection) -> Self {
        Self {
            table_name: format_name(table_name),
            column_name: column_name.to_string(),
            direction,
            nulls: None,
        }
    }

    /// Creates an `ORDER BY` qualified with an explicit table/join alias preserved verbatim.
    pub fn from_alias(alias: &str, column_name: &str, direction: OrderDirection) -> Self {
        Self {
            table_name: alias.to_string(),
            column_name: column_name.to_string(),
            direction,
            nulls: None,
        }
    }

    pub fn nulls_first(mut self) -> Self {
        self.nulls = Some(NullsOrder::First);
        self
    }

    pub fn nulls_last(mut self) -> Self {
        self.nulls = Some(NullsOrder::Last);
        self
    }

    pub fn to_sql<DB: Database>(&self, db: &DB) -> String {
        let dir = match self.direction {
            OrderDirection::Asc => "ASC",
            OrderDirection::Desc => "DESC",
        };
        let nulls = match self.nulls {
            Some(NullsOrder::First) => " NULLS FIRST",
            Some(NullsOrder::Last) => " NULLS LAST",
            None => "",
        };
        format!(
            "{}{}{}.{}{}{} {}{}",
            db.backtick_open(),
            self.table_name,
            db.backtick_close(),
            db.backtick_open(),
            self.column_name,
            db.backtick_close(),
            dir,
            nulls
        )
    }
}

/// Cursor direction for keyset/cursor-based pagination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorDirection {
    After,
    Before,
}

/// Result of a cursor-paginated query.
#[derive(Debug, Clone)]
pub struct CursorPage<T> {
    pub items: Vec<T>,
    pub has_more: bool,
    pub limit: i64,
}
