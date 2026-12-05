use beatrix_macro::RelationalModel;
#[table_name = "user"]
struct UserInsert {
    id: i32,
    #[name = "custom_name"]
    name: String,
}
impl beatrix_core::relational::table::Table for UserInsert {
    fn table_details() -> beatrix_core::relational::table::TableDetails {
        beatrix_core::relational::table::TableDetails {
            name: "user".to_string(),
            alias: None,
        }
    }
    fn columns() -> Vec<Box<dyn beatrix_core::relational::column::ColumnType>> {
        <[_]>::into_vec(::alloc::boxed::box_new([
            Box::new(Self::id()) as Box<dyn beatrix_core::relational::column::ColumnType>,
            Box::new(Self::name()) as Box<dyn beatrix_core::relational::column::ColumnType>,
        ]))
    }
    fn select<DB: beatrix_core::sqlx::Database>() -> beatrix_core::relational::select::Select<Self, DB>
    where
        Self: Sized,
    {
        <beatrix_core::relational::select::Select<Self, DB> as beatrix_core::relational::select::SelectType<DB>>::new(
            <Self as beatrix_core::relational::table::Table>::columns(),
            <[_]>::into_vec(::alloc::boxed::box_new([
                <Self as beatrix_core::relational::table::Table>::table_details(),
            ])),
        )
    }
}
impl UserInsert {
    pub fn id() -> beatrix_core::relational::column::Column<i32> {
        beatrix_core::relational::column::Column::new("user", "id", None)
    }
    pub fn name() -> beatrix_core::relational::column::Column<String> {
        beatrix_core::relational::column::Column::new("user", "custom_name", None)
    }
}
impl beatrix_core::sqlx::FromRow<'_, beatrix_core::sqlx::postgres::PgRow> for UserInsert {
    fn from_row(
        row: &'_ beatrix_core::sqlx::postgres::PgRow,
    ) -> Result<Self, beatrix_core::sqlx::Error> {
        use beatrix_core::sqlx::Row;
        Ok(Self {
            id: row.try_get("id")?,
            name: row.try_get("custom_name")?,
        })
    }
}
impl beatrix_core::relational::insert::Insertable<beatrix_core::sqlx::Postgres> for UserInsert {
    fn insert_columns() -> Vec<&'static str> {
        vec!["id", "custom_name"]
    }
    fn bind_insert_values(
        &self,
        qb: &mut beatrix_core::relational::query::QueryBuilder<beatrix_core::sqlx::Postgres>,
    ) {
        qb.push("", Some(self.id.clone()));
        qb.push("", Some(self.name.clone()));
    }
}
fn main() {}
