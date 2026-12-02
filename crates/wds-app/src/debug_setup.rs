//! Set Up Debugging: what the server needs before WDS debugs on it, each
//! with how to get it: a command to copy, SQL to copy for an administrator,
//! or Enable when this login may do it. Check Again reads the server anew.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{Role, footer, ordered};
use wds_catalog::debugger::Requirement;

use crate::connections::Connections;
use crate::icons::AppIcon;
use crate::servers::ServerId;

const WIDTH: f32 = 620.;

/// Reads the server again and goes on: the debugger, or this anew.
pub type Again = Rc<dyn Fn(&mut Window, &mut App)>;

pub fn show(
    requirements: Vec<Requirement>,
    server: ServerId,
    database: String,
    servers: Entity<Connections>,
    again: Again,
    window: &mut Window,
    cx: &mut App,
) {
    let build = move |main, _: &mut Window, cx: &mut App| {
        cx.new(|_| Setup {
            requirements,
            server,
            database,
            servers,
            again,
            busy: false,
            error: None,
            main,
        })
    };
    let size = size(px(WIDTH), px(360.));
    dialog_window::show(
        "Set Up Debugging".into(),
        size,
        window,
        cx,
        build,
        |_, _, _| false,
    );
}

struct Setup {
    requirements: Vec<Requirement>,
    server: ServerId,
    database: String,
    servers: Entity<Connections>,
    again: Again,
    /// Enable is running.
    busy: bool,
    error: Option<String>,
    main: Option<Main>,
}

impl Setup {
    fn check_again(&self, window: &mut Window, cx: &mut App) {
        dialog_window::close(window, cx);
        let again = self.again.clone();
        match self.main {
            Some(main) => main.run(cx, move |window, cx| again(window, cx)),
            None => window.defer(cx, move |window, cx| again(window, cx)),
        }
    }

    fn enable(&mut self, sql: String, window: &mut Window, cx: &mut Context<Self>) {
        let done = self.servers.update(cx, |servers, _| {
            servers.execute(&self.server, &self.database, sql)
        });
        self.busy = true;
        self.error = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(()) => this.check_again(window, cx),
                    Err(err) => {
                        this.error = Some(err);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn render_requirement(
        &self,
        ix: usize,
        requirement: &Requirement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let icon = if requirement.met {
            AppIcon::CircleCheck
        } else {
            AppIcon::CircleMinus
        };
        let copy = requirement.copy.clone().map(|text| {
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px_2()
                        .py_1()
                        .rounded(theme.radius)
                        .bg(theme.muted)
                        .text_sm()
                        .font_family(theme.mono_font_family.clone())
                        .child(text.clone()),
                )
                .child(
                    Button::new(("setup-copy", ix))
                        .outline()
                        .small()
                        .icon(AppIcon::Copy)
                        .label("Copy")
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                        }),
                )
        });
        let fix = requirement.fix.clone().map(|sql| {
            Button::new(("setup-enable", ix))
                .outline()
                .small()
                .label("Enable")
                .disabled(self.busy)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.enable(sql.clone(), window, cx)),
                )
        });
        h_flex()
            .items_start()
            .gap_3()
            .child(Icon::new(icon).size_5().flex_none().mt(px(1.)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(requirement.title.clone()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(requirement.help.clone()),
                    )
                    .children(copy)
                    .children(fix.map(|fix| h_flex().child(fix))),
            )
    }
}

impl Render for Setup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let requirements = self.requirements.clone();
        let rows: Vec<AnyElement> = requirements
            .iter()
            .enumerate()
            .map(|(ix, requirement)| {
                self.render_requirement(ix, requirement, cx)
                    .into_any_element()
            })
            .collect();
        let theme = cx.theme();
        v_flex()
            .w_full()
            .gap_4()
            .child(
                div()
                    .text_sm()
                    .child("The server needs these before WDS can debug on it."),
            )
            .children(rows)
            .when_some(self.error.clone(), |this, error| {
                this.child(div().text_sm().text_color(theme.danger).child(error))
            })
            .child(
                footer(cx).children(ordered([
                    (
                        Role::Main,
                        Button::new("setup-check")
                            .primary()
                            .label("Check Again")
                            .min_w(px(80.))
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.check_again(window, cx)),
                            ),
                    ),
                    (
                        Role::Dismiss,
                        Button::new("setup-close")
                            .outline()
                            .label("Close")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ])),
            )
    }
}
