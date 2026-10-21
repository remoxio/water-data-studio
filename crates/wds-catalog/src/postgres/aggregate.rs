//! Aggregates of PostgreSQL: a state function folding rows into a state,
//! and the final function turning it into the result. Overloaded ones
//! share a name, so they are found by it and their arguments, as the tree
//! lists them.

use super::table::{alter_grants, grantee, literal, qualified};
use super::{ddl, routine, text};
use crate::Row;
use crate::forms::AggregateDef;
use crate::postgres::ddl::Quote;
use crate::scripts::{Reads, ScriptOptions, Verb};
use crate::table::{Privilege, grant_list};

/// One row: (name, arguments, state function, state type, final function,
/// initial condition, combine function, sort operator, parallel, kind,
/// comment). Takes the schema and the name with its arguments.
const AGGREGATE: &str = concat!(
    "select p.proname, pg_catalog.pg_get_function_identity_arguments(p.oid),\n  ",
    function_name!("a.aggtransfn"),
    ",\n  ",
    type_name!("a.aggtranstype"),
    ",\n  ",
    function_name!("a.aggfinalfn"),
    ",\n  coalesce(a.agginitval, ''),\n  ",
    function_name!("a.aggcombinefn"),
    ",\n  ",
    operator_name!("a.aggsortop"),
    ",\n",
    "  p.proparallel::text, a.aggkind::text,\n",
    "  coalesce(pg_catalog.obj_description(p.oid, 'pg_proc'), '')\n",
    "from pg_catalog.pg_proc p\n",
    "join pg_catalog.pg_namespace n on n.oid = p.pronamespace\n",
    "join pg_catalog.pg_aggregate a on a.aggfnoid = p.oid\n",
    "where n.nspname = ?\n",
    "and p.proname || '(' || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')' = ?"
);

pub const PRIVILEGES: [Privilege; 1] = [Privilege::Execute];

pub fn reads(schema: &str, listed: &str) -> Reads {
    let params = vec![schema.to_owned(), listed.to_owned()];
    vec![(AGGREGATE, params.clone()), (routine::GRANTS, params)]
}

pub fn def(schema: &str, rows: &[Vec<Row>]) -> Option<AggregateDef> {
    let row = rows[0].first()?;
    let parallel = match text(row, 8).as_str() {
        "s" => "SAFE",
        "r" => "RESTRICTED",
        _ => "UNSAFE",
    };
    Some(AggregateDef {
        schema: schema.to_owned(),
        name: text(row, 0),
        arguments: text(row, 1),
        state_function: text(row, 2),
        state_type: text(row, 3),
        final_function: text(row, 4),
        initial_condition: text(row, 5),
        combine_function: text(row, 6),
        sort_operator: text(row, 7),
        parallel: parallel.into(),
        hypothetical: text(row, 9) == "h",
        comment: text(row, 10),
        grants: grant_list(&rows[1], &PRIVILEGES),
    })
}

/// "hydro.spread(numeric)"; one without arguments takes "*".
fn signature(def: &AggregateDef, name: &str, quote: Quote) -> String {
    let arguments = match def.arguments.trim() {
        "" => "*",
        arguments => arguments,
    };
    format!("{}({arguments})", qualified(&def.schema, name, quote))
}

fn comment_on(def: &AggregateDef, name: &str, quote: Quote) -> String {
    let comment = if def.comment.is_empty() {
        "NULL".to_owned()
    } else {
        literal(&def.comment)
    };
    format!(
        "COMMENT ON AGGREGATE {} IS {comment}",
        signature(def, name, quote)
    )
}

pub fn create(def: &AggregateDef, quote: Quote) -> Vec<String> {
    let mut options = vec![
        format!("SFUNC = {}", def.state_function.trim()),
        format!("STYPE = {}", def.state_type.trim()),
    ];
    if !def.final_function.trim().is_empty() {
        options.push(format!("FINALFUNC = {}", def.final_function.trim()));
    }
    if !def.initial_condition.is_empty() {
        options.push(format!("INITCOND = {}", literal(&def.initial_condition)));
    }
    if !def.combine_function.trim().is_empty() {
        options.push(format!("COMBINEFUNC = {}", def.combine_function.trim()));
    }
    if !def.sort_operator.trim().is_empty() {
        options.push(format!("SORTOP = {}", def.sort_operator.trim()));
    }
    if !def.parallel.is_empty() && def.parallel != "UNSAFE" {
        options.push(format!("PARALLEL = {}", def.parallel));
    }
    if def.hypothetical {
        options.push("HYPOTHETICAL".into());
    }
    let mut statements = vec![format!(
        "CREATE AGGREGATE {} (\n    {}\n)",
        signature(def, &def.name, quote),
        options.join(",\n    ")
    )];
    if !def.comment.is_empty() {
        statements.push(comment_on(def, &def.name, quote));
    }
    statements
}

