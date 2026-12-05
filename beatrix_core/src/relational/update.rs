use super::{
    column::Column,
    data_type::bind::BindValue,
    db::Database,
    error::BeatrixError,
    filters::{FilterType, LogicalOperator},
    query::QueryBuilder,
    table::TableDetails,
};

/// Fluent `UPDATE` query builder supporting partial updates, `WHERE`, and `RETURNING`.
pub struct Update<T, Backend: sqlx::Database> {
    table: TableDetails,
    assignments: Vec<(String, Box<dyn BindValue<Backend>>)>,
    filter: Option<Box<dyn FilterType<Backend>>>,
    returning: Option<Vec<String>>,
    _marker: std::marker::PhantomData<T>,
}

impl<T: Send + Sync, Backend: sqlx::Database> Update<T, Backend> {
    pub fn new(table: TableDetails) -> Self {
        Self {
            table,
            assignments: Vec::new(),
            filter: None,
            returning: None,
            _marker: std::marker::PhantomData,
        }
    }

    /// Sets a column to a new value: `.set(User::name(), "John Doe".to_string())`.
    pub fn set<V>(mut self, col: Column<V>, value: V) -> Self
    where
        V: BindValue<Backend> + 'static,
    {
        self.assignments
            .push((col.column_name.to_string(), Box::new(value)));
        self
    }

    /// Conditionally sets a column only if `value` is `Some(...)` (partial update helper).
    pub fn set_if_some<V>(self, col: Column<V>, value: Option<V>) -> Self
    where
        V: BindValue<Backend> + 'static,
    {
        if let Some(v) = value {
            self.set(col, v)
        } else {
            self
        }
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

    /// Optimistic concurrency check: adds `WHERE col = expected` to prevent lost updates.
    pub fn version_check<V>(self, col: Column<V>, expected: V) -> Self
    where
        V: Clone + Send + Sync + 'static + for<'q> sqlx::Encode<'q, Backend> + sqlx::Type<Backend>,
    {
        self.where_clause(col.eq(expected))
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
        if self.assignments.is_empty() {
            return Err(BeatrixError::ValidationError(
                "UPDATE query requires at least one `.set(...)` assignment".into(),
            ));
        }

        let open = db.backtick_open();
        let close = db.backtick_close();
        let tbl = self.table.table_name();

        let mut qb = QueryBuilder::new(format!("UPDATE {}{}{} SET ", open, tbl, close));
        for (i, (col, val)) in self.assignments.iter().enumerate() {
            let prefix = if i > 0 { ", " } else { "" };
            qb.push_boxed(
                &format!("{}{}{}{} = ", prefix, open, col, close),
                Some(val.clone()),
            );
        }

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

    /// Executes the `UPDATE` statement and returns the affected row count.
    pub async fn execute<Db>(&self, db: &Db) -> Result<u64, BeatrixError>
    where
        Db: Database<Backend = Backend> + Sync,
    {
        let qb = self.to_sql(db)?;
        db.execute(&qb).await
    }

    /// Executes `UPDATE ... RETURNING ...` and returns one updated row.
    pub async fn fetch_one<A, Db>(&self, db: &Db) -> Result<A, BeatrixError>
    where
        A: Send + Unpin + for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>,
        Db: Database<Backend = Backend> + Sync,
    {
        let qb = self.to_sql(db)?;
        db.fetch_one::<A>(&qb).await
    }

    /// Executes `UPDATE ... RETURNING ...` and returns all updated rows.
    pub async fn fetch_all<A, Db>(&self, db: &Db) -> Result<Vec<A>, BeatrixError>
    where
        A: Send + Unpin + for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>,
        Db: Database<Backend = Backend> + Sync,
    {
        let qb = self.to_sql(db)?;
        db.fetch_all::<A>(&qb).await
    }
}
