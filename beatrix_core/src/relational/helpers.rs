pub(crate) fn format_name(name: &str) -> String {
    let mut new_name: String = "".into();

    for (index, char) in name.chars().enumerate() {
        if char.is_uppercase() {
            if index == 0 {
                new_name.push(char.to_ascii_lowercase());
            } else {
                new_name.push_str(&format!("_{}", char.to_ascii_lowercase()));
            }
        } else {
            new_name.push(char);
        }
    }

    new_name
}

/// Escapes embedded double quotes in SQL identifiers by doubling them.
pub(crate) fn escape_ident(ident: &str) -> String {
    ident.replace('"', "\"\"")
}

/// Escapes `%`, `_`, and `\` in literal strings before wrapping with `LIKE` wildcards.
pub(crate) fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}
