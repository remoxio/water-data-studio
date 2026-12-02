//! Detach a database, leaving its files on the server, and Attach them
//! again, as SQL Server has them. The primary data file lists the others,
//! as they were; a file moved along with it is found next to it.

use std::collections::{HashMap, HashSet};

use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::admin::{self, Attach, BackupFile};

use crate::db_admin::{
    Place, Query, Run, ServerFiles, Task, footer, muted, progress_row, query, read, start,
};
use crate::message::Message;
use crate::register_dialog::{field, section};
use crate::session::Session;

// Detach.

pub fn detach(place: Place, window: &mut Window, cx: &mut App) {
    let session = Session::new();
    let admin = place.admin();
    let reads: Vec<Query> = vec![
        (admin.sessions().to_owned(), vec![place.database.clone()]),
        (admin.file_paths().to_owned(), vec![place.database.clone()]),
    ];
    let read = read(&session, place.reg.clone(), reads);
    window
        .spawn(cx, async move |cx| {
            let rows = match read.await {
                Ok(Ok(rows)) => rows,
                Ok(Err(err)) => {
                    let _ = cx.update(|window, cx| Message::error("Detach", err).show(window, cx));
                    return;
                }
                Err(_) => return,
            };
            let others = rows[0]
                .first()
                .and_then(|row| row.first().cloned().flatten())
                .and_then(|count| count.parse().ok())
                .unwrap_or(0);
            let files = rows[1]
                .iter()
                .map(|row| {
                    let cell = |ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
                    (cell(2), cell(1).eq_ignore_ascii_case("LOG"))
                })
                .collect();
            let _ = cx.update(|window, cx| {
                let title = format!("Detach {}", place.database);
                crate::db_admin::show(title, window, cx, move |_, cx| {
                    cx.new(|_| DetachDialog {
                        place,
                        session,
                        others,
                        files,
                        close: false,
                        statistics: false,
                        run: Run::default(),
                    })
                });
            });
        })
        .detach();
}

struct DetachDialog {
    place: Place,
    session: Session,
    others: u32,
    /// Each file's path, and whether it is a log.
    files: Vec<(String, bool)>,
    close: bool,
    statistics: bool,
    run: Run,
}

impl Task for DetachDialog {
    fn place(&self) -> &Place {
        &self.place
    }
    fn session(&self) -> &Session {
        &self.session
    }
    fn run(&self) -> &Run {
        &self.run
    }
    fn run_mut(&mut self) -> &mut Run {
        &mut self.run
    }
}

impl DetachDialog {
    fn statements(&self, cx: &App) -> Vec<String> {
        let place = &self.place;
        place.admin().detach(
            &place.database,
            self.close,
            self.statistics,
            place.quote(cx),
        )
    }

    fn detach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let statements = self.statements(cx);
        let told = format!(
            "Detached {}; its files stay on the server.",
            self.place.database
        );
        let closing = self.place.closing(cx);
        cx.spawn_in(window, async move |this, cx| {
            closing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                start(
                    this,
                    "Detach",
                    statements,
                    false,
                    told,
                    window,
                    cx,
                    |place, _, cx| place.reload(cx),
                )
            });
        })
        .detach();
    }
}

