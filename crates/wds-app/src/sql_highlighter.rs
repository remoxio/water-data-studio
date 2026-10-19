//! SQL highlighting batch by batch. The editor's grammar only knows `;`
//! between statements, so each statement separator line (GO) reaches it as
//! a `;` padded to the same length, and every offset stays where it was.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::highlighter::input_highlighter_factory;
use gpui_kit::component::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope,
};
use gpui_kit::*;

use crate::options::Options;

/// Has `editor` highlight the statement separator of the options.
pub fn install(editor: &mut EditorState, cx: &mut Context<EditorState>) {
    let separator = cx.global::<Options>().pg_separator();
    let stock = input_highlighter_factory();
    editor.set_highlighter_factory(
        Rc::new(move |language| {
            let inner = stock(language)?;
            Some(Box::new(BatchHighlighter {
                inner,
                separator: separator.clone(),
                was_masked: false,
            }) as Box<dyn InputHighlighter>)
        }),
        cx,
    );
}

struct BatchHighlighter {
    inner: Box<dyn InputHighlighter>,
    separator: String,
    /// The last text the parser saw was masked.
    was_masked: bool,
}

impl BatchHighlighter {
    /// `text` with its separator lines as `;`, or `None` when it has none.
    fn masked(&self, text: &Rope) -> Option<Rope> {
        if self.separator.is_empty() {
            return None;
        }
        let source = text.to_string();
        let mut masked = String::with_capacity(source.len());
        let mut found = false;
        for line in source.split_inclusive('\n') {
            let trimmed = line.trim();
            if trimmed.eq_ignore_ascii_case(&self.separator) {
                let start = line.len() - line.trim_start().len();
                let end = start + trimmed.len();
                masked.push_str(&line[..start]);
                masked.push(';');
                masked.push_str(&" ".repeat(end - start - 1));
                masked.push_str(&line[end..]);
                found = true;
            } else {
                masked.push_str(line);
            }
        }
        found.then(|| Rope::from(masked.as_str()))
    }
}

impl InputHighlighter for BatchHighlighter {
    fn language(&self) -> SharedString {
        self.inner.language()
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        // A separator changes the text around an edit too, so the parser
        // starts over.
        match self.masked(text) {
            Some(masked) => {
                self.inner.update(None, &masked, folding, window, cx);
                self.was_masked = true;
            }
            None => {
                let edit = if self.was_masked { None } else { edit };
                self.inner.update(edit, text, folding, window, cx);
                self.was_masked = false;
            }
        }
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        self.inner.styles(range, resolver)
    }

    fn fold_ranges(&self, text: &Rope) -> Vec<FoldRange> {
        match self.masked(text) {
            Some(masked) => self.inner.fold_ranges(&masked),
            None => self.inner.fold_ranges(text),
        }
    }
}
