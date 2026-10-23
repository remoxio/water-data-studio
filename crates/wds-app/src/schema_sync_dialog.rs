//! Synchronize: the script that makes the target like the source for the
//! differences checked. What depends on what changes is made again with it,
//! columns that become NOT NULL are filled or left nullable, and the script
//! goes to a new Query Analyzer on the target, a file or the clipboard.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::Dialect;
use wds_catalog::schema_sync::{self, Dependent, Difference, Fill, Level, NotNull, Sync, Warning};

use crate::data_compare::Services;
use crate::export::{Listed, Separator};
use crate::format_options::{chosen, listed};
use crate::grid::{Cell, EditGrid, GridState};
use crate::options::Options;
use crate::register_dialog::{field, section};
use crate::schema_compare::{Settings, Snapshot};
use crate::sql_highlighter;
use crate::table_form::{Choice, choice, picked};

const TITLE: &str = "Synchronize";
const WIDTH: f32 = 1040.;
const BODY_HEIGHT: f32 = 620.;
const TABS: [&str; 4] = ["Made Again", "NOT NULL Columns", "Options", "Script"];
const FILLS: [&str; 3] = ["Fill with a value", "Allow NULL", "Leave as it is"];

#[allow(clippy::too_many_arguments)]
pub fn open(
    services: Services,
    settings: Settings,
    dialect: Dialect,
    source: Rc<Snapshot>,
    target: Rc<Snapshot>,
    chosen: Vec<Difference>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| {
        SyncDialog::new(
            services, settings, dialect, source, target, chosen, window, cx,
        )
    });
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

struct Issue {
    issue: NotNull,
    action: Choice,
    value: Entity<InputState>,
}

struct SyncDialog {
    services: Services,
    settings: Settings,
    dialect: Dialect,
    source: Rc<Snapshot>,
    target: Rc<Snapshot>,
    chosen: Vec<Difference>,
    dependents: Vec<(Dependent, bool)>,
    issues: Vec<Issue>,
    separator: Choice,
    header: bool,
    comments: bool,
    tab: usize,
    script: Entity<EditorState>,
    warnings: Vec<Warning>,
    dependents_grid: Entity<GridState>,
    issues_grid: Entity<GridState>,
}

