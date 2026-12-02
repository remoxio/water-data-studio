//! Opening an SQL file: in a Query Analyzer on the server picked for it, or
//! in a text editor.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{Role, responses};
use wds_servers::registry::ServerRegistry;

use crate::server_tree::{Chosen, Picked, ServerTree};
use crate::servers::ServerId;

const WIDTH: f32 = 480.;
const TREE_HEIGHT: f32 = 300.;

pub enum Choice {
    /// A Query Analyzer on this server.
    Query(ServerId),
    Text,
}

type Done = Rc<RefCell<Option<Box<dyn FnOnce(Choice, &mut Window, &mut App)>>>>;

/// Asks how to open `file`, the server `selected` picked first.
pub fn open(
    file: String,
    registry: Entity<ServerRegistry>,
    selected: &ServerId,
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(Choice, &mut Window, &mut App) + 'static,
) {
    let known = registry.read(cx).get(selected).is_some();
    let selected = selected.clone();
    let done: Done = Rc::new(RefCell::new(Some(Box::new(done))));
    let title = format!("Open {file}");
    // The caller's window takes the choice, after this dialog closed.
    let main = Main::of(window);
    let build = move |_, window: &mut Window, cx: &mut App| {
        let servers = cx.new(|cx| ServerTree::new(registry, |_| true, &selected, cx));
        cx.new(|cx| {
            let subscriptions = [
                cx.subscribe(
                    &servers,
                    |this: &mut SqlOpenDialog, _, picked: &Picked, cx| {
                        this.server = Some(picked.0.clone());
                        cx.notify();
                    },
                ),
                cx.subscribe_in(
                    &servers,
                    window,
                    |this: &mut SqlOpenDialog, _, chosen: &Chosen, window, cx| {
                        this.server = Some(chosen.0.clone());
                        this.choose_query(window, cx);
                    },
                ),
            ];
            SqlOpenDialog {
                file,
                servers,
                server: known.then_some(selected),
                done,
                main,
                _subscriptions: subscriptions,
            }
        })
    };
    let ok = |view: &Entity<SqlOpenDialog>, window: &mut Window, cx: &mut App| {
        view.update(cx, |this, cx| this.choose_query(window, cx));
        true
    };
    let size = size(px(WIDTH), px(TREE_HEIGHT + 120.));
    dialog_window::show(title, size, window, cx, build, ok);
}

struct SqlOpenDialog {
    file: String,
    servers: Entity<ServerTree>,
    server: Option<ServerId>,
    done: Done,
    main: Main,
    _subscriptions: [Subscription; 2],
}

impl SqlOpenDialog {
    fn finish(&mut self, choice: Choice, window: &mut Window, cx: &mut App) {
        if let Some(done) = self.done.borrow_mut().take() {
            dialog_window::close(window, cx);
            self.main
                .run(cx, move |window, cx| done(choice, window, cx));
        }
    }

    fn choose_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(server) = self.server.clone() {
            self.finish(Choice::Query(server), window, cx);
        }
    }
}

impl Render for SqlOpenDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .child(format!("Open {} in a Query Analyzer on:", self.file)),
            )
            .child(
                div()
                    .h(px(TREE_HEIGHT))
                    .py_1()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius)
                    .child(self.servers.clone()),
            )
            .child(responses(
                cx,
                [
                    (
                        Role::Main,
                        Button::new("sql-open-query")
                            .primary()
                            .label("Open in Query Analyzer")
                            .disabled(self.server.is_none())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.choose_query(window, cx)),
                            ),
                    ),
                    (
                        Role::Other,
                        Button::new("sql-open-text")
                            .outline()
                            .label("Open in Text Editor")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.finish(Choice::Text, window, cx)
                            })),
                    ),
                    (
                        Role::Dismiss,
                        Button::new("sql-open-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ],
            ))
    }
}
