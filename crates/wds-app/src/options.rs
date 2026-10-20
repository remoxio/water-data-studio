//! File › Options: the settings, their pages, and options.json.

use std::collections::BTreeMap;
use std::{fs, io};

use gpui_kit::Global;
use serde_json::Value;
use wds_catalog::{Dialect, Quote};

use crate::registry::config_dir;

pub enum Kind {
    Check(bool),
    Text(&'static str),
    Number(u32),
    /// The first choice is the default.
    Choice(&'static [&'static str]),
}

pub struct Setting {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: Kind,
}

pub struct Page {
    pub path: [&'static str; 2],
    pub settings: &'static [Setting],
}

pub const SEPARATOR: &str = "scripting.statement_separator";
pub const DROP_ON_CREATE: &str = "scripting.drop_on_create";
/// The settings every dialect's Scripts page has.
pub struct ScriptKeys {
    pub page: usize,
    pub quote: &'static str,
    pub qualify: &'static str,
    pub separator: &'static str,
    pub quote_table_completion: &'static str,
    pub quote_column_completion: &'static str,
    pub completion_case: &'static str,
}

pub fn script_keys(dialect: Dialect) -> ScriptKeys {
    match dialect {
        Dialect::Postgres => ScriptKeys {
            page: SCRIPTS_POSTGRES,
            quote: "postgres.quote_identifier",
            qualify: "postgres.qualify_with_schema",
            separator: "postgres.statement_separator",
            quote_table_completion: "postgres.quote_table_completion",
            quote_column_completion: "postgres.quote_column_completion",
            completion_case: "postgres.completion_case",
        },
        Dialect::SqlServer => ScriptKeys {
            page: SCRIPTS_SQL_SERVER,
            quote: "sqlserver.quote_identifier",
            qualify: "sqlserver.qualify_with_schema",
            separator: "sqlserver.statement_separator",
            quote_table_completion: "sqlserver.quote_table_completion",
            quote_column_completion: "sqlserver.quote_column_completion",
            completion_case: "sqlserver.completion_case",
        },
        Dialect::MySql => ScriptKeys {
            page: SCRIPTS_MYSQL,
            quote: "mysql.quote_identifier",
            qualify: "mysql.qualify_with_database",
            separator: "mysql.statement_separator",
            quote_table_completion: "mysql.quote_table_completion",
            quote_column_completion: "mysql.quote_column_completion",
            completion_case: "mysql.completion_case",
        },
        Dialect::MariaDb => ScriptKeys {
            page: SCRIPTS_MARIADB,
            quote: "mariadb.quote_identifier",
            qualify: "mariadb.qualify_with_database",
            separator: "mariadb.statement_separator",
            quote_table_completion: "mariadb.quote_table_completion",
            quote_column_completion: "mariadb.quote_column_completion",
            completion_case: "mariadb.completion_case",
        },
    }
}
pub const AUTO_COMPLETE: &str = "auto_completion.enabled";

const QUOTE: &[&str] = &["None", "Always"];

pub const GENERAL_APPEARANCE: usize = 0;
pub const GENERAL_SCRIPTING: usize = 1;
pub const SCRIPTS_POSTGRES: usize = 3;
pub const SCRIPTS_SQL_SERVER: usize = 4;
pub const SCRIPTS_MYSQL: usize = 5;
pub const SCRIPTS_MARIADB: usize = 6;
pub const TAB_POSITION: &str = "documents.tab_position";
/// "Follow system" follows the desktop's light or dark mode.
pub const THEME: &str = "appearance.theme";
const COMPLETION_CASE: &[&str] = &["Default", "Upper", "Lower"];

pub const PAGES: &[Page] = &[
    Page {
        path: ["General", "Appearance"],
        settings: &[
            Setting {
                key: THEME,
                label: "Theme",
                kind: Kind::Choice(&["Follow system", "Light mode", "Dark mode"]),
            },
            Setting {
                key: TAB_POSITION,
                label: "Document Tabs",
                kind: Kind::Choice(&["Top", "Bottom", "Left", "Right"]),
            },
        ],
    },
    Page {
        path: ["General", "Scripting"],
        settings: &[
            Setting {
                key: "scripting.indentation",
                label: "Indentation",
                kind: Kind::Number(4),
            },
            Setting {
                key: SEPARATOR,
                label: "Statement Separator",
                kind: Kind::Text("GO"),
            },
            Setting {
                key: DROP_ON_CREATE,
                label: "Script DROP on CREATE",
                kind: Kind::Check(false),
            },
            Setting {
                key: "scripting.grant_on_create",
                label: "Script GRANT on CREATE",
                kind: Kind::Check(false),
            },
            Setting {
                key: "scripting.format_select",
                label: "Format SELECT script when scripting",
                kind: Kind::Check(false),
            },
            Setting {
                key: "scripting.conditional_drop_tables",
                label: "Use conditional DROP DDL for Tables",
                kind: Kind::Check(false),
            },
        ],
    },
    Page {
        path: ["General", "Auto Completion"],
        settings: &[Setting {
            key: AUTO_COMPLETE,
            label: "Enable Auto Completion",
            kind: Kind::Check(true),
        }],
    },
    Page {
        path: ["Scripts", "PostgreSQL"],
        settings: &[
            Setting {
                key: "postgres.comment_block",
                label: "Server Side Comment: /* */",
                kind: Kind::Check(true),
            },
            Setting {
                key: "postgres.comment_slashes",
                label: "Server Side Comment: //",
                kind: Kind::Check(false),
            },
            Setting {
                key: "postgres.comment_dashes",
                label: "Server Side Comment: --",
                kind: Kind::Check(true),
            },
            Setting {
                key: "postgres.quote_identifier",
                label: "Quote Identifier",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: "postgres.qualify_with_schema",
                label: "Qualify Object w/ Schema",
                kind: Kind::Check(true),
            },
            Setting {
                key: "postgres.visual_editing_quote",
                label: "Visual Editing Quote Identifier",
                kind: Kind::Check(true),
            },
            Setting {
                key: "postgres.quote_table_completion",
                label: "Quote Identifier for Table Completion",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: "postgres.quote_column_completion",
                label: "Quote Identifier for Column Completion",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: "postgres.statement_separator",
                label: "Statement Separator",
                kind: Kind::Text(""),
            },
            Setting {
                key: "postgres.semicolon_separator",
                label: "';' Statement separator",
                kind: Kind::Check(false),
            },
            Setting {
                key: "postgres.completion_case",
                label: "Case for Auto Completion",
                kind: Kind::Choice(COMPLETION_CASE),
            },
            Setting {
                key: "postgres.dollar_quote",
                label: "Dollar Quoting Value",
                kind: Kind::Text("$$"),
            },
        ],
    },
    Page {
        path: ["Scripts", "SQL Server"],
        settings: &[
            Setting {
                key: "sqlserver.quote_identifier",
                label: "Quote Identifier",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: "sqlserver.qualify_with_schema",
                label: "Qualify Object w/ Schema",
                kind: Kind::Check(true),
            },
            Setting {
                key: "sqlserver.quote_table_completion",
                label: "Quote Identifier for Table Completion",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: "sqlserver.quote_column_completion",
                label: "Quote Identifier for Column Completion",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: "sqlserver.statement_separator",
                label: "Statement Separator",
                kind: Kind::Text(""),
            },
            Setting {
                key: "sqlserver.completion_case",
                label: "Case for Auto Completion",
                kind: Kind::Choice(COMPLETION_CASE),
            },
        ],
    },
    Page {
        path: ["Scripts", "MySQL"],
        settings: &[
            Setting {
                key: "mysql.quote_identifier",
                label: "Quote Identifier",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: "mysql.qualify_with_database",
                label: "Qualify Object w/ Database",
                kind: Kind::Check(false),
            },
            Setting {
                key: "mysql.quote_table_completion",
                label: "Quote Identifier for Table Completion",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: "mysql.quote_column_completion",
                label: "Quote Identifier for Column Completion",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: "mysql.statement_separator",
                label: "Statement Separator",
                kind: Kind::Text(""),
            },
            Setting {
                key: "mysql.completion_case",
                label: "Case for Auto Completion",
                kind: Kind::Choice(COMPLETION_CASE),
            },
        ],
    },
    Page {
        path: ["Scripts", "MariaDB"],
        settings: &[
            Setting {
                key: "mariadb.quote_identifier",
                label: "Quote Identifier",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: "mariadb.qualify_with_database",
                label: "Qualify Object w/ Database",
                kind: Kind::Check(false),
            },
            Setting {
                key: "mariadb.quote_table_completion",
                label: "Quote Identifier for Table Completion",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: "mariadb.quote_column_completion",
                label: "Quote Identifier for Column Completion",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: "mariadb.statement_separator",
                label: "Statement Separator",
                kind: Kind::Text(""),
            },
            Setting {
                key: "mariadb.completion_case",
                label: "Case for Auto Completion",
                kind: Kind::Choice(COMPLETION_CASE),
            },
        ],
    },
];

/// Values set by the user; the others are the defaults.
#[derive(Clone, Default)]
pub struct Options(BTreeMap<String, Value>);

impl Global for Options {}

impl Options {
    pub fn load() -> Self {
        fs::read(config_dir().join("options.json"))
            .ok()
            .and_then(|json| serde_json::from_slice(&json).ok())
            .map(Self)
            .unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let dir = config_dir();
        fs::create_dir_all(&dir)?;
        let json = serde_json::to_vec_pretty(&self.0).map_err(io::Error::other)?;
        fs::write(dir.join("options.json"), json)
    }

