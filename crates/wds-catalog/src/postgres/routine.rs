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

/// One row: (definition, comment, kind, name, arguments, "1" when it
/// returns rows). Takes the schema and the name with its arguments.
const ROUTINE: &str = concat!(
    "select pg_catalog.pg_get_functiondef(p.oid),\n",
    "  coalesce(pg_catalog.obj_description(p.oid, 'pg_proc'), ''), p.prokind, p.proname,\n",
    "  pg_catalog.pg_get_function_identity_arguments(p.oid),\n",
    "  case when p.proretset then '1' else '0' end\n",
    routine!(),
    listed_as!()
);

/// (mode, name, type) of each argument, in order; the mode is i, o, b (in
/// and out), v (variadic) or t (a returned column). Takes the schema and the
/// name with its arguments.
const ARGUMENTS: &str = concat!(
    "select coalesce(a.mode::text, 'i'), coalesce(a.name, ''),\n  ",
    type_name!("a.type"),
    "\n",
    routine!(),
    "cross join lateral rows from (\n",
    "  pg_catalog.unnest(coalesce(p.proallargtypes, p.proargtypes::pg_catalog.oid[])),\n",
    "  pg_catalog.unnest(p.proargmodes), pg_catalog.unnest(p.proargnames))\n",
    "  with ordinality as a(type, mode, name, ord)\n",
    listed_as!(),
    "\norder by a.ord"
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

/// What Script Object reads: [`reads`], and the arguments to run it with.
pub fn script_reads(schema: &str, listed: &str) -> Reads {
    let mut reads = reads(schema, listed);
    reads.push((ARGUMENTS, vec![schema.to_owned(), listed.to_owned()]));
    reads
}

/// An argument as [`ARGUMENTS`] reads it.
struct Argument {
    mode: String,
    name: String,
    data_type: String,
}

impl Argument {
    /// Given when it is called: not an OUT one, which a procedure takes as
    /// NULL and a function leaves out, nor a returned column.
    fn passed(&self, procedure: bool) -> bool {
        match self.mode.as_str() {
            "o" => procedure,
            "t" => false,
            _ => true,
        }
    }

    fn returned(&self) -> bool {
        matches!(self.mode.as_str(), "o" | "b" | "t")
    }

    /// Its value to fill in: "<name>", or "<type>" without a name.
    fn placeholder(&self) -> String {
        match self.name.as_str() {
            "" => format!("<{}>", self.data_type),
            name => format!("<{name}>"),
        }
    }

    /// What the call is given for it: its value, NULL for an OUT one.
    fn value(&self) -> String {
        match self.mode.as_str() {
            "o" => "NULL".into(),
            _ => self.variadic(self.placeholder()),
        }
    }

    fn variadic(&self, value: String) -> String {
        if self.mode == "v" {
            format!("VARIADIC {value}")
        } else {
            value
        }
    }

    /// The name a DO block declares it as.
    fn variable(&self, ix: usize, quote: Quote) -> String {
        if self.name.is_empty() {
            format!("arg{}", ix + 1)
        } else {
            ddl::name(&self.name, quote)
        }
    }
}

fn arguments(rows: &[Row]) -> Vec<Argument> {
    rows.iter()
        .map(|row| Argument {
            mode: text(row, 0),
            name: text(row, 1),
            data_type: text(row, 2),
        })
        .collect()
}

/// EXECUTE: SELECT of a function, all of its columns when it returns rows
/// or OUT arguments; CALL of a procedure.
fn execute(routine: &str, procedure: bool, returns_rows: bool, arguments: &[Argument]) -> String {
    let values: Vec<String> = arguments
        .iter()
        .filter(|a| a.passed(procedure))
        .map(Argument::value)
        .collect();
    let call = format!("{routine}({})", values.join(", "));
    if procedure {
        format!("CALL {call}")
    } else if returns_rows || arguments.iter().any(Argument::returned) {
        format!("SELECT * FROM {call}")
    } else {
        format!("SELECT {call}")
    }
}

/// EXECUTE BIND: a function as a prepared statement, its arguments bound as
/// $1, $2…; a procedure, which cannot be prepared, in a DO block with a
/// variable for each argument, telling its OUT ones as notices.
fn execute_bind(
    name: &str,
    routine: &str,
    procedure: bool,
    returns_rows: bool,
    arguments: &[Argument],
    o: &ScriptOptions,
) -> Vec<String> {
    let gap = format!("\n{}", " ".repeat(o.indent));
    if procedure {
        let declared: Vec<String> = arguments
            .iter()
            .enumerate()
            .map(|(ix, a)| {
                let variable = a.variable(ix, o.quote);
                match a.mode.as_str() {
                    "o" => format!("{variable} {};", a.data_type),
                    _ => format!("{variable} {} := {};", a.data_type, a.placeholder()),
                }
            })
            .collect();
        let variables: Vec<String> = arguments
            .iter()
            .enumerate()
            .map(|(ix, a)| a.variadic(a.variable(ix, o.quote)))
            .collect();
        let mut body = vec![format!("CALL {routine}({});", variables.join(", "))];
        for (ix, a) in arguments.iter().enumerate().filter(|(_, a)| a.returned()) {
            let variable = a.variable(ix, o.quote);
            body.push(format!("RAISE NOTICE '{variable} = %', {variable};"));
        }
        let declare = if declared.is_empty() {
            String::new()
        } else {
            format!("DECLARE{gap}{}\n", declared.join(&gap))
        };
        return vec![format!(
            "DO $$\n{declare}BEGIN{gap}{}\nEND\n$$",
            body.join(&gap)
        )];
    }
    let passed: Vec<&Argument> = arguments.iter().filter(|a| a.passed(false)).collect();
    let statement = ddl::name(&format!("{name}_bind"), o.quote);

    let binds: Vec<String> = passed
        .iter()
        .enumerate()
        .map(|(ix, a)| a.variadic(format!("${}", ix + 1)))
        .collect();
    let values: Vec<String> = passed.iter().map(|a| a.placeholder()).collect();
    let list = |items: &[String]| {
        if items.is_empty() {
            String::new()
        } else {
            format!("({})", items.join(", "))
        }
    };
    let select = if returns_rows || arguments.iter().any(Argument::returned) {
        "SELECT * FROM"
    } else {
        "SELECT"
    };
    let types: Vec<String> = passed.iter().map(|a| a.data_type.clone()).collect();
    vec![
        format!(
            "PREPARE {statement}{} AS{gap}{select} {routine}({})",
            list(&types),
            binds.join(", ")
        ),
        format!("EXECUTE {statement}{}", list(&values)),
        format!("DEALLOCATE {statement}"),
    ]
}

/// CREATE without OR REPLACE.
fn created(definition: &str) -> String {
    match definition.strip_prefix("CREATE OR REPLACE ") {
        Some(rest) => format!("CREATE {rest}"),
        None => definition.to_owned(),
    }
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

/// Script Object of a procedure or function, from the rows of
/// [`script_reads`]: CREATE writes its definition, CREATE OR REPLACE (and
/// ALTER) made to replace the one there; EXECUTE and EXECUTE BIND run it.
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
    let returns_rows = rows[0].first().is_some_and(|row| text(row, 5) == "1");
    let arguments = rows.get(2).map(|rows| arguments(rows)).unwrap_or_default();
    let called = qualified(schema, &def.name, o.quote);
    Ok(match verb {
        Verb::Drop => vec![drop],
        Verb::Execute => vec![execute(&called, def.procedure, returns_rows, &arguments)],
        Verb::ExecuteBind => execute_bind(
            &def.name,
            &called,
            def.procedure,
            returns_rows,
            &arguments,
            o,
        ),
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
            statements.push(if verb == Verb::Create {
                created(&def.source)
            } else {
                or_replace(&def.source)
            });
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
