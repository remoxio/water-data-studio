//! Procedures and functions of PostgreSQL. Overloaded ones share a name,
//! so they are found by their name and arguments as the tree lists them:
//! "cm_to_m(cm numeric)".

use super::table::{alter_grants, grantee, literal, qualified};
use super::{ddl, text};
use crate::forms::RoutineDef;
use crate::postgres::ddl::Quote;
use crate::scripts::{Reads, ScriptOptions, Verb, replace_create};
use crate::table::{Privilege, grant_list};
use crate::{Folder, Row};

macro_rules! routine {
    () => {
        concat!(
            "from pg_catalog.pg_proc p\n",
            "join pg_catalog.pg_namespace n on n.oid = p.pronamespace\n",
        )
    };
}

macro_rules! listed_as {
    () => {
        concat!(
            "where n.nspname = ? and p.proname || '(' || ",
            "pg_catalog.pg_get_function_identity_arguments(p.oid) || ')' = ?"
        )
    };
}

/// One row: (definition, comment, kind, name, arguments). Takes the schema
/// and the name with its arguments.
const ROUTINE: &str = concat!(
    "select pg_catalog.pg_get_functiondef(p.oid),\n",
    "  coalesce(pg_catalog.obj_description(p.oid, 'pg_proc'), ''), p.prokind, p.proname,\n",
    "  pg_catalog.pg_get_function_identity_arguments(p.oid)\n",
    routine!(),
    listed_as!()
);

/// (grantee, privilege, grantable) but the owner's. Takes the schema and
/// the name with its arguments.
pub(super) const GRANTS: &str = concat!(
    "select case when x.grantee = 0 then 'PUBLIC' else pg_catalog.pg_get_userbyid(x.grantee) end,\n",
    "  x.privilege_type, case when x.is_grantable then '1' else '0' end\n",
    routine!(),
    "cross join lateral pg_catalog.aclexplode(p.proacl) x\n",
    listed_as!(),
    " and x.grantee <> p.proowner\n",
    "order by 1, 2"
);

pub const PRIVILEGES: [Privilege; 1] = [Privilege::Execute];

fn keyword(procedure: bool) -> &'static str {
    if procedure { "PROCEDURE" } else { "FUNCTION" }
}

pub fn new_source(folder: Folder) -> &'static str {
    match folder {
        Folder::Procedures => "(p_value integer)\nLANGUAGE plpgsql\nAS $$\nBEGIN\nEND\n$$",
        _ => {
            "(p_value integer)\nRETURNS integer\nLANGUAGE plpgsql\nAS $$\nBEGIN\n    RETURN p_value;\nEND\n$$"
        }
    }
}

pub fn reads(schema: &str, listed: &str) -> Reads {
    let params = vec![schema.to_owned(), listed.to_owned()];
    vec![(ROUTINE, params.clone()), (GRANTS, params)]
}

/// `listed` is the name with its arguments. The definition names it as
/// `quote` has it.
pub fn def(
    folder: Folder,
    schema: &str,
    listed: &str,
    rows: &[Vec<Row>],
    quote: Quote,
) -> Result<RoutineDef, String> {
    let noun = if folder == Folder::Procedures {
        "procedure"
    } else {
        "function"
    };
    let row = rows[0]
        .first()
        .ok_or_else(|| format!("The {noun} {schema}.{listed} no longer exists."))?;
    let name = text(row, 3);
    let source = renamed(text(row, 0).trim(), &qualified(schema, &name, quote));
    Ok(RoutineDef {
        schema: schema.to_owned(),
        name,
        procedure: text(row, 2) == "p",
        arguments: text(row, 4),
        source,
        comment: text(row, 1),
        grants: grant_list(&rows[1], &PRIVILEGES),
        privileges: &PRIVILEGES,
        extended_properties: Vec::new(),
    })
}

