use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Field, Fields, Lit, Meta};

// --- 1. Helper Functions (Compile-Time Only) ---

/// Extracts a string value from a named attribute (e.g., #[name = "foo"])
fn get_attr_string(attrs: &[syn::Attribute], attr_ident: &str) -> Option<String> {
    attrs.iter().find_map(|attr| {
        if attr.path().is_ident(attr_ident) {
            if let Meta::NameValue(nv) = &attr.meta {
                if let syn::Expr::Lit(expr_lit) = &nv.value {
                    if let Lit::Str(lit_str) = &expr_lit.lit {
                        return Some(lit_str.value());
                    }
                }
            }
        }
        None
    })
}

/// Grabs all named fields from the struct
fn get_struct_fields(ast: &DeriveInput) -> Vec<&Field> {
    if let Data::Struct(data) = &ast.data {
        if let Fields::Named(fields) = &data.fields {
            return fields.named.iter().collect();
        }
    }
    vec![]
}

fn get_table_name(ast: &DeriveInput) -> String {
    get_attr_string(&ast.attrs, "table_name").unwrap_or_else(|| ast.ident.to_string())
}

// --- 2. Code Generators ---

/// Generates the individual `pub fn id() -> Column<i32>` methods
fn gen_field_methods(ast: &DeriveInput, table_name: &str) -> TokenStream {
    let fields = get_struct_fields(ast);

    let field_fns = fields.into_iter().filter_map(|field| {
        let ident = field.ident.as_ref()?;
        let field_type = &field.ty;

        // Use custom name or fallback to the struct field's name
        let col_name = get_attr_string(&field.attrs, "name").unwrap_or_else(|| ident.to_string());

        // We use quote! to generate hardcoded string literals (&'static str)
        Some(quote! {
            pub fn #ident() -> beatrix_core::relational::column::Column<#field_type> {
                beatrix_core::relational::column::Column::new(#table_name, #col_name, None)
            }
        })
    });

    quote! { #(#field_fns)* }
}

/// Generates the `fn columns()` method for the Table trait
fn gen_trait_columns_method(ast: &DeriveInput) -> TokenStream {
    let fields = get_struct_fields(ast);

    let col_instantiations = fields.into_iter().filter_map(|field| {
        let ident = field.ident.as_ref()?;
        // We reuse the generated field methods (e.g., Self::id()) to build the array
        Some(quote! {
            Box::new(Self::#ident()) as Box<dyn beatrix_core::relational::column::ColumnType>
        })
    });

    quote! {
        fn columns() -> Vec<Box<dyn beatrix_core::relational::column::ColumnType>> {
            vec![
                #(#col_instantiations),*
            ]
        }
    }
}

fn gen_from_row_impl(ast: &DeriveInput) -> TokenStream {
    let struct_name = &ast.ident;
    let (impl_generics, ty_generics, where_clause) = ast.generics.split_for_impl();
    let fields = get_struct_fields(ast);

    let field_extracts = fields.into_iter().filter_map(|field| {
        let field_ident = field.ident.as_ref()?;
        let col_name =
            get_attr_string(&field.attrs, "name").unwrap_or_else(|| field_ident.to_string());

        Some(quote! {
            #field_ident: row.try_get(#col_name)?
        })
    });

    quote! {
        impl #impl_generics beatrix_core::sqlx::FromRow<'_, beatrix_core::sqlx::postgres::PgRow> for #struct_name #ty_generics #where_clause {
            fn from_row(row: &'_ beatrix_core::sqlx::postgres::PgRow) -> Result<Self, beatrix_core::sqlx::Error> {
                use beatrix_core::sqlx::Row;
                Ok(Self {
                    #(#field_extracts),*
                })
            }
        }
    }
}

fn has_attr(attrs: &[syn::Attribute], attr_ident: &str) -> bool {
    attrs.iter().any(|attr| attr.path().is_ident(attr_ident))
}

fn gen_insertable_impl(ast: &DeriveInput) -> TokenStream {
    let struct_name = &ast.ident;
    let (impl_generics, ty_generics, where_clause) = ast.generics.split_for_impl();
    let fields = get_struct_fields(ast);

    let insert_fields: Vec<&Field> = fields
        .into_iter()
        .filter(|f| !has_attr(&f.attrs, "auto_increment") && !has_attr(&f.attrs, "skip_insert"))
        .collect();

    let col_names = insert_fields.iter().filter_map(|f| {
        let ident = f.ident.as_ref()?;
        let col_name = get_attr_string(&f.attrs, "name").unwrap_or_else(|| ident.to_string());
        Some(quote! { #col_name })
    });

    let bind_stmts = insert_fields.iter().filter_map(|f| {
        let ident = f.ident.as_ref()?;
        Some(quote! {
            qb.push("", Some(self.#ident.clone()));
        })
    });

    quote! {
        impl #impl_generics beatrix_core::relational::insert::Insertable<beatrix_core::sqlx::Postgres> for #struct_name #ty_generics #where_clause {
            fn insert_columns() -> Vec<&'static str> {
                vec![#(#col_names),*]
            }

            fn bind_insert_values(
                &self,
                qb: &mut beatrix_core::relational::query::QueryBuilder<beatrix_core::sqlx::Postgres>,
            ) {
                #(#bind_stmts)*
            }
        }
    }
}

// --- 3. The Main Macro Entry Point ---

pub fn impl_relational_model(ast: &DeriveInput) -> TokenStream {
    let struct_name = &ast.ident;
    let (impl_generics, ty_generics, where_clause) = ast.generics.split_for_impl();
    let table_name = get_table_name(ast);

    let field_methods = gen_field_methods(ast, &table_name);
    let trait_columns_method = gen_trait_columns_method(ast);
    let from_row_impl = gen_from_row_impl(ast);
    let insertable_impl = gen_insertable_impl(ast);

    quote! {
        impl #impl_generics beatrix_core::relational::table::Table for #struct_name #ty_generics #where_clause {
            fn table_details() -> beatrix_core::relational::table::TableDetails {
                beatrix_core::relational::table::TableDetails {
                    name: #table_name.to_string(),
                    alias: None,
                }
            }

            // Insert the generated columns() function here
            #trait_columns_method

            fn select<DB: beatrix_core::sqlx::Database>() -> beatrix_core::relational::select::Select<Self, DB>
            where
                Self: Sized,
            {
                <beatrix_core::relational::select::Select<Self, DB> as beatrix_core::relational::select::SelectType<DB>>::new(
                    <Self as beatrix_core::relational::table::Table>::columns(),
                    vec![<Self as beatrix_core::relational::table::Table>::table_details()],
                )
            }
        }

        impl #impl_generics #struct_name #ty_generics #where_clause {
            // Insert the generated pub fn id(), pub fn name() here
            #field_methods
        }

        #from_row_impl
        #insertable_impl
    }
}

#[cfg(test)]
mod tests {
    use super::*; // Import your impl_relational_model function
    use syn::parse_str;

    #[test]
    fn test_macro_expansion() {
        // 1. Define the input code exactly as a user would write it
        let input_code = r#"
            #[table_name = "users"]
            struct UserInsert {
                id: i32,
                #[name = "custom_name"]
                name: String,
            }
        "#;

        // 2. Parse the string into a syn::DeriveInput AST
        let ast = parse_str::<DeriveInput>(input_code).expect("Failed to parse input");

        // 3. Run your generator function
        let expanded_tokens = impl_relational_model(&ast);

        // 4. Convert the generated TokenStream back to a string
        let expanded_string = expanded_tokens.to_string();

        // Print it to the console so you can inspect it visually
        // Run with: cargo test -- --nocapture
        println!("=== GENERATED CODE ===");
        println!("{}", expanded_string);
        println!("======================");

        let output = expanded_string.clone();
        assert!(
            output.contains("Select")
                && output.contains("Insertable")
                && output.contains("FromRow"),
            "Generated output should contain Select, Insertable, and FromRow"
        );
        assert!(expanded_string.contains(r#"name : "users" . to_string ()"#));
    }
}
