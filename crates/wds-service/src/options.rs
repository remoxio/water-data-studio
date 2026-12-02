//! Settings (File › Settings, or Water Data Studio › Settings on macOS):
//! the settings, their pages, and options.json.

use std::collections::BTreeMap;
use std::path::Path;
use std::{fs, io};

use serde_json::Value;
use wds_catalog::admin::Client;
use wds_catalog::format::{FormatOptions, KeywordCase};
use wds_catalog::scripts::ScriptOptions;
use wds_catalog::{Dialect, Quote};

use wds_servers::registry::config_dir;

pub enum Kind {
    Check(bool),
    Text(&'static str),
    Number(u32),
    /// The choices, and the default.
    Choice(&'static [&'static str], &'static str),
    /// Kept sealed, shown masked.
    Secret,
    /// The folder of a client's tools; empty to find them.
    Folder(Client),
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
const FORMAT_CASE: &str = "scripting.format_keyword_case";
const FORMAT_WIDTH: &str = "scripting.format_line_width";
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
    /// Whether completion writes table names with their schema.
    pub completion_schema: Option<&'static str>,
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
            completion_schema: None,
        },
        Dialect::SqlServer => ScriptKeys {
            page: SCRIPTS_SQL_SERVER,
            quote: "sqlserver.quote_identifier",
            qualify: "sqlserver.qualify_with_schema",
            separator: "sqlserver.statement_separator",
            quote_table_completion: "sqlserver.quote_table_completion",
            quote_column_completion: "sqlserver.quote_column_completion",
            completion_case: "sqlserver.completion_case",
            completion_schema: Some("sqlserver.completion_schema"),
        },
        Dialect::MySql | Dialect::MySql4 => ScriptKeys {
            page: SCRIPTS_MYSQL,
            quote: "mysql.quote_identifier",
            qualify: "mysql.qualify_with_database",
            separator: "mysql.statement_separator",
            quote_table_completion: "mysql.quote_table_completion",
            quote_column_completion: "mysql.quote_column_completion",
            completion_case: "mysql.completion_case",
            completion_schema: None,
        },
        Dialect::MariaDb => ScriptKeys {
            page: SCRIPTS_MARIADB,
            quote: "mariadb.quote_identifier",
            qualify: "mariadb.qualify_with_database",
            separator: "mariadb.statement_separator",
            quote_table_completion: "mariadb.quote_table_completion",
            quote_column_completion: "mariadb.quote_column_completion",
            completion_case: "mariadb.completion_case",
            completion_schema: None,
        },
        Dialect::Oracle => ScriptKeys {
            page: SCRIPTS_ORACLE,
            quote: "oracle.quote_identifier",
            qualify: "oracle.qualify_with_schema",
            separator: "oracle.statement_separator",
            quote_table_completion: "oracle.quote_table_completion",
            quote_column_completion: "oracle.quote_column_completion",
            completion_case: "oracle.completion_case",
            completion_schema: None,
        },
        Dialect::Sqlite => ScriptKeys {
            page: SCRIPTS_SQLITE,
            quote: "sqlite.quote_identifier",
            qualify: "sqlite.qualify_with_database",
            separator: "sqlite.statement_separator",
            quote_table_completion: "sqlite.quote_table_completion",
            quote_column_completion: "sqlite.quote_column_completion",
            completion_case: "sqlite.completion_case",
            completion_schema: None,
        },
        Dialect::Db2 => ScriptKeys {
            page: SCRIPTS_DB2,
            quote: "db2.quote_identifier",
            qualify: "db2.qualify_with_schema",
            separator: "db2.statement_separator",
            quote_table_completion: "db2.quote_table_completion",
            quote_column_completion: "db2.quote_column_completion",
            completion_case: "db2.completion_case",
            completion_schema: None,
        },
    }
}
pub const AUTO_COMPLETE: &str = "auto_completion.enabled";
/// Runs ask for the values of `:name`, `?` and `${name}`.
pub const ASK_PARAMETERS: &str = "execution.ask_parameters";
/// Runs ask before an UPDATE or DELETE without WHERE.
pub const CONFIRM_EVERY_ROW: &str = "execution.confirm_every_row";