/// The definition with `name` for the one pg_get_functiondef writes after
/// CREATE OR REPLACE FUNCTION (or PROCEDURE), up to its arguments.
fn renamed(definition: &str, name: &str) -> String {
    let Some(start) = [
        "CREATE OR REPLACE FUNCTION ",
        "CREATE OR REPLACE PROCEDURE ",
    ]
    .iter()
    .find_map(|head| definition.starts_with(head).then_some(head.len())) else {
        return definition.to_owned();
    };
    let mut quoted = false;
    let end = definition[start..]
        .char_indices()
        .find_map(|(at, c)| match c {
            '"' => {
                quoted = !quoted;
                None
            }
            '(' if !quoted => Some(start + at),
            _ => None,
        });
    match end {
        Some(end) => format!("{}{name}{}", &definition[..start], &definition[end..]),
        None => definition.to_owned(),
    }
}

/// "hydro.cm_to_m(cm numeric)" from the name with its arguments, the name
/// quoted as needed.
fn signature(schema: &str, listed: &str, quote: Quote) -> String {
    match listed.split_once('(') {
        Some((name, arguments)) => format!("{}({arguments}", qualified(schema, name, quote)),
        None => qualified(schema, listed, quote),
    }
}

/// `source` is what follows the name, its arguments first.
pub fn create(folder: Folder, schema: &str, name: &str, source: &str, quote: Quote) -> String {
    let source = source.trim();
    let gap = if source.starts_with('(') { "" } else { "\n" };
    format!(
        "CREATE {} {}{gap}{source}",
        keyword(folder == Folder::Procedures),
        qualified(schema, name, quote)
    )
}

/// The source as edited, made to replace the one there; then a rename,
/// the comment and the grants.
pub fn alter(old: &RoutineDef, new: &RoutineDef, quote: Quote) -> Vec<String> {
    let mut statements = Vec::new();
    let source = new.source.trim();
    if source != old.source.trim() {
        statements.push(or_replace(source));
    }
    let kind = keyword(old.procedure);
    let mut routine = format!(
        "{}({})",
        qualified(&old.schema, &old.name, quote),
        old.arguments
    );
    if new.name != old.name {
        statements.push(format!(
            "ALTER {kind} {routine} RENAME TO {}",
            ddl::name(&new.name, quote)
        ));
        routine = format!(
            "{}({})",
            qualified(&old.schema, &new.name, quote),
            old.arguments
        );
    }
    if new.comment != old.comment {
        let comment = if new.comment.is_empty() {
            "NULL".to_owned()
        } else {
            literal(&new.comment)
        };
        statements.push(format!("COMMENT ON {kind} {routine} IS {comment}"));
    }
    statements.extend(alter_grants(
        &format!("{kind} {routine}"),
        &old.grants,
        &new.grants,
        quote,
    ));
    statements
}

/// CREATE as CREATE OR REPLACE, so the one there is replaced.
fn or_replace(source: &str) -> String {
    let words: Vec<String> = source
        .split_whitespace()
        .take(3)
        .map(str::to_uppercase)
        .collect();
    if words.first().map(String::as_str) == Some("CREATE")
        && words.get(1).map(String::as_str) != Some("OR")
    {
        replace_create(source, "CREATE OR REPLACE")
    } else {
        source.to_owned()
    }
}

/// `listed` is the name with its arguments.
pub fn drop(folder: Folder, schema: &str, listed: &str, quote: Quote) -> String {
    format!(
        "DROP {} {}",
        keyword(folder == Folder::Procedures),
        signature(schema, listed, quote)
    )
}

