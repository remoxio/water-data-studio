//! A text file in a tab of its own: JSON and XML coloured and folding,
//! other text plain; Find and Replace, Save and Save As.

use std::path::Path;

use gpui_kit::component::input::{Editor, EditorState, Escape, InputEvent, Replace, Search};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::find_bar::FindBar;
use crate::menus::{FindNext, FindPrevious, FindWordAtCaret, Save, SaveAs};
use crate::message::Message;
use crate::text_file::TextFile;
use crate::value_viewer::{self, Format};
use crate::work_area::{Document, DocumentEvent};

pub const CONTEXT: &str = "TextEditor";
/// The largest file opened here.
pub const LIMIT: u64 = 10 << 20;

pub struct TextEditor {
    editor: Entity<EditorState>,
    file: TextFile,
    /// Changed since read or saved.
    edited: bool,
    find_bar: Entity<FindBar>,
    _subscriptions: [Subscription; 2],
}

fn format_of(path: &Path) -> Option<Format> {
    match path.extension()?.to_string_lossy().to_lowercase().as_str() {
        "json" => Some(Format::Json),
        "xml" | "xsd" => Some(Format::Xml),
        _ => None,
    }
}

/// Prose wraps; data and code keep their lines.
fn wraps(path: &Path) -> bool {
    path.extension().is_some_and(|e| {
        matches!(
            e.to_string_lossy().to_lowercase().as_str(),
            "txt" | "text" | "md" | "log"
        )
    })
}

impl TextEditor {
    pub fn new(file: TextFile, text: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let format = format_of(&file.path);
        let wrap = wraps(&file.path);
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("text")
                .line_number(true)
                .folding(format.is_some())
                .soft_wrap(wrap)
                .searchable(false);
            if let Some(format) = format {
                value_viewer::highlight(&mut editor, format, cx);
            }
            editor.set_value(text, window, cx);
            editor
        });
        let changes = cx.subscribe(&editor, |this, _, event, cx| {
            if let InputEvent::Change = event {
                this.edited = true;
                cx.notify();
            }
        });
        let find_bar = cx.new(|cx| FindBar::new(editor.clone(), window, cx));
        let found = cx.observe(&find_bar, |_, _, cx| cx.notify());
        Self {
            editor,
            file,
            edited: false,
            find_bar,
            _subscriptions: [changes, found],
        }
    }

    fn save(&mut self, as_new: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !as_new {
            return self.write(self.file.clone(), window, cx);
        }
        let this = cx.entity().downgrade();
        TextFile::ask(
            self.file.name(),
            Some(&self.file),
            window,
            cx,
            move |file, window, cx| {
                let _ = this.update(cx, |this, cx| this.write(file, window, cx));
            },
        );
    }

    fn write(&mut self, file: TextFile, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        match file.write(&text) {
            Ok(()) => {
                crate::recent::add(&file.path, cx);
                self.file = file;
                self.edited = false;
                cx.notify();
            }
            Err(err) => {
                let text = format!("{} could not be saved: {err}", file.path.display());
                Message::error("Save", text).show(window, cx);
            }
        }
    }

    fn escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        match self.find_bar.read(cx).is_open() {
            true => self.find_bar.update(cx, |bar, cx| bar.close(window, cx)),
            false => cx.propagate(),
        }
    }
}

impl EventEmitter<DocumentEvent> for TextEditor {}

impl Focusable for TextEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.read(cx).focus_handle(cx)
    }
}

impl Document for TextEditor {
    fn title(&self, _: &App) -> SharedString {
        let changed = if self.edited { "*" } else { "" };
        format!("{}{changed}", self.file.name()).into()
    }

    fn has_changes(&self, _: &App) -> bool {
        self.edited
    }

    fn discard_text(&self) -> &'static str {
        "Closing the editor will discard changes you've made."
    }

    fn file_moved(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        if let Some(file) = Some(&mut self.file)
            && let Some(path) = crate::work_area::moved(&file.path, from, to)
        {
            file.path = path;
            cx.notify();
        }
    }

    fn file(&self) -> Option<&Path> {
        Some(&self.file.path)
    }
}

impl Render for TextEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let find_open = self.find_bar.read(cx).is_open();
        v_flex()
            .size_full()
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &Save, window, cx| this.save(false, window, cx)))
            .on_action(cx.listener(|this, _: &SaveAs, window, cx| this.save(true, window, cx)))
            .on_action(cx.listener(|this, _: &Search, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.toggle(false, window, cx))
            }))
            .on_action(cx.listener(|this, _: &Replace, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.toggle(true, window, cx))
            }))
            .on_action(cx.listener(|this, _: &FindNext, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.find_again(true, window, cx))
            }))
            .on_action(cx.listener(|this, _: &FindPrevious, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.find_again(false, window, cx))
            }))
            .on_action(cx.listener(|this, _: &FindWordAtCaret, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.find_word_at_caret(window, cx))
            }))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .on_action(cx.listener(Self::escape))
                    .child(Editor::new(&self.editor).bordered(false).size_full())
                    .when(find_open, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top_1()
                                .right(px(16.))
                                .child(self.find_bar.clone()),
                        )
                    }),
            )
    }
}
