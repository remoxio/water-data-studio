//! The tab of a Schema Compare or a Database Synchronization: the objects
//! of both sides, grouped by how they differ, each checked for the script
//! or not, and the selected one's definitions line by line.

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::progress::Progress as Bar;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use similar::{ChangeTag, TextDiff};
use wds_catalog::Dialect;
use wds_catalog::schema_sync::{self, Defined, Difference, Status};

use crate::data_compare::Services;
use crate::grid::{Cell, EditGrid, GridState, tool_button};
use crate::icons::AppIcon;
use crate::schema_compare::{self, Progress, Settings, Snapshot, Tool};
use crate::servers::ServerId;
use crate::work_area::{Document, DocumentEvent};

/// Shows the comparison of `settings` in `into`, or in a new tab.
pub fn start(
    services: Services,
    settings: Settings,
    into: Option<WeakEntity<CompareView>>,
    window: &mut Window,
    cx: &mut App,
) {
    let _ = services.workspace.update(cx, |workspace, _| {
        workspace.remember_compare(settings.clone())
    });
    let view = match into.and_then(|view| view.upgrade()) {
        Some(view) => {
            view.update(cx, |view, _| view.settings = settings);
            view
        }
        None => {
            let view = cx.new(|cx| CompareView::new(services.clone(), settings, window, cx));
            let opened = view.clone();
            let _ = services.workspace.update(cx, |workspace, cx| {
                workspace.open_document(opened, window, cx)
            });
            view
        }
    };
    view.update(cx, |view, cx| view.compare(window, cx));
}

pub struct CompareView {
    services: Services,
    settings: Settings,
    dialect: Option<Dialect>,
    source: Rc<Snapshot>,
    target: Rc<Snapshot>,
    differences: Vec<Difference>,
    /// Chosen for the script, by their place in `differences`.
    checked: HashSet<usize>,
    show_identical: bool,
    /// The grid's rows, by their place in `differences`.
    shown: Vec<usize>,
    grid: Entity<GridState>,
    /// While both sides are read: how far, 0 to 100.
    reading: Option<f32>,
    error: Option<String>,
    focus: FocusHandle,
    _grid: Subscription,
}

