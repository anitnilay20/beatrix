use crate::relational::db::postgres::Postgres;
use crate::relational::error::BeatrixError;

/// Builder for a single column definition inside `CREATE TABLE`.
#[derive(Debug, Clone)]
pub struct ColumnBuilder {
    name: String,
    sql_type: String,
    primary_key: bool,
    not_null: bool,
    unique: bool,
    default_expr: Option<String>,
    references: Option<(String, String)>,
    on_delete_cascade: bool,
}

impl ColumnBuilder {
    pub fn new(name: impl Into<String>, sql_type: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            sql_type: sql_type.into(),
            primary_key: false,
            not_null: false,
            unique: false,
            default_expr: None,
            references: None,
            on_delete_cascade: false,
        }
    }

    pub fn primary_key(&mut self) -> &mut Self {
        self.primary_key = true;
        self
    }

    pub fn not_null(&mut self) -> &mut Self {
        self.not_null = true;
        self
    }

    pub fn nullable(&mut self) -> &mut Self {
        self.not_null = false;
        self
    }

    pub fn unique(&mut self) -> &mut Self {
        self.unique = true;
        self
    }

    pub fn default_raw(&mut self, expr: impl Into<String>) -> &mut Self {
        self.default_expr = Some(expr.into());
        self
    }

    pub fn references(&mut self, table: impl Into<String>, column: impl Into<String>) -> &mut Self {
        self.references = Some((table.into(), column.into()));
        self
    }

    pub fn on_delete_cascade(&mut self) -> &mut Self {
        self.on_delete_cascade = true;
        self
    }

    pub fn to_sql(&self) -> String {
        let mut parts = vec![format!("\"{}\" {}", self.name, self.sql_type)];
        if self.primary_key {
            parts.push("PRIMARY KEY".to_string());
        }
        if self.not_null && !self.primary_key {
            parts.push("NOT NULL".to_string());
        }
        if self.unique && !self.primary_key {
            parts.push("UNIQUE".to_string());
        }
        if let Some(def) = &self.default_expr {
            parts.push(format!("DEFAULT {}", def));
        }
        if let Some((ref_tbl, ref_col)) = &self.references {
            let mut fk = format!("REFERENCES \"{}\"(\"{}\")", ref_tbl, ref_col);
            if self.on_delete_cascade {
                fk.push_str(" ON DELETE CASCADE");
            }
            parts.push(fk);
        }
        parts.join(" ")
    }
}

/// Builder for `CREATE TABLE` statements.
#[derive(Debug, Default)]
pub struct TableBuilder {
    columns: Vec<ColumnBuilder>,
}

