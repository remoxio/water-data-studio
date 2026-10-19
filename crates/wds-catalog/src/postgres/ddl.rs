//! DDL statements for PostgreSQL objects.

#[derive(Clone, Copy, PartialEq)]
pub enum Quote {
    /// Only names that would not read back unchanged.
    Needed,
    Always,
}

pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub fn ident(name: &str) -> String {
    let mut chars = name.chars();
    let bare = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '$')
        && !RESERVED.contains(&name);
    if bare {
        name.to_owned()
    } else {
        quote_ident(name)
    }
}

/// Reserved keywords, also those allowed only as function or type names.
const RESERVED: &[&str] = &[
    "all",
    "analyse",
    "analyze",
    "and",
    "any",
    "array",
    "as",
    "asc",
    "asymmetric",
    "authorization",
    "binary",
    "both",
    "case",
    "cast",
    "check",
    "collate",
    "collation",
    "column",
    "concurrently",
    "constraint",
    "create",
    "cross",
    "current_catalog",
    "current_date",
    "current_role",
    "current_schema",
    "current_time",
    "current_timestamp",
    "current_user",
    "default",
    "deferrable",
    "desc",
    "distinct",
    "do",
    "else",
    "end",
    "except",
    "false",
    "fetch",
    "for",
    "foreign",
    "freeze",
    "from",
    "full",
    "grant",
    "group",
    "having",
    "ilike",
    "in",
    "initially",
    "inner",
    "intersect",
    "into",
    "is",
    "isnull",
    "join",
    "lateral",
    "leading",
    "left",
    "like",
    "limit",
    "localtime",
    "localtimestamp",
    "natural",
    "not",
    "notnull",
    "null",
    "offset",
    "on",
    "only",
    "or",
    "order",
    "outer",
    "overlaps",
    "placing",
    "primary",
    "references",
    "returning",
    "right",
    "select",
    "session_user",
    "similar",
    "some",
    "symmetric",
    "system_user",
    "table",
    "tablesample",
    "then",
    "to",
    "trailing",
    "true",
    "union",
    "unique",
    "user",
    "using",
    "variadic",
    "verbose",
    "when",
    "where",
    "window",
    "with",
];

pub fn name(name: &str, quote: Quote) -> String {
    match quote {
        Quote::Needed => ident(name),
        Quote::Always => quote_ident(name),
    }
}

/// `template` and `tablespace` are left out when empty.
pub fn create_database(database: &str, template: &str, tablespace: &str, quote: Quote) -> String {
    let mut sql = format!("CREATE DATABASE {}", name(database, quote));
    if !template.is_empty() {
        sql.push_str(&format!(" TEMPLATE {}", name(template, quote)));
    }
    if !tablespace.is_empty() {
        sql.push_str(&format!(" TABLESPACE {}", name(tablespace, quote)));
    }
    sql
}

pub fn drop_database(database: &str, quote: Quote) -> String {
    format!("DROP DATABASE {}", name(database, quote))
}

pub fn create_schema(schema: &str, quote: Quote) -> String {
    format!("CREATE SCHEMA {}", name(schema, quote))
}

pub fn drop_schema(schema: &str, quote: Quote) -> String {
    format!("DROP SCHEMA {} RESTRICT", name(schema, quote))
}

/// `schema` is left out when `None`.
pub fn select_top(schema: Option<&str>, table: &str, rows: usize, quote: Quote) -> String {
    let table = match schema {
        Some(schema) => format!("{}.{}", name(schema, quote), name(table, quote)),
        None => name(table, quote),
    };
    format!("SELECT * FROM {table} LIMIT {rows}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_quoted_only_when_needed() {
        assert_eq!(ident("hydro"), "hydro");
        assert_eq!(ident("_tmp$1"), "_tmp$1");
        assert_eq!(ident("Hydro"), "\"Hydro\"");
        assert_eq!(ident("1st"), "\"1st\"");
        assert_eq!(ident("user"), "\"user\"");
        assert_eq!(ident("vízállás"), "\"vízállás\"");
        assert_eq!(ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(ident(""), "\"\"");
    }

    #[test]
    fn schema_statements() {
        assert_eq!(
            create_schema("sample", Quote::Always),
            "CREATE SCHEMA \"sample\""
        );
        assert_eq!(
            create_schema("x\"y", Quote::Always),
            "CREATE SCHEMA \"x\"\"y\""
        );
        assert_eq!(create_schema("hydro", Quote::Needed), "CREATE SCHEMA hydro");
        assert_eq!(
            drop_schema("hydro", Quote::Needed),
            "DROP SCHEMA hydro RESTRICT"
        );
        assert_eq!(
            drop_schema("Sample", Quote::Needed),
            "DROP SCHEMA \"Sample\" RESTRICT"
        );
    }

    #[test]
    fn database_statements() {
        assert_eq!(
            create_database("river_data", "template0", "", Quote::Needed),
            "CREATE DATABASE river_data TEMPLATE template0"
        );
        assert_eq!(
            create_database("Rivers", "", "fast", Quote::Needed),
            "CREATE DATABASE \"Rivers\" TABLESPACE fast"
        );
        assert_eq!(
            drop_database("river_data", Quote::Needed),
            "DROP DATABASE river_data"
        );
    }

    #[test]
    fn select_top_rows() {
        assert_eq!(
            select_top(Some("hydro"), "alerts", 1000, Quote::Needed),
            "SELECT * FROM hydro.alerts LIMIT 1000"
        );
        assert_eq!(
            select_top(None, "Alerts", 10, Quote::Needed),
            "SELECT * FROM \"Alerts\" LIMIT 10"
        );
    }
}
