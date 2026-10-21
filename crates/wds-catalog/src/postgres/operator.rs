//! Operators of PostgreSQL: a symbol for a function of one or two operand
//! types. Overloaded ones share the symbol, so they are found by it and
//! their operand types, as the tree lists them.

use super::table::literal;
use super::text;
use crate::Row;
use crate::forms::OperatorDef;
use crate::postgres::ddl::{self, Quote};
use crate::scripts::{Reads, ScriptOptions, Verb};

/// One row: (name, left type, right type, function, commutator, negator,
/// restrict, join, hashes, merges, comment). Takes the schema and the name
/// with its operand types.
const OPERATOR: &str = concat!(
    "select o.oprname,\n  ",
    type_name!("o.oprleft"),
    ",\n  ",
    type_name!("o.oprright"),
    ",\n  ",
    function_name!("o.oprcode"),
    ",\n  ",
    operator_name!("o.oprcom"),
    ",\n  ",
    operator_name!("o.oprnegate"),
    ",\n  ",
    function_name!("o.oprrest"),
    ",\n  ",
    function_name!("o.oprjoin"),
    ",\n",
    "  case when o.oprcanhash then '1' else '0' end,\n",
    "  case when o.oprcanmerge then '1' else '0' end,\n",
    "  coalesce(pg_catalog.obj_description(o.oid, 'pg_operator'), '')\n",
    "from pg_catalog.pg_operator o\n",
    "join pg_catalog.pg_namespace n on n.oid = o.oprnamespace\n",
    "where n.nspname = ? and ",
    operator_listed!(),
    " = ?"
);

pub fn reads(schema: &str, listed: &str) -> Reads {
    vec![(OPERATOR, vec![schema.to_owned(), listed.to_owned()])]
}

pub fn def(schema: &str, rows: &[Vec<Row>]) -> Option<OperatorDef> {
    let row = rows[0].first()?;
    Some(OperatorDef {
        schema: schema.to_owned(),
        name: text(row, 0),
        left: text(row, 1),
        right: text(row, 2),
        function: text(row, 3),
        commutator: text(row, 4),
        negator: text(row, 5),
        restrict: text(row, 6),
        join: text(row, 7),
        hashes: text(row, 8) == "1",
        merges: text(row, 9) == "1",
        comment: text(row, 10),
    })
}

/// "hydro.<->": a symbol takes no quotes.
fn name(def: &OperatorDef, quote: Quote) -> String {
    format!("{}.{}", ddl::name(&def.schema, quote), def.name)
}

/// "hydro.<-> (hydro.geo_point, hydro.geo_point)".
fn signature(def: &OperatorDef, quote: Quote) -> String {
    let left = if def.left.is_empty() {
        "NONE"
    } else {
        def.left.trim()
    };
    format!("{} ({left}, {})", name(def, quote), def.right.trim())
}

fn comment_on(def: &OperatorDef, quote: Quote) -> String {
    let comment = if def.comment.is_empty() {
        "NULL".to_owned()
    } else {
        literal(&def.comment)
    };
    format!("COMMENT ON OPERATOR {} IS {comment}", signature(def, quote))
}

pub fn create(def: &OperatorDef, quote: Quote) -> Vec<String> {
    let mut options = vec![format!("FUNCTION = {}", def.function.trim())];
    if !def.left.trim().is_empty() {
        options.push(format!("LEFTARG = {}", def.left.trim()));
    }
    options.push(format!("RIGHTARG = {}", def.right.trim()));
    for (option, value) in [
        ("COMMUTATOR", &def.commutator),
        ("NEGATOR", &def.negator),
        ("RESTRICT", &def.restrict),
        ("JOIN", &def.join),
    ] {
        if !value.trim().is_empty() {
            options.push(format!("{option} = {}", value.trim()));
        }
    }
    if def.hashes {
        options.push("HASHES".into());
    }
    if def.merges {
        options.push("MERGES".into());
    }
    let mut statements = vec![format!(
        "CREATE OPERATOR {} (\n    {}\n)",
        name(def, quote),
        options.join(",\n    ")
    )];
    if !def.comment.is_empty() {
        statements.push(comment_on(def, quote));
    }
    statements
}

