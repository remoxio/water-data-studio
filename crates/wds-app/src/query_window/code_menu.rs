//! The Code menu's commands on a Query Analyzer's text.

use std::ops::Range;

use gpui_kit::component::WindowExt;
use gpui_kit::component::input::EditorState;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use wds_catalog::Quote;
use wds_catalog::completion::{TableRef, insert_at, table_refs};
use wds_catalog::format;
use wds_catalog::sql_edit::{self, Change, Syntax};

use super::QueryWindow;
use crate::completion::TableColumns;
use crate::menus::{
    ConvertToValueList, FillInAliasedColumns, FillInColumns, FillInValues, FormatScript,
    FormatStatement, KeywordsUpperNamesLower, NewDelete, NewInsert, NewSelect, NewUpdate,
    SqlToLowerCase, SqlToUpperCase, ToggleBlockComment, ToggleLineComment, ToggleStatementComment,
};
use crate::options::Options;
use crate::{sql_highlighter, value_list_dialog};

#[derive(Clone, Copy)]
enum Statement {
    Select,
    Insert,
    Update,
    Delete,
}

#[derive(Clone, Copy)]
enum Case {
    Upper,
    Lower,
    KeywordsUpper,
}

pub(super) fn listen(view: Div, cx: &Context<QueryWindow>) -> Div {
    view.on_action(cx.listener(|this, _: &NewSelect, window, cx| {
        this.new_statement(Statement::Select, window, cx)
    }))
    .on_action(cx.listener(|this, _: &NewInsert, window, cx| {
        this.new_statement(Statement::Insert, window, cx)
    }))
    .on_action(cx.listener(|this, _: &NewUpdate, window, cx| {
        this.new_statement(Statement::Update, window, cx)
    }))
    .on_action(cx.listener(|this, _: &NewDelete, window, cx| {
        this.new_statement(Statement::Delete, window, cx)
    }))
    .on_action(
        cx.listener(|this, _: &FillInColumns, window, cx| this.fill_in_columns(false, window, cx)),
    )
    .on_action(cx.listener(|this, _: &FillInAliasedColumns, window, cx| {
        this.fill_in_columns(true, window, cx)
    }))
    .on_action(cx.listener(|this, _: &FillInValues, window, cx| this.fill_in_values(window, cx)))
    .on_action(cx.listener(|this, _: &ToggleLineComment, window, cx| {
        this.edit(window, cx, |text, selection| {
            Some(sql_edit::toggle_line_comment(text, selection))
        })
    }))
    .on_action(cx.listener(|this, _: &ToggleBlockComment, window, cx| {
        this.edit(window, cx, |text, selection| {
            Some(sql_edit::toggle_block_comment(text, selection))
        })
    }))
    .on_action(cx.listener(|this, _: &ToggleStatementComment, window, cx| {
        let separator = this.separator(cx);
        this.edit(window, cx, |text, selection| {
            sql_edit::toggle_statement_comment(text, selection, &separator)
        })
    }))
    .on_action(
        cx.listener(|this, _: &SqlToUpperCase, window, cx| this.recase(Case::Upper, window, cx)),
    )
    .on_action(
        cx.listener(|this, _: &SqlToLowerCase, window, cx| this.recase(Case::Lower, window, cx)),
    )
    .on_action(
        cx.listener(|this, _: &KeywordsUpperNamesLower, window, cx| {
            this.recase(Case::KeywordsUpper, window, cx)
        }),
    )
    .on_action(cx.listener(|this, _: &ConvertToValueList, window, cx| {
        this.convert_to_value_list(window, cx)
    }))
    .on_action(cx.listener(|this, _: &FormatStatement, window, cx| this.format(false, window, cx)))
    .on_action(cx.listener(|this, _: &FormatScript, window, cx| this.format(true, window, cx)))
}

/// Makes `change`, replacing only the part that differs.
fn apply(
    editor: &mut EditorState,
    change: Change,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    let text = editor.value().to_string();
    let old = &text[change.range.clone()];
    let new = change.text.as_str();
    let same = |a: char, b: char| a == b;
    let prefix: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| same(*a, *b))
        .map(|(a, _)| a.len_utf8())
        .sum();
    let suffix: usize = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, b)| same(*a, *b))
        .map(|(a, _)| a.len_utf8())
        .sum();
    let range = change.range.start + prefix..change.range.end - suffix;
    let insert = &new[prefix..new.len() - suffix];
    if !range.is_empty() || !insert.is_empty() {
        editor.set_selected_range(range, cx);
        editor.replace(insert.to_owned(), window, cx);
    }
    editor.set_selected_range(change.selection, cx);
}

