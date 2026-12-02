//! Message boxes: error, warning, question; as gpui-helper's dialogs (shared
//! with Spark Commander) show them on each desktop.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::*;
use gpui_look::dialogs::window::{Choice, Style};

pub const SQL_FAILED: &str = "An SQL statement failed to execute.";

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Error,
    Warning,
    Question,
    Information,
}

type Answer = Rc<RefCell<Option<Box<dyn FnOnce(Option<usize>, &mut Window, &mut App)>>>>;

pub struct Message {
    kind: Kind,
    title: SharedString,
    text: SharedString,
    buttons: &'static [&'static str],
    default: usize,
}

impl Message {
    pub fn error(title: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self::new(Kind::Error, title, text, &["OK"])
    }

    pub fn warning(title: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self::new(Kind::Warning, title, text, &["OK"])
    }

    pub fn information(title: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self::new(Kind::Information, title, text, &["OK"])
    }

    pub fn question(title: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self::new(Kind::Question, title, text, &["Yes", "No"])
    }

    fn new(
        kind: Kind,
        title: impl Into<SharedString>,
        text: impl Into<SharedString>,
        buttons: &'static [&'static str],
    ) -> Self {
        Self {
            kind,
            title: title.into(),
            text: text.into(),
            buttons,
            default: 0,
        }
    }

    /// `default` is the button Enter picks.
    pub fn buttons(mut self, buttons: &'static [&'static str], default: usize) -> Self {
        self.buttons = buttons;
        self.default = default;
        self
    }

    pub fn show(self, window: &mut Window, cx: &mut App) {
        self.ask(window, cx, |_, _, _| {});
    }

    /// `answer` gets the button's index, or `None` on Esc; it runs on
    /// `window` after the message closed.
    pub fn ask(
        self,
        window: &mut Window,
        cx: &mut App,
        answer: impl FnOnce(Option<usize>, &mut Window, &mut App) + 'static,
    ) {
        let answer: Answer = Rc::new(RefCell::new(Some(Box::new(answer))));
        let reply = |choice: Option<usize>| {
            let answer = answer.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                if let Some(answer) = answer.borrow_mut().take() {
                    answer(choice, window, cx);
                }
            })
        };
        let choices = self.buttons.iter().enumerate().map(|(ix, label)| Choice {
            label: (*label).to_owned(),
            style: match ix == self.default {
                true => Style::Primary,
                false => Style::Outline,
            },
            run: reply(Some(ix)),
        });
        // Room for an SQL error's text.
        let width = match self.kind {
            Kind::Error => px(640.),
            Kind::Warning | Kind::Question | Kind::Information => px(460.),
        };
        gpui_look::dialogs::window::ask(
            self.title.to_string(),
            self.text.to_string(),
            choices.collect(),
            Some(self.default),
            width,
            window,
            cx,
            reply(None),
        );
    }
}
