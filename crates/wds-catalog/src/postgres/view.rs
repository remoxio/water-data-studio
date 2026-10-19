//! PostgreSQL views and materialized views.

use super::table::{alter_grants, grant_list, literal, qualified};
use super::text;
use crate::Row;
use crate::postgres::ddl::{self, Quote};
use crate::table::Grant;

/// One row: the view's query, its options ("check_option=local, …"; "" for
/// none) and its comment. Takes the schema and the view's name.
pub const VIEW: &str = "\
select pg_catalog.pg_get_viewdef(c.oid, true),
  coalesce(pg_catalog.array_to_string(c.reloptions, ', '), ''),
  coalesce(pg_catalog.obj_description(c.oid, 'pg_class'), '')
from pg_catalog.pg_class c
where c.oid = pg_catalog.to_regclass(pg_catalog.quote_ident(?) || '.' || pg_catalog.quote_ident(?))";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ViewDef {
    pub schema: String,
    pub name: String,
    /// The whole CREATE OR REPLACE VIEW statement, as Alter View edits it.
    pub source: String,
    pub comment: String,
    pub grants: Vec<Grant>,
}

/// From the rows of VIEW and GRANTS; `None` when there is no such view.
pub fn view_def(
    schema: &str,
    name: &str,
    view: &[Row],
    grants: &[Row],
    quote: Quote,
) -> Option<ViewDef> {
    let row = view.first()?;
    Some(ViewDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        source: source(schema, name, &text(row, 1), &text(row, 0), quote),
        comment: text(row, 2),
        grants: grant_list(grants),
    })
}

/// CREATE OR REPLACE VIEW; the options go in WITH, CHECK OPTION included,
/// so replacing the view keeps them.
pub fn source(schema: &str, name: &str, options: &str, query: &str, quote: Quote) -> String {
    let with = if options.is_empty() {
        String::new()
    } else {
        format!(" WITH ({options})")
    };
    let query = query.trim_end().trim_end_matches(';').trim_end();
    format!(
        "CREATE OR REPLACE VIEW {}{with}\nAS\n{query}",
        qualified(schema, name, quote)
    )
}

/// The edited source first, under the old name it names; then the new
/// name, comment and grants.
pub fn alter_view(old: &ViewDef, new: &ViewDef, quote: Quote) -> Vec<String> {
    let mut statements = Vec::new();
    if new.source.trim() != old.source.trim() {
        statements.push(new.source.trim().to_owned());
    }
    let mut view = qualified(&old.schema, &old.name, quote);
    if new.name != old.name {
        statements.push(format!(
            "ALTER VIEW {view} RENAME TO {}",
            ddl::name(&new.name, quote)
        ));
        view = qualified(&old.schema, &new.name, quote);
    }
    if new.comment != old.comment {
        let comment = if new.comment.is_empty() {
            "NULL".to_owned()
        } else {
            literal(&new.comment)
        };
        statements.push(format!("COMMENT ON VIEW {view} IS {comment}"));
    }
    statements.extend(alter_grants(&view, &old.grants, &new.grants, quote));
    statements
}

pub fn drop_view(schema: &str, name: &str, materialized: bool, quote: Quote) -> String {
    let kind = if materialized {
        "MATERIALIZED VIEW"
    } else {
        "VIEW"
    };
    format!("DROP {kind} {}", qualified(schema, name, quote))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::Privilege;

    fn latest_levels() -> ViewDef {
        ViewDef {
            schema: "hydro".into(),
            name: "latest_levels".into(),
            source: source(
                "hydro",
                "latest_levels",
                "",
                " SELECT code\n   FROM stations;",
                Quote::Needed,
            ),
            ..Default::default()
        }
    }

    #[test]
    fn view_sources() {
        assert_eq!(
            latest_levels().source,
            "CREATE OR REPLACE VIEW hydro.latest_levels\nAS\n SELECT code\n   FROM stations"
        );
        assert_eq!(
            source(
                "hydro",
                "open",
                "check_option=local",
                "SELECT 1",
                Quote::Needed
            ),
            "CREATE OR REPLACE VIEW hydro.open WITH (check_option=local)\nAS\nSELECT 1"
        );
    }

    #[test]
    fn alters_views() {
        let old = latest_levels();
        assert!(alter_view(&old, &old, Quote::Needed).is_empty());
        let new = ViewDef {
            name: "levels_now".into(),
            source: format!("{}\n  WHERE code IS NOT NULL", old.source),
            comment: "Newest reading per station".into(),
            grants: vec![Grant {
                grantee: "analyst".into(),
                privileges: [(Privilege::Select, false)].into(),
            }],
            ..old.clone()
        };
        assert_eq!(
            alter_view(&old, &new, Quote::Needed),
            [
                new.source.as_str(),
                "ALTER VIEW hydro.latest_levels RENAME TO levels_now",
                "COMMENT ON VIEW hydro.levels_now IS 'Newest reading per station'",
                "GRANT SELECT ON hydro.levels_now TO analyst",
            ]
        );
        assert_eq!(
            drop_view("hydro", "levels_now", false, Quote::Needed),
            "DROP VIEW hydro.levels_now"
        );
    }
}
