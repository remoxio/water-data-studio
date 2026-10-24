//! An index's definition, as the Create Index and Alter Index forms edit it.

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct IndexDef {
    /// The table's schema, which is the index's too.
    pub schema: String,
    pub name: String,
    pub table: String,
    pub unique: bool,
    /// The access method: btree, hash, gist, …; empty for btree.
    pub method: String,
    /// The key columns, in order.
    pub columns: Vec<IndexColumn>,
    /// The INCLUDE columns.
    pub include: Vec<String>,
    /// Empty: the database's default tablespace.
    pub tablespace: String,
    /// A partial index's condition, without WHERE.
    pub predicate: String,
    pub comment: String,
    /// The server's CREATE INDEX of a loaded index (pg_get_indexdef).
    pub definition: String,
    /// Per key column of a loaded index, its operator class when it is the
    /// default one, which the definition leaves out; else "".
    pub opclasses: Vec<String>,
    /// The dialect's own settings, by [`crate::forms::ObjectOption::key`];
    /// a missing one is the server's default.
    pub options: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct IndexColumn {
    /// A column's name, or an expression as the server writes it.
    pub name: String,
    pub expression: bool,
    pub descending: bool,
}
