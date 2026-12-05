use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Fields, Lit, Meta};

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

fn to_snake_case(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if ch.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

pub fn impl_postgres_enum(ast: &DeriveInput) -> TokenStream {
    let enum_name = &ast.ident;
    let pg_type_name = get_attr_string(&ast.attrs, "pg_type")
        .unwrap_or_else(|| to_snake_case(&enum_name.to_string()));
    let pg_array_name = format!("_{}", pg_type_name);

    let variants = match &ast.data {
        Data::Enum(data_enum) => &data_enum.variants,
        _ => {
            return syn::Error::new_spanned(
                enum_name,
                "PostgresEnum can only be derived for enums",
            )
            .to_compile_error();
        }
    };

    let mut encode_arms = Vec::new();
    let mut decode_arms = Vec::new();

    for variant in variants {
        if !matches!(variant.fields, Fields::Unit) {
            return syn::Error::new_spanned(variant, "PostgresEnum only supports unit variants")
                .to_compile_error();
        }
        let v_ident = &variant.ident;
        let v_str = get_attr_string(&variant.attrs, "pg_name")
            .unwrap_or_else(|| to_snake_case(&v_ident.to_string()));

        encode_arms.push(quote! {
            #enum_name::#v_ident => #v_str
        });
        decode_arms.push(quote! {
            #v_str => Ok(#enum_name::#v_ident)
        });
    }

    quote! {
        #[cfg(feature = "postgres")]
        impl beatrix_core::sqlx::Type<beatrix_core::sqlx::Postgres> for #enum_name {
            fn type_info() -> beatrix_core::sqlx::postgres::PgTypeInfo {
                beatrix_core::sqlx::postgres::PgTypeInfo::with_name(#pg_type_name)
            }
        }

        #[cfg(feature = "postgres")]
        impl beatrix_core::sqlx::postgres::PgHasArrayType for #enum_name {
            fn array_type_info() -> beatrix_core::sqlx::postgres::PgTypeInfo {
                beatrix_core::sqlx::postgres::PgTypeInfo::with_name(#pg_array_name)
            }
        }

        #[cfg(feature = "postgres")]
        impl<'q> beatrix_core::sqlx::Encode<'q, beatrix_core::sqlx::Postgres> for #enum_name {
            fn encode_by_ref(
                &self,
                buf: &mut beatrix_core::sqlx::postgres::PgArgumentBuffer,
            ) -> Result<beatrix_core::sqlx::encode::IsNull, beatrix_core::sqlx::error::BoxDynError> {
                let s: &str = match self {
                    #(#encode_arms),*
                };
                <&str as beatrix_core::sqlx::Encode<'q, beatrix_core::sqlx::Postgres>>::encode(s, buf)
            }
        }

        #[cfg(feature = "postgres")]
        impl<'r> beatrix_core::sqlx::Decode<'r, beatrix_core::sqlx::Postgres> for #enum_name {
            fn decode(
                value: beatrix_core::sqlx::postgres::PgValueRef<'r>,
            ) -> Result<Self, beatrix_core::sqlx::error::BoxDynError> {
                let s = <&str as beatrix_core::sqlx::Decode<'r, beatrix_core::sqlx::Postgres>>::decode(value)?;
                match s {
                    #(#decode_arms),*,
                    other => Err(format!("Unknown enum variant '{}' for {}", other, #pg_type_name).into()),
                }
            }
        }
    }
}