impl SyncDialog {
    #[allow(clippy::too_many_arguments)]
    fn new(
        services: Services,
        settings: Settings,
        dialect: Dialect,
        source: Rc<Snapshot>,
        target: Rc<Snapshot>,
        chosen: Vec<Difference>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let dependents = schema_sync::dependents(
            dialect,
            &chosen,
            &source.defined,
            &target.defined,
            &target.edges,
        );
        let fills: Vec<SharedString> = FILLS.iter().map(|f| (*f).into()).collect();
        let issues = schema_sync::not_null(dialect, &chosen, &source.defined, &target.defined)
            .into_iter()
            .map(|issue| Issue {
                issue,
                action: choice(&fills, FILLS[0], window, cx),
                value: cx
                    .new(|cx| InputState::new(window, cx).placeholder("An SQL value: 0, 'n/a'")),
            })
            .collect();
        let script = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql");
            sql_highlighter::install(&mut editor, None, cx);
            editor
        });
        Self {
            dependents: dependents.into_iter().map(|d| (d, true)).collect(),
            issues,
            separator: listed(Separator::ALL, Separator::Options, window, cx),
            header: true,
            comments: true,
            tab: 0,
            script,
            warnings: Vec::new(),
            dependents_grid: cx.new(GridState::new),
            issues_grid: cx.new(GridState::new),
            services,
            settings,
            dialect,
            source,
            target,
            chosen,
        }
    }

    fn target_label(&self, ix: usize) -> String {
        schema_sync::label(&self.target.defined[ix])
    }

    fn separator(&self, cx: &App) -> String {
        chosen(&self.separator, Separator::Options, cx)
            .text(cx.global::<Options>().separator(self.dialect))
    }

    /// The script, and its warnings.
    fn script_text(&self, cx: &App) -> (String, Vec<Warning>) {
        let d = self.dialect;
        let options = cx.global::<Options>();
        let map = self.settings.schema_map();
        let new_schemas: Vec<String> = match d.has_schemas() {
            true => map
                .iter()
                .map(|(_, t)| t.clone())
                .filter(|t| !self.target.schemas.iter().any(|s| s == t))
                .collect(),
            false => Vec::new(),
        };
        let sync = Sync {
            dialect: d,
            quote: options.quote(d),
            source: &self.source.defined,
            target: &self.target.defined,
            source_edges: &self.source.edges,
            target_edges: &self.target.edges,
            schemas: &map,
            options: &self.settings.options,
            new_schemas: &new_schemas,
        };
        let dependents: Vec<Dependent> = self
            .dependents
            .iter()
            .filter(|(_, on)| *on)
            .map(|(dep, _)| dep.clone())
            .collect();
        let fills: Vec<(NotNull, Fill)> = self
            .issues
            .iter()
            .map(|issue| {
                let value = issue.value.read(cx).value().trim().to_owned();
                let fill = match FILLS.iter().position(|f| *f == picked(&issue.action, cx)) {
                    Some(0) if !value.is_empty() => Fill::Value(value),
                    Some(1) => Fill::AllowNull,
                    _ => Fill::Leave,
                };
                (issue.issue.clone(), fill)
            })
            .collect();
        let plan = sync.plan(&self.chosen, &dependents, &fills);
        let separator = self.separator(cx);
        let mut text = String::new();
        if self.header {
            let side = |s: &crate::schema_compare::Side| format!("{} › {}", s.server, s.database);
            let schemas: Vec<String> = map
                .iter()
                .map(|(s, t)| {
                    if s == t {
                        s.clone()
                    } else {
                        format!("{s} → {t}")
                    }
                })
                .collect();
            text.push_str(&format!(
                "-- Makes {} like {}\n",
                side(&self.settings.target),
                side(&self.settings.source)
            ));
            if !schemas.is_empty() {
                text.push_str(&format!("-- Schemas: {}\n", schemas.join(", ")));
            }
            text.push_str(&format!(
                "-- Made by Water Data Studio on {}\n",
                chrono::Local::now().format("%Y-%m-%d %H:%M")
            ));
            text.push_str(
                "-- Run it on the target. It runs without a transaction: back the database up \
                 first, and stop the run at its first error.\n",
            );
            for warning in plan.warnings.iter().filter(|w| w.level == Level::High) {
                text.push_str(&format!("-- {}: {}\n", warning.object, warning.text));
            }
            text.push('\n');
        }
        let preamble: Vec<String> = d
            .scripts()
            .generator_preamble()
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        text.push_str(&wds_catalog::script(&preamble, &separator));
        // Comments not yet in a batch with a statement.
        let mut loose = self.header && preamble.is_empty();
        let mut about = "";
        for step in &plan.steps {
            if self.comments && step.about != about {
                text.push_str(&format!("\n-- {}\n", step.about));
                loose = true;
            }
            about = &step.about;
            if loose && !separator.is_empty() && schema_sync::keeps_comments(d, &step.sql) {
                text.push_str(&format!("{separator}\n"));
            }
            loose = false;
            text.push_str(&wds_catalog::script(
                std::slice::from_ref(&step.sql),
                &separator,
            ));
        }
        (text, plan.warnings)
    }

    fn show_tab(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == 3 {
            let (text, warnings) = self.script_text(cx);
            self.warnings = warnings;
            self.script
                .update(cx, |editor, cx| editor.set_value(text, window, cx));
        }
        cx.notify();
    }

    fn text(&mut self, window: &mut Window, cx: &mut Context<Self>) -> String {
        self.show_tab(3, window, cx);
        self.script.read(cx).value().to_string()
    }

    fn open_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text(window, cx);
        let target = self.settings.target.clone();
        // Several schemas: the database's own search path.
        let schema = match self.settings.schema_map().as_slice() {
            [(_, one)] => Some(one.clone()),
            _ => None,
        };
        window.close_dialog(cx);
        let _ = self.services.workspace.update(cx, |workspace, cx| {
            workspace.open_query(
                &target.server,
                target.database.clone(),
                schema,
                &text,
                window,
                cx,
            )
        });
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text(window, cx);
        let target = self.settings.target.clone();
        let name = format!("{}-sync", target.database);
        let _ = self.services.workspace.update(cx, |workspace, cx| {
            workspace.save_script(&target.server, &name, text, window, cx, |_, _| {})
        });
    }

    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text(window, cx);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        window.push_notification("The script is on the clipboard.", cx);
    }

    fn render_dependents(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let this = cx.entity().downgrade();
        let rows: Vec<Vec<Cell>> = self
            .dependents
            .iter()
            .enumerate()
            .map(|(ix, (dep, on))| {
                let this = this.clone();
                vec![
                    Cell::check(
                        ("dependent", ix),
                        *on,
                        false,
                        move |checked: &bool, _: &mut Window, cx: &mut App| {
                            let _ = this.update(cx, |this, cx| {
                                this.dependents[ix].1 = *checked;
                                cx.notify();
                            });
                        },
                    ),
                    Cell::text(
                        self.target.defined[dep.target]
                            .object
                            .folder
                            .map_or("", |f| f.singular()),
                    ),
                    Cell::text(self.target_label(dep.target)),
                    Cell::text(self.target_label(dep.because)),
                ]
            })
            .collect();
        let chosen = self.chosen.len();
        v_flex()
            .size_full()
            .gap_2()
            .child(
                div().text_sm().text_color(theme.muted_foreground).child(format!(
                    "{chosen} differences are checked. These objects of the target depend on what \
                     the script drops or changes, so it drops them first and makes them again \
                     after; unchecked, they are left for the script to break on."
                )),
            )
            .child(
                EditGrid::new("sync-dependents", &self.dependents_grid)
                    .column("", 40.)
                    .column("Type", 140.)
                    .column("Object", 330.)
                    .column("Depends on", 330.)
                    .rows(rows)
                    .editable(false)
                    .flex_1(),
            )
            .into_any_element()
    }

    fn render_issues(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let rows: Vec<Vec<Cell>> = self
            .issues
            .iter()
            .map(|issue| {
                vec![
                    Cell::text(self.target_label(issue.issue.table)),
                    Cell::text(issue.issue.column.clone()),
                    Cell::text(if issue.issue.added {
                        "Added"
                    } else {
                        "Becomes NOT NULL"
                    }),
                    Cell::select(&issue.action, false, cx),
                    Cell::input(&issue.value, false, cx),
                ]
            })
            .collect();
        v_flex()
            .size_full()
            .gap_2()
            .child(div().text_sm().text_color(theme.muted_foreground).child(
                "Rows of the target may have no value in these columns. The script fills them \
                     with the value first, keeps them nullable, or leaves them, when it fails on \
                     a row without a value.",
            ))
            .child(
                EditGrid::new("sync-not-null", &self.issues_grid)
                    .column("Table", 260.)
                    .column("Column", 160.)
                    .column("Change", 150.)
                    .column("Do", 170.)
                    .column("Value", 220.)
                    .rows(rows)
                    .editable(false)
                    .flex_1(),
            )
            .into_any_element()
    }

    fn render_options(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .gap_2()
            .child(section("Script", cx))
            .child(field("Statement end:", Select::new(&self.separator)))
            .child(field(
                "",
                Checkbox::new("header")
                    .label("A header saying what it does, and its warnings")
                    .checked(self.header)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.header = *checked;
                        cx.notify();
                    })),
            ))
            .child(field(
                "",
                Checkbox::new("comments")
                    .label("A comment over each object's statements")
                    .checked(self.comments)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.comments = *checked;
                        cx.notify();
                    })),
            ))
            .into_any_element()
    }

    fn render_script(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let warnings = self.warnings.iter().map(|w| {
            let color = match w.level {
                Level::High => theme.danger,
                Level::Medium => theme.warning,
                Level::Low => theme.muted_foreground,
            };
            h_flex()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .w(px(60.))
                        .flex_none()
                        .text_color(color)
                        .child(w.level.label()),
                )
                .child(div().w(px(260.)).flex_none().child(w.object.clone()))
                .child(div().flex_1().child(w.text.clone()))
        });
        v_flex()
            .size_full()
            .gap_2()
            .child(Editor::new(&self.script).readonly(true).flex_1())
            .when(!self.warnings.is_empty(), |page| {
                page.child(
                    v_flex()
                        .id("sync-warnings")
                        .max_h(px(120.))
                        .gap_1()
                        .overflow_y_scroll()
                        .children(warnings),
                )
            })
            .into_any_element()
    }
}

