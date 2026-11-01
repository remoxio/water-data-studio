//! The login prompt: asks for a server's password when none is saved, or
//! for another login to the server (Query Analyzer as), as a modal
//! dialog centred on the window.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::connections::Connections;
use crate::register_dialog::field;
use crate::servers::{Registration, ServerId};

const WIDTH: f32 = 480.;
/// Approximate dialog height, to centre it vertically.
const HEIGHT: f32 = 300.;

/// What the user entered.
pub struct Login {
    pub login: String,
    pub password: String,
    pub remember: bool,
}

/// Receives the result once: the login, or `None` when cancelled.
type Done = Box<dyn FnOnce(Option<Login>, &mut Window, &mut App)>;

impl Connections {
    /// Asks for the login of `server` when it has none yet; `done` runs
    /// once it has one, not when the prompt is cancelled, and never inside
    /// this call.
    pub fn log_in(
        &mut self,
        server: &ServerId,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Window, &mut App) + 'static,
    ) {
        let Some(reg) = self.registration(server).cloned() else {
            return;
        };
        if self.credentials_for(server).is_some() {
            return window.defer(cx, done);
        }
        let this = cx.entity().downgrade();
        let server = server.clone();
        open(&reg, None, window, cx, move |login, window, cx| {
            let Some(login) = login else { return };
            let saved = this.update(cx, |this, cx| this.logged_in(&server, login, cx));
            if let Ok(Err(err)) = saved {
                window.push_notification(Notification::error(err), cx);
            }
            done(window, cx);
        });
    }
}

/// Asks for the password of `reg`. `error` explains why it is asked again,
/// such as a rejected password.
pub fn open(
    reg: &Registration,
    error: Option<String>,
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(Option<Login>, &mut Window, &mut App) + 'static,
) {
    show(reg, error, false, window, cx, done);
}

/// Asks for a login name and password to use instead of the registered
/// ones, starting with `reg`'s login name; nothing is remembered.
pub fn authenticate(
    reg: &Registration,
    error: Option<String>,
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(Option<Login>, &mut Window, &mut App) + 'static,
) {
    show(reg, error, true, window, cx, done);
}

fn show(
    reg: &Registration,
    error: Option<String>,
    authenticate: bool,
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(Option<Login>, &mut Window, &mut App) + 'static,
) {
    let done: Rc<RefCell<Option<Done>>> = Rc::new(RefCell::new(Some(Box::new(done))));
    let view = cx.new(|cx| LoginDialog::new(reg, error, authenticate, done.clone(), window, cx));
    let first = if authenticate && reg.login.is_empty() {
        view.read(cx).login.clone()
    } else {
        view.read(cx).password.clone()
    };
    window.open_dialog(cx, move |dialog, window, _| {
        let done = done.clone();
        let confirm = view.clone();
        let free = window.viewport_size().height - px(HEIGHT);
        dialog
            .title(if authenticate {
                "Authenticate"
            } else {
                "Login"
            })
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
            // Enter connects; the dialog then closes itself.
            .on_ok(move |_, window, cx| {
                confirm.update(cx, |this, cx| this.submit(true, window, cx));
                true
            })
            // Esc and the close button cancel.
            .on_close(move |_, window, cx| {
                if let Some(done) = done.borrow_mut().take() {
                    done(None, window, cx);
                }
            })
    });
    // The dialog takes focus when it opens; hand it to the first empty field.
    window.defer(cx, move |window, cx| {
        first.update(cx, |input, cx| input.focus(window, cx));
    });
}

struct LoginDialog {
    server: String,
    target: String,
    error: Option<String>,
    login: Entity<InputState>,
    password: Entity<InputState>,
    remember: bool,
    /// Another login than the registered one.
    authenticate: bool,
    done: Rc<RefCell<Option<Done>>>,
}

impl LoginDialog {
    fn new(
        reg: &Registration,
        error: Option<String>,
        authenticate: bool,
        done: Rc<RefCell<Option<Done>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let login = cx.new(|cx| InputState::new(window, cx).default_value(reg.login.clone()));
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let target = match reg.port {
            _ if reg.host.trim().is_empty() && !reg.url.trim().is_empty() => reg.url.clone(),
            Some(port) => format!("{}:{port}/{}", reg.host, reg.database),
            None => format!("{}/{}", reg.host, reg.database),
        };
        Self {
            server: reg.name.clone(),
            target,
            error,
            login,
            password,
            remember: reg.remember_password && !authenticate,
            authenticate,
            done,
        }
    }

    /// Hands the result to the caller, once. It runs after this dialog has
    /// closed, so a prompt it opens (after a wrong password) stays open.
    fn submit(&mut self, connect: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(done) = self.done.borrow_mut().take() else {
            return;
        };
        let login = connect.then(|| Login {
            login: self.login.read(cx).value().trim().to_owned(),
            password: self.password.read(cx).value().to_string(),
            remember: self.remember,
        });
        window.defer(cx, move |window, cx| done(login, window, cx));
    }

    fn close(&mut self, connect: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.submit(connect, window, cx);
        window.close_dialog(cx);
    }
}

impl Render for LoginDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .w_full()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .text_sm()
                    .child(if self.authenticate {
                        format!("Log in to {} as another user.", self.server)
                    } else {
                        format!("Enter the password to connect to {}.", self.server)
                    })
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(self.target.clone()),
                    ),
            )
            .when_some(self.error.clone(), |el, error| {
                el.child(div().text_sm().text_color(theme.danger).child(error))
            })
            .child(field("Login Name:", Input::new(&self.login)))
            .child(field("Password:", Input::new(&self.password).mask_toggle()))
            .when(!self.authenticate, |el| {
                el.child(field(
                    "",
                    Checkbox::new("login-remember")
                        .label("Remember Password")
                        .checked(self.remember)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            this.remember = *checked;
                            cx.notify();
                        })),
                ))
            })
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .child(div().flex_1())
                    .child(
                        Button::new("login-connect")
                            .primary()
                            .label(if self.authenticate { "OK" } else { "Connect" })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close(true, window, cx)),
                            ),
                    )
                    .child(
                        Button::new("login-cancel")
                            .outline()
                            .label("Cancel")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close(false, window, cx)),
                            ),
                    ),
            )
    }
}
