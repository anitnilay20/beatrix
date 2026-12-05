use super::db::Database;
use super::filters::{Expression, FilterType};
use super::helpers::format_name;
use super::order::OrderBy;
use super::query::QueryBuilder;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggregateFunc {
    Count,
    CountDistinct,
    Sum,
    Avg,
    Min,
    Max,
    RowNumber,
    Rank,
    DenseRank,
}

impl AggregateFunc {
    pub fn sql_name(&self) -> &'static str {
        match self {
            AggregateFunc::Count | AggregateFunc::CountDistinct => "COUNT",
            AggregateFunc::Sum => "SUM",
            AggregateFunc::Avg => "AVG",
            AggregateFunc::Min => "MIN",
            AggregateFunc::Max => "MAX",
            AggregateFunc::RowNumber => "ROW_NUMBER",
            AggregateFunc::Rank => "RANK",
            AggregateFunc::DenseRank => "DENSE_RANK",
        }
    }
}

/// Window specification (`OVER (PARTITION BY ... ORDER BY ...)`).
#[derive(Debug, Clone, Default)]
pub struct WindowSpec {
    pub partition_by: Vec<(String, String)>,
    pub order_by: Vec<OrderBy>,
}

impl WindowSpec {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn partition_by<T>(mut self, col: super::column::Column<T>) -> Self {
        self.partition_by
            .push((format_name(col.table_name), col.column_name.to_string()));
        self
    }

    pub fn order_by(mut self, order: OrderBy) -> Self {
        self.order_by.push(order);
        self
    }

    pub fn to_sql<DB: Database>(&self, db: &DB) -> String {
        let mut parts = Vec::new();
        if !self.partition_by.is_empty() {
            let cols: Vec<String> = self
                .partition_by
                .iter()
                .map(|(t, c)| {
                    format!(
                        "{}{}.{}.{}{}",
                        db.backtick_open(),
                        t,
                        "",
                        c,
                        db.backtick_close()
                    )
                    .replace(
                        "..",
                        &format!("{}.{}", db.backtick_close(), db.backtick_open()),
                    )
                })
                .collect();
            parts.push(format!("PARTITION BY {}", cols.join(", ")));
        }
        if !self.order_by.is_empty() {
            let orders: Vec<String> = self.order_by.iter().map(|o| o.to_sql(db)).collect();
            parts.push(format!("ORDER BY {}", orders.join(", ")));
        }
        format!("OVER ({})", parts.join(" "))
    }
}

/// An aggregate or window function expression in `SELECT` or `HAVING`.
#[derive(Debug, Clone)]
pub struct AggregateExpr {
    pub func: AggregateFunc,
    pub table_name: String,
    pub column_name: String,
    pub alias: Option<String>,
    pub window: Option<WindowSpec>,
    pub custom_sql: Option<String>,
}

impl AggregateExpr {
    pub fn new(func: AggregateFunc, table_name: &str, column_name: &str) -> Self {
        Self {
            func,
            table_name: format_name(table_name),
            column_name: column_name.to_string(),
            alias: None,
            window: None,
            custom_sql: None,
        }
    }

    pub fn custom(sql: impl Into<String>, alias: impl Into<String>) -> Self {
        Self {
            func: AggregateFunc::Count,
            table_name: String::new(),
            column_name: String::new(),
            alias: Some(alias.into()),
            window: None,
            custom_sql: Some(sql.into()),
        }
    }

    pub fn row_number() -> Self {
        Self {
            func: AggregateFunc::RowNumber,
            table_name: String::new(),
            column_name: String::new(),
            alias: Some("row_number".to_string()),
            window: Some(WindowSpec::new()),
            custom_sql: None,
        }
    }

    pub fn rank() -> Self {
        Self {
            func: AggregateFunc::Rank,
            table_name: String::new(),
            column_name: String::new(),
            alias: Some("rank".to_string()),
            window: Some(WindowSpec::new()),
            custom_sql: None,
        }
    }

    pub fn dense_rank() -> Self {
        Self {
            func: AggregateFunc::DenseRank,
            table_name: String::new(),
            column_name: String::new(),
            alias: Some("dense_rank".to_string()),
            window: Some(WindowSpec::new()),
            custom_sql: None,
        }
    }

