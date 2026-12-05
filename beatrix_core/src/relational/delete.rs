use super::{
    db::Database,
    error::BeatrixError,
    filters::{FilterType, LogicalOperator},
    query::QueryBuilder,
    table::TableDetails,
};

/// Fluent `DELETE FROM` query builder supporting `WHERE`, soft deletes, and `RETURNING`.
pub struct Delete<T, Backend: sqlx::Database> {
    table: TableDetails,
    filter: Option<Box<dyn FilterType<Backend>>>,
    soft_delete_col: Option<String>,
    cascade: bool,
    returning: Option<Vec<String>>,
    _marker: std::marker::PhantomData<T>,
}

impl<T: Send + Sync, Backend: sqlx::Database> Delete<T, Backend> {
    pub fn new(table: TableDetails) -> Self {
        Self {
            table,
            filter: None,
            soft_delete_col: None,
            cascade: false,
            returning: None,
            _marker: std::marker::PhantomData,
        }
    }

    /// Enables cascade handling (uses `TRUNCATE ... CASCADE` when deleting all rows without a `WHERE` clause).
    /// Note: PostgreSQL `TRUNCATE` does not report a deleted row count (`execute` returns `0`).
    pub fn cascade(mut self) -> Self {
        self.cascade = true;
        self
    }

    /// Adds a `WHERE` filter (combining multiple calls with `AND`).
    pub fn where_clause(mut self, filter: impl Into<Box<dyn FilterType<Backend>>>) -> Self {
        let f = filter.into();
        self.filter = Some(match self.filter {
            Some(existing) => Box::new(LogicalOperator::And(vec![existing, f])),
            None => f,
        });
        self
    }

    /// Alias for `.where_clause()`.
    pub fn filter(self, filter: impl Into<Box<dyn FilterType<Backend>>>) -> Self {
        self.where_clause(filter)
    }

    /// Enables soft delete using the default `deleted_at` timestamp column (`UPDATE ... SET "deleted_at" = NOW()`).
    pub fn soft_delete(mut self) -> Self {
        self.soft_delete_col = Some("deleted_at".to_string());
        self
    }

    /// Enables soft delete using a custom timestamp column name.
    pub fn soft_delete_column(mut self, column: impl Into<String>) -> Self {
        self.soft_delete_col = Some(column.into());
        self
    }

    /// Appends `RETURNING *`.
    pub fn returning_all(mut self) -> Self {
        self.returning = Some(vec!["*".to_string()]);
        self
    }

    /// Appends `RETURNING col1, col2, ...`.
    pub fn returning(mut self, cols: &[&str]) -> Self {
        self.returning = Some(cols.iter().map(|s| s.to_string()).collect());
        self
    }

    pub fn to_sql<Db: Database<Backend = Backend>>(
        &self,
        db: &Db,
    ) -> Result<QueryBuilder<Backend>, BeatrixError> {
        let open = db.backtick_open();
        let close = db.backtick_close();
        let tbl = self.table.table_name();
        let is_truncate = self.soft_delete_col.is_none() && self.cascade && self.filter.is_none();

        if is_truncate && self.returning.is_some() {
            return Err(BeatrixError::ValidationError(
                "TRUNCATE ... CASCADE does not support RETURNING in PostgreSQL".into(),
            ));
        }

        let mut qb = if let Some(col) = &self.soft_delete_col {
            QueryBuilder::new(format!(
                "UPDATE {}{}{} SET {}{}{} = NOW()",
                open, tbl, close, open, col, close
            ))
        } else if is_truncate {
            QueryBuilder::new(format!("TRUNCATE TABLE {}{}{} CASCADE", open, tbl, close))
        } else {
            QueryBuilder::new(format!("DELETE FROM {}{}{}", open, tbl, close))
        };

        if let Some(filter) = &self.filter {
            qb.push_sql(" WHERE ");
            filter.add_to_query(&mut qb);
        }

        if let Some(ret) = &self.returning {
            if ret.len() == 1 && ret[0] == "*" {
                qb.push_sql(" RETURNING *");
            } else {
                let rcols: Vec<String> = ret
                    .iter()
                    .map(|c| format!("{}{}{}", open, c, close))
                    .collect();
                qb.push_sql(&format!(" RETURNING {}", rcols.join(", ")));
            }
        }

        Ok(qb)
    }

    /// Executes the `DELETE` (or soft delete) statement and returns the affected row count.
    pub async fn execute<Db>(&self, db: &Db) -> Result<u64, BeatrixError>
    where
        Db: Database<Backend = Backend> + Sync,
    {
        let qb = self.to_sql(db)?;
        db.execute(&qb).await
    }

    /// Executes `DELETE ... RETURNING ...` and returns one deleted row.
    pub async fn fetch_one<A, Db>(&self, db: &Db) -> Result<A, BeatrixError>
    where
        A: Send + Unpin + for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>,
        Db: Database<Backend = Backend> + Sync,
    {
        let qb = self.to_sql(db)?;
        db.fetch_one::<A>(&qb).await
    }

    /// Executes `DELETE ... RETURNING ...` and returns all deleted rows.
    pub async fn fetch_all<A, Db>(&self, db: &Db) -> Result<Vec<A>, BeatrixError>
    where
        A: Send + Unpin + for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>,
        Db: Database<Backend = Backend> + Sync,
    {
        let qb = self.to_sql(db)?;
        db.fetch_all::<A>(&qb).await
    }
}
