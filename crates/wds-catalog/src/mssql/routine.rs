//! Stored procedures and functions of SQL Server.

use super::{ddl, table};
use crate::forms::RoutineDef;
use crate::scripts::{Reads, replace_create};
use crate::table::{Privilege, grant_list};
use crate::tree::text;
use crate::{Folder, Quote, Row};

use Privilege::*;

/// One row, (definition, type), none for no such object; no definition
/// when it is encrypted or a CLR one. Takes the schema and name.
const ROUTINE: &str = "\
select m.definition, o.type from sys.objects o
left join sys.sql_modules m on m.object_id = o.object_id
where o.object_id = object_id(quotename(?) + '.' + quotename(?))";

/// (name, value) of its extended properties. Takes the schema and name.
pub(super) const PROPERTIES: &str = "\
select ep.name, coalesce(cast(ep.value as nvarchar(4000)), '')
from sys.extended_properties ep
where ep.class = 1 and ep.minor_id = 0
  and ep.major_id = object_id(quotename(?) + '.' + quotename(?))
order by ep.name";

pub const PROCEDURE_PRIVILEGES: [Privilege; 5] =
    [Execute, Alter, Control, TakeOwnership, ViewDefinition];
pub const SCALAR_PRIVILEGES: [Privilege; 6] = [
    Execute,
    References,
    Alter,
    Control,
    TakeOwnership,
    ViewDefinition,
];
pub const TABLE_FUNCTION_PRIVILEGES: [Privilege; 9] = [
    Select,
    Insert,
    Update,
    Delete,
    References,
    Alter,
    Control,
    TakeOwnership,
    ViewDefinition,
];

fn keyword(folder: Folder) -> &'static str {
    match folder {
        Folder::Functions => "FUNCTION",
        _ => "PROCEDURE",
    }
}

fn noun(folder: Folder) -> &'static str {
    match folder {
        Folder::Functions => "function",
        _ => "procedure",
    }
}

pub fn new_source(folder: Folder) -> &'static str {
    match folder {
        Folder::Functions => "(@value int)\nRETURNS int\nAS\nBEGIN\n    RETURN @value;\nEND",
        _ => "    @value int = NULL\nAS\nBEGIN\n    SET NOCOUNT ON;\nEND",
    }
}

pub fn reads(schema: &str, name: &str) -> Reads {
    let params = vec![schema.to_owned(), name.to_owned()];
    vec![
        (ROUTINE, params.clone()),
        (table::GRANTS, params.clone()),
        (PROPERTIES, params),
    ]
}

/// The source opens with ALTER and the name as it is now: a renamed one's
/// text still has its old name.
pub fn def(
    folder: Folder,
    schema: &str,
    name: &str,
    rows: &[Vec<Row>],
    quote: Quote,
) -> Result<RoutineDef, String> {
    let noun = noun(folder);
    let row = rows[0]
        .first()
        .ok_or_else(|| format!("The {noun} {schema}.{name} no longer exists."))?;
    let definition = text(row, 0);
    if definition.trim().is_empty() {
        return Err(format!(
            "The {noun} {schema}.{name} has no definition to alter: it is encrypted, \
             or not written in Transact-SQL."
        ));
    }
    let privileges: &'static [Privilege] = match (folder, text(row, 1).trim()) {
        (Folder::Functions, "IF" | "TF" | "FT") => &TABLE_FUNCTION_PRIVILEGES,
        (Folder::Functions, _) => &SCALAR_PRIVILEGES,
        _ => &PROCEDURE_PRIVILEGES,
    };
    Ok(RoutineDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        procedure: folder == Folder::Procedures,
        source: statement(
            &definition,
            "ALTER",
            folder,
            &ddl::qualified(schema, name, quote),
        ),
        grants: grant_list(&rows[1], privileges),
        privileges,
        extended_properties: rows[2]
            .iter()
            .map(|row| (text(row, 0), text(row, 1)))
            .collect(),
        ..Default::default()
    })
}

/// The statement as written, opening with `verb PROCEDURE name` (or
/// FUNCTION) the forms' way; all after the name stays.
pub fn statement(definition: &str, verb: &str, folder: Folder, name: &str) -> String {
    let definition = definition.trim();
    let opening = ddl::split_opening(definition, keyword(folder)).or_else(|| {
        (folder == Folder::Procedures)
            .then(|| ddl::split_opening(definition, "PROC"))
            .flatten()
    });
    match opening {
        Some((lead, rest)) => format!("{lead}{verb} {} {name}{rest}", keyword(folder)),
        None => replace_create(definition, verb),
    }
}

/// `source` is what follows the name: a function's parameters follow it on
/// its line, a procedure's on the next.
pub fn create(folder: Folder, schema: &str, name: &str, source: &str, quote: Quote) -> String {
    let name = ddl::qualified(schema, name, quote);
    let source = source.trim_end().trim_start_matches(['\r', '\n']);
    let keyword = keyword(folder);
    if source.trim_start().starts_with('(') {
        format!("CREATE {keyword} {name} {}", source.trim_start())
    } else {
        format!("CREATE {keyword} {name}\n{source}")
    }
}

pub fn drop(folder: Folder, schema: &str, name: &str, quote: Quote) -> String {
    format!(
        "DROP {} {}",
        keyword(folder),
        ddl::qualified(schema, name, quote)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_with_the_name_as_it_is_now() {
        let definition = "-- acks\ncreate proc hydro.old_name\n    @code char(5)\nas\nbegin\nend;";
        assert_eq!(
            statement(definition, "ALTER", Folder::Procedures, "[hydro].[acks]"),
            "-- acks\nALTER PROCEDURE [hydro].[acks]\n    @code char(5)\nas\nbegin\nend;"
        );
        let function = "create function hydro.cm_to_m (@cm decimal(9, 1))\nreturns decimal(9, 3)";
        assert_eq!(
            statement(function, "CREATE", Folder::Functions, "hydro.cm_to_m"),
            "CREATE FUNCTION hydro.cm_to_m (@cm decimal(9, 1))\nreturns decimal(9, 3)"
        );
    }

    #[test]
    fn creates_from_what_follows_the_name() {
        assert_eq!(
            create(
                Folder::Functions,
                "hydro",
                "f",
                "(@a int)\nRETURNS int",
                Quote::Needed
            ),
            "CREATE FUNCTION hydro.f (@a int)\nRETURNS int"
        );
        assert_eq!(
            create(
                Folder::Procedures,
                "hydro",
                "p",
                "\n    @a int\nAS\nSELECT 1\n",
                Quote::Needed
            ),
            "CREATE PROCEDURE hydro.p\n    @a int\nAS\nSELECT 1"
        );
    }
}