/// PostgreSQL renames an aggregate, and keeps what makes it.
pub fn alter(old: &AggregateDef, new: &AggregateDef, quote: Quote) -> Result<Vec<String>, String> {
    let made = |d: &AggregateDef| {
        (
            d.arguments.trim().to_owned(),
            d.state_function.trim().to_owned(),
            d.state_type.trim().to_owned(),
            d.final_function.trim().to_owned(),
            d.initial_condition.clone(),
            d.combine_function.trim().to_owned(),
            d.sort_operator.trim().to_owned(),
            d.parallel.clone(),
        )
    };
    if made(old) != made(new) {
        return Err(
            "PostgreSQL cannot change what makes an aggregate: drop it and create it anew.".into(),
        );
    }
    let mut statements = Vec::new();
    let mut name = old.name.clone();
    if new.name != old.name {
        statements.push(format!(
            "ALTER AGGREGATE {} RENAME TO {}",
            signature(old, &old.name, quote),
            ddl::name(&new.name, quote)
        ));
        name = new.name.clone();
    }
    if new.comment != old.comment {
        statements.push(comment_on(new, &name, quote));
    }
    statements.extend(alter_grants(
        &format!("FUNCTION {}", signature(old, &name, quote)),
        &old.grants,
        &new.grants,
        quote,
    ));
    Ok(statements)
}

pub fn drop(def: &AggregateDef, quote: Quote) -> String {
    format!("DROP AGGREGATE {}", signature(def, &def.name, quote))
}

/// Script Object of an aggregate, from the rows of [`reads`].
pub fn script(
    schema: &str,
    listed: &str,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let def = def(schema, rows)
        .ok_or_else(|| format!("The aggregate {schema}.{listed} no longer exists."))?;
    let target = signature(&def, &def.name, o.quote);
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!("DROP AGGREGATE {exists}{target}");
    Ok(match verb {
        Verb::Drop => vec![drop],
        Verb::Alter => vec![format!(
            "ALTER AGGREGATE {target}\n{}RENAME TO <NEW_NAME>",
            " ".repeat(o.indent)
        )],
        Verb::Grant | Verb::Revoke => def
            .grants
            .iter()
            .flat_map(|g| {
                let to = grantee(&g.grantee, o.quote);
                let target = &target;
                g.privileges
                    .values()
                    .map(move |&option| match (verb, option) {
                        (Verb::Grant, false) => {
                            format!("GRANT EXECUTE ON FUNCTION {target} TO {to}")
                        }
                        (Verb::Grant, true) => {
                            format!("GRANT EXECUTE ON FUNCTION {target} TO {to} WITH GRANT OPTION")
                        }
                        (_, false) => format!("REVOKE EXECUTE ON FUNCTION {target} FROM {to}"),
                        (_, true) => {
                            format!("REVOKE EXECUTE ON FUNCTION {target} FROM {to} CASCADE")
                        }
                    })
            })
            .collect(),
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

    fn spread() -> AggregateDef {
        AggregateDef {
            schema: "hydro".into(),
            name: "spread".into(),
            arguments: "numeric".into(),
            state_function: "hydro.spread_step".into(),
            state_type: "numeric[]".into(),
            final_function: "hydro.spread_final".into(),
            parallel: "UNSAFE".into(),
            ..Default::default()
        }
    }

    #[test]
    fn creates_and_renames() {
        assert_eq!(
            create(&spread(), Quote::Needed),
            [
                "CREATE AGGREGATE hydro.spread(numeric) (\n    SFUNC = hydro.spread_step,\n    STYPE = numeric[],\n    FINALFUNC = hydro.spread_final\n)"
            ]
        );
        let renamed = AggregateDef {
            name: "range_of".into(),
            comment: "Max minus min".into(),
            ..spread()
        };
        assert_eq!(
            alter(&spread(), &renamed, Quote::Needed).unwrap(),
            [
                "ALTER AGGREGATE hydro.spread(numeric) RENAME TO range_of",
                "COMMENT ON AGGREGATE hydro.range_of(numeric) IS 'Max minus min'",
            ]
        );
        let changed = AggregateDef {
            state_type: "numeric".into(),
            ..spread()
        };
        assert!(alter(&spread(), &changed, Quote::Needed).is_err());
    }
}