impl TableBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn id(&mut self) -> &mut ColumnBuilder {
        let mut col = ColumnBuilder::new("id", "SERIAL");
        col.primary_key();
        self.columns.push(col);
        self.columns.last_mut().unwrap()
    }

    pub fn big_id(&mut self) -> &mut ColumnBuilder {
        let mut col = ColumnBuilder::new("id", "BIGSERIAL");
        col.primary_key();
        self.columns.push(col);
        self.columns.last_mut().unwrap()
    }

    pub fn uuid(&mut self, name: impl Into<String>) -> &mut ColumnBuilder {
        self.columns.push(ColumnBuilder::new(name, "UUID"));
        self.columns.last_mut().unwrap()
    }

    pub fn string(&mut self, name: impl Into<String>) -> &mut ColumnBuilder {
        let mut col = ColumnBuilder::new(name, "VARCHAR(255)");
        col.not_null();
        self.columns.push(col);
        self.columns.last_mut().unwrap()
    }

    pub fn text(&mut self, name: impl Into<String>) -> &mut ColumnBuilder {
        self.columns.push(ColumnBuilder::new(name, "TEXT"));
        self.columns.last_mut().unwrap()
    }

    pub fn integer(&mut self, name: impl Into<String>) -> &mut ColumnBuilder {
        self.columns.push(ColumnBuilder::new(name, "INTEGER"));
        self.columns.last_mut().unwrap()
    }

    pub fn bigint(&mut self, name: impl Into<String>) -> &mut ColumnBuilder {
        self.columns.push(ColumnBuilder::new(name, "BIGINT"));
        self.columns.last_mut().unwrap()
    }

    pub fn float(&mut self, name: impl Into<String>) -> &mut ColumnBuilder {
        self.columns
            .push(ColumnBuilder::new(name, "DOUBLE PRECISION"));
        self.columns.last_mut().unwrap()
    }

    pub fn boolean(&mut self, name: impl Into<String>) -> &mut ColumnBuilder {
        self.columns.push(ColumnBuilder::new(name, "BOOLEAN"));
        self.columns.last_mut().unwrap()
    }

    pub fn timestamp(&mut self, name: impl Into<String>) -> &mut ColumnBuilder {
        self.columns
            .push(ColumnBuilder::new(name, "TIMESTAMP WITHOUT TIME ZONE"));
        self.columns.last_mut().unwrap()
    }

    pub fn timestamptz(&mut self, name: impl Into<String>) -> &mut ColumnBuilder {
        self.columns
            .push(ColumnBuilder::new(name, "TIMESTAMP WITH TIME ZONE"));
        self.columns.last_mut().unwrap()
    }

    pub fn jsonb(&mut self, name: impl Into<String>) -> &mut ColumnBuilder {
        self.columns.push(ColumnBuilder::new(name, "JSONB"));
        self.columns.last_mut().unwrap()
    }

    pub fn timestamps(&mut self) {
        let mut created = ColumnBuilder::new("created_at", "TIMESTAMP WITH TIME ZONE");
        created.not_null().default_raw("NOW()");
        self.columns.push(created);
        let mut updated = ColumnBuilder::new("updated_at", "TIMESTAMP WITH TIME ZONE");
        updated.not_null().default_raw("NOW()");
        self.columns.push(updated);
    }

    pub fn custom(
        &mut self,
        name: impl Into<String>,
        sql_type: impl Into<String>,
    ) -> &mut ColumnBuilder {
        self.columns.push(ColumnBuilder::new(name, sql_type));
        self.columns.last_mut().unwrap()
    }

    pub fn build_create_sql(&self, table_name: &str) -> String {
        let cols: Vec<String> = self.columns.iter().map(|c| c.to_sql()).collect();
        format!(
            "CREATE TABLE \"{}\" (\n    {}\n);",
            table_name,
            cols.join(",\n    ")
        )
    }
}

/// Builder for `ALTER TABLE` statements.
#[derive(Debug, Default)]
pub struct AlterTableBuilder {
    up_stmts: Vec<String>,
    down_stmts: Vec<String>,
    irreversible: bool,
}

impl AlterTableBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_column(mut self, table: &str, col: ColumnBuilder) -> Self {
        let col_name = col.name.clone();
        self.up_stmts.push(format!(
            "ALTER TABLE \"{}\" ADD COLUMN {};",
            table,
            col.to_sql()
        ));
        self.down_stmts.push(format!(
            "ALTER TABLE \"{}\" DROP COLUMN IF EXISTS \"{}\";",
            table, col_name
        ));
        self
    }

    pub fn drop_column(mut self, table: &str, column_name: &str) -> Self {
        self.up_stmts.push(format!(
            "ALTER TABLE \"{}\" DROP COLUMN IF EXISTS \"{}\";",
            table, column_name
        ));
        self.irreversible = true;
        self
    }

    pub fn rename_column(mut self, table: &str, old_name: &str, new_name: &str) -> Self {
        self.up_stmts.push(format!(
            "ALTER TABLE \"{}\" RENAME COLUMN \"{}\" TO \"{}\";",
            table, old_name, new_name
        ));
        self.down_stmts.push(format!(
            "ALTER TABLE \"{}\" RENAME COLUMN \"{}\" TO \"{}\";",
            table, new_name, old_name
        ));
        self
    }

    pub fn alter_column_type(mut self, table: &str, column_name: &str, new_type: &str) -> Self {
        self.up_stmts.push(format!(
            "ALTER TABLE \"{}\" ALTER COLUMN \"{}\" TYPE {};",
            table, column_name, new_type
        ));
        self.irreversible = true;
        self
    }
}

