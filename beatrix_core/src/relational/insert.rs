use super::{
    column::Column, data_type::bind::BindValue, db::Database, error::BeatrixError,
    query::QueryBuilder, table::TableDetails,
};

/// Trait implemented by `#[derive(RelationalModel)]` for structs that can be inserted.
pub trait Insertable<DB: sqlx::Database>: Send + Sync {
    fn insert_columns() -> Vec<&'static str>;
    fn bind_insert_values(&self, qb: &mut QueryBuilder<DB>);
}

#[derive(Debug, Clone)]
pub enum OnConflict {
    DoNothing,
    DoUpdate {
        target_columns: Vec<String>,
        update_columns: Vec<String>,
    },
}

/// Fluent `INSERT INTO` query builder supporting single, batch, upsert, and `RETURNING`.
pub struct Insert<T, Backend: sqlx::Database> {
    table: TableDetails,
    columns: Vec<String>,
    rows: Vec<Vec<Box<dyn BindValue<Backend>>>>,
    on_conflict: Option<OnConflict>,
    returning: Option<Vec<String>>,
    _marker: std::marker::PhantomData<T>,
}

impl<T: Send + Sync, Backend: sqlx::Database> Insert<T, Backend> {
    pub fn new(table: TableDetails) -> Self {
        Self {
            table,
            columns: Vec::new(),
            rows: Vec::new(),
            on_conflict: None,
            returning: None,
            _marker: std::marker::PhantomData,
        }
    }

    /// Inserts a single model struct.
    pub fn values(mut self, model: T) -> Self
    where
        T: Insertable<Backend>,
    {
        if self.columns.is_empty() {
            self.columns = T::insert_columns()
                .into_iter()
                .map(|s| s.to_string())
                .collect();
        }
        let mut temp_qb = QueryBuilder::new(String::new());
        model.bind_insert_values(&mut temp_qb);
        let row_vals: Vec<Box<dyn BindValue<Backend>>> = temp_qb
            .build()
            .iter()
            .filter_map(|(_, v)| v.clone())
            .collect();
        self.rows.push(row_vals);
        self
    }

    /// Inserts multiple model structs in a single batch `INSERT` statement.
    pub fn values_many(mut self, models: Vec<T>) -> Self
    where
        T: Insertable<Backend>,
    {
        for m in models {
            self = self.values(m);
        }
        self
    }

    /// Sets an individual column/value pair for the first row (manual insert builder).
    pub fn value<V>(mut self, col: Column<V>, val: V) -> Self
    where
        V: BindValue<Backend> + 'static,
    {
        self.columns.push(col.column_name.to_string());
        if self.rows.is_empty() {
            self.rows.push(Vec::new());
        }
        self.rows[0].push(Box::new(val));
        self
    }

    /// Appends `ON CONFLICT DO NOTHING`.
    pub fn on_conflict_do_nothing(mut self) -> Self {
        self.on_conflict = Some(OnConflict::DoNothing);
        self
    }

    /// Appends `ON CONFLICT (targets) DO UPDATE SET col = EXCLUDED.col, ...`.
    pub fn on_conflict_do_update(
        mut self,
        target_columns: &[&str],
        update_columns: &[&str],
    ) -> Self {
        self.on_conflict = Some(OnConflict::DoUpdate {
            target_columns: target_columns.iter().map(|s| s.to_string()).collect(),
            update_columns: update_columns.iter().map(|s| s.to_string()).collect(),
        });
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
        if self.columns.is_empty() || self.rows.is_empty() {
            return Err(BeatrixError::ValidationError(
                "INSERT query requires at least one column and one row".into(),
            ));
        }
        if self.rows.iter().any(|r| r.len() != self.columns.len()) {
            return Err(BeatrixError::ValidationError(
                "INSERT row length does not match column count".into(),
            ));
        }

        let open = db.backtick_open();
        let close = db.backtick_close();
        let cols_sql: Vec<String> = self
            .columns
            .iter()
            .map(|c| format!("{}{}{}", open, c, close))
            .collect();

        let mut qb = QueryBuilder::new(format!(
            "INSERT INTO {}{}{} ({}) VALUES ",
            open,
            self.table.table_name(),
            close,
            cols_sql.join(", ")
        ));

        for (r_idx, row) in self.rows.iter().enumerate() {
            if r_idx > 0 {
                qb.push_sql(", ");
            }
            qb.push_sql("(");
            for (c_idx, val) in row.iter().enumerate() {
                if c_idx > 0 {
                    qb.push_sql(", ");
                }
                // Push raw boxed value
                qb.push_boxed("", Some(val.clone()));
            }
            qb.push_sql(")");
        }

        if let Some(conflict) = &self.on_conflict {
            match conflict {
                OnConflict::DoNothing => qb.push_sql(" ON CONFLICT DO NOTHING"),
                OnConflict::DoUpdate {
                    target_columns,
                    update_columns,
                } => {
                    let targets: Vec<String> = target_columns
                        .iter()
                        .map(|c| format!("{}{}{}", open, c, close))
                        .collect();
                    let updates: Vec<String> = update_columns
                        .iter()
                        .map(|c| {
                            format!("{}{}{} = EXCLUDED.{}{}{}", open, c, close, open, c, close)
                        })
                        .collect();
                    qb.push_sql(&format!(
                        " ON CONFLICT ({}) DO UPDATE SET {}",
                        targets.join(", "),
                        updates.join(", ")
                    ));
                }
            }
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

    /// Executes the `INSERT` statement and returns the number of affected rows.
    pub async fn execute<Db>(&self, db: &Db) -> Result<u64, BeatrixError>
    where
        Db: Database<Backend = Backend> + Sync,
    {
        let qb = self.to_sql(db)?;
        db.execute(&qb).await
    }

    /// Executes the `INSERT ... RETURNING ...` statement and returns the inserted row.
    pub async fn fetch_one<A, Db>(&self, db: &Db) -> Result<A, BeatrixError>
    where
        A: Send + Unpin + for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>,
        Db: Database<Backend = Backend> + Sync,
    {
        let qb = self.to_sql(db)?;
        db.fetch_one::<A>(&qb).await
    }

    /// Executes the `INSERT ... RETURNING ...` statement and returns all inserted rows.
    pub async fn fetch_all<A, Db>(&self, db: &Db) -> Result<Vec<A>, BeatrixError>
    where
        A: Send + Unpin + for<'r> sqlx::FromRow<'r, <Backend as sqlx::Database>::Row>,
        Db: Database<Backend = Backend> + Sync,
    {
        let qb = self.to_sql(db)?;
        db.fetch_all::<A>(&qb).await
    }
}
