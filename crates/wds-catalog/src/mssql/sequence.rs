//! Sequences of SQL Server: their numbers, extended properties and
//! permissions. ALTER SEQUENCE restarts one but keeps its type and start.

use super::alter::{alter_grants, path, property_changes, rename};
use super::{ddl, routine, table};
use crate::forms::{SequenceDef, SequenceFeatures};
use crate::scripts::{Reads, ScriptOptions, Verb};
use crate::table::{Privilege, grant_list};
use crate::tree::text;
use crate::{Quote, Row};

use Privilege::*;

/// One row: (type, start, increment, minimum, maximum, cache, cycle, current
/// value). The cache is empty for the server's default, "0" for none.
/// Takes the schema and name.
const SEQUENCE: &str = "\
select case when t.name in ('decimal', 'numeric')
    then t.name + '(' + cast(s.precision as varchar(3)) + ', 0)' else t.name end,
  cast(s.start_value as nvarchar(40)), cast(s.increment as nvarchar(40)),
  cast(s.minimum_value as nvarchar(40)), cast(s.maximum_value as nvarchar(40)),
  case when s.is_cached = 0 then '0' when s.cache_size is null then ''
    else cast(s.cache_size as nvarchar(20)) end,
  case when s.is_cycling = 1 then '1' else '0' end,
  coalesce(cast(s.current_value as nvarchar(40)), '')
from sys.sequences s
join sys.types t on t.user_type_id = s.user_type_id
where s.object_id = object_id(quotename(?) + '.' + quotename(?))";

pub const PRIVILEGES: [Privilege; 6] = [
    Update,
    References,
    Alter,
    Control,
    TakeOwnership,
    ViewDefinition,
];

pub const FEATURES: SequenceFeatures = SequenceFeatures {
    data_types: &[
        "tinyint",
        "smallint",
        "int",
        "bigint",
        "decimal(18, 0)",
        "numeric(18, 0)",
    ],
    retypes: false,
    alters_start: false,
    owned_by: false,
    caches_none: true,
};

pub fn reads(schema: &str, name: &str) -> Reads {
    let params = vec![schema.to_owned(), name.to_owned()];
    vec![
        (SEQUENCE, params.clone()),
        (table::GRANTS, params.clone()),
        (routine::PROPERTIES, params),
    ]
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
        current: text(row, 7),
        grants: grant_list(&rows[1], &PRIVILEGES),
        extended_properties: rows[2]
            .iter()
            .map(|row| (text(row, 0), text(row, 1)))
            .collect(),
        ..Default::default()
    })
}

fn cache(cache: &str) -> String {
    match cache.trim() {
        "" => "CACHE".into(),
        "0" => "NO CACHE".into(),
        size => format!("CACHE {size}"),
    }
}

pub fn create(def: &SequenceDef, quote: Quote) -> Vec<String> {
    let mut options = Vec::new();
    for (clause, value) in [
        ("AS", &def.data_type),
        ("START WITH", &def.start),
        ("INCREMENT BY", &def.increment),
        ("MINVALUE", &def.minimum),
        ("MAXVALUE", &def.maximum),
    ] {
        if !value.trim().is_empty() {
            options.push(format!("{clause} {}", value.trim()));
        }
    }
    if def.cycle {
        options.push("CYCLE".into());
    }
    if !def.cache.trim().is_empty() {
        options.push(cache(&def.cache));
    }
    let sequence = ddl::qualified(&def.schema, &def.name, quote);
    let mut statements = vec![
        std::iter::once(format!("CREATE SEQUENCE {sequence}"))
            .chain(options)
            .collect::<Vec<_>>()
            .join("\n    "),
    ];
    statements.extend(property_changes(
        (&def.schema, "SEQUENCE", &def.name),
        None,
        &[],
        &def.extended_properties,
    ));
    statements
}