fn tell(text: &str, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::info(text.to_owned()), cx);
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl QueryWindow {
    fn separator(&self, cx: &App) -> String {
        cx.global::<Options>().separator_for(self.dialect)
    }

    /// The statement at `offset`, and where it starts.
    fn statement_at<'a>(&self, text: &'a str, offset: usize, cx: &App) -> (&'a str, usize) {
        let range =
            sql_edit::statement_lines(text, offset, &self.separator(cx)).unwrap_or(offset..offset);
        (&text[range.clone()], range.start)
    }

    fn text_and_selection(&self, cx: &App) -> (String, Range<usize>) {
        let editor = self.editor.read(cx);
        (editor.value().to_string(), editor.selected_range())
    }

    fn edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&str, Range<usize>) -> Option<Change>,
    ) {
        self.editor.update(cx, |editor, cx| {
            let text = editor.value().to_string();
            if let Some(change) = change(&text, editor.selected_range()) {
                apply(editor, change, window, cx);
            }
            editor.focus(window, cx);
        });
    }

    /// The selection, or else the whole script.
    fn recase(&mut self, case: Case, window: &mut Window, cx: &mut Context<Self>) {
        let (dialect, separator) = (self.dialect, self.separator(cx));
        let syntax = Syntax::of(dialect);
        self.edit(window, cx, |text, selection| {
            let within = match selection.is_empty() {
                true => 0..text.len(),
                false => selection.clone(),
            };
            let changed = match case {
                Case::Upper => sql_edit::recase(text, within.clone(), syntax, |_| true),
                Case::Lower => sql_edit::recase(text, within.clone(), syntax, |_| false),
                Case::KeywordsUpper => {
                    let keywords = sql_highlighter::keyword_ranges(text, dialect, &separator);
                    sql_edit::recase(text, within.clone(), syntax, |word| {
                        let ix = keywords.partition_point(|k| k.end <= word.start);
                        keywords.get(ix).is_some_and(|k| k.start < word.end)
                    })
                }
            };
            let selection = match changed.len() == within.len() {
                true => selection,
                false => within.start..within.start + changed.len(),
            };
            Some(Change {
                range: within,
                text: changed,
                selection,
            })
        });
    }

    /// Format Statement: the selection, or the statement at the caret;
    /// Format Script: all of it.
    fn format(&mut self, script: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (dialect, separator) = (self.dialect, self.separator(cx));
        let options = cx.global::<Options>().format();
        let mut told = None;
        self.edit(window, cx, |text, selection| {
            let range = match (script, selection.is_empty()) {
                (true, _) => 0..text.len(),
                (false, false) => selection.clone(),
                (false, true) => {
                    let found = format::statement_at(text, selection.start, dialect, &separator);
                    let Some(range) = found else {
                        told = Some("There is no statement at the caret.");
                        return None;
                    };
                    range
                }
            };
            let line = text[..range.start].rfind('\n').map_or(0, |at| at + 1);
            let column = text[line..range.start].chars().count();
            let old = &text[range.clone()];
            let Some(formatted) = format::format(old, column, dialect, &separator, &options) else {
                told = Some(
                    "The SQL was left as it is: formatting it would change more than its layout.",
                );
                return None;
            };
            let selection = match selection.is_empty() || script {
                true => {
                    let caret = selection.start.clamp(range.start, range.end) - range.start;
                    let caret = range.start + format::moved_offset(old, &formatted, caret);
                    caret..caret
                }
                false => range.start..range.start + formatted.len(),
            };
            Some(Change {
                range,
                text: formatted,
                selection,
            })
        });
        if let Some(text) = told {
            tell(text, window, cx);
        }
    }

    /// The statement for the table named at the caret, or one with the
    /// table left to pick.
    fn new_statement(&mut self, kind: Statement, window: &mut Window, cx: &mut Context<Self>) {
        let (text, selection) = self.text_and_selection(cx);
        let name = match selection.is_empty() {
            true => sql_edit::name_at(&text, selection.start),
            false => sql_edit::name_at(&text, selection.start)
                .filter(|(range, _)| range.end >= selection.end),
        };
        let (Some(completions), Some((range, parts))) = (self.completions.clone(), name) else {
            return self.write_statement(kind, None, window, cx);
        };
        let found = completions.columns_of(
            vec![TableRef {
                name: parts,
                alias: None,
            }],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let table = found.await.into_iter().next();
            let _ = this.update_in(cx, |this, window, cx| {
                if this.editor.read(cx).value() == text.as_str() {
                    this.write_statement(kind, table.map(|t| (range, t)), window, cx);
                }
            });
        })
        .detach();
    }

    fn write_statement(
        &mut self,
        kind: Statement,
        table: Option<(Range<usize>, TableColumns)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (text, selection) = self.text_and_selection(cx);
        let (range, name, columns, space) = match table {
            Some((range, table)) => {
                let name = text[range.clone()].to_owned();
                (range, name, table.columns, "")
            }
            None => {
                // Not into the middle of a word.
                let at = match selection.is_empty() {
                    true => {
                        let after: usize = text[selection.start..]
                            .chars()
                            .take_while(|c| is_word(*c))
                            .map(char::len_utf8)
                            .sum();
                        selection.start + after
                    }
                    false => selection.start,
                };
                let range = match selection.is_empty() {
                    true => at..at,
                    false => selection.clone(),
                };
                let space = match text[..range.start].chars().next_back() {
                    Some(c) if !c.is_whitespace() && !matches!(c, '(' | ';') => " ",
                    _ => "",
                };
                (range, String::new(), Vec::new(), space)
            }
        };
        let blank = name.is_empty();
        let names: Vec<String> = match &self.completions {
            Some(completions) => columns
                .iter()
                .map(|(column, _)| completions.name_text(column, cx))
                .collect(),
            None => Vec::new(),
        };
        let (statement, caret) = match kind {
            Statement::Select => {
                let s = format!("SELECT * FROM {name}");
                let len = s.len();
                (s, len)
            }
            Statement::Insert if blank || names.is_empty() => {
                let s = format!("INSERT INTO {name} () VALUES ()");
                let caret = match blank {
                    true => "INSERT INTO ".len(),
                    false => s.len() - " VALUES ()".len() - 1,
                };
                (s, caret)
            }
            Statement::Insert => {
                let values: Vec<&str> = columns
                    .iter()
                    .map(|(_, ty)| sql_edit::placeholder(ty))
                    .collect();
                let values = values.join(", ");
                let s = format!(
                    "INSERT INTO {name} ({}) VALUES ({values})",
                    names.join(", ")
                );
                let caret = s.len() - values.len() - 1;
                (s, caret)
            }
            Statement::Update => {
                let s = format!("UPDATE {name} SET  WHERE ");
                let caret = match blank {
                    true => "UPDATE ".len(),
                    false => "UPDATE ".len() + name.len() + " SET ".len(),
                };
                (s, caret)
            }
            Statement::Delete => {
                let s = format!("DELETE FROM {name} WHERE ");
                let caret = match blank {
                    true => "DELETE FROM ".len(),
                    false => s.len(),
                };
                (s, caret)
            }
        };
        let caret = range.start + space.len() + caret;
        self.editor.update(cx, |editor, cx| {
            let change = Change {
                range,
                text: format!("{space}{statement}"),
                selection: caret..caret,
            };
            apply(editor, change, window, cx);
            editor.focus(window, cx);
            if blank {
                editor.show_completions(window, cx);
            }
        });
    }

    /// The columns of the statement's tables, or of the INSERT's table in
    /// its column list, at the caret or in place of a `*`.
    fn fill_in_columns(&mut self, aliases: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(completions) = self.completions.clone() else {
            return;
        };
        let (text, selection) = self.text_and_selection(cx);
        let star = match selection.is_empty() {
            true => sql_edit::star_at(&text, selection.start),
            false => None,
        };
        let (statement, start) = self.statement_at(&text, selection.start, cx);
        let insert =
            insert_at(statement, selection.start - start).filter(|insert| insert.in_columns);
        let refs = match &insert {
            Some(insert) => vec![TableRef {
                name: insert.table.clone(),
                alias: None,
            }],
            None => table_refs(statement, selection.start - start),
        };
        if refs.is_empty() {
            return tell(
                "The statement names no table to take columns from.",
                window,
                cx,
            );
        }
        let (target, only) = match star {
            Some((range, alias)) => (range, alias),
            None => (selection, None),
        };
        let qualify = aliases && insert.is_none();
        let in_insert = insert.is_some();
        let found = completions.columns_of(refs, cx);
        cx.spawn_in(window, async move |this, cx| {
            let tables = found.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.editor.read(cx).value() != text.as_str() {
                    return;
                }
                let tables: Vec<TableColumns> = tables
                    .into_iter()
                    .filter(|t| {
                        only.as_ref()
                            .is_none_or(|q| t.qualifier.eq_ignore_ascii_case(q))
                    })
                    .collect();
                if tables.is_empty() {
                    return tell(
                        "The columns of the statement's tables are not known.",
                        window,
                        cx,
                    );
                }
                let shared = |name: &str| {
                    tables
                        .iter()
                        .filter(|t| t.columns.iter().any(|(c, _)| c.eq_ignore_ascii_case(name)))
                        .count()
                        > 1
                };
                let dialect = completions.dialect();
                let mut list = Vec::new();
                for table in &tables {
                    let qualifier = dialect.name(&table.qualifier, Quote::Needed);
                    for (column, _) in &table.columns {
                        let name = completions.name_text(column, cx);
                        list.push(match !in_insert && (qualify || shared(column)) {
                            true => format!("{qualifier}.{name}"),
                            false => name,
                        });
                    }
                }
                let list = list.join(", ");
                let end = target.start + list.len();
                this.edit(window, cx, |_, _| {
                    Some(Change {
                        range: target,
                        text: list,
                        selection: end..end,
                    })
                });
            });
        })
        .detach();
    }

    /// A value for each column of the INSERT, by its type.
    fn fill_in_values(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(completions) = self.completions.clone() else {
            return;
        };
        let (text, selection) = self.text_and_selection(cx);
        let (statement, start) = self.statement_at(&text, selection.start, cx);
        let Some(insert) = insert_at(statement, selection.start - start) else {
            return tell("Put the caret in an INSERT statement first.", window, cx);
        };
        let name = insert.table.join(".");
        let found = completions.columns_of(
            vec![TableRef {
                name: insert.table,
                alias: None,
            }],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let table = found.await.into_iter().next();
            let _ = this.update_in(cx, |this, window, cx| {
                if this.editor.read(cx).value() != text.as_str() {
                    return;
                }
                let Some(table) = table else {
                    return tell(&format!("The columns of {name} are not known."), window, cx);
                };
                let type_of = |column: &String| {
                    table
                        .columns
                        .iter()
                        .find(|(c, _)| c.eq_ignore_ascii_case(column))
                        .map_or("", |(_, ty)| ty.as_str())
                };
                let types: Vec<&str> = match insert.columns.is_empty() {
                    true => table.columns.iter().map(|(_, ty)| ty.as_str()).collect(),
                    false => insert.columns.iter().map(type_of).collect(),
                };
                let values: Vec<&str> = types.into_iter().map(sql_edit::placeholder).collect();
                let values = values.join(", ");
                let end = selection.start + values.len();
                this.edit(window, cx, |_, _| {
                    Some(Change {
                        range: selection,
                        text: values,
                        selection: end..end,
                    })
                });
            });
        })
        .detach();
    }

    fn convert_to_value_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, selection) = self.text_and_selection(cx);
        if text[selection.clone()].trim().is_empty() {
            return tell("Select the values to convert first.", window, cx);
        }
        let source = text[selection.clone()].to_owned();
        let view = cx.entity().downgrade();
        value_list_dialog::open(source, window, cx, move |list, window, cx| {
            let selection = selection.clone();
            let _ = view.update(cx, |this, cx| {
                let end = selection.start + list.len();
                this.edit(window, cx, |_, _| {
                    Some(Change {
                        range: selection.clone(),
                        selection: selection.start..end,
                        text: list,
                    })
                });
            });
        });
    }
}
