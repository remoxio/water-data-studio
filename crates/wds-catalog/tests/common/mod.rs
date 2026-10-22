//! Checks shared by the dialect tests.

use wds_catalog::scripts::Verb;

/// A script does what its menu entry says: ALTER alters, CREATE OR REPLACE
/// replaces, CREATE makes it without replacing.
pub fn says_what_it_does(verb: Verb, statements: &[String]) {
    let Some(first) = statements
        .iter()
        .map(|sql| leading(sql))
        .find(|sql| verb == Verb::Drop || !sql.starts_with("DROP "))
    else {
        return;
    };
    let ok = match verb {
        Verb::Alter => first.starts_with("ALTER "),
        Verb::CreateOrReplace => first.starts_with("CREATE OR REPLACE "),
        Verb::Create | Verb::CreateFull => !first.starts_with("CREATE OR "),
        _ => true,
    };
    assert!(ok, "{} writes {first}", verb.label());
}

/// The statement's words in upper case, after its comments and MariaDB's
/// SET STATEMENT … FOR.
fn leading(sql: &str) -> String {
    let mut rest = sql.trim_start();
    loop {
        if let Some(line) = rest.strip_prefix("--") {
            rest = line
                .split_once('\n')
                .map_or("", |(_, next)| next)
                .trim_start();
        } else if let Some(block) = rest.strip_prefix("/*") {
            rest = block
                .split_once("*/")
                .map_or("", |(_, next)| next)
                .trim_start();
        } else {
            break;
        }
    }
    let words = rest
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase();
    match words.strip_prefix("SET STATEMENT ") {
        Some(set) => set
            .split_once(" FOR ")
            .map_or(set, |(_, sql)| sql)
            .to_owned(),
        None => words,
    }
}
