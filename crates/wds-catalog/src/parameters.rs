//! The parameters a script asks values for as it runs: `:name`, `${name}`,
//! `?` (not on PostgreSQL, where it is a JSON operator), and Oracle's
//! `&name`. Values go into the SQL as they are written.

use std::ops::Range;

use crate::Dialect;
use crate::sql_edit::{Scanned, Syntax, scan};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    /// As written, without Oracle's `&&` and trailing `.`; `None` for `?`.
    pub name: Option<String>,
    pub range: Range<usize>,
}

/// `text` with comments, strings and quoted names blanked out, so what is
/// left is code; it keeps every byte's place.
fn code(text: &str, syntax: Syntax) -> Vec<u8> {
    let mut code = text.as_bytes().to_vec();
    scan(text, syntax, |found| {
        let blank = match found {
            Scanned::Comment(range) => Some(range),
            Scanned::Other(range) => {
                let s = &text[range.clone()];
                let quoted = s.starts_with(['\'', '"', '`', '['])
                    || (s.len() > 1 && s.starts_with('$') && s.ends_with('$'));
                quoted.then_some(range)
            }
            _ => None,
        };
        if let Some(range) = blank {
            code[range].fill(b' ');
        }
    });
    code
}

fn name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80
}

fn name_part(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$' | b'#') || c >= 0x80
}

/// The length of the name at the start of `bytes`.
fn name_len(bytes: &[u8]) -> usize {
    match bytes.first() {
        Some(&c) if name_start(c) => bytes.iter().take_while(|&&c| name_part(c)).count(),
        _ => 0,
    }
}

/// The parameters of `text`, in order. A routine's or trigger's definition
/// has none but `${name}`: its `:new` is no parameter.
pub fn find(text: &str, dialect: Option<Dialect>) -> Vec<Parameter> {
    let code = code(text, Syntax::of(dialect));
    crate::format::statement_ranges(text, dialect)
        .into_iter()
        .flat_map(|range| in_statement(text, &code, range, dialect))
        .collect()
}

fn in_statement(
    text: &str,
    code: &[u8],
    range: Range<usize>,
    dialect: Option<Dialect>,
) -> Vec<Parameter> {
    let defines = String::from_utf8_lossy(&code[range.clone()])
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .find(|word| !word.is_empty())
        .is_some_and(|first| {
            first.eq_ignore_ascii_case("create") || first.eq_ignore_ascii_case("alter")
        });
    let oracle = dialect == Some(Dialect::Oracle);
    let mut found = Vec::new();
    let mut ix = range.start;
    while ix < range.end {
        let before = ix.checked_sub(1).map(|b| code[b]);
        let rest = &code[ix..range.end];
        match code[ix] {
            b'$' if rest.get(1) == Some(&b'{') => {
                let len = name_len(&rest[2..]);
                if len > 0 && rest.get(2 + len) == Some(&b'}') {
                    let end = ix + 3 + len;
                    found.push(Parameter {
                        name: Some(text[ix..end].to_owned()),
                        range: ix..end,
                    });
                    ix = end;
                    continue;
                }
            }
            b':' if !defines => {
                let after_value =
                    before.is_some_and(|b| name_part(b) || matches!(b, b':' | b')' | b']'));
                let len = name_len(&rest[1..]);
                if !after_value && len > 0 {
                    let end = ix + 1 + len;
                    found.push(Parameter {
                        name: Some(text[ix..end].to_owned()),
                        range: ix..end,
                    });
                    ix = end;
                    continue;
                }
            }
            b'?' if !defines && dialect != Some(Dialect::Postgres) => {
                found.push(Parameter {
                    name: None,
                    range: ix..ix + 1,
                });
            }
            b'&' if oracle && !defines => {
                let amps = if rest.get(1) == Some(&b'&') { 2 } else { 1 };
                let len = name_len(&rest[amps..]);
                if len > 0 {
                    let name_end = ix + amps + len;
                    let end = name_end + usize::from(code.get(name_end) == Some(&b'.'));
                    found.push(Parameter {
                        name: Some(format!("&{}", &text[ix + amps..name_end])),
                        range: ix..end,
                    });
                    ix = end;
                    continue;
                }
            }
            _ => {}
        }
        ix += 1;
    }
    found
}

/// `text` with each parameter replaced by its value.
pub fn substitute(
    text: &str,
    parameters: &[Parameter],
    mut value: impl FnMut(&Parameter) -> String,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for parameter in parameters {
        out.push_str(&text[at..parameter.range.start]);
        out.push_str(&value(parameter));
        at = parameter.range.end;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(sql: &str, dialect: Option<Dialect>) -> Vec<String> {
        find(sql, dialect)
            .into_iter()
            .map(|p| p.name.unwrap_or_else(|| "?".into()))
            .collect()
    }

    #[test]
    fn finds_named_and_positional() {
        let ms = Some(Dialect::SqlServer);
        assert_eq!(
            names(
                "select * from t where a = :id and b = ? and c = ${schema}",
                ms
            ),
            [":id", "?", "${schema}"]
        );
        assert_eq!(
            names("select ':x', \"?\" -- :y ?\n from t /* ${z} */", ms),
            Vec::<String>::new()
        );
    }

    #[test]
    fn leaves_what_is_no_parameter() {
        let pg = Some(Dialect::Postgres);
        assert_eq!(
            names(
                "select a::int, b[1:n], data ? 'key' from t where x = :x",
                pg
            ),
            [":x"]
        );
        assert_eq!(names("select $1, $$:no$$ from t", pg), Vec::<String>::new());
        assert_eq!(
            names("alter table t add b int;\nselect * from t where a = :a", pg),
            [":a"]
        );
        let my = Some(Dialect::MySql);
        assert_eq!(names("set @a := 1; select @a", my), Vec::<String>::new());
        let ora = Some(Dialect::Oracle);
        assert_eq!(
            names(
                "create trigger t before insert on x for each row begin :new.a := 1; end;",
                ora
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn oracle_substitution_variables() {
        let ora = Some(Dialect::Oracle);
        let sql = "select * from &&owner..tab where id = &id";
        let found = find(sql, ora);
        assert_eq!(names(sql, ora), ["&owner", "&id"]);
        let values = ["HR", "7"];
        let mut next = values.iter();
        let out = substitute(sql, &found, |_| next.next().unwrap().to_string());
        assert_eq!(out, "select * from HR.tab where id = 7");
        // Elsewhere & is an operator.
        assert_eq!(
            names("select a & b from t", Some(Dialect::MySql)),
            Vec::<String>::new()
        );
    }
}
