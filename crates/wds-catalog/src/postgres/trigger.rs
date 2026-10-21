//! Triggers and rules of PostgreSQL tables.

use super::ddl;
use super::table::qualified;
use crate::forms::{TABLE_PLACEHOLDER, TriggerDef};
use crate::scripts::Reads;
use crate::tree::text;
use crate::{Kind, Quote, Row};

macro_rules! table_oid {
    () => {
        "pg_catalog.to_regclass(pg_catalog.quote_ident(?) || '.' || pg_catalog.quote_ident(?))"
    };
}

const TRIGGER: &str = concat!(
    "select pg_catalog.pg_get_triggerdef(t.oid, true) from pg_catalog.pg_trigger t\n",
    "where t.tgrelid = ",
    table_oid!(),
    " and t.tgname = ?"
);

const RULE: &str = concat!(
    "select pg_catalog.pg_get_ruledef(r.oid, true) from pg_catalog.pg_rewrite r\n",
    "where r.ev_class = ",
    table_oid!(),
    " and r.rulename = ?"
);

pub(super) fn keyword(kind: Kind) -> &'static str {
    match kind {
        Kind::Rule => "RULE",
        _ => "TRIGGER",
    }
}

fn table_name(schema: &str, table: &str, quote: Quote) -> String {
    if table.is_empty() {
        TABLE_PLACEHOLDER.to_owned()
    } else {
        qualified(schema, table, quote)
    }
}

pub fn new_body(kind: Kind, schema: &str, table: &str, quote: Quote) -> String {
    let table = table_name(schema, table, quote);
    match kind {
        Kind::Rule => format!("AS ON INSERT TO {table}\nDO INSTEAD NOTHING"),
        _ => format!(
            "AFTER INSERT OR UPDATE OR DELETE ON {table}\nFOR EACH ROW\nEXECUTE FUNCTION <function>()"
        ),
    }
}

pub fn reads(kind: Kind, schema: &str, table: &str, name: &str) -> Reads {
    let sql = match kind {
        Kind::Rule => RULE,
        _ => TRIGGER,
    };
    vec![(sql, vec![schema.into(), table.into(), name.into()])]
}

/// Constraint triggers are not read: CREATE TRIGGER cannot make them.
pub fn trigger_def(
    kind: Kind,
    schema: &str,
    table: &str,
    name: &str,
    rows: &[Vec<Row>],
) -> Option<TriggerDef> {
    let definition = text(rows.first()?.first()?, 0);
    let rest = definition
        .trim()
        .strip_prefix(&format!("CREATE {} ", keyword(kind)))?;
    let body = rest[name_len(rest)..]
        .trim()
        .trim_end_matches(';')
        .trim_end();
    let body = match kind {
        Kind::Rule => body.to_owned(),
        _ => lines(body),
    };
    Some(TriggerDef {
        schema: schema.into(),
        table: table.into(),
        name: name.into(),
        body,
    })
}

/// pg_get_triggerdef writes one line; FOR EACH and EXECUTE start their own.
fn lines(body: &str) -> String {
    let mut body = body.to_owned();
    for clause in [" FOR EACH ", " EXECUTE FUNCTION "] {
        if let Some(at) = body.find(clause) {
            body.replace_range(at..at + 1, "\n");
        }
    }
    body
}

/// The length of the name `text` starts with, quoted or not.
fn name_len(text: &str) -> usize {
    let Some(quoted) = text.strip_prefix('"') else {
        return text.find(char::is_whitespace).unwrap_or(text.len());
    };
    let mut at = 0;
    while let Some(end) = quoted[at..].find('"') {
        at += end + 1;
        if !quoted[at..].starts_with('"') {
            return at + 1;
        }
        at += 1;
    }
    text.len()
}

pub fn create(kind: Kind, def: &TriggerDef, quote: Quote) -> String {
    format!(
        "CREATE {} {} {}",
        keyword(kind),
        ddl::name(&def.name, quote),
        def.body.trim()
    )
}

/// A rename alone is ALTER … RENAME; a rule keeps its name with CREATE OR
/// REPLACE; else the old one is dropped and the new one created.
pub fn alter(kind: Kind, old: &TriggerDef, new: &TriggerDef, quote: Quote) -> Vec<String> {
    let changed = old.body.trim() != new.body.trim();
    let renamed = old.name != new.name;
    match (changed, renamed) {
        (false, false) => Vec::new(),
        (false, true) => vec![format!(
            "ALTER {} {} ON {} RENAME TO {}",
            keyword(kind),
            ddl::name(&old.name, quote),
            qualified(&old.schema, &old.table, quote),
            ddl::name(&new.name, quote)
        )],
        (true, false) if kind == Kind::Rule => {
            vec![create(kind, new, quote).replacen("CREATE", "CREATE OR REPLACE", 1)]
        }
        (true, _) => vec![
            drop(kind, &old.schema, &old.table, &old.name, quote),
            create(kind, new, quote),
        ],
    }
}

pub fn drop(kind: Kind, schema: &str, table: &str, name: &str, quote: Quote) -> String {
    format!(
        "DROP {} {} ON {}",
        keyword(kind),
        ddl::name(name, quote),
        qualified(schema, table, quote)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(kind: Kind, definition: &str) -> Option<TriggerDef> {
        let rows = vec![vec![vec![Some(definition.to_owned())]]];
        trigger_def(kind, "hydro", "alerts", "x", &rows)
    }

    #[test]
    fn reads_what_follows_the_name() {
        let def = read(
            Kind::Trigger,
            "CREATE TRIGGER \"Odd \"\" name\" AFTER INSERT ON hydro.alerts FOR EACH ROW EXECUTE FUNCTION hydro.f()",
        )
        .unwrap();
        assert_eq!(
            def.body,
            "AFTER INSERT ON hydro.alerts\nFOR EACH ROW\nEXECUTE FUNCTION hydro.f()"
        );
        let def = read(
            Kind::Rule,
            "CREATE RULE keep AS\n    ON DELETE TO hydro.alerts DO INSTEAD NOTHING;",
        )
        .unwrap();
        assert_eq!(
            def.body,
            "AS\n    ON DELETE TO hydro.alerts DO INSTEAD NOTHING"
        );
        assert!(
            read(
                Kind::Trigger,
                "CREATE CONSTRAINT TRIGGER c AFTER INSERT ON t"
            )
            .is_none()
        );
    }

    #[test]
    fn alters_by_what_changed() {
        let old = TriggerDef {
            schema: "hydro".into(),
            table: "alerts".into(),
            name: "keep".into(),
            body: "AS ON DELETE TO hydro.alerts DO INSTEAD NOTHING".into(),
        };
        let renamed = TriggerDef {
            name: "kept".into(),
            ..old.clone()
        };
        assert_eq!(
            alter(Kind::Rule, &old, &renamed, Quote::Needed),
            ["ALTER RULE keep ON hydro.alerts RENAME TO kept"]
        );
        let changed = TriggerDef {
            body: "AS ON UPDATE TO hydro.alerts DO INSTEAD NOTHING".into(),
            ..old.clone()
        };
        assert_eq!(
            alter(Kind::Rule, &old, &changed, Quote::Needed),
            ["CREATE OR REPLACE RULE keep AS ON UPDATE TO hydro.alerts DO INSTEAD NOTHING"]
        );
        assert_eq!(
            alter(Kind::Trigger, &old, &changed, Quote::Needed)[0],
            "DROP TRIGGER keep ON hydro.alerts"
        );
        assert!(alter(Kind::Rule, &old, &old, Quote::Needed).is_empty());
    }
}