pub fn alter(old: &SequenceDef, new: &SequenceDef, quote: Quote) -> Result<Vec<String>, String> {
    let changed = |a: &str, b: &str| a.trim() != b.trim();
    if changed(&old.data_type, &new.data_type) {
        return Err(
            "SQL Server cannot change a sequence's data type: drop it and create it anew.".into(),
        );
    }
    if changed(&old.start, &new.start) {
        return Err(
            "SQL Server keeps a sequence's start value; Restart With sets where it goes on.".into(),
        );
    }
    let mut options = Vec::new();
    if !new.restart.trim().is_empty() {
        options.push(format!("RESTART WITH {}", new.restart.trim()));
    }
    for (clause, before, after, none) in [
        ("INCREMENT BY", &old.increment, &new.increment, None),
        ("MINVALUE", &old.minimum, &new.minimum, Some("NO MINVALUE")),
        ("MAXVALUE", &old.maximum, &new.maximum, Some("NO MAXVALUE")),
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
    if new.cycle != old.cycle {
        options.push(if new.cycle { "CYCLE" } else { "NO CYCLE" }.into());
    }
    if changed(&old.cache, &new.cache) {
        options.push(cache(&new.cache));
    }
    let mut statements = Vec::new();
    if !options.is_empty() {
        statements.push(format!(
            "ALTER SEQUENCE {} {}",
            ddl::qualified(&old.schema, &old.name, quote),
            options.join(" ")
        ));
    }
    if new.name != old.name {
        statements.push(rename(&path(&[&old.schema, &old.name]), &new.name, None));
    }
    statements.extend(property_changes(
        (&old.schema, "SEQUENCE", &new.name),
        None,
        &old.extended_properties,
        &new.extended_properties,
    ));
    statements.extend(alter_grants(
        &ddl::qualified(&old.schema, &new.name, quote),
        &old.grants,
        &new.grants,
        quote,
    ));
    Ok(statements)
}

pub fn drop(schema: &str, name: &str, quote: Quote) -> String {
    format!("DROP SEQUENCE {}", ddl::qualified(schema, name, quote))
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
    let def = def(schema, name, rows)
        .ok_or_else(|| format!("The sequence {schema}.{name} no longer exists."))?;
    let sequence = ddl::qualified(schema, name, o.quote);
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!("DROP SEQUENCE {exists}{sequence}");
    Ok(match verb {
        Verb::Drop => vec![drop],
        Verb::Grant => alter_grants(&sequence, &[], &def.grants, o.quote),
        Verb::Revoke => alter_grants(&sequence, &def.grants, &[], o.quote),
        Verb::Alter => {
            let mut options = Vec::new();
            for (clause, value) in [
                ("INCREMENT BY", &def.increment),
                ("MINVALUE", &def.minimum),
                ("MAXVALUE", &def.maximum),
            ] {
                if !value.is_empty() {
                    options.push(format!("{clause} {value}"));
                }
            }
            options.push(if def.cycle { "CYCLE" } else { "NO CYCLE" }.into());
            options.push(cache(&def.cache));
            let gap = format!("\n{}", " ".repeat(o.indent));
            vec![format!(
                "ALTER SEQUENCE {sequence}{gap}{}",
                options.join(&gap)
            )]
        }
        _ => {
            let mut statements = if o.drop_first { vec![drop] } else { Vec::new() };
            statements.extend(create(&def, o.quote));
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
            data_type: "int".into(),
            start: "1000".into(),
            increment: "1".into(),
            minimum: "-2147483648".into(),
            maximum: "2147483647".into(),
            ..Default::default()
        }
    }

    #[test]
    fn creates_and_alters() {
        let def = SequenceDef {
            cache: "0".into(),
            cycle: true,
            ..alert_numbers()
        };
        assert_eq!(
            create(&def, Quote::Needed),
            [
                "CREATE SEQUENCE hydro.alert_number_seq\n    AS int\n    START WITH 1000\n    INCREMENT BY 1\n    MINVALUE -2147483648\n    MAXVALUE 2147483647\n    CYCLE\n    NO CACHE"
            ]
        );
        let new = SequenceDef {
            restart: "5000".into(),
            maximum: String::new(),
            cache: "50".into(),
            ..def.clone()
        };
        assert_eq!(
            alter(&def, &new, Quote::Needed).unwrap(),
            ["ALTER SEQUENCE hydro.alert_number_seq RESTART WITH 5000 NO MAXVALUE CACHE 50"]
        );
        let retyped = SequenceDef {
            data_type: "bigint".into(),
            ..def.clone()
        };
        assert!(alter(&def, &retyped, Quote::Needed).is_err());
    }
}
