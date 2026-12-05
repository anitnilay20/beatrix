use crate::relational::data_type::bind::BindValue;

type OptionalBoxedValue<DB> = Option<Box<dyn BindValue<DB>>>;

#[derive(Clone)]
pub struct QueryBuilder<DB: sqlx::Database> {
    query: String,
    filter: Vec<(String, OptionalBoxedValue<DB>)>,
}

impl<DB: sqlx::Database> QueryBuilder<DB> {
    pub fn new(query: String) -> Self {
        Self {
            query,
            filter: Vec::new(),
        }
    }

    pub fn push<T>(&mut self, sql: &str, value: Option<T>)
    where
        T: BindValue<DB> + 'static,
    {
        let boxed_val: Option<Box<dyn BindValue<DB>>> =
            value.map(|v| Box::new(v) as Box<dyn BindValue<DB>>);
        self.filter.push((sql.to_string(), boxed_val));
    }

    pub fn push_sql(&mut self, sql: &str) {
        self.filter.push((sql.to_string(), None));
    }

    pub fn push_boxed(&mut self, sql: &str, value: Option<Box<dyn BindValue<DB>>>) {
        self.filter.push((sql.to_string(), value));
    }

    pub fn append_query_builder(&mut self, other: &QueryBuilder<DB>) {
        if !other.query.is_empty() {
            self.filter.push((other.query.clone(), None));
        }
        for (sql, val) in &other.filter {
            self.filter.push((sql.clone(), val.clone()));
        }
    }

    pub fn query(&self) -> String {
        self.query.clone()
    }

    pub fn build(&self) -> &[(String, OptionalBoxedValue<DB>)] {
        &self.filter
    }

    /// Renders the SQL template with `$N` placeholders for inspection/debugging.
    pub fn debug_sql(&self) -> String {
        let mut out = self.query.clone();
        let mut param_idx = 1usize;
        for (sql, val) in &self.filter {
            out.push_str(sql);
            if val.is_some() {
                out.push_str(&format!("${}", param_idx));
                param_idx += 1;
            }
        }
        out
    }

    /// Materializes the query into a `$N`-parameterized SQL string and owned `DB::Arguments`
    /// for incremental streaming.
    pub fn to_sql_and_args(&self) -> (String, DB::Arguments<'static>)
    where
        DB::Arguments<'static>: Default,
    {
        let mut sql_out = self.query.clone();
        let mut args = DB::Arguments::<'static>::default();
        let mut param_idx = 1usize;
        for (fragment, val) in &self.filter {
            sql_out.push_str(fragment);
            if let Some(bindable) = val {
                sql_out.push_str(&format!("${}", param_idx));
                param_idx += 1;
                bindable.add_to_args(&mut args);
            }
        }
        (sql_out, args)
    }
}
