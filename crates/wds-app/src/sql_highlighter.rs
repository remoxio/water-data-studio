//! SQL highlighting that copes with separator lines (GO) and `<name>`
//! placeholders: the grammar gets them masked to the same length.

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
                separators: Vec::new(),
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
    separators: Vec<Range<usize>>,
}

impl BatchHighlighter {
    /// Separator lines as `;`, placeholders as ` name `, and where the
    /// separators are; `None` when there is nothing to mask.
    fn masked(&self, text: &Rope) -> Option<(Rope, Vec<Range<usize>>)> {
        let source = text.to_string();
        let mut masked = String::with_capacity(source.len());
        let mut separators = Vec::new();
        let mut found = false;
        for line in source.split_inclusive('\n') {
            let trimmed = line.trim();
            if !self.separator.is_empty() && trimmed.eq_ignore_ascii_case(&self.separator) {
                let start = line.len() - line.trim_start().len();
                let end = start + trimmed.len();
                separators.push(masked.len() + start..masked.len() + end);
                masked.push_str(&line[..start]);
                masked.push(';');
                masked.push_str(&" ".repeat(end - start - 1));
                masked.push_str(&line[end..]);
                found = true;
            } else if let Some(line) = without_placeholders(line) {
                masked.push_str(&line);
                found = true;
            } else {
                masked.push_str(line);
            }
        }
        found.then(|| (Rope::from(masked.as_str()), separators))
    }
}

fn without_placeholders(line: &str) -> Option<String> {
    let mut bytes = line.as_bytes().to_vec();
    let mut found = false;
    let mut chars = line.char_indices().peekable();
    while let Some((open, c)) = chars.next() {
        if c != '<' {
            continue;
        }
        let mut name = 0;
        while chars
            .peek()
            .is_some_and(|(_, c)| c.is_alphanumeric() || *c == '_')
        {
            chars.next();
            name += 1;
        }
        if name > 0
            && let Some((close, '>')) = chars.peek().copied()
        {
            chars.next();
            bytes[open] = b' ';
            bytes[close] = b' ';
            found = true;
        }
    }
    found.then(|| String::from_utf8(bytes).unwrap_or_else(|_| line.to_owned()))
}

/// `runs` with `style` over `marks`, which are sorted.
fn overlay(
    runs: Vec<(Range<usize>, HighlightStyle)>,
    marks: &[Range<usize>],
    style: HighlightStyle,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut out = Vec::with_capacity(runs.len());
    for (run, run_style) in runs {
        let mut at = run.start;
        for mark in marks
            .iter()
            .filter(|mark| mark.start < run.end && mark.end > run.start)
        {
            let (start, end) = (mark.start.max(run.start), mark.end.min(run.end));
            if at < start {
                out.push((at..start, run_style));
            }
            out.push((start..end, style));
            at = end;
        }
        if at < run.end {
            out.push((at..run.end, run_style));
        }
    }
    out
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
            Some((masked, separators)) => {
                self.inner.update(None, &masked, folding, window, cx);
                self.was_masked = true;
                self.separators = separators;
            }
            None => {
                let edit = if self.was_masked { None } else { edit };
                self.inner.update(edit, text, folding, window, cx);
                self.was_masked = false;
                self.separators.clear();
            }
        }
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let runs = self.inner.styles(range, resolver);
        match resolver.style("keyword") {
            Some(keyword) if !self.separators.is_empty() => {
                overlay(runs, &self.separators, keyword)
            }
            _ => runs,
        }
    }

    fn fold_ranges(&self, text: &Rope) -> Vec<FoldRange> {
        match self.masked(text) {
            Some((masked, _)) => self.inner.fold_ranges(&masked),
            None => self.inner.fold_ranges(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{overlay, without_placeholders};
    use gpui_kit::HighlightStyle;

    #[test]
    fn masks_placeholders() {
        assert_eq!(
            without_placeholders("SET a = <a>, b = <b_2>").as_deref(),
            Some("SET a =  a , b =  b_2 ")
        );
        assert_eq!(without_placeholders("WHERE a <> b AND c < d"), None);
    }

    #[test]
    fn overlays_marks() {
        let (plain, mark) = (
            HighlightStyle::default(),
            HighlightStyle {
                fade_out: Some(0.5),
                ..Default::default()
            },
        );
        assert_eq!(
            overlay(vec![(0..10, plain)], &[2..4, 6..8], mark),
            [
                (0..2, plain),
                (2..4, mark),
                (4..6, plain),
                (6..8, mark),
                (8..10, plain)
            ]
        );
    }
}
