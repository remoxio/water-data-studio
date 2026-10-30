//! Results and messages as read-only text, selected and copied as any text;
//! the lines that tell of errors are red.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme;
use gpui_kit::component::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope,
};
use gpui_kit::*;
use wds_jdbc::ResultTable;

/// The widest a column of a text result gets, in characters.
const WIDEST: usize = 128;

pub struct OutputText {
    pub editor: Entity<EditorState>,
    errors: Rc<RefCell<Errors>>,
}

struct Errors {
    ranges: Vec<Range<usize>>,
    color: Hsla,
}

impl OutputText {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self::build(true, window, cx)
    }

    /// Unwrapped: its tables scroll sideways, and its lines are not each
    /// measured to wrap them, which takes long for many.
    pub fn tables(window: &mut Window, cx: &mut App) -> Self {
        Self::build(false, window, cx)
    }

    fn build(wrap: bool, window: &mut Window, cx: &mut App) -> Self {
        let errors = Rc::new(RefCell::new(Errors {
            ranges: Vec::new(),
            color: cx.theme().red,
        }));
        let shared = errors.clone();
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("text")
                .line_number(false)
                .folding(false)
                .soft_wrap(wrap);
            editor.set_highlighter_factory(
                Rc::new(move |_| {
                    Some(Box::new(ErrorLines(shared.clone())) as Box<dyn InputHighlighter>)
                }),
                cx,
            );
            editor
        });
        Self { editor, errors }
    }

    /// Shows `lines`, those marked `true` in red.
    pub fn set(&self, lines: &[(String, bool)], window: &mut Window, cx: &mut App) {
        let mut text = String::new();
        let mut ranges = Vec::new();
        for (line, error) in lines {
            let start = text.len();
            text.push_str(line);
            if *error {
                ranges.push(start..text.len());
            }
            text.push('\n');
        }
        *self.errors.borrow_mut() = Errors {
            ranges,
            color: cx.theme().red,
        };
        self.editor
            .update(cx, |editor, cx| editor.set_value(text, window, cx));
    }
}

/// `table` as fixed-width text: the column names, a rule under each, then
/// the rows; NULL for a missing value.
pub fn table_lines(table: &ResultTable) -> Vec<String> {
    let cell = |value: &Option<String>| -> String {
        let value = value.as_deref().unwrap_or("NULL");
        let flat: String = value
            .chars()
            .map(|c| {
                if c == '\n' || c == '\r' || c == '\t' {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        flat.chars().take(WIDEST).collect()
    };
    let rows: Vec<Vec<String>> = table
        .rows
        .iter()
        .map(|row| row.iter().map(cell).collect())
        .collect();
    let widths: Vec<usize> = table
        .columns
        .iter()
        .enumerate()
        .map(|(ix, column)| {
            rows.iter()
                .filter_map(|row| row.get(ix))
                .map(|value| value.chars().count())
                .chain([column.name.chars().count().min(WIDEST)])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |values: &mut dyn Iterator<Item = String>| -> String {
        let padded: Vec<String> = values
            .zip(&widths)
            .map(|(value, width)| {
                let pad = width.saturating_sub(value.chars().count());
                format!("{value}{}", " ".repeat(pad))
            })
            .collect();
        padded.join(" ").trim_end().to_owned()
    };
    let mut lines = vec![
        line(&mut table.columns.iter().map(|c| c.name.clone())),
        line(&mut widths.iter().map(|width| "-".repeat(*width))),
    ];
    lines.extend(rows.into_iter().map(|row| line(&mut row.into_iter())));
    lines
}

struct ErrorLines(Rc<RefCell<Errors>>);

impl InputHighlighter for ErrorLines {
    fn language(&self) -> SharedString {
        "text".into()
    }

    fn update(
        &mut self,
        _: Option<InputEdit>,
        _: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<EditorState>,
    ) {
    }

    fn styles(
        &self,
        range: &Range<usize>,
        _: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let errors = self.0.borrow();
        let red = HighlightStyle {
            color: Some(errors.color),
            ..HighlightStyle::default()
        };
        let mut runs = Vec::new();
        let mut at = range.start;
        for error in &errors.ranges {
            let (start, end) = (error.start.max(range.start), error.end.min(range.end));
            if start >= end {
                continue;
            }
            if at < start {
                runs.push((at..start, HighlightStyle::default()));
            }
            runs.push((start..end, red));
            at = end;
        }
        if at < range.end {
            runs.push((at..range.end, HighlightStyle::default()));
        }
        runs
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use wds_jdbc::{Column, ResultTable};

    use super::table_lines;

    #[test]
    fn tables_line_up_as_text() {
        let column = |name: &str| Column {
            name: name.into(),
            type_name: "varchar".into(),
            sql_type: 12,
            ..Column::default()
        };
        let table = ResultTable {
            columns: vec![column("db"), column("user_name")],
            rows: vec![
                vec![Some("waterdata".into()), Some("analyst".into())],
                vec![Some("x".into()), None],
            ],
            truncated: false,
        };
        assert_eq!(
            table_lines(&table),
            [
                "db        user_name",
                "--------- ---------",
                "waterdata analyst",
                "x         NULL",
            ]
        );
    }
}
