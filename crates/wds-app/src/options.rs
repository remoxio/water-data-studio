//! File › Options: the settings, their pages, and options.json.

use std::collections::BTreeMap;
use std::{fs, io};

use gpui_kit::Global;
use serde_json::Value;
use wds_catalog::postgres::ddl::Quote;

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
pub const PG_QUOTE: &str = "postgres.quote_identifier";
pub const PG_SEPARATOR: &str = "postgres.statement_separator";
pub const PG_QUALIFY: &str = "postgres.qualify_with_schema";
pub const PG_QUOTE_TABLE_COMPLETION: &str = "postgres.quote_table_completion";
pub const PG_QUOTE_COLUMN_COMPLETION: &str = "postgres.quote_column_completion";
pub const PG_COMPLETION_CASE: &str = "postgres.completion_case";
pub const AUTO_COMPLETE: &str = "auto_completion.enabled";

const QUOTE: &[&str] = &["None", "Always"];

pub const GENERAL_SCRIPTING: usize = 0;
pub const SCRIPTS_POSTGRES: usize = 2;

pub const PAGES: &[Page] = &[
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
                key: PG_QUOTE,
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
                key: PG_QUOTE_TABLE_COMPLETION,
                label: "Quote Identifier for Table Completion",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: PG_QUOTE_COLUMN_COMPLETION,
                label: "Quote Identifier for Column Completion",
                kind: Kind::Choice(QUOTE),
            },
            Setting {
                key: PG_SEPARATOR,
                label: "Statement Separator",
                kind: Kind::Text(""),
            },
            Setting {
                key: "postgres.semicolon_separator",
                label: "';' Statement separator",
                kind: Kind::Check(false),
            },
            Setting {
                key: PG_COMPLETION_CASE,
                label: "Case for Auto Completion",
                kind: Kind::Choice(&["Default", "Upper", "Lower"]),
            },
            Setting {
                key: "postgres.dollar_quote",
                label: "Dollar Quoting Value",
                kind: Kind::Text("$$"),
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

    /// PostgreSQL's own separator, else the general one.
    pub fn pg_separator(&self) -> String {
        match self.text(PG_SEPARATOR) {
            pg if pg.is_empty() => self.text(SEPARATOR),
            pg => pg,
        }
    }

    pub fn pg_quote(&self) -> Quote {
        match self.text(PG_QUOTE).as_str() {
            "Always" => Quote::Always,
            _ => Quote::Needed,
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
        assert_eq!(options.text(PG_QUOTE), "None");
        assert!(options.check("postgres.comment_block"));
        options.set(DROP_ON_CREATE, Value::Bool(true));
        options.set(SEPARATOR, Value::String(String::new()));
        assert!(options.check(DROP_ON_CREATE));
        assert_eq!(options.text(SEPARATOR), "");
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