/// The quoting each server reads; "None" quotes only names that need it.
const QUOTE_DOUBLE: &[&str] = &["None", "\"name\""];
const QUOTE_BRACKETS: &[&str] = &["None", "[name]"];
const QUOTE_BACKTICKS: &[&str] = &["None", "`name`"];

pub const GENERAL_APPEARANCE: usize = 0;
pub const GENERAL_SCRIPTING: usize = 1;
pub const SCRIPTS_POSTGRES: usize = 5;
pub const SCRIPTS_SQL_SERVER: usize = 6;
pub const SCRIPTS_MYSQL: usize = 7;
pub const SCRIPTS_MARIADB: usize = 8;
pub const SCRIPTS_ORACLE: usize = 9;
pub const SCRIPTS_SQLITE: usize = 10;
pub const SCRIPTS_DB2: usize = 11;
pub const AI_ASSISTANT: usize = 12;
pub const CLIENT_TOOLS: usize = 13;
/// Off, or the provider the AI Assist panel talks with.
pub const AI_PROVIDER: &str = "ai.provider";
pub const AI_OFF: &str = "Off";
/// The side the AI Assist panel's tab is on.
pub const AI_SIDE: &str = "ai.panel_side";
pub const TAB_POSITION: &str = "documents.tab_position";
/// "Follow system" follows the desktop's light or dark mode.
pub const THEME: &str = "appearance.theme";
/// The keyboard shortcuts' profile, by name.
pub const KEYMAP_PROFILE: &str = "keyboard.profile";
/// The keymap profiles' names, as Settings offers them.
pub const KEYMAP_PROFILES: &[&str] = &[
    "Water Data Studio",
    "SQL Server Management Studio",
    "JetBrains DataGrip",
    "Aqua Data Studio",
    "Visual Studio Code",
];
/// The user's keys, per profile and command.
pub const KEYMAP_CUSTOM: &str = "keyboard.custom";
const COMPLETION_CASE: &[&str] = &["Default", "Upper", "Lower"];