impl Render for SyncDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let page = match self.tab {
            0 => self.render_dependents(cx),
            1 => self.render_issues(cx),
            2 => self.render_options(cx),
            _ => self.render_script(cx),
        };
        let counts = [self.dependents.len(), self.issues.len()];
        v_flex()
            .w_full()
            .h(px(BODY_HEIGHT))
            .gap_3()
            .child(
                TabBar::new("sync-tabs")
                    .underline()
                    .selected_index(self.tab)
                    .children(TABS.iter().enumerate().map(|(ix, label)| {
                        let label = match counts.get(ix) {
                            Some(n) => format!("{label} ({n})"),
                            None => (*label).to_owned(),
                        };
                        Tab::new().label(label)
                    }))
                    .on_click(
                        cx.listener(|this, ix: &usize, window, cx| this.show_tab(*ix, window, cx)),
                    ),
            )
            .child(v_flex().flex_1().min_h_0().child(page))
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(border)
                    .child(div().flex_1())
                    .child(
                        Button::new("open-query")
                            .primary()
                            .label("Open in Query Analyzer")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_query(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("save")
                            .outline()
                            .label("Save As…")
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(
                        Button::new("copy")
                            .outline()
                            .label("Copy")
                            .on_click(cx.listener(|this, _, window, cx| this.copy(window, cx))),
                    )
                    .child(
                        Button::new("close")
                            .outline()
                            .label("Close")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