/// Script Object of a procedure or function, from the rows of [`reads`]:
/// CREATE and ALTER write its definition, made to replace the one there.
pub fn script(
    folder: Folder,
    schema: &str,
    listed: &str,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let def = def(folder, schema, listed, rows, o.quote)?;
    let kind = keyword(def.procedure);
    let routine = format!(
        "{}({})",
        qualified(schema, &def.name, o.quote),
        def.arguments
    );
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!("DROP {kind} {exists}{routine}");
    Ok(match verb {
        Verb::Drop => vec![drop],
        Verb::Grant | Verb::Revoke => def
            .grants
            .iter()
            .flat_map(|g| {
                let to = grantee(&g.grantee, o.quote);
                let routine = &routine;
                g.privileges
                    .values()
                    .map(move |&option| match (verb, option) {
                        (Verb::Grant, false) => {
                            format!("GRANT EXECUTE ON {kind} {routine} TO {to}")
                        }
                        (Verb::Grant, true) => {
                            format!("GRANT EXECUTE ON {kind} {routine} TO {to} WITH GRANT OPTION")
                        }
                        (_, false) => format!("REVOKE EXECUTE ON {kind} {routine} FROM {to}"),
                        (_, true) => {
                            format!("REVOKE EXECUTE ON {kind} {routine} FROM {to} CASCADE")
                        }
                    })
            })
            .collect(),
        _ => {
            let mut statements = if o.drop_first && verb == Verb::Create {
                vec![drop]
            } else {
                Vec::new()
            };
            statements.push(or_replace(&def.source));
            if !def.comment.is_empty() {
                statements.push(format!(
                    "COMMENT ON {kind} {routine} IS {}",
                    literal(&def.comment)
                ));
            }
            statements
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_as_the_options_quote() {
        let definition =
            "CREATE OR REPLACE PROCEDURE hydro.acknowledge_alerts(IN p_code text)\n LANGUAGE sql";
        assert_eq!(
            renamed(definition, "\"hydro\".\"acknowledge_alerts\""),
            "CREATE OR REPLACE PROCEDURE \"hydro\".\"acknowledge_alerts\"(IN p_code text)\n LANGUAGE sql"
        );
        let odd = "CREATE OR REPLACE FUNCTION hydro.\"a(b\"(x integer)";
        assert_eq!(
            renamed(odd, "hydro.f"),
            "CREATE OR REPLACE FUNCTION hydro.f(x integer)"
        );
    }
    use crate::table::Grant;
    use std::collections::BTreeMap;

    fn cm_to_m() -> RoutineDef {
        RoutineDef {
            schema: "hydro".into(),
            name: "cm_to_m".into(),
            arguments: "cm numeric".into(),
            source: "CREATE OR REPLACE FUNCTION hydro.cm_to_m(cm numeric)\n RETURNS numeric\n LANGUAGE sql\nAS $function$select cm / 100$function$".into(),
            privileges: &PRIVILEGES,
            ..Default::default()
        }
    }

    #[test]
    fn alters_by_name_and_arguments() {
        let old = cm_to_m();
        let new = RoutineDef {
            name: "Cm To M".into(),
            source: old.source.replace("CREATE OR REPLACE", "create"),
            comment: "Centimetres in metres".into(),
            grants: vec![Grant {
                grantee: "analyst".into(),
                privileges: BTreeMap::from([(Privilege::Execute, false)]),
            }],
            ..old.clone()
        };
        assert_eq!(
            alter(&old, &new, Quote::Needed),
            [
                "CREATE OR REPLACE FUNCTION hydro.cm_to_m(cm numeric)\n RETURNS numeric\n LANGUAGE sql\nAS $function$select cm / 100$function$",
                "ALTER FUNCTION hydro.cm_to_m(cm numeric) RENAME TO \"Cm To M\"",
                "COMMENT ON FUNCTION hydro.\"Cm To M\"(cm numeric) IS 'Centimetres in metres'",
                "GRANT EXECUTE ON FUNCTION hydro.\"Cm To M\"(cm numeric) TO analyst",
            ]
        );
        assert!(alter(&old, &old, Quote::Needed).is_empty());
    }

    #[test]
    fn creates_and_drops() {
        assert_eq!(
            create(
                Folder::Procedures,
                "hydro",
                "ack",
                "(p_code text)\nLANGUAGE sql\nAS $$select 1$$",
                Quote::Needed
            ),
            "CREATE PROCEDURE hydro.ack(p_code text)\nLANGUAGE sql\nAS $$select 1$$"
        );
        assert_eq!(
            drop(
                Folder::Functions,
                "hydro",
                "Level Status(p integer)",
                Quote::Needed
            ),
            "DROP FUNCTION hydro.\"Level Status\"(p integer)"
        );
    }
}