pub const PAGES: &[Page] = &[
    Page {
        path: ["General", "Appearance"],
        settings: &[
            Setting {
                key: THEME,
                label: "Theme",
                kind: Kind::Choice(
                    &["Follow system", "Light mode", "Dark mode"],
                    "Follow system",
                ),
            },
            Setting {
                key: TAB_POSITION,
                label: "Document Tabs",
                kind: Kind::Choice(&["Top", "Bottom", "Left", "Right"], "Top"),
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
            Setting {
                key: FORMAT_CASE,
                label: "Keyword Case when Formatting",
                kind: Kind::Choice(&["Upper", "Lower", "Unchanged"], "Upper"),
            },
            Setting {
                key: FORMAT_WIDTH,
                label: "Line Width when Formatting",
                kind: Kind::Number(120),
            },
        ],
    },
    Page {
        path: ["General", "Keyboard"],
        settings: &[Setting {
            key: KEYMAP_PROFILE,
            label: "Keyboard Shortcuts",
            kind: Kind::Choice(KEYMAP_PROFILES, "Water Data Studio"),
        }],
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
        path: ["General", "Query Execution"],
        settings: &[
            Setting {
                key: ASK_PARAMETERS,
                label: "Ask for values of :name, ? and ${name} parameters",
                kind: Kind::Check(true),
            },
            Setting {
                key: CONFIRM_EVERY_ROW,
                label: "Ask before UPDATE or DELETE without WHERE",
                kind: Kind::Check(true),
            },
        ],
    },
    Page {
        path: ["Scripts", "PostgreSQL"],
        settings: &[
            Setting {
                key: "postgres.quote_identifier",
                label: "Quote Identifier",
                kind: Kind::Choice(QUOTE_DOUBLE, "None"),
            },
            Setting {
                key: "postgres.qualify_with_schema",
                label: "Qualify Object w/ Schema",
                kind: Kind::Check(true),
            },
            Setting {
                key: "postgres.quote_table_completion",
                label: "Quote Identifier for Table Completion",
                kind: Kind::Choice(QUOTE_DOUBLE, "None"),
            },
            Setting {
                key: "postgres.quote_column_completion",
                label: "Quote Identifier for Column Completion",
                kind: Kind::Choice(QUOTE_DOUBLE, "None"),
            },
            Setting {
                key: "postgres.statement_separator",
                label: "Statement Separator",
                kind: Kind::Text(""),
            },
            Setting {
                key: "postgres.completion_case",
                label: "Case for Auto Completion",
                kind: Kind::Choice(COMPLETION_CASE, "Default"),
            },
        ],
    },
    Page {
        path: ["Scripts", "SQL Server"],
        settings: &[
            Setting {
                key: "sqlserver.quote_identifier",
                label: "Quote Identifier",
                kind: Kind::Choice(QUOTE_BRACKETS, "[name]"),
            },
            Setting {
                key: "sqlserver.qualify_with_schema",
                label: "Qualify Object w/ Schema",
                kind: Kind::Check(true),
            },
            Setting {
                key: "sqlserver.quote_table_completion",
                label: "Quote Identifier for Table Completion",
                kind: Kind::Choice(QUOTE_BRACKETS, "None"),
            },
            Setting {
                key: "sqlserver.quote_column_completion",
                label: "Quote Identifier for Column Completion",
                kind: Kind::Choice(QUOTE_BRACKETS, "None"),
            },
            Setting {
                key: "sqlserver.statement_separator",
                label: "Statement Separator",
                kind: Kind::Text(""),
            },
            Setting {
                key: "sqlserver.completion_case",
                label: "Case for Auto Completion",
                kind: Kind::Choice(COMPLETION_CASE, "Default"),
            },
            Setting {
                key: "sqlserver.completion_schema",
                label: "Include Schema for Table Completion",
                kind: Kind::Check(false),
            },
        ],
    },
    Page {
        path: ["Scripts", "MySQL"],
        settings: &[
            Setting {
                key: "mysql.quote_identifier",
                label: "Quote Identifier",
                kind: Kind::Choice(QUOTE_BACKTICKS, "None"),
            },
            Setting {
                key: "mysql.qualify_with_database",
                label: "Qualify Object w/ Database",
                kind: Kind::Check(false),
            },
            Setting {
                key: "mysql.quote_table_completion",
                label: "Quote Identifier for Table Completion",
                kind: Kind::Choice(QUOTE_BACKTICKS, "None"),
            },
            Setting {
                key: "mysql.quote_column_completion",
                label: "Quote Identifier for Column Completion",
                kind: Kind::Choice(QUOTE_BACKTICKS, "None"),
            },
            Setting {
                key: "mysql.statement_separator",
                label: "Statement Separator",
                kind: Kind::Text(""),
            },
            Setting {
                key: "mysql.completion_case",
                label: "Case for Auto Completion",
                kind: Kind::Choice(COMPLETION_CASE, "Default"),
            },
        ],
    },
    Page {
        path: ["Scripts", "MariaDB"],
        settings: &[
            Setting {
                key: "mariadb.quote_identifier",
                label: "Quote Identifier",
                kind: Kind::Choice(QUOTE_BACKTICKS, "None"),
            },
            Setting {
                key: "mariadb.qualify_with_database",
                label: "Qualify Object w/ Database",
                kind: Kind::Check(false),
            },
            Setting {
                key: "mariadb.quote_table_completion",
                label: "Quote Identifier for Table Completion",
                kind: Kind::Choice(QUOTE_BACKTICKS, "None"),
            },
            Setting {
                key: "mariadb.quote_column_completion",
                label: "Quote Identifier for Column Completion",
                kind: Kind::Choice(QUOTE_BACKTICKS, "None"),
            },
            Setting {
                key: "mariadb.statement_separator",
                label: "Statement Separator",
                kind: Kind::Text(""),
            },
            Setting {
                key: "mariadb.completion_case",
                label: "Case for Auto Completion",
                kind: Kind::Choice(COMPLETION_CASE, "Default"),
            },
        ],
    },
    Page {
        path: ["Scripts", "Oracle"],
        settings: &[
            Setting {
                key: "oracle.quote_identifier",
                label: "Quote Identifier",
                kind: Kind::Choice(QUOTE_DOUBLE, "None"),
            },
            Setting {
                key: "oracle.qualify_with_schema",
                label: "Qualify Object w/ Schema",
                kind: Kind::Check(true),
            },
            Setting {
                key: "oracle.quote_table_completion",
                label: "Quote Identifier for Table Completion",
                kind: Kind::Choice(QUOTE_DOUBLE, "None"),
            },
            Setting {
                key: "oracle.quote_column_completion",
                label: "Quote Identifier for Column Completion",
                kind: Kind::Choice(QUOTE_DOUBLE, "None"),
            },
            // PL/SQL holds `;`, so its blocks end at a line of their own.
            Setting {
                key: "oracle.statement_separator",
                label: "Statement Separator",
                kind: Kind::Text("/"),
            },
            Setting {
                key: "oracle.completion_case",
                label: "Case for Auto Completion",
                kind: Kind::Choice(COMPLETION_CASE, "Default"),
            },
        ],
    },
    Page {
        path: ["Scripts", "SQLite"],
        settings: &[
            Setting {
                key: "sqlite.quote_identifier",
                label: "Quote Identifier",
                kind: Kind::Choice(QUOTE_DOUBLE, "None"),
            },
            Setting {
                key: "sqlite.qualify_with_database",
                label: "Qualify Object w/ Database",
                kind: Kind::Check(false),
            },
            Setting {
                key: "sqlite.quote_table_completion",
                label: "Quote Identifier for Table Completion",
                kind: Kind::Choice(QUOTE_DOUBLE, "None"),
            },
            Setting {
                key: "sqlite.quote_column_completion",
                label: "Quote Identifier for Column Completion",
                kind: Kind::Choice(QUOTE_DOUBLE, "None"),
            },
            // Statements end at their `;`, a trigger's at its END.
            Setting {
                key: "sqlite.statement_separator",
                label: "Statement Separator",
                kind: Kind::Text(""),
            },
            Setting {
                key: "sqlite.completion_case",
                label: "Case for Auto Completion",
                kind: Kind::Choice(COMPLETION_CASE, "Default"),
            },
        ],
    },
    Page {
        path: ["Scripts", "Db2"],
        settings: &[
            Setting {
                key: "db2.quote_identifier",
                label: "Quote Identifier",
                kind: Kind::Choice(QUOTE_DOUBLE, "None"),
            },
            Setting {
                key: "db2.qualify_with_schema",
                label: "Qualify Object w/ Schema",
                kind: Kind::Check(true),
            },
            Setting {
                key: "db2.quote_table_completion",
                label: "Quote Identifier for Table Completion",
                kind: Kind::Choice(QUOTE_DOUBLE, "None"),
            },
            Setting {
                key: "db2.quote_column_completion",
                label: "Quote Identifier for Column Completion",
                kind: Kind::Choice(QUOTE_DOUBLE, "None"),
            },
            // Statements end at their `;`, compound ones at their END.
            Setting {
                key: "db2.statement_separator",
                label: "Statement Separator",
                kind: Kind::Text(""),
            },
            Setting {
                key: "db2.completion_case",
                label: "Case for Auto Completion",
                kind: Kind::Choice(COMPLETION_CASE, "Default"),
            },
        ],
    },
    Page {
        path: ["General", "AI Assistant"],
        settings: &[
            Setting {
                key: AI_PROVIDER,
                label: "Provider",
                kind: Kind::Choice(&[AI_OFF, "Claude (Anthropic)", "OpenAI"], AI_OFF),
            },
            Setting {
                key: AI_SIDE,
                label: "Panel Side",
                kind: Kind::Choice(&["Right", "Left"], "Right"),
            },
            Setting {
                key: "ai.claude.key",
                label: "Claude API Key",
                kind: Kind::Secret,
            },
            Setting {
                key: "ai.claude.model",
                label: "Claude Model",
                kind: Kind::Text("claude-opus-5-5"),
            },
            Setting {
                key: "ai.openai.key",
                label: "OpenAI API Key",
                kind: Kind::Secret,
            },
            Setting {
                key: "ai.openai.model",
                label: "OpenAI Model",
                kind: Kind::Text("gpt-6-astra"),
            },
        ],
    },
    Page {
        path: ["General", "Client Tools"],
        settings: &[
            Setting {
                key: "clients.postgres",
                label: "PostgreSQL",
                kind: Kind::Folder(Client::Postgres),
            },
            Setting {
                key: "clients.mysql",
                label: "MySQL",
                kind: Kind::Folder(Client::MySql),
            },
            Setting {
                key: "clients.mariadb",
                label: "MariaDB",
                kind: Kind::Folder(Client::MariaDb),
            },
        ],
    },
];

/// Values set by the user; the others are the defaults.
#[derive(Clone, Default)]
pub struct Options(BTreeMap<String, Value>);

impl Options {
    /// The settings, and why they are the defaults when the file cannot
    /// be read; it is then copied aside, for the next save not to lose it.
    pub fn load() -> (Self, Option<String>) {
        Self::load_from(&config_dir())
    }

    /// The same, from the settings folder `config`.
    pub fn load_from(config: &Path) -> (Self, Option<String>) {
        let path = config.join("options.json");
        let read = match fs::read(&path) {
            Ok(json) => serde_json::from_slice(&json).map_err(|err| err.to_string()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(err) => Err(err.to_string()),
        };
        let (mut options, problem) = match read {
            Ok(values) => (Self(values), None),
            Err(err) => {
                let aside = path.with_extension("json.bad");
                let kept = match fs::copy(&path, &aside) {
                    Ok(_) => format!("It was copied to {}.", aside.display()),
                    Err(copy) => format!("Copying it aside failed too: {copy}."),
                };
                let text = format!(
                    "The settings in {} could not be read, so the defaults are used: {err}\n{kept}",
                    path.display()
                );
                (Self::default(), Some(text))
            }
        };
        // Quoting was "None" or "Always" before it showed its style.
        for setting in PAGES.iter().flat_map(|page| page.settings) {
            if let Kind::Choice(choices @ ["None", _], _) = setting.kind
                && options.text(setting.key) == "Always"
            {
                options.set(setting.key, Value::String(choices[1].to_owned()));
            }
        }
        (options, problem)
    }

    pub fn save(&self) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(&self.0).map_err(io::Error::other)?;
        wds_servers::files::write_atomic(&config_dir().join("options.json"), &json)
    }

    pub fn check(&self, key: &str) -> bool {
        match (self.0.get(key), &setting(key).kind) {
            (Some(Value::Bool(value)), _) => *value,
            (_, Kind::Check(default)) => *default,
            _ => false,
        }
    }

    pub fn text(&self, key: &str) -> String {
        match self.0.get(key).cloned().unwrap_or_else(|| default(key)) {
            Value::String(text) => text,
            other => other.to_string(),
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
        self.quoting(script_keys(dialect).quote)
    }

    /// A Quote Identifier setting's value.
    pub fn quoting(&self, key: &str) -> Quote {
        match self.text(key).as_str() {
            "None" => Quote::Needed,
            _ => Quote::Always,
        }
    }

    /// Whether scripts name objects with their schema.
    pub fn qualify(&self, dialect: Dialect) -> bool {
        self.check(script_keys(dialect).qualify)
    }

    /// How Script Object and the generators write.
    pub fn script_options(&self, dialect: Dialect) -> ScriptOptions {
        ScriptOptions {
            quote: self.quote(dialect),
            qualify: self.qualify(dialect),
            indent: self.text("scripting.indentation").parse().unwrap_or(4),
            drop_first: self.check(DROP_ON_CREATE),
            conditional_drop: self.check("scripting.conditional_drop_tables"),
            grants: self.check("scripting.grant_on_create"),
            format_select: self.check("scripting.format_select"),
        }
    }

    /// How Code › Format lays SQL out.
    pub fn format(&self) -> FormatOptions {
        FormatOptions {
            keyword_case: match self.text(FORMAT_CASE).as_str() {
                "Lower" => KeywordCase::Lower,
                "Unchanged" => KeywordCase::Unchanged,
                _ => KeywordCase::Upper,
            },
            line_width: self.text(FORMAT_WIDTH).parse().unwrap_or(120),
            indent: self.text("scripting.indentation").parse().unwrap_or(4),
        }
    }

    /// The general separator without a dialect.
    pub fn separator_for(&self, dialect: Option<Dialect>) -> String {
        match dialect {
            Some(dialect) => self.separator(dialect),
            None => self.text(SEPARATOR),
        }
    }

    /// Defaults are not stored, so a changed default applies.
    /// A flag of WDS's own, not a setting the dialog shows.
    pub fn flag(&self, key: &str) -> bool {
        matches!(self.0.get(key), Some(Value::Bool(true)))
    }

    pub fn raise_flag(&mut self, key: &str) {
        self.0.insert(key.to_owned(), Value::Bool(true));
    }

    /// A secret setting as it was entered.
    pub fn secret(&self, key: &str) -> Option<String> {
        let sealed = self.text(key);
        wds_servers::secret::open(&wds_servers::registry::config_dir(), &sealed)
            .filter(|text| !text.is_empty())
    }

    /// Settings of WDS's own kept as one value, as a dialog's.
    pub fn kept(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    pub fn keep(&mut self, key: &str, value: Value) {
        self.0.insert(key.to_owned(), value);
    }

    pub fn set(&mut self, key: &str, value: Value) {
        if value == default(key) {
            self.0.remove(key);
        } else {
            self.0.insert(key.to_owned(), value);
        }
    }
}

fn default(key: &str) -> Value {
    match setting(key).kind {
        Kind::Check(default) => Value::Bool(default),
        Kind::Text(default) | Kind::Choice(_, default) => Value::String(default.to_owned()),
        Kind::Number(default) => Value::from(default),
        Kind::Secret | Kind::Folder(_) => Value::String(String::new()),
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
        assert_eq!(options.quote(Dialect::SqlServer), Quote::Always);
        assert!(options.qualify(Dialect::SqlServer));
        options.set(DROP_ON_CREATE, Value::Bool(true));
        options.set(SEPARATOR, Value::String(String::new()));
        assert!(options.check(DROP_ON_CREATE));
        assert_eq!(options.text(SEPARATOR), "");
        options.set(SEPARATOR, Value::String("GO".into()));
        assert!(!options.0.contains_key(SEPARATOR));
    }

    #[test]
    fn every_dialect_has_its_scripts_page() {
        for dialect in [
            Dialect::Postgres,
            Dialect::SqlServer,
            Dialect::MySql,
            Dialect::MariaDb,
            Dialect::MySql4,
            Dialect::Oracle,
            Dialect::Sqlite,
            Dialect::Db2,
        ] {
            let keys = script_keys(dialect);
            let page = &PAGES[keys.page];
            for key in [
                keys.quote,
                keys.qualify,
                keys.separator,
                keys.quote_table_completion,
                keys.quote_column_completion,
                keys.completion_case,
            ]
            .into_iter()
            .chain(keys.completion_schema)
            {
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
