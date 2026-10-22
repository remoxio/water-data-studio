//! Tablespaces of PostgreSQL: owner, directory, planner options, comment
//! and who may make objects in them. CREATE TABLESPACE runs outside a
//! transaction; the rest of the form's statements after it.

use super::ddl;
use super::table::{grant_changes, literal};
use crate::forms::TablespaceDef;
use crate::scripts::Reads;
use crate::table::{Grant, Privilege, grant_list};
use crate::tree::text;
use crate::{Quote, Row};

pub const OPTIONS: &[&str] = &[
    "seq_page_cost",
    "random_page_cost",
    "effective_io_concurrency",
    "maintenance_io_concurrency",
];

pub const PRIVILEGES: [Privilege; 1] = [Privilege::Create];

/// One row: (owner, directory, options as `k=v` joined by commas,
/// comment). Takes the name.
const TABLESPACE: &str = "\
select pg_catalog.pg_get_userbyid(spcowner), pg_catalog.pg_tablespace_location(oid),
  coalesce(array_to_string(spcoptions, ','), ''),
  coalesce(pg_catalog.shobj_description(oid, 'pg_tablespace'), '')
from pg_catalog.pg_tablespace where spcname = ?";

/// (grantee, privilege, '1' with grant option). Takes the name.
const GRANTS: &str = "\
select case when a.grantee = 0 then 'PUBLIC' else pg_catalog.pg_get_userbyid(a.grantee) end,
  a.privilege_type, case when a.is_grantable then '1' else '0' end
from pg_catalog.pg_tablespace t
cross join lateral pg_catalog.aclexplode(t.spcacl) a
where t.spcname = ? and a.grantee <> t.spcowner
order by 1, 2";

pub fn reads(name: &str) -> Reads {
    let named = vec![name.to_owned()];
    vec![(TABLESPACE, named.clone()), (GRANTS, named)]
}

pub fn def(name: &str, rows: &[Vec<Row>]) -> Option<TablespaceDef> {
    let row = rows[0].first()?;
    let set = text(row, 2);
    let options = OPTIONS
        .iter()
        .map(|option| {
            let value = set
                .split(',')
                .filter_map(|pair| pair.split_once('='))
                .find(|(k, _)| k == option)
                .map(|(_, v)| v.to_owned())
                .unwrap_or_default();
            ((*option).to_owned(), value)
        })
        .collect();
    Some(TablespaceDef {
        name: name.to_owned(),
        owner: text(row, 0),
        location: text(row, 1),
        options,
        comment: text(row, 3),
        grants: grant_list(&rows[1], &PRIVILEGES),
    })
}

fn grantee(name: &str, quote: Quote) -> String {
    if name == "PUBLIC" {
        name.to_owned()
    } else {
        ddl::name(name, quote)
    }
}

fn alter_grants(target: &str, old: &[Grant], new: &[Grant], quote: Quote) -> Vec<String> {
    let none = Default::default();
    let mut statements = Vec::new();
    for grant in new.iter().filter(|g| !g.grantee.is_empty()) {
        let before = old
            .iter()
            .find(|o| o.grantee == grant.grantee)
            .map_or(&none, |o| &o.privileges);
        statements.extend(grant_changes(
            target,
            &grantee(&grant.grantee, quote),
            before,
            &grant.privileges,
        ));
    }
    for o in old
        .iter()
        .filter(|o| !new.iter().any(|g| g.grantee == o.grantee))
    {
        statements.extend(grant_changes(
            target,
            &grantee(&o.grantee, quote),
            &o.privileges,
            &none,
        ));
    }
    statements
}

fn set(options: &[(String, String)]) -> Vec<String> {
    options
        .iter()
        .filter(|(_, v)| !v.trim().is_empty())
        .map(|(k, v)| format!("{k} = {}", v.trim()))
        .collect()
}