    pub fn check(&self, key: &str) -> bool {
        match (self.0.get(key), &setting(key).kind) {
            (Some(Value::Bool(value)), _) => *value,
            (_, Kind::Check(default)) => *default,
            _ => false,
        }
    }

    pub fn text(&self, key: &str) -> String {
        if let Some(value) = self.0.get(key) {
            return match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
        }
        match &setting(key).kind {
            Kind::Text(default) => (*default).to_owned(),
            Kind::Number(default) => default.to_string(),
            Kind::Choice(choices) => choices[0].to_owned(),
            Kind::Check(default) => default.to_string(),
        }
    }

    /// The dialect's own separator, else the general one.
    pub fn separator(&self, dialect: Dialect) -> String {
        match self.text(script_keys(dialect).separator) {
            own if own.is_empty() => self.text(SEPARATOR),
            own => own,
        }
    }

    pub fn quote(&self, dialect: Dialect) -> Quote {
        match self.text(script_keys(dialect).quote).as_str() {
            "Always" => Quote::Always,
            _ => Quote::Needed,
        }
    }

    /// Whether scripts name objects with their schema.
    pub fn qualify(&self, dialect: Dialect) -> bool {
        self.check(script_keys(dialect).qualify)
    }

    /// The general separator without a dialect.
    pub fn separator_for(&self, dialect: Option<Dialect>) -> String {
        match dialect {
            Some(dialect) => self.separator(dialect),
            None => self.text(SEPARATOR),
        }
    }

