//! Import from Aqua Data Studio: its registered servers, each with what
//! importing would do; the ones WDS takes can be imported, with their
//! passwords, and the wizard run again later.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, WindowExt, h_flex, v_flex};
use gpui_kit::*;

use crate::ads_import::{self, AdsConnection, Status};
use crate::grid::{Cell, EditGrid, GridState};
use crate::message::Message;
use crate::register_dialog::field;
use crate::registry::ServerRegistry;

const TITLE: &str = "Import from Aqua Data Studio";
const WIDTH: f32 = 1080.;
const BODY_HEIGHT: f32 = 520.;
/// What a known password shows as, ten dots whatever its length: no one
/// types these characters.
const HIDDEN: &str =
    "\u{e000}\u{e000}\u{e000}\u{e000}\u{e000}\u{e000}\u{e000}\u{e000}\u{e000}\u{e000}";

pub fn open(registry: Entity<ServerRegistry>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let view = cx.new(|cx| ImportDialog::new(registry, window, cx));
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(BODY_HEIGHT + 80.);
        dialog
            .title(TITLE)
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
    });
}

struct Row {
    connection: AdsConnection,
    status: Status,
    checked: bool,
    /// The password read from ADS or filled in for all.
    known: Option<String>,
    /// Shows [`HIDDEN`] for `known`, or what is typed over it.
    password: Entity<InputState>,
}

impl Row {
    fn password(&self, cx: &App) -> String {
        let typed = self.password.read(cx).value();
        if typed.as_ref() == HIDDEN {
            self.known.clone().unwrap_or_default()
        } else {
            typed.to_string()
        }
    }
}

struct ImportDialog {
    registry: Entity<ServerRegistry>,
    folder: Option<PathBuf>,
    folder_field: Entity<InputState>,
    rows: Vec<Row>,
    /// Why the folder could not be read.
    error: Option<String>,
    grid: Entity<GridState>,
    same_password: Entity<InputState>,
    remember: bool,
}

impl ImportDialog {
    fn new(registry: Entity<ServerRegistry>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            registry,
            folder: ads_import::default_folder(),
            folder_field: cx.new(|cx| InputState::new(window, cx)),
            rows: Vec::new(),
            error: None,
            grid: cx.new(GridState::new),
            same_password: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder("Password")
            }),
            remember: true,
        };
        this.read(window, cx);
        this
    }

    /// Reads the folder's connections, each with what importing would do.
    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self
            .folder
            .as_ref()
            .map(|f| f.display().to_string())
            .unwrap_or_default();
        self.folder_field
            .update(cx, |field, cx| field.set_value(shown, window, cx));
        self.rows.clear();
        self.error = None;
        let Some(folder) = self.folder.clone() else {
            return;
        };
        let connections = match ads_import::read_folder(&folder) {
            Ok(connections) => connections,
            Err(err) => {
                self.error = Some(format!("{}: {err}", folder.display()));
                return cx.notify();
            }
        };
        for connection in connections {
            let status = ads_import::status(&connection, self.registry.read(cx));
            let known = connection.password.clone();
            let shown = if known.is_some() { HIDDEN } else { "" };
            let password = cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder("Ask on connect")
                    .default_value(shown)
            });
            self.rows.push(Row {
                checked: matches!(status, Status::New),
                connection,
                status,
                known,
                password,
            });
        }
        self.grid.update(cx, |grid, cx| grid.clear(cx));
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.folder = Some(path);
                    this.read(window, cx);
                });
            }
        })
        .detach();
    }

    /// The password typed below goes to every checked row.
    fn fill_passwords(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let password = self.same_password.read(cx).value().to_string();
        let shown = if password.is_empty() { "" } else { HIDDEN };
        for row in self.rows.iter_mut().filter(|r| r.checked) {
            row.known = Some(password.clone()).filter(|p| !p.is_empty());
            row.password
                .update(cx, |input, cx| input.set_value(shown, window, cx));
        }
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut imported = 0;
        let mut failed = Vec::new();
        for row in self
            .rows
            .iter()
            .filter(|r| r.checked && r.status.importable())
        {
            let password = row.password(cx);
            let remember = self.remember;
            let saved = self.registry.update(cx, |registry, cx| {
                let (previous, reg) =
                    ads_import::registration(&row.connection, &password, remember, registry);
                let saved = registry.save(previous.as_deref(), reg);
                cx.notify();
                saved
            });
            match saved {
                Ok(()) => imported += 1,
                Err(err) => failed.push(format!("{}: {err}", row.connection.name)),
            }
        }
        window.close_dialog(cx);
        let mut text = match imported {
            1 => "1 server was imported.".to_owned(),
            n => format!("{n} servers were imported."),
        };
        if failed.is_empty() {
            Message::information(TITLE, text).show(window, cx);
        } else {
            text.push_str("\n\nNot imported:\n");
            text.push_str(&failed.join("\n"));
            Message::error(TITLE, text).show(window, cx);
        }
    }
}