pub fn create(def: &TablespaceDef, quote: Quote) -> Vec<String> {
    let name = ddl::name(&def.name, quote);
    let mut create = format!("CREATE TABLESPACE {name}");
    if !def.owner.trim().is_empty() {
        create.push_str(&format!(" OWNER {}", ddl::name(def.owner.trim(), quote)));
    }
    create.push_str(&format!(" LOCATION {}", literal(def.location.trim())));
    let options = set(&def.options);
    if !options.is_empty() {
        create.push_str(&format!(" WITH ({})", options.join(", ")));
    }
    let mut statements = vec![create];
    if !def.comment.trim().is_empty() {
        statements.push(format!(
            "COMMENT ON TABLESPACE {name} IS {}",
            literal(def.comment.trim())
        ));
    }
    statements.extend(alter_grants(
        &format!("TABLESPACE {name}"),
        &[],
        &def.grants,
        quote,
    ));
    statements
}

pub fn alter(old: &TablespaceDef, new: &TablespaceDef, quote: Quote) -> Vec<String> {
    let mut name = ddl::name(&old.name, quote);
    let mut statements = Vec::new();
    if old.name != new.name {
        let renamed = ddl::name(&new.name, quote);
        statements.push(format!("ALTER TABLESPACE {name} RENAME TO {renamed}"));
        name = renamed;
    }
    if old.owner != new.owner && !new.owner.trim().is_empty() {
        statements.push(format!(
            "ALTER TABLESPACE {name} OWNER TO {}",
            ddl::name(new.owner.trim(), quote)
        ));
    }
    let before = |option: &str| {
        old.options
            .iter()
            .find(|(k, _)| k == option)
            .map_or("", |(_, v)| v.trim())
    };
    let changed: Vec<(String, String)> = new
        .options
        .iter()
        .filter(|(k, v)| before(k) != v.trim())
        .cloned()
        .collect();
    let to_set = set(&changed);
    if !to_set.is_empty() {
        statements.push(format!(
            "ALTER TABLESPACE {name} SET ({})",
            to_set.join(", ")
        ));
    }
    let reset: Vec<&str> = changed
        .iter()
        .filter(|(_, v)| v.trim().is_empty())
        .map(|(k, _)| k.as_str())
        .collect();
    if !reset.is_empty() {
        statements.push(format!(
            "ALTER TABLESPACE {name} RESET ({})",
            reset.join(", ")
        ));
    }
    if old.comment.trim() != new.comment.trim() {
        let comment = match new.comment.trim() {
            "" => "NULL".to_owned(),
            comment => literal(comment),
        };
        statements.push(format!("COMMENT ON TABLESPACE {name} IS {comment}"));
    }
    statements.extend(alter_grants(
        &format!("TABLESPACE {name}"),
        &old.grants,
        &new.grants,
        quote,
    ));
    statements
}

pub fn drop(name: &str, quote: Quote) -> String {
    format!("DROP TABLESPACE {}", ddl::name(name, quote))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_alters() {
        let def = TablespaceDef {
            name: "fast".into(),
            owner: "postgres".into(),
            location: "/srv/fast".into(),
            options: vec![("random_page_cost".into(), "1.1".into())],
            comment: "SSD".into(),
            ..TablespaceDef::default()
        };
        assert_eq!(
            create(&def, Quote::Needed),
            [
                "CREATE TABLESPACE fast OWNER postgres LOCATION '/srv/fast' WITH (random_page_cost = 1.1)",
                "COMMENT ON TABLESPACE fast IS 'SSD'",
            ]
        );
        let changed = TablespaceDef {
            name: "quick".into(),
            options: vec![
                ("random_page_cost".into(), String::new()),
                ("seq_page_cost".into(), "0.5".into()),
            ],
            ..def.clone()
        };
        assert_eq!(
            alter(&def, &changed, Quote::Needed),
            [
                "ALTER TABLESPACE fast RENAME TO quick",
                "ALTER TABLESPACE quick SET (seq_page_cost = 0.5)",
                "ALTER TABLESPACE quick RESET (random_page_cost)",
            ]
        );
    }
}
