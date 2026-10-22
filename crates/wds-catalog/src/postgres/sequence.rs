//! Sequences of PostgreSQL: their numbers, the column they go with, the
//! comment and the grants. ALTER SEQUENCE changes all of it.

use super::table::{GRANTS, alter_grants, literal, qualified};
use super::{ddl, text};
use crate::Row;
use crate::forms::{SequenceDef, SequenceFeatures};
use crate::postgres::ddl::Quote;
use crate::scripts::{Reads, ScriptOptions, Verb};
use crate::table::{Privilege, grant_list};

/// One row: (type, start, increment, minimum, maximum, cache, cycle, owning
/// column, last value, comment). Takes the schema and name.
const SEQUENCE: &str = "\
select pg_catalog.format_type(s.seqtypid, null), s.seqstart::text, s.seqincrement::text,
  s.seqmin::text, s.seqmax::text, s.seqcache::text, case when s.seqcycle then '1' else '0' end,
  coalesce((select pg_catalog.quote_ident(t.relname) || '.' || pg_catalog.quote_ident(a.attname)
    from pg_catalog.pg_depend d
    join pg_catalog.pg_class t on t.oid = d.refobjid
    join pg_catalog.pg_attribute a on a.attrelid = d.refobjid and a.attnum = d.refobjsubid
    where d.classid = 'pg_catalog.pg_class'::pg_catalog.regclass and d.objid = c.oid
      and d.refclassid = 'pg_catalog.pg_class'::pg_catalog.regclass and d.deptype = 'a'), ''),
  coalesce((select q.last_value::text from pg_catalog.pg_sequences q
    where q.schemaname = n.nspname and q.sequencename = c.relname), ''),
  coalesce(pg_catalog.obj_description(c.oid, 'pg_class'), '')
from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
join pg_catalog.pg_sequence s on s.seqrelid = c.oid
where n.nspname = ? and c.relname = ?";

pub const PRIVILEGES: [Privilege; 3] = [Privilege::Usage, Privilege::Select, Privilege::Update];

pub const FEATURES: SequenceFeatures = SequenceFeatures {
    data_types: &["smallint", "integer", "bigint"],
    retypes: true,
    alters_start: true,
    owned_by: true,
    caches_none: false,
};

pub fn reads(schema: &str, name: &str) -> Reads {
    let params = vec![schema.to_owned(), name.to_owned()];
    vec![(SEQUENCE, params.clone()), (GRANTS, params)]
}

pub fn def(schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<SequenceDef> {
    let row = rows[0].first()?;
    Some(SequenceDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        data_type: text(row, 0),
        start: text(row, 1),
        increment: text(row, 2),
        minimum: text(row, 3),
        maximum: text(row, 4),
        cache: text(row, 5),
        cycle: text(row, 6) == "1",
        owned_by: text(row, 7),
        current: text(row, 8),
        comment: text(row, 9),
        grants: grant_list(&rows[1], &PRIVILEGES),
        ..Default::default()
    })
}

fn comment_on(sequence: &str, comment: &str) -> String {
    let comment = if comment.is_empty() {
        "NULL".to_owned()
    } else {
        literal(comment)
    };
    format!("COMMENT ON SEQUENCE {sequence} IS {comment}")
}

pub fn create(def: &SequenceDef, quote: Quote) -> Vec<String> {
    let mut options = Vec::new();
    for (clause, value) in [
        ("AS", &def.data_type),
        ("INCREMENT BY", &def.increment),
        ("MINVALUE", &def.minimum),
        ("MAXVALUE", &def.maximum),
        ("START WITH", &def.start),
        ("CACHE", &def.cache),
        ("OWNED BY", &def.owned_by),
    ] {
        if !value.trim().is_empty() {
            options.push(format!("{clause} {}", value.trim()));
        }
    }
    if def.cycle {
        options.push("CYCLE".into());
    }
    let sequence = qualified(&def.schema, &def.name, quote);
    let mut statements = vec![
        std::iter::once(format!("CREATE SEQUENCE {sequence}"))
            .chain(options)
            .collect::<Vec<_>>()
            .join("\n    "),
    ];
    if !def.comment.is_empty() {
        statements.push(comment_on(&sequence, &def.comment));
    }
    statements
}

pub fn alter(old: &SequenceDef, new: &SequenceDef, quote: Quote) -> Vec<String> {
    let changed = |a: &str, b: &str| a.trim() != b.trim();
    let mut options = Vec::new();
    if changed(&old.data_type, &new.data_type) && !new.data_type.trim().is_empty() {
        options.push(format!("AS {}", new.data_type.trim()));
    }
    // An emptied bound goes back to the type's; an emptied number stays.
    for (clause, before, after, none) in [
        ("INCREMENT BY", &old.increment, &new.increment, None),
        ("MINVALUE", &old.minimum, &new.minimum, Some("NO MINVALUE")),
        ("MAXVALUE", &old.maximum, &new.maximum, Some("NO MAXVALUE")),
        ("START WITH", &old.start, &new.start, None),
        ("CACHE", &old.cache, &new.cache, None),
        (
            "OWNED BY",
            &old.owned_by,
            &new.owned_by,
            Some("OWNED BY NONE"),
        ),
    ] {
        if !changed(before, after) {
            continue;
        }
        match (after.trim(), none) {
            ("", Some(none)) => options.push(none.to_owned()),
            ("", None) => {}
            (value, _) => options.push(format!("{clause} {value}")),
        }
    }
    if !new.restart.trim().is_empty() {
        options.push(format!("RESTART WITH {}", new.restart.trim()));
    }
    if new.cycle != old.cycle {
        options.push(if new.cycle { "CYCLE" } else { "NO CYCLE" }.into());
    }
    let mut sequence = qualified(&old.schema, &old.name, quote);
    let mut statements = Vec::new();
    if !options.is_empty() {
        statements.push(format!("ALTER SEQUENCE {sequence} {}", options.join(" ")));
    }
    if new.name != old.name {
        statements.push(format!(
            "ALTER SEQUENCE {sequence} RENAME TO {}",
            ddl::name(&new.name, quote)
        ));
        sequence = qualified(&old.schema, &new.name, quote);
    }
    if new.comment != old.comment {
        statements.push(comment_on(&sequence, &new.comment));
    }
    statements.extend(alter_grants(
        &format!("SEQUENCE {sequence}"),
        &old.grants,
        &new.grants,
        quote,
    ));
    statements
}

