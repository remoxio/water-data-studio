//! The data masking rules a registration keeps; Tools › Data Masking in the
//! app edits and applies them.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Masking {
    pub enabled: bool,
    /// Masked columns' headers say so.
    pub mark_headers: bool,
    pub rules: Vec<MaskRule>,
}

impl Masking {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaskRule {
    pub enabled: bool,
    pub database: String,
    pub schema: String,
    pub table: String,
    pub column: String,
    /// Shown instead of the values; empty shows NULL.
    pub with: String,
}

impl MaskRule {
    pub fn same_column(&self, other: &MaskRule) -> bool {
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        same(&self.database, &other.database)
            && same(&self.schema, &other.schema)
            && same(&self.table, &other.table)
            && same(&self.column, &other.column)
    }
}