    pub fn r#as(mut self, alias: impl Into<String>) -> Self {
        self.alias = Some(alias.into());
        self
    }

    pub fn over(mut self, spec: WindowSpec) -> Self {
        self.window = Some(spec);
        self
    }

    pub fn expr_sql<DB: Database>(&self, db: &DB) -> String {
        self.expr_sql_with_quotes(db.backtick_open(), db.backtick_close())
    }

    pub fn expr_sql_with_quotes(&self, open: &str, close: &str) -> String {
        let base = if let Some(custom) = &self.custom_sql {
            custom.clone()
        } else {
            match self.func {
                AggregateFunc::RowNumber | AggregateFunc::Rank | AggregateFunc::DenseRank => {
                    format!("{}()", self.func.sql_name())
                }
                AggregateFunc::CountDistinct => {
                    format!(
                        "COUNT(DISTINCT {}{}{}.{}{}{})",
                        open, self.table_name, close, open, self.column_name, close
                    )
                }
                _ => {
                    if self.column_name == "*" {
                        format!("{}(*)", self.func.sql_name())
                    } else {
                        format!(
                            "{}({}{}{}.{}{}{})",
                            self.func.sql_name(),
                            open,
                            self.table_name,
                            close,
                            open,
                            self.column_name,
                            close
                        )
                    }
                }
            }
        };
        if let Some(win) = &self.window {
            let mut parts = Vec::new();
            if !win.partition_by.is_empty() {
                let pcols: Vec<String> = win
                    .partition_by
                    .iter()
                    .map(|(t, c)| format!("{}{}{}.{}{}{}", open, t, close, open, c, close))
                    .collect();
                parts.push(format!("PARTITION BY {}", pcols.join(", ")));
            }
            if !win.order_by.is_empty() {
                let ocols: Vec<String> = win
                    .order_by
                    .iter()
                    .map(|o| {
                        let dir = match o.direction {
                            super::order::OrderDirection::Asc => "ASC",
                            super::order::OrderDirection::Desc => "DESC",
                        };
                        let nulls = match o.nulls {
                            Some(super::order::NullsOrder::First) => " NULLS FIRST",
                            Some(super::order::NullsOrder::Last) => " NULLS LAST",
                            None => "",
                        };
                        format!(
                            "{}{}{}.{}{}{} {}{}",
                            open, o.table_name, close, open, o.column_name, close, dir, nulls
                        )
                    })
                    .collect();
                parts.push(format!("ORDER BY {}", ocols.join(", ")));
            }
            format!("{} OVER ({})", base, parts.join(" "))
        } else {
            base
        }
    }

    pub fn to_sql<DB: Database>(&self, db: &DB) -> String {
        let expr = self.expr_sql(db);
        if let Some(alias) = &self.alias {
            format!(
                "{} AS {}{}{}",
                expr,
                db.backtick_open(),
                super::helpers::escape_ident(alias),
                db.backtick_close()
            )
        } else {
            expr
        }
    }

    pub fn gt<V>(self, value: V) -> AggregateFilter<V> {
        AggregateFilter {
            expr: self,
            op: Expression::Gt,
            value,
        }
    }

    pub fn gte<V>(self, value: V) -> AggregateFilter<V> {
        AggregateFilter {
            expr: self,
            op: Expression::Gte,
            value,
        }
    }

    pub fn lt<V>(self, value: V) -> AggregateFilter<V> {
        AggregateFilter {
            expr: self,
            op: Expression::Lt,
            value,
        }
    }

    pub fn lte<V>(self, value: V) -> AggregateFilter<V> {
        AggregateFilter {
            expr: self,
            op: Expression::Lte,
            value,
        }
    }

    pub fn eq<V>(self, value: V) -> AggregateFilter<V> {
        AggregateFilter {
            expr: self,
            op: Expression::Eq,
            value,
        }
    }
}

/// Filter on an aggregate expression for `HAVING` clauses.
pub struct AggregateFilter<V> {
    pub expr: AggregateExpr,
    pub op: Expression,
    pub value: V,
}

impl<V, DB> FilterType<DB> for AggregateFilter<V>
where
    V: Clone + Send + Sync + 'static,
    DB: sqlx::Database,
    V: for<'q> sqlx::Encode<'q, DB> + sqlx::Type<DB>,
{
    fn add_to_query(&self, query_builder: &mut QueryBuilder<DB>) {
        use super::sql::Sql;
        let agg_sql = self.expr.expr_sql_with_quotes("\"", "\"");
        query_builder.push(
            &format!("{} {} ", agg_sql, self.op.to_sql()),
            Some(self.value.clone()),
        );
    }

    fn and(self: Box<Self>, and: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(super::filters::LogicalOperator::And(vec![self, and]))
    }

    fn or(self: Box<Self>, or: Box<dyn FilterType<DB>>) -> Box<dyn FilterType<DB>> {
        Box::new(super::filters::LogicalOperator::Or(vec![self, or]))
    }
}

impl<V, DB> From<AggregateFilter<V>> for Box<dyn FilterType<DB>>
where
    V: Clone + Send + Sync + 'static,
    DB: sqlx::Database,
    V: for<'q> sqlx::Encode<'q, DB> + sqlx::Type<DB>,
{
    fn from(f: AggregateFilter<V>) -> Self {
        Box::new(f)
    }
}