/// PostgreSQL sets the estimators anew, a commutator or negator only where
/// there is none, and HASHES or MERGES only on; the symbol, operand types
/// and function stay.
pub fn alter(old: &OperatorDef, new: &OperatorDef, quote: Quote) -> Result<Vec<String>, String> {
    let same = |a: &str, b: &str| a.trim() == b.trim();
    if !same(&old.name, &new.name)
        || !same(&old.left, &new.left)
        || !same(&old.right, &new.right)
        || !same(&old.function, &new.function)
    {
        return Err(
            "PostgreSQL cannot change an operator's symbol, operand types or function: \
             drop it and create it anew."
                .into(),
        );
    }
    let mut set = Vec::new();
    for (option, before, after) in [
        ("RESTRICT", &old.restrict, &new.restrict),
        ("JOIN", &old.join, &new.join),
    ] {
        if !same(before, after) {
            let value = if after.trim().is_empty() {
                "NONE"
            } else {
                after.trim()
            };
            set.push(format!("{option} = {value}"));
        }
    }
    for (option, before, after) in [
        ("COMMUTATOR", &old.commutator, &new.commutator),
        ("NEGATOR", &old.negator, &new.negator),
    ] {
        if same(before, after) {
            continue;
        }
        if !before.trim().is_empty() {
            return Err(format!(
                "PostgreSQL cannot change or remove the {} of an operator once set.",
                option.to_lowercase()
            ));
        }
        set.push(format!("{option} = {}", after.trim()));
    }
    for (option, before, after) in [
        ("HASHES", old.hashes, new.hashes),
        ("MERGES", old.merges, new.merges),
    ] {
        match (before, after) {
            (false, true) => set.push(option.into()),
            (true, false) => {
                return Err(format!(
                    "PostgreSQL cannot turn {option} off once an operator has it."
                ));
            }
            _ => {}
        }
    }
    let mut statements = Vec::new();
    if !set.is_empty() {
        statements.push(format!(
            "ALTER OPERATOR {} SET ({})",
            signature(old, quote),
            set.join(", ")
        ));
    }
    if new.comment != old.comment {
        statements.push(comment_on(new, quote));
    }
    Ok(statements)
}

pub fn drop(def: &OperatorDef, quote: Quote) -> String {
    format!("DROP OPERATOR {}", signature(def, quote))
}

/// Script Object of an operator, from the rows of [`reads`].
pub fn script(
    schema: &str,
    listed: &str,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let def = def(schema, rows)
        .ok_or_else(|| format!("The operator {schema}.{listed} no longer exists."))?;
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!("DROP OPERATOR {exists}{}", signature(&def, o.quote));
    Ok(match verb {
        Verb::Drop => vec![drop],
        Verb::Alter => vec![format!(
            "ALTER OPERATOR {}\n{}SET (RESTRICT = <RESTRICT_FUNCTION>, JOIN = <JOIN_FUNCTION>)",
            signature(&def, o.quote),
            " ".repeat(o.indent)
        )],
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

    fn distance() -> OperatorDef {
        OperatorDef {
            schema: "hydro".into(),
            name: "<->".into(),
            left: "hydro.geo_point".into(),
            right: "hydro.geo_point".into(),
            function: "hydro.geo_distance_km".into(),
            commutator: "OPERATOR(hydro.<->)".into(),
            ..Default::default()
        }
    }

    #[test]
    fn creates_with_its_options() {
        let def = OperatorDef {
            comment: "Kilometres apart".into(),
            ..distance()
        };
        assert_eq!(
            create(&def, Quote::Needed),
            [
                "CREATE OPERATOR hydro.<-> (\n    FUNCTION = hydro.geo_distance_km,\n    LEFTARG = hydro.geo_point,\n    RIGHTARG = hydro.geo_point,\n    COMMUTATOR = OPERATOR(hydro.<->)\n)",
                "COMMENT ON OPERATOR hydro.<-> (hydro.geo_point, hydro.geo_point) IS 'Kilometres apart'",
            ]
        );
    }

    #[test]
    fn alters_what_postgres_lets() {
        let old = distance();
        let new = OperatorDef {
            restrict: "scalarltsel".into(),
            hashes: true,
            ..old.clone()
        };
        assert_eq!(
            alter(&old, &new, Quote::Needed).unwrap(),
            [
                "ALTER OPERATOR hydro.<-> (hydro.geo_point, hydro.geo_point) SET (RESTRICT = scalarltsel, HASHES)"
            ]
        );
        let recommuted = OperatorDef {
            commutator: "<->".into(),
            ..old.clone()
        };
        assert!(alter(&old, &recommuted, Quote::Needed).is_err());
        let prefix = OperatorDef {
            left: String::new(),
            ..old
        };
        assert_eq!(
            drop(&prefix, Quote::Needed),
            "DROP OPERATOR hydro.<-> (NONE, hydro.geo_point)"
        );
    }
}
