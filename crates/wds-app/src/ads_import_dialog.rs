//! Import from Aqua Data Studio: its registered servers, each with what
//! importing would do; the ones WDS takes are imported as ADS has them,
//! a saved password remembered, and the wizard can run again later.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, WindowExt, h_flex, v_flex};
use gpui_kit::*;

use crate::ads_import::{self, AdsConnection, Status};
use crate::grid::{Cell, EditGrid, GridState};
use crate::message::Message;
use crate::register_dialog::field;
use wds_servers::registry::ServerRegistry;

const TITLE: &str = "Import from Aqua Data Studio";
const WIDTH: f32 = 1080.;
const BODY_HEIGHT: f32 = 520.;
/// A saved password, whatever its length.
const HIDDEN: &str = "••••••••••";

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
}

struct ImportDialog {
    registry: Entity<ServerRegistry>,
    folder: Option<PathBuf>,
    folder_field: Entity<InputState>,
    rows: Vec<Row>,
    /// Why the folder could not be read.
    error: Option<String>,
    grid: Entity<GridState>,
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
            self.rows.push(Row {
                checked: matches!(status, Status::New),
                connection,
                status,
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

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut imported = 0;
        let mut failed = Vec::new();
        for row in self
            .rows
            .iter()
            .filter(|r| r.checked && r.status.importable())
        {
            // As ADS has it: a saved password is remembered, else asked for.
            let password = row.connection.password.clone().unwrap_or_default();
            let saved = self.registry.update(cx, |registry, cx| {
                let (previous, reg) =
                    ads_import::registration(&row.connection, &password, true, registry);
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
                    Cell::text(if c.password.is_some() {
                        HIDDEN
                    } else {
                        "Not saved"
                    }),
                    Cell::text(
                        c.properties
                            .iter()
                            .map(|p| {
                                let value = if p.is_secret() { HIDDEN } else { &p.value };
                                format!("{}={value}", p.name)
                            })
                            .collect::<Vec<_>>()
                            .join("; "),
                    ),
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
                    .column("Server", 150.)
                    .column("Server Group", 120.)
                    .column("Type", 110.)
                    .column("Host", 140.)
                    .column("Login", 90.)
                    .column("Status", 110.)
                    .column("Password", 100.)
                    .column("Driver Properties", 180.)
                    .rows(rows)
                    .editable(false)
                    .flex_1(),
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
                            .child("Imported as ADS has them, passwords too; change them in Server Properties. Run this again from File."),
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
