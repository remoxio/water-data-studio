//! Message boxes: error, warning, question.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, FocusableExt, Icon, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::icons::AppIcon;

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
    over: Option<Bounds<Pixels>>,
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
            over: None,
        }
    }

    /// `default` is the button Enter picks.
    pub fn buttons(mut self, buttons: &'static [&'static str], default: usize) -> Self {
        self.buttons = buttons;
        self.default = default;
        self
    }

    /// Opens centred over `bounds`, the part of the window it is about.
    pub fn over(mut self, bounds: Option<Bounds<Pixels>>) -> Self {
        self.over = bounds;
        self
    }

    pub fn show(self, window: &mut Window, cx: &mut App) {
        self.ask(window, cx, |_, _, _| {});
    }

    /// `answer` gets the button's index, or `None` on Esc; it runs after
    /// the dialog closed.
    pub fn ask(
        self,
        window: &mut Window,
        cx: &mut App,
        answer: impl FnOnce(Option<usize>, &mut Window, &mut App) + 'static,
    ) {
        let answer: Answer = Rc::new(RefCell::new(Some(Box::new(answer))));
        let (width, height) = match self.kind {
            Kind::Error => (640., 300.),
            Kind::Warning | Kind::Question | Kind::Information => (460., 170.),
        };
        let title = self.title.clone();
        let default = self.default;
        let over = self.over;
        let view = cx.new(|_| MessageBox {
            message: self,
            answer: answer.clone(),
        });
        window.open_dialog(cx, move |dialog, window, _| {
            let on_ok = answer.clone();
            let on_close = answer.clone();
            let free = window.viewport_size().height - px(height);
            let dialog = dialog
                .title(title.clone())
                .width(px(width))
                .overlay_closable(false);
            match over {
                Some(bounds) => dialog.center_over(bounds),
                None => dialog.margin_top((free / 2.).max(px(16.))),
            }
            .child(view.clone())
            .on_ok(move |_, window, cx| {
                finish(&on_ok, Some(default), window, cx);
                true
            })
            .on_close(move |_, window, cx| finish(&on_close, None, window, cx))
        });
    }
}

fn finish(answer: &Answer, choice: Option<usize>, window: &mut Window, cx: &mut App) {
    if let Some(answer) = answer.borrow_mut().take() {
        window.defer(cx, move |window, cx| answer(choice, window, cx));
    }
}

struct MessageBox {
    message: Message,
    answer: Answer,
}

impl Render for MessageBox {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let message = &self.message;
        let (icon, color) = match message.kind {
            Kind::Error => (AppIcon::CircleMinus, theme.danger),
            Kind::Warning => (AppIcon::TriangleAlert, theme.warning),
            Kind::Question => (AppIcon::CircleQuestionMark, theme.info),
            Kind::Information => (AppIcon::Info, theme.info),
        };
        let text = div().text_sm().child(message.text.clone());
        let text = if message.kind == Kind::Error {
            div()
                .id("message-text")
                .flex_1()
                .min_w_0()
                .min_h(px(120.))
                .max_h(px(320.))
                .overflow_y_scrollbar()
                .p_2()
                .border_1()
                .border_color(theme.border)
                .rounded(theme.radius)
                .child(text)
                .into_any_element()
        } else {
            text.flex_1().min_w_0().into_any_element()
        };
        v_flex()
            .w_full()
            .gap_4()
            .child(
                h_flex()
                    .when(message.kind == Kind::Error, |row| row.items_start())
                    .when(message.kind != Kind::Error, |row| row.items_center())
                    .gap_3()
                    .child(Icon::new(icon).size_12().flex_none().text_color(color))
                    .child(text),
            )
            .child(h_flex().justify_center().gap_2().children(
                message.buttons.iter().enumerate().map(|(ix, &label)| {
                    Button::new(("message-button", ix))
                        .focus_ring(false)
                        .label(label)
                        .min_w(px(80.))
                        .when(ix == message.default, |button| button.primary())
                        .when(ix != message.default, |button| button.outline())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            finish(&this.answer, Some(ix), window, cx);
                            window.close_dialog(cx);
                        }))
                }),
            ))
    }
}