impl Render for DetachDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let others = match self.others {
            0 => "No one else is connected to it.".to_owned(),
            1 => "1 other session is connected to it.".to_owned(),
            n => format!("{n} other sessions are connected to it."),
        };
        let files = self.files.iter().map(|(path, log)| {
            h_flex()
                .gap_2()
                .text_sm()
                .child(div().flex_1().min_w_0().text_ellipsis().child(path.clone()))
                .child(div().text_color(theme.muted_foreground).child(if *log {
                    "Log"
                } else {
                    "Data"
                }))
        });
        v_flex()
            .w_full()
            .gap_3()
            .child(div().text_sm().child(format!(
                "{} leaves the server. Its files stay where they are, for Attach Database to bring it back:",
                self.place.database
            )))
            .child(
                v_flex()
                    .gap_1()
                    .px_2()
                    .py_1p5()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius)
                    .children(files),
            )
            .child(muted(others, cx))
            .child(
                Checkbox::new("detach-close")
                    .label("Close existing connections, rolling back their work")
                    .checked(self.close)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.close = *checked;
                        cx.notify();
                    })),
            )
            .child(
                Checkbox::new("detach-statistics")
                    .label("Update statistics first")
                    .checked(self.statistics)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.statistics = *checked;
                        cx.notify();
                    })),
            )
            .children(progress_row(&self.run, cx))
            .child(footer(
                self,
                "Detach",
                true,
                |this, window, cx| {
                    let statements = this.statements(cx);
                    this.place.script(&statements, window, cx)
                },
                |this, window, cx| this.detach(window, cx),
                cx,
            ))
    }
}

// Attach.

pub fn attach(place: Place, window: &mut Window, cx: &mut App) {
    let session = Session::new();
    let read = read(
        &session,
        place.reg.clone(),
        vec![query(place.admin().folders())],
    );
    window
        .spawn(cx, async move |cx| {
            let data = match read.await {
                Ok(Ok(rows)) => rows[0]
                    .first()
                    .and_then(|row| row.get(1).cloned().flatten())
                    .unwrap_or_default(),
                Ok(Err(err)) => {
                    let _ = cx.update(|window, cx| Message::error("Attach", err).show(window, cx));
                    return;
                }
                Err(_) => return,
            };
            let _ = cx.update(|window, cx| {
                crate::db_admin::show("Attach Database".into(), window, cx, move |window, cx| {
                    let source = cx.new(|cx| {
                        InputState::new(window, cx).default_value(admin::join(&data, ""))
                    });
                    let name = cx.new(|cx| InputState::new(window, cx));
                    cx.new(|cx| {
                        let entered = cx.subscribe_in(
                            &source,
                            window,
                            |this: &mut AttachDialog, _, event, window, cx| {
                                if let InputEvent::PressEnter { .. } = event {
                                    this.read_files(window, cx);
                                }
                            },
                        );
                        AttachDialog {
                            place: Place {
                                database: String::new(),
                                ..place
                            },
                            session,
                            source,
                            name,
                            files: Vec::new(),
                            rebuild_log: false,
                            reading: false,
                            run: Run::default(),
                            _entered: entered,
                        }
                    })
                });
            });
        })
        .detach();
}

/// A file of the database, where it is now.
#[derive(Debug, Clone, PartialEq)]
struct Located {
    file: BackupFile,
    path: String,
    found: bool,
}

/// The name a path ends in.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Each file where the primary file lists it, else next to `primary`, by
/// the names each folder holds; the primary file is where it was picked.
fn locate(
    files: &[BackupFile],
    primary: &str,
    held: &HashMap<String, Vec<String>>,
) -> Vec<Located> {
    let holds = |folder: &str, name: &str| {
        held.get(folder).is_some_and(|names| {
            names.iter().any(|held| match folder.contains('\\') {
                true => held.eq_ignore_ascii_case(name),
                false => held == name,
            })
        })
    };
    let beside = admin::parent(primary);
    files
        .iter()
        .enumerate()
        .map(|(ix, file)| {
            let name = file_name(&file.physical);
            let (path, found) = if ix == 0 {
                (primary.to_owned(), true)
            } else if holds(admin::parent(&file.physical), name) {
                (file.physical.clone(), true)
            } else if holds(beside, name) {
                (admin::join(beside, name), true)
            } else {
                (file.physical.clone(), false)
            };
            Located {
                file: file.clone(),
                path,
                found,
            }
        })
        .collect()
}

