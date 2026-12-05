//! Procedural derive macros for Beatrix models and PostgreSQL enum types.

extern crate proc_macro;
use proc_macro::TokenStream;
use syn::{parse_macro_input, DeriveInput};

#[cfg(feature = "postgres")]
mod relational;
#[cfg(feature = "postgres")]
mod types;

/// Derives `Table`, `FromRow`, `Insertable`, and typed column accessors for a struct.
///
/// Supported attributes:
/// - `#[table_name = "..."]` on the struct to override the snake_case table name.
/// - `#[name = "..."]` on a field to override the column name.
/// - `#[auto_increment]` or `#[skip_insert]` on a field to omit it from `INSERT` statements.
#[cfg(feature = "postgres")]
#[proc_macro_derive(
    RelationalModel,
    attributes(table_name, name, auto_increment, skip_insert)
)]
pub fn derive_relational_model(input: TokenStream) -> TokenStream {
    relational::impl_relational_model(&parse_macro_input!(input as DeriveInput)).into()
}

/// Derives `sqlx::Type`, `PgHasArrayType`, `Encode`, and `Decode` for a unit-variant Rust enum
/// mapped to a PostgreSQL `ENUM` type.
///
/// Supported attributes:
/// - `#[pg_type = "..."]` on the enum to specify the PostgreSQL enum type name.
/// - `#[pg_name = "..."]` on a variant to override its snake_case PostgreSQL label.
#[cfg(feature = "postgres")]
#[proc_macro_derive(PostgresEnum, attributes(pg_type, pg_name))]
pub fn derive_postgres_enum(input: TokenStream) -> TokenStream {
    types::impl_postgres_enum(&parse_macro_input!(input as DeriveInput)).into()
}