/// Represents a versioned PostgreSQL schema migration with `up` and `down` SQL statements.
#[derive(Debug, Clone)]
pub struct Migration {
    pub version: i64,
    pub name: String,
    pub up_statements: Vec<String>,
    pub down_statements: Vec<String>,
    pub irreversible: bool,
}

impl Migration {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            version: 1,
            name: name.into(),
            up_statements: Vec::new(),
            down_statements: Vec::new(),
            irreversible: false,
        }
    }

    pub fn version(mut self, version: i64) -> Self {
        self.version = version;
        self
    }

    pub fn create_table<F>(mut self, table_name: &str, f: F) -> Self
    where
        F: FnOnce(&mut TableBuilder),
    {
        let mut tb = TableBuilder::new();
        f(&mut tb);
        self.up_statements.push(tb.build_create_sql(table_name));
        self.down_statements.insert(
            0,
            format!("DROP TABLE IF EXISTS \"{}\" CASCADE;", table_name),
        );
        self
    }

    /// Generates a `CREATE TABLE` migration from a `Table` model's columns.
    /// Note: Because `Table::columns()` does not carry SQL type metadata, `id` is mapped to
    /// `SERIAL` and all other columns are mapped to `TEXT`. Use `create_table` for explicit types.
    pub fn create_table_for<T: crate::relational::table::Table>(self) -> Self {
        let details = T::table_details();
        let table_name = details.table_name();
        let cols = T::columns();
        self.create_table(&table_name, |tb| {
            for col in cols {
                if col.column_name() == "id" {
                    tb.id();
                } else {
                    tb.custom(col.column_name(), "TEXT");
                }
            }
        })
    }

    pub fn alter_table<F>(mut self, table_name: &str, f: F) -> Self
    where
        F: FnOnce(AlterTableBuilder, &str) -> AlterTableBuilder,
    {
        let ab = f(AlterTableBuilder::new(), table_name);
        if ab.irreversible {
            self.irreversible = true;
        }
        self.up_statements.extend(ab.up_stmts);
        for d in ab.down_stmts {
            self.down_statements.insert(0, d);
        }
        self
    }

    pub fn drop_table(mut self, table_name: &str) -> Self {
        self.up_statements
            .push(format!("DROP TABLE IF EXISTS \"{}\" CASCADE;", table_name));
        self.irreversible = true;
        self
    }

    pub fn raw_sql(mut self, sql: impl Into<String>) -> Self {
        self.up_statements.push(sql.into());
        self
    }

    pub fn raw_down_sql(mut self, sql: impl Into<String>) -> Self {
        self.down_statements.push(sql.into());
        self.irreversible = false;
        self
    }

    pub fn up_sql(&self) -> String {
        self.up_statements.join("\n")
    }

    pub fn down_sql(&self) -> String {
        self.down_statements.join("\n")
    }

    /// Executes the `up` migration statements directly against `Postgres`.
    pub async fn run(&self, db: &Postgres) -> Result<(), BeatrixError> {
        let sql = self.up_sql();
        if !sql.trim().is_empty() {
            db.execute_raw(&sql).await?;
        }
        Ok(())
    }

    /// Executes the `down` migration statements directly against `Postgres`.
    pub async fn rollback(&self, db: &Postgres) -> Result<(), BeatrixError> {
        let sql = self.down_sql();
        if !sql.trim().is_empty() {
            db.execute_raw(&sql).await?;
        }
        Ok(())
    }
}