impl CompareView {
    fn new(services: Services, settings: Settings, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let grid = cx.new(GridState::new);
        let observed = cx.observe(&grid, |_, _, cx| cx.notify());
        Self {
            services,
            settings,
            dialect: None,
            source: Rc::default(),
            target: Rc::default(),
            differences: Vec::new(),
            checked: HashSet::new(),
            show_identical: false,
            shown: Vec::new(),
            grid,
            reading: None,
            error: None,
            focus: cx.focus_handle(),
            _grid: observed,
        }
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading.is_some() {
            return;
        }
        let settings = self.settings.clone();
        self.dialect = self.services.dialect(&settings.source.server, cx);
        let Some(dialect) = self.dialect else {
            self.error = Some(format!(
                "{} cannot be compared yet.",
                self.services.name(&settings.source.server, cx)
            ));
            return cx.notify();
        };
        self.error = None;
        self.reading = Some(0.);
        cx.notify();
        let halves = Rc::new(std::cell::Cell::new((0f32, 0f32)));
        let this = cx.entity().downgrade();
        let report = |left: bool| -> Progress {
            let (halves, this) = (halves.clone(), this.clone());
            Rc::new(move |percent: f32, cx: &mut AsyncApp| {
                let (mut a, mut b) = halves.get();
                if left {
                    a = percent;
                } else {
                    b = percent;
                }
                halves.set((a, b));
                let _ = this.update(cx, |this, cx| {
                    this.reading = Some((a + b) / 2.);
                    cx.notify();
                });
            })
        };
        let target_schemas: Vec<String> = settings
            .schema_map(dialect)
            .into_iter()
            .map(|(_, t)| t)
            .collect();
        let source = schema_compare::read(
            &self.services,
            settings.source.clone(),
            dialect,
            settings.folders.clone(),
            &settings.options,
            report(true),
            cx,
        );
        let target_side = schema_compare::Side {
            schemas: target_schemas,
            ..settings.target.clone()
        };
        let target = schema_compare::read(
            &self.services,
            target_side,
            dialect,
            settings.folders.clone(),
            &settings.options,
            report(false),
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let (source, target) = futures::future::join(source, target).await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match (source, target) {
                    (Ok(source), Ok(target)) => this.set(source, target, cx),
                    (Err(err), _) => this.error = Some(format!("The source: {err}")),
                    (_, Err(err)) => this.error = Some(format!("The target: {err}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set(&mut self, source: Snapshot, target: Snapshot, cx: &mut Context<Self>) {
        let Some(dialect) = self.dialect else { return };
        let map = self.settings.schema_map(dialect);
        let mut differences = schema_sync::compare(
            dialect,
            &source.defined,
            &target.defined,
            &map,
            &self.settings.options,
        );
        let rank = |d: &Difference| {
            let defined = self.defined(d, &source, &target);
            (
                d.status,
                d.folder.label(),
                schema_sync::label(defined).to_lowercase(),
            )
        };
        differences.sort_by_key(|d| rank(d));
        self.checked = match self.settings.tool {
            Tool::Synchronize => (0..differences.len())
                .filter(|ix| differences[*ix].status != Status::Identical)
                .collect(),
            Tool::Compare => HashSet::new(),
        };
        self.differences = differences;
        self.source = Rc::new(source);
        self.target = Rc::new(target);
        self.refresh_rows(cx);
    }

    fn defined<'a>(
        &self,
        d: &Difference,
        source: &'a Snapshot,
        target: &'a Snapshot,
    ) -> &'a Defined {
        match (d.source, d.target) {
            (Some(s), _) => &source.defined[s],
            (None, Some(t)) => &target.defined[t],
            (None, None) => unreachable!("a difference has a side"),
        }
    }

    fn refresh_rows(&mut self, cx: &mut Context<Self>) {
        self.shown = (0..self.differences.len())
            .filter(|ix| self.show_identical || self.differences[*ix].status != Status::Identical)
            .collect();
        self.grid.update(cx, |grid, cx| grid.clear(cx));
        cx.notify();
    }

    fn change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        schema_compare::open(
            self.services.clone(),
            self.settings.clone(),
            Some(cx.entity().downgrade()),
            window,
            cx,
        );
    }

    fn synchronize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialect) = self.dialect else { return };
        let chosen: Vec<Difference> = self
            .differences
            .iter()
            .enumerate()
            .filter(|(ix, d)| self.checked.contains(ix) && d.status != Status::Identical)
            .map(|(_, d)| d.clone())
            .collect();
        if chosen.is_empty() {
            return crate::message::Message::warning(
                self.settings.tool.title(),
                "Check the differences the script takes care of.",
            )
            .show(window, cx);
        }
        crate::schema_sync_dialog::open(
            self.services.clone(),
            self.settings.clone(),
            dialect,
            self.source.clone(),
            self.target.clone(),
            chosen,
            window,
            cx,
        );
    }

    fn check_all(&mut self, on: bool, cx: &mut Context<Self>) {
        for &ix in &self.shown {
            if self.differences[ix].status == Status::Identical {
                continue;
            }
            if on {
                self.checked.insert(ix);
            } else {
                self.checked.remove(&ix);
            }
        }
        cx.notify();
    }

    fn counts(&self) -> String {
        let count = |status: Status| {
            self.differences
                .iter()
                .filter(|d| d.status == status)
                .count()
        };
        format!(
            "{} different, {} only in the source, {} only in the target, {} identical; {} checked",
            count(Status::Different),
            count(Status::OnlyInSource),
            count(Status::OnlyInTarget),
            count(Status::Identical),
            self.checked.len()
        )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.reading.is_some();
        h_flex()
            .flex_wrap()
            .gap_1()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                tool_button("change", AppIcon::SlidersHorizontal, "Change")
                    .ghost()
                    .small()
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.change(window, cx))),
            )
            .child(
                tool_button("again", AppIcon::RefreshCw, "Compare Again")
                    .ghost()
                    .small()
                    .loading(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.compare(window, cx))),
            )
            .child(
                tool_button("sync", AppIcon::GitCompareArrows, "Synchronize…")
                    .ghost()
                    .small()
                    .disabled(busy || self.checked.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.synchronize(window, cx))),
            )
            .child(
                tool_button("check-all", AppIcon::SelectAll, "Check All")
                    .ghost()
                    .small()
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.check_all(true, cx))),
            )
            .child(
                tool_button("check-none", AppIcon::X, "Uncheck All")
                    .ghost()
                    .small()
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.check_all(false, cx))),
            )
            .child(
                div().px_2().child(
                    Checkbox::new("identical")
                        .label("Identical too")
                        .checked(self.show_identical)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.show_identical = *checked;
                            this.refresh_rows(cx);
                        })),
                ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .ml_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .map(|status| match (self.reading, &self.error) {
                        (Some(percent), _) => status
                            .child("Reading both databases…")
                            .child(Bar::new("reading").small().w(px(160.)).value(percent)),
                        (None, Some(err)) => status.child(err.clone()),
                        (None, None) => status.child(self.counts()),
                    }),
            )
    }

    fn render_grid(&self, cx: &mut Context<Self>) -> EditGrid {
        let this = cx.entity().downgrade();
        let rows: Vec<Vec<Cell>> = self
            .shown
            .iter()
            .map(|&ix| {
                let d = &self.differences[ix];
                let name = |side: Option<usize>, snapshot: &Snapshot| {
                    side.map(|i| schema_sync::label(&snapshot.defined[i]))
                        .unwrap_or_default()
                };
                let this = this.clone();
                let check = match d.status {
                    Status::Identical => Cell::text("="),
                    _ => Cell::check(
                        ("difference", ix),
                        self.checked.contains(&ix),
                        false,
                        move |checked: &bool, _: &mut Window, cx: &mut App| {
                            let _ = this.update(cx, |this, cx| {
                                if *checked {
                                    this.checked.insert(ix);
                                } else {
                                    this.checked.remove(&ix);
                                }
                                cx.notify();
                            });
                        },
                    ),
                };
                vec![
                    check,
                    Cell::text(d.status.label()),
                    Cell::text(d.folder.singular()),
                    Cell::text(name(d.source, &self.source)),
                    Cell::text(name(d.target, &self.target)),
                ]
            })
            .collect();
        EditGrid::new("schema-differences", &self.grid)
            .column("", 40.)
            .column("Status", 130.)
            .column("Type", 130.)
            .column("Source", 320.)
            .column("Target", 320.)
            .rows(rows)
            .editable(false)
    }

    /// The selected object's definitions, the target's lines that go and
    /// the source's that come marked.
    fn render_diff(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let selected = self
            .grid
            .read(cx)
            .selected_row()
            .and_then(|row| self.shown.get(row))
            .map(|&ix| &self.differences[ix]);
        let text = |side: Option<usize>, snapshot: &Snapshot| {
            side.map(|i| snapshot.defined[i].create.join("\n\n"))
                .unwrap_or_default()
        };
        let header = format!(
            "− {}    + {}",
            schema_compare::side_label(&self.settings.target, &self.services, cx),
            schema_compare::side_label(&self.settings.source, &self.services, cx),
        );
        let lines: Vec<AnyElement> = match selected {
            None => vec![
                div()
                    .text_color(theme.muted_foreground)
                    .child("Select an object to see how its definitions differ.")
                    .into_any_element(),
            ],
            Some(d) => {
                let (old, new) = (text(d.target, &self.target), text(d.source, &self.source));
                let diff = TextDiff::from_lines(&old, &new);
                diff.iter_all_changes()
                    .map(|change| {
                        let (mark, bg) = match change.tag() {
                            ChangeTag::Delete => ("−", Some(theme.danger.opacity(0.15))),
                            ChangeTag::Insert => ("+", Some(theme.success.opacity(0.18))),
                            ChangeTag::Equal => (" ", None),
                        };
                        let line = change.value().trim_end_matches(['\n', '\r']).to_owned();
                        h_flex()
                            .w_full()
                            .when_some(bg, |row, bg| row.bg(bg))
                            .items_start()
                            .child(div().w(px(18.)).flex_none().child(mark))
                            .child(div().flex_1().min_w_0().child(line))
                            .into_any_element()
                    })
                    .collect()
            }
        };
        v_flex()
            .h(px(300.))
            .flex_none()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(header),
            )
            .child(
                v_flex()
                    .id("schema-diff")
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .font_family(theme.mono_font_family.clone())
                    .text_sm()
                    .overflow_y_scrollbar()
                    .children(lines),
            )
    }
}

impl EventEmitter<DocumentEvent> for CompareView {}

impl Focusable for CompareView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for CompareView {
    fn title(&self, cx: &App) -> SharedString {
        let label = self.settings.label(&self.services, cx);
        format!("{}: {}", self.settings.tool.title(), label).into()
    }

    fn server(&self) -> Option<&ServerId> {
        Some(&self.settings.target.server)
    }
}

impl Render for CompareView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .track_focus(&self.focus)
            .child(self.render_toolbar(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .child(self.render_grid(cx).flex_1()),
            )
            .child(self.render_diff(cx))
    }
}
