//! Domains of PostgreSQL: a type with a default, NOT NULL and CHECK
//! constraints.

use super::table::{alter_grants, literal, qualified};
use super::text;
use crate::Row;
use crate::forms::DomainDef;
use crate::postgres::ddl::{self, Quote};
use crate::scripts::{Reads, ScriptOptions, Verb};
use crate::table::{Privilege, grant_list, unwrap_parens};

macro_rules! domain_oid {
    () => {
        "pg_catalog.to_regtype(pg_catalog.quote_ident(?) || '.' || pg_catalog.quote_ident(?))"
    };
}

/// One row: (type, collation, default, not null, comment). Takes the
/// schema and name.
const DOMAIN: &str = concat!(
    "select pg_catalog.format_type(t.typbasetype, t.typtypmod),\n",
    "  case when t.typcollation <> 0 and t.typcollation <> b.typcollation\n",
    "    then pg_catalog.quote_ident(c.collname) else '' end,\n",
    "  coalesce(t.typdefault, ''), case when t.typnotnull then '1' else '0' end,\n",
    "  coalesce(pg_catalog.obj_description(t.oid, 'pg_type'), '')\n",
    "from pg_catalog.pg_type t\n",
    "join pg_catalog.pg_type b on b.oid = t.typbasetype\n",
    "left join pg_catalog.pg_collation c on c.oid = t.typcollation\n",
    "where t.typtype = 'd' and t.oid = ",
    domain_oid!()
);

/// (name, definition) of its CHECK constraints. Takes the schema and name.
const CHECKS: &str = concat!(
    "select c.conname, pg_catalog.pg_get_constraintdef(c.oid, true)\n",
    "from pg_catalog.pg_constraint c\n",
    "where c.contype = 'c' and c.contypid = ",
    domain_oid!(),
    "\norder by c.conname"
);

/// (grantee, privilege, grantable) but the owner's. Takes the schema and
/// name.
const GRANTS: &str = concat!(
    "select case when x.grantee = 0 then 'PUBLIC' else pg_catalog.pg_get_userbyid(x.grantee) end,\n",
    "  x.privilege_type, case when x.is_grantable then '1' else '0' end\n",
    "from pg_catalog.pg_type t\n",
    "cross join lateral pg_catalog.aclexplode(t.typacl) x\n",
    "where t.oid = ",
    domain_oid!(),
    " and x.grantee <> t.typowner\n",
    "order by 1, 2"
);

pub const PRIVILEGES: [Privilege; 1] = [Privilege::Usage];

pub fn reads(schema: &str, name: &str) -> Reads {
    let params = vec![schema.to_owned(), name.to_owned()];
    [DOMAIN, CHECKS, GRANTS]
        .into_iter()
        .map(|sql| (sql, params.clone()))
        .collect()
}

pub fn def(schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<DomainDef> {
    let row = rows[0].first()?;
    Some(DomainDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        data_type: text(row, 0),
        collation: text(row, 1),
        default: text(row, 2),
        not_null: text(row, 3) == "1",
        checks: rows[1]
            .iter()
            .map(|row| (text(row, 0), condition(&text(row, 1)).to_owned()))
            .collect(),
        comment: text(row, 4),
        grants: grant_list(&rows[2], &PRIVILEGES),
    })
}

/// "VALUE > 0" from "CHECK (VALUE > 0)".
fn condition(definition: &str) -> &str {
    let definition = definition.trim();
    let check = definition
        .get(..5)
        .filter(|word| word.eq_ignore_ascii_case("CHECK"))
        .map_or(definition, |_| definition[5..].trim_start());
    unwrap_parens(check)
}

fn check(name: &str, condition: &str, quote: Quote) -> String {
    if name.is_empty() {
        format!("CHECK ({condition})")
    } else {
        format!("CONSTRAINT {} CHECK ({condition})", ddl::name(name, quote))
    }
}

fn comment_on(domain: &str, comment: &str) -> String {
    let comment = if comment.is_empty() {
        "NULL".to_owned()
    } else {
        literal(comment)
    };
    format!("COMMENT ON DOMAIN {domain} IS {comment}")
}

pub fn create(def: &DomainDef, quote: Quote) -> Vec<String> {
    let domain = qualified(&def.schema, &def.name, quote);
    let mut sql = format!("CREATE DOMAIN {domain} AS {}", def.data_type.trim());
    if !def.collation.is_empty() {
        sql.push_str(&format!("\n    COLLATE {}", def.collation));
    }
    if !def.default.is_empty() {
        sql.push_str(&format!("\n    DEFAULT {}", def.default));
    }
    if def.not_null {
        sql.push_str("\n    NOT NULL");
    }
    for (name, condition) in &def.checks {
        sql.push_str(&format!("\n    {}", check(name, condition, quote)));
    }
    let mut statements = vec![sql];
    if !def.comment.is_empty() {
        statements.push(comment_on(&domain, &def.comment));
    }
    statements
}