struct AttachDialog {
    place: Place,
    session: Session,
    /// The primary data file.
    source: Entity<InputState>,
    name: Entity<InputState>,
    files: Vec<Located>,
    rebuild_log: bool,
    reading: bool,
    run: Run,
    _entered: Subscription,
}

impl Task for AttachDialog {
    fn place(&self) -> &Place {
        &self.place
    }
    fn session(&self) -> &Session {
        &self.session
    }
    fn run(&self) -> &Run {
        &self.run
    }
    fn run_mut(&mut self) -> &mut Run {
        &mut self.run
    }
}

impl AttachDialog {
    fn source(&self, cx: &App) -> String {
        self.source.read(cx).value().trim().to_owned()
    }

    /// Reads the database's name and files from the primary file, then
    /// looks for each in its folder and next to the primary file.
    fn read_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let primary = self.source(cx);
        if primary.is_empty() || primary.ends_with(['/', '\\']) {
            return;
        }
        self.reading = true;
        cx.notify();
        let admin = self.place.admin();
        let (session, reg) = (self.session.clone(), self.place.reg.clone());
        let listed = read(
            &session,
            reg.clone(),
            vec![
                query(admin.attach_name(&primary)),
                query(admin.attach_files(&primary)),
            ],
        );
        cx.spawn_in(window, async move |this, cx| {
            let gone = || Err("The connection thread stopped unexpectedly.".to_owned());
            let found = match listed.await.unwrap_or_else(|_| gone()) {
                Ok(rows) => {
                    let name = admin.read_attach_name(&rows[0]);
                    let files = admin.read_attach_files(&rows[1]);
                    let mut folders: Vec<String> = files
                        .iter()
                        .map(|file| admin::parent(&file.physical).to_owned())
                        .chain([admin::parent(&primary).to_owned()])
                        .collect::<HashSet<_>>()
                        .into_iter()
                        .collect();
                    folders.sort();
                    let reads = folders.iter().map(|f| query(admin.folder(f))).collect();
                    match read(&session, reg, reads).await.unwrap_or_else(|_| gone()) {
                        Ok(listings) => {
                            let held = folders
                                .into_iter()
                                .zip(listings)
                                .map(|(folder, rows)| {
                                    let names = admin
                                        .read_folder(&rows)
                                        .into_iter()
                                        .filter(|(_, file)| *file)
                                        .map(|(name, _)| name)
                                        .collect();
                                    (folder, names)
                                })
                                .collect();
                            Ok((name, locate(&files, &primary, &held)))
                        }
                        Err(err) => Err(err),
                    }
                }
                Err(err) => Err(err),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.reading = false;
                match found {
                    Ok((name, files)) => {
                        this.name
                            .update(cx, |input, cx| input.set_value(name, window, cx));
                        this.rebuild_log = files.iter().any(|f| f.file.log && !f.found);
                        this.files = files;
                    }
                    Err(err) => {
                        this.files.clear();
                        Message::error("Attach", err).show(window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.source(cx);
        let input = self.source.clone();
        let this = cx.entity().downgrade();
        ServerFiles::open(
            self.place.clone(),
            self.session.clone(),
            path,
            false,
            window,
            cx,
            move |picked, window, cx| {
                input.update(cx, |input, cx| input.set_value(picked, window, cx));
                let _ = this.update(cx, |this, cx| this.read_files(window, cx));
            },
        );
    }

    fn attach(&self, cx: &App) -> Attach {
        Attach {
            database: self.name.read(cx).value().trim().to_owned(),
            files: self
                .files
                .iter()
                .filter(|f| !(self.rebuild_log && f.file.log))
                .map(|f| f.path.clone())
                .collect(),
            rebuild_log: self.rebuild_log,
        }
    }

    fn statements(&self, cx: &App) -> Vec<String> {
        self.place
            .admin()
            .attach(&self.attach(cx), self.place.quote(cx))
    }

    /// The files are read, and the data files are all there.
    fn ready(&self, cx: &App) -> bool {
        !self.files.is_empty()
            && !self.attach(cx).database.is_empty()
            && self.files.iter().all(|f| f.found || f.file.log)
            && (self.rebuild_log || self.files.iter().all(|f| f.found))
    }

    fn start_attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let attach = self.attach(cx);
        let statements = self.statements(cx);
        let told = format!("Attached {}.", attach.database);
        start(
            self,
            "Attach",
            statements,
            false,
            told,
            window,
            cx,
            |place, _, cx| place.reload(cx),
        );
    }
}

impl Render for AttachDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let files = self.files.iter().map(|f| {
            let kind = if f.file.log { "Log" } else { "Data" };
            let left_out = self.rebuild_log && f.file.log;
            let status = match (f.found, left_out) {
                (_, true) => div().text_color(theme.muted_foreground).child("Left out"),
                (true, false) => div().text_color(theme.muted_foreground).child("Found"),
                (false, false) => div().text_color(theme.danger).child("Not found"),
            };
            field(
                format!("{} ({kind})", f.file.logical),
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_ellipsis()
                            .child(f.path.clone()),
                    )
                    .child(div().w(px(70.)).child(status)),
            )
        });
        let logs_missing = self.files.iter().any(|f| f.file.log && !f.found);
        let ready = self.ready(cx);
        v_flex()
            .w_full()
            .gap_2()
            .child(section("Source", cx))
            .child(muted(
                "The database's primary data file (.mdf), as the server sees its disks:",
                cx,
            ))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.source).small()))
                    .child(
                        Button::new("attach-browse")
                            .outline()
                            .small()
                            .label("…")
                            .tooltip("Browse")
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    )
                    .child(
                        Button::new("attach-read")
                            .outline()
                            .small()
                            .label("Read")
                            .loading(self.reading)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.read_files(window, cx)),
                            ),
                    ),
            )
            .when(!self.files.is_empty(), |el| {
                el.child(section("Files", cx))
                    .children(files)
                    .child(section("Destination", cx))
                    .child(field("Attach as", Input::new(&self.name).small()))
                    .child(
                        Checkbox::new("attach-rebuild-log")
                            .label("Make a new log file, leaving the old one out")
                            .checked(self.rebuild_log)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.rebuild_log = *checked;
                                cx.notify();
                            })),
                    )
                    .when(logs_missing, |el| {
                        el.child(muted(
                            "A new log file works only for a database that was detached cleanly.",
                            cx,
                        ))
                    })
            })
            .children(progress_row(&self.run, cx))
            .child(footer(
                self,
                "Attach",
                ready,
                |this, window, cx| {
                    let statements = this.statements(cx);
                    this.place.script(&statements, window, cx)
                },
                |this, window, cx| this.start_attach(window, cx),
                cx,
            ))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use wds_catalog::admin::BackupFile;

    use super::locate;

    #[test]
    fn files_moved_with_the_primary_one() {
        let file = |physical: &str, log| BackupFile {
            logical: String::new(),
            physical: physical.into(),
            log,
        };
        let files = [
            file("/data/sales.mdf", false),
            file("/data/sales_2.ndf", false),
            file("/logs/sales_log.ldf", true),
        ];
        let held = HashMap::from([
            (
                "/moved".to_owned(),
                vec!["sales.mdf".to_owned(), "sales_2.ndf".to_owned()],
            ),
            ("/logs".to_owned(), Vec::new()),
            ("/data".to_owned(), Vec::new()),
        ]);
        let located = locate(&files, "/moved/sales.mdf", &held);
        let found: Vec<(&str, bool)> = located.iter().map(|f| (f.path.as_str(), f.found)).collect();
        assert_eq!(
            found,
            [
                ("/moved/sales.mdf", true),
                ("/moved/sales_2.ndf", true),
                ("/logs/sales_log.ldf", false),
            ]
        );
    }
}
