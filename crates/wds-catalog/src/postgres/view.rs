//! PostgreSQL views and materialized views.

use super::table::{alter_grants, grant_list, literal, qualified};
use super::text;
use crate::Row;
use crate::postgres::ddl::{self, Quote};
use crate::table::Grant;

/// Takes the schema and the view's name.
pub const VIEW: &str = "\
select pg_catalog.pg_get_viewdef(c.oid, true),
  coalesce(pg_catalog.array_to_string(c.reloptions, ', '), ''),
  coalesce(pg_catalog.obj_description(c.oid, 'pg_class'), ''),
  case when c.relkind = 'm' then '1' else '0' end,
  coalesce(t.spcname, ''),
  case when c.relispopulated then '1' else '0' end,
  pg_catalog.pg_get_userbyid(c.relowner)
from pg_catalog.pg_class c
left join pg_catalog.pg_tablespace t on t.oid = c.reltablespace
where c.oid = pg_catalog.to_regclass(pg_catalog.quote_ident(?) || '.' || pg_catalog.quote_ident(?))";

/// Takes the schema and the view's name.
pub const INDEXES: &str = "\
select pg_catalog.pg_get_indexdef(i.indexrelid)
from pg_catalog.pg_index i
where i.indrelid = pg_catalog.to_regclass(pg_catalog.quote_ident(?) || '.' || pg_catalog.quote_ident(?))
order by i.indexrelid";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ViewDef {
    pub schema: String,
    pub name: String,
    pub materialized: bool,
    /// The whole CREATE statement, as Alter edits it.
    pub source: String,
    pub comment: String,
    pub grants: Vec<Grant>,
    /// Materialized: restored when Alter re-creates it.
    pub owner: String,
    pub indexes: Vec<String>,
}

impl ViewDef {
    fn kind(&self) -> &'static str {
        if self.materialized {
            "MATERIALIZED VIEW"
        } else {
            "VIEW"
        }
    }
}

/// From the rows of VIEW, GRANTS and INDEXES; `None` when there is no
/// such view.
pub fn view_def(
    schema: &str,
    name: &str,
    view: &[Row],
    grants: &[Row],
    indexes: &[Row],
    quote: Quote,
) -> Option<ViewDef> {
    let row = view.first()?;
    let materialized = text(row, 3) == "1";
    let source = if materialized {
        let populated = text(row, 5) == "1";
        materialized_source(
            schema,
            name,
            &text(row, 1),
            &text(row, 4),
            &text(row, 0),
            populated,
            quote,
        )
    } else {
        source(schema, name, &text(row, 1), &text(row, 0), quote)
    };
    Some(ViewDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        materialized,
        source,
        comment: text(row, 2),
        grants: grant_list(grants),
        owner: text(row, 6),
        indexes: indexes.iter().map(|row| text(row, 0)).collect(),
    })
}

/// CREATE OR REPLACE VIEW; the options go in WITH, CHECK OPTION included,
/// so replacing the view keeps them.
pub fn source(schema: &str, name: &str, options: &str, query: &str, quote: Quote) -> String {
    format!(
        "CREATE OR REPLACE VIEW {}{}\nAS\n{}",
        qualified(schema, name, quote),
        with(options),
        trimmed(query)
    )
}

fn materialized_source(
    schema: &str,
    name: &str,
    options: &str,
    tablespace: &str,
    query: &str,
    populated: bool,
    quote: Quote,
) -> String {
    let tablespace = if tablespace.is_empty() {
        String::new()
    } else {
        format!(" TABLESPACE {}", ddl::name(tablespace, quote))
    };
    format!(
        "CREATE MATERIALIZED VIEW {}{}{tablespace}\nAS\n{}\nWITH {}DATA",
        qualified(schema, name, quote),
        with(options),
        trimmed(query),
        if populated { "" } else { "NO " }
    )
}

fn with(options: &str) -> String {
    if options.is_empty() {
        String::new()
    } else {
        format!(" WITH ({options})")
    }
}

fn trimmed(query: &str) -> &str {
    query.trim_end().trim_end_matches(';').trim_end()
}

/// A materialized view cannot be replaced: a new source drops and creates
/// it again, then restores its indexes, owner, comment and grants.
pub fn alter_view(old: &ViewDef, new: &ViewDef, quote: Quote) -> Vec<String> {
    let kind = old.kind();
    let mut statements = Vec::new();
    let mut view = qualified(&old.schema, &old.name, quote);
    let recreated = old.materialized && new.source.trim() != old.source.trim();
    if recreated {
        statements.push(format!("DROP {kind} {view}"));
    }
    if new.source.trim() != old.source.trim() {
        statements.push(new.source.trim().to_owned());
    }
    if recreated {
        statements.extend(old.indexes.iter().cloned());
        if !old.owner.is_empty() {
            statements.push(format!(
                "ALTER {kind} {view} OWNER TO {}",
                ddl::name(&old.owner, quote)
            ));
        }
    }
    if new.name != old.name {
        statements.push(format!(
            "ALTER {kind} {view} RENAME TO {}",
            ddl::name(&new.name, quote)
        ));
        view = qualified(&old.schema, &new.name, quote);
    }
    if new.comment != old.comment || (recreated && !new.comment.is_empty()) {
        let comment = if new.comment.is_empty() {
            "NULL".to_owned()
        } else {
            literal(&new.comment)
        };
        statements.push(format!("COMMENT ON {kind} {view} IS {comment}"));
    }
    let before = if recreated { &[][..] } else { &old.grants };
    statements.extend(alter_grants(&view, before, &new.grants, quote));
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

    #[test]
    fn recreates_materialized_views() {
        let old = ViewDef {
            schema: "hydro".into(),
            name: "daily".into(),
            materialized: true,
            source: materialized_source(
                "hydro",
                "daily",
                "",
                "fast",
                "SELECT 1 AS a;",
                true,
                Quote::Needed,
            ),
            comment: "Per day".into(),
            grants: vec![Grant {
                grantee: "analyst".into(),
                privileges: [(Privilege::Select, false)].into(),
            }],
            owner: "hydro_owner".into(),
            indexes: vec!["CREATE UNIQUE INDEX daily_key ON hydro.daily USING btree (a)".into()],
        };
        assert_eq!(
            old.source,
            "CREATE MATERIALIZED VIEW hydro.daily TABLESPACE fast\nAS\nSELECT 1 AS a\nWITH DATA"
        );
        let renamed = ViewDef {
            name: "per_day".into(),
            ..old.clone()
        };
        assert_eq!(
            alter_view(&old, &renamed, Quote::Needed),
            ["ALTER MATERIALIZED VIEW hydro.daily RENAME TO per_day"]
        );
        let new = ViewDef {
            source: old.source.replace("1 AS a", "2 AS a"),
            ..old.clone()
        };
        assert_eq!(
            alter_view(&old, &new, Quote::Needed),
            [
                "DROP MATERIALIZED VIEW hydro.daily",
                new.source.as_str(),
                "CREATE UNIQUE INDEX daily_key ON hydro.daily USING btree (a)",
                "ALTER MATERIALIZED VIEW hydro.daily OWNER TO hydro_owner",
                "COMMENT ON MATERIALIZED VIEW hydro.daily IS 'Per day'",
                "GRANT SELECT ON hydro.daily TO analyst",
            ]
        );
        assert_eq!(
            drop_view("hydro", "daily", true, Quote::Needed),
            "DROP MATERIALIZED VIEW hydro.daily"
        );
    }
}