/// The type and collation stay: ALTER DOMAIN cannot change them. A changed
/// condition is dropped and added again.
pub fn alter(old: &DomainDef, new: &DomainDef, quote: Quote) -> Vec<String> {
    let mut domain = qualified(&old.schema, &old.name, quote);
    let mut statements = Vec::new();
    if new.default != old.default {
        statements.push(if new.default.is_empty() {
            format!("ALTER DOMAIN {domain} DROP DEFAULT")
        } else {
            format!("ALTER DOMAIN {domain} SET DEFAULT {}", new.default)
        });
    }
    if new.not_null != old.not_null {
        let change = if new.not_null { "SET" } else { "DROP" };
        statements.push(format!("ALTER DOMAIN {domain} {change} NOT NULL"));
    }
    let kept = |list: &[(String, String)], (name, condition): &(String, String)| {
        list.iter().any(|(n, c)| n == name && c == condition)
    };
    for old_check in &old.checks {
        if !kept(&new.checks, old_check) {
            statements.push(format!(
                "ALTER DOMAIN {domain} DROP CONSTRAINT {}",
                ddl::name(&old_check.0, quote)
            ));
        }
    }
    for new_check in &new.checks {
        if !kept(&old.checks, new_check) {
            statements.push(format!(
                "ALTER DOMAIN {domain} ADD {}",
                check(&new_check.0, &new_check.1, quote)
            ));
        }
    }
    if new.name != old.name {
        statements.push(format!(
            "ALTER DOMAIN {domain} RENAME TO {}",
            ddl::name(&new.name, quote)
        ));
        domain = qualified(&old.schema, &new.name, quote);
    }
    if new.comment != old.comment {
        statements.push(comment_on(&domain, &new.comment));
    }
    statements.extend(alter_grants(
        &format!("DOMAIN {domain}"),
        &old.grants,
        &new.grants,
        quote,
    ));
    statements
}

pub fn drop(schema: &str, name: &str, quote: Quote) -> String {
    format!("DROP DOMAIN {}", qualified(schema, name, quote))
}

/// Script Object of a domain, from the rows of [`reads`]: CREATE as the
/// form makes it, an ALTER to fill in, DROP, and the USAGE granted.
pub fn script(
    schema: &str,
    name: &str,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let target = qualified(schema, name, o.quote);
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!("DROP DOMAIN {exists}{target}");
    Ok(match verb {
        Verb::Drop => vec![drop],
        Verb::Alter => vec![format!(
            "ALTER DOMAIN {target}\n{}ADD CONSTRAINT <CONSTRAINT_NAME> CHECK (<CONDITION>)",
            " ".repeat(o.indent)
        )],
        Verb::Grant | Verb::Revoke => super::datatype::usage_script(
            &format!("DOMAIN {target}"),
            &rows[2],
            verb == Verb::Grant,
            o,
        ),
        _ => {
            let def = def(schema, name, rows)
                .ok_or_else(|| format!("The domain {schema}.{name} no longer exists."))?;
            let mut statements = if o.drop_first { vec![drop] } else { Vec::new() };
            statements.extend(create(&def, o.quote));
            statements
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level_cm() -> DomainDef {
        DomainDef {
            schema: "hydro".into(),
            name: "level_cm".into(),
            data_type: "numeric(7,1)".into(),
            checks: vec![("level_cm_check".into(), "VALUE >= 0".into())],
            ..Default::default()
        }
    }

    #[test]
    fn reads_the_condition() {
        assert_eq!(
            condition("CHECK (VALUE >= 0::numeric)"),
            "VALUE >= 0::numeric"
        );
        assert_eq!(
            condition("CHECK ((VALUE > 0) AND (VALUE < 9))"),
            "(VALUE > 0) AND (VALUE < 9)"
        );
    }

    #[test]
    fn creates_and_alters() {
        let def = DomainDef {
            default: "0".into(),
            not_null: true,
            comment: "Water level".into(),
            ..level_cm()
        };
        assert_eq!(
            create(&def, Quote::Needed),
            [
                "CREATE DOMAIN hydro.level_cm AS numeric(7,1)\n    DEFAULT 0\n    NOT NULL\n    CONSTRAINT level_cm_check CHECK (VALUE >= 0)",
                "COMMENT ON DOMAIN hydro.level_cm IS 'Water level'",
            ]
        );
        let changed = DomainDef {
            name: "level".into(),
            default: String::new(),
            checks: vec![("level_cm_check".into(), "VALUE >= -10".into())],
            comment: String::new(),
            ..def.clone()
        };
        assert_eq!(
            alter(&def, &changed, Quote::Needed),
            [
                "ALTER DOMAIN hydro.level_cm DROP DEFAULT",
                "ALTER DOMAIN hydro.level_cm DROP CONSTRAINT level_cm_check",
                "ALTER DOMAIN hydro.level_cm ADD CONSTRAINT level_cm_check CHECK (VALUE >= -10)",
                "ALTER DOMAIN hydro.level_cm RENAME TO level",
                "COMMENT ON DOMAIN hydro.level IS NULL",
            ]
        );
        assert!(alter(&def, &def, Quote::Needed).is_empty());
    }
}