    pub fn set(&mut self, key: &str, value: Value) {
        self.0.insert(key.to_owned(), value);
    }
}

fn setting(key: &str) -> &'static Setting {
    PAGES
        .iter()
        .flat_map(|page| page.settings)
        .find(|setting| setting.key == key)
        .unwrap_or_else(|| panic!("unknown option {key}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_set_values() {
        let mut options = Options::default();
        assert_eq!(options.text(SEPARATOR), "GO");
        assert_eq!(options.text("scripting.indentation"), "4");
        assert_eq!(options.text(script_keys(Dialect::Postgres).quote), "None");
        assert!(options.qualify(Dialect::SqlServer));
        assert!(options.check("postgres.comment_block"));
        options.set(DROP_ON_CREATE, Value::Bool(true));
        options.set(SEPARATOR, Value::String(String::new()));
        assert!(options.check(DROP_ON_CREATE));
        assert_eq!(options.text(SEPARATOR), "");
    }

    #[test]
    fn every_dialect_has_its_scripts_page() {
        for dialect in [Dialect::Postgres, Dialect::SqlServer] {
            let keys = script_keys(dialect);
            let page = &PAGES[keys.page];
            for key in [
                keys.quote,
                keys.qualify,
                keys.separator,
                keys.quote_table_completion,
                keys.quote_column_completion,
                keys.completion_case,
            ] {
                assert!(page.settings.iter().any(|s| s.key == key), "{key}");
            }
        }
    }

    #[test]
    fn keys_are_unique() {
        let mut keys: Vec<_> = PAGES
            .iter()
            .flat_map(|page| page.settings)
            .map(|setting| setting.key)
            .collect();
        let count = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), count);
    }
}