pub fn drop(schema: &str, name: &str, quote: Quote) -> String {
    format!("DROP SEQUENCE {}", qualified(schema, name, quote))
}

/// Script Object of a sequence, from the rows of [`reads`]. ALTER writes
/// what it has now, to be changed; it does not restart it.
pub fn script(
    schema: &str,
    name: &str,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let mut def = def(schema, name, rows)
        .ok_or_else(|| format!("The sequence {schema}.{name} no longer exists."))?;
    // The forms set the search path; a script names the column's schema.
    if !def.owned_by.is_empty() {
        def.owned_by = format!("{}.{}", ddl::name(schema, o.quote), def.owned_by);
    }
    let sequence = qualified(schema, name, o.quote);
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!("DROP SEQUENCE {exists}{sequence}");
    let target = format!("SEQUENCE {sequence}");
    Ok(match verb {
        Verb::Drop => vec![drop],
        Verb::Grant => alter_grants(&target, &[], &def.grants, o.quote),
        Verb::Revoke => alter_grants(&target, &def.grants, &[], o.quote),
        Verb::Alter => {
            let mut options = Vec::new();
            for (clause, value) in [
                ("AS", &def.data_type),
                ("INCREMENT BY", &def.increment),
                ("MINVALUE", &def.minimum),
                ("MAXVALUE", &def.maximum),
                ("START WITH", &def.start),
                ("CACHE", &def.cache),
            ] {
                if !value.is_empty() {
                    options.push(format!("{clause} {value}"));
                }
            }
            options.push(if def.cycle { "CYCLE" } else { "NO CYCLE" }.into());
            options.push(match def.owned_by.as_str() {
                "" => "OWNED BY NONE".into(),
                column => format!("OWNED BY {column}"),
            });
            let gap = format!("\n{}", " ".repeat(o.indent));
            vec![format!(
                "ALTER SEQUENCE {sequence}{gap}{}",
                options.join(&gap)
            )]
        }
        // The owning column comes apart: a script makes the sequence before
        // the table whose default reads it.
        _ => {
            let mut statements = if o.drop_first { vec![drop] } else { Vec::new() };
            let owned_by = def.owned_by.trim().to_owned();
            statements.extend(create(
                &SequenceDef {
                    owned_by: String::new(),
                    ..def
                },
                o.quote,
            ));
            if !owned_by.is_empty() {
                statements.push(format!("ALTER SEQUENCE {sequence} OWNED BY {owned_by}"));
            }
            statements
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert_numbers() -> SequenceDef {
        SequenceDef {
            schema: "hydro".into(),
            name: "alert_number_seq".into(),
            data_type: "bigint".into(),
            start: "1000".into(),
            increment: "1".into(),
            minimum: "1".into(),
            maximum: "9223372036854775807".into(),
            cache: "1".into(),
            owned_by: "alerts.alert_no".into(),
            ..Default::default()
        }
    }

    #[test]
    fn creates_with_its_numbers() {
        let def = SequenceDef {
            maximum: String::new(),
            cycle: true,
            comment: "Alert numbers".into(),
            ..alert_numbers()
        };
        assert_eq!(
            create(&def, Quote::Needed),
            [
                "CREATE SEQUENCE hydro.alert_number_seq\n    AS bigint\n    INCREMENT BY 1\n    MINVALUE 1\n    START WITH 1000\n    CACHE 1\n    OWNED BY alerts.alert_no\n    CYCLE",
                "COMMENT ON SEQUENCE hydro.alert_number_seq IS 'Alert numbers'",
            ]
        );
    }

    #[test]
    fn alters_renames_and_restarts() {
        let old = alert_numbers();
        let new = SequenceDef {
            name: "alert_no_seq".into(),
            increment: "5".into(),
            maximum: String::new(),
            owned_by: String::new(),
            restart: "2000".into(),
            cycle: true,
            ..old.clone()
        };
        assert_eq!(
            alter(&old, &new, Quote::Needed),
            [
                "ALTER SEQUENCE hydro.alert_number_seq INCREMENT BY 5 NO MAXVALUE OWNED BY NONE RESTART WITH 2000 CYCLE",
                "ALTER SEQUENCE hydro.alert_number_seq RENAME TO alert_no_seq",
            ]
        );
        assert!(alter(&old, &old, Quote::Needed).is_empty());
    }
}