impl Render for ImportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let rows: Vec<Vec<Cell>> = self
            .rows
            .iter()
            .enumerate()
            .map(|(ix, row)| {
                let c = &row.connection;
                let this = this.clone();
                let importable = row.status.importable();
                let server_type = match c.server_type {
                    Some(server_type) => server_type.to_owned(),
                    None => format!("{} (ADS)", c.rdbms),
                };
                let host = match c.port {
                    Some(port) => format!("{}:{port}", c.host),
                    None => c.host.clone(),
                };
                vec![
                    Cell::check(
                        ("import", ix),
                        row.checked,
                        !importable,
                        move |checked: &bool, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.rows[ix].checked = *checked;
                                cx.notify();
                            });
                        },
                    ),
                    Cell::text(c.name.clone()),
                    Cell::text(c.group.clone()),
                    Cell::text(server_type),
                    Cell::text(host),
                    Cell::text(c.login.clone()),
                    Cell::text(row.status.label()),
                    // Never in the clear.
                    if importable {
                        Cell::input(&row.password, false, cx)
                    } else if row.password(cx).is_empty() {
                        Cell::text("")
                    } else {
                        Cell::text("••••••••••")
                    },
                ]
            })
            .collect();
        let checked = self
            .rows
            .iter()
            .filter(|r| r.checked && r.status.importable())
            .count();
        let theme = cx.theme();
        v_flex()
            .w_full()
            .h(px(BODY_HEIGHT))
            .pt_1()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(field("ADS connections:", Input::new(&self.folder_field).disabled(true))),
                    )
                    .child(
                        Button::new("browse")
                            .outline()
                            .label("Browse...")
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
            )
            .children(self.error.clone().map(|err| {
                div().text_sm().text_color(theme.danger).child(err)
            }))
            .child(
                EditGrid::new("ads-connections", &self.grid)
                    .column("", 32.)
                    .column("Server", 160.)
                    .column("Server Group", 140.)
                    .column("Type", 110.)
                    .column("Host", 150.)
                    .column("Login", 110.)
                    .column("Status", 130.)
                    .column("Password", 150.)
                    .rows(rows)
                    .editable(false)
                    .flex_1(),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Checkbox::new("remember")
                            .label("Remember passwords")
                            .checked(self.remember)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.remember = *checked;
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(div().text_sm().child("For the checked servers:"))
                    .child(div().w(px(180.)).child(Input::new(&self.same_password)))
                    .child(
                        Button::new("fill")
                            .outline()
                            .label("Fill")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.fill_passwords(window, cx)
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("Only the types WDS supports can be imported; run this again from File later."),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("import")
                            .primary()
                            .label("Import")
                            .min_w(px(80.))
                            .disabled(checked == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.import(window, cx))),
                    )
                    .child(
                        Button::new("cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
