//! Database Properties drawn from the dialect's pages, read only.

use gpui_kit::component::button::Button;
use gpui_kit::component::chart::PieChart;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::{DatabaseOption, DatabasePage, PageContent, Shown};
use wds_catalog::{Node, Row};

use crate::connections::Connections;
use crate::grid::{Cell, EditGrid, GridState, check, label};
use crate::icons::AppIcon;
use crate::message::Message;
use crate::property_grid::{Property, PropertyGrid, PropertyGridState};
use crate::register_dialog::section;
use crate::servers::ServerId;
use crate::tree_menu::Target as TreeTarget;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
const CHART_SIZE: f32 = 220.;
/// A little longer than a chart takes to draw in. Shown again later, the
/// charts are drawn at once.
const CHARTS_DRAWN: std::time::Duration = std::time::Duration::from_millis(1500);

/// Each page's rows, or why the database's own catalogs could not be read.
type PageRows = Result<Vec<Row>, String>;

/// The reads of the database's own catalogs, `local`, back among the others.
pub fn in_page_order(
    pages: usize,
    local: &[usize],
    shared: Vec<Vec<Row>>,
    own: Result<Vec<Vec<Row>>, String>,
) -> Vec<PageRows> {
    let mut shared = shared.into_iter();
    let mut own = own.map(Vec::into_iter);
    (0..pages)
        .map(|ix| {
            if !local.contains(&ix) {
                return Ok(shared.next().unwrap_or_default());
            }
            match &mut own {
                Ok(own) => Ok(own.next().unwrap_or_default()),
                Err(err) => Err(err.clone()),
            }
        })
        .collect()
}

pub struct DatabaseProperties {
    server: ServerId,
    name: String,
    pages: &'static [DatabasePage],
    rows: Vec<PageRows>,
    page: usize,
    grids: Vec<Entity<GridState>>,
    options: Entity<PropertyGridState>,
    focus: FocusHandle,
    /// When the usage charts were first shown.
    charts_shown: Option<std::time::Instant>,
}

impl DatabaseProperties {
    pub fn new(
        server: ServerId,
        name: String,
        pages: &'static [DatabasePage],
        rows: Vec<PageRows>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            server,
            name,
            pages,
            rows,
            page: 0,
            grids: pages.iter().map(|_| cx.new(GridState::new)).collect(),
            options: cx.new(|_| PropertyGridState::new(true)),
            focus: cx.focus_handle(),
            charts_shown: None,
        }
    }

    fn render_page(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let rows = match self.rows.get(ix) {
            Some(Ok(rows)) => rows.as_slice(),
            Some(Err(err)) => {
                return div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("Not available: {err}"))
                    .into_any_element();
            }
            None => &[],
        };
        let first = rows.first();
        match self.pages[ix].content {
            PageContent::Facts(groups) => render_facts(ix, groups, first, cx),
            PageContent::Table(columns) => {
                render_table(ix, columns, rows, &self.grids[ix]).into_any_element()
            }
            PageContent::Options(options) => render_options(options, first, &self.options),
            PageContent::Usage(charts) => {
                let appear = self
                    .charts_shown
                    .is_none_or(|shown| shown.elapsed() < CHARTS_DRAWN);
                render_usage(charts, first, appear, cx)
            }
        }
    }
}

fn icon(page: &DatabasePage) -> AppIcon {
    match (page.title, &page.content) {
        ("Data Files", _) => AppIcon::Database,
        ("Transaction Log", _) => AppIcon::ScrollText,
        ("Filegroups", _) => AppIcon::Layers,
        ("Privileges", _) => AppIcon::Shield,
        ("Schemas", _) => AppIcon::Schema,
        ("Extensions", _) => AppIcon::Package,
        ("Tables" | "Largest Tables", _) => AppIcon::Table,
        ("Settings", _) => AppIcon::SlidersHorizontal,
        (_, PageContent::Facts(_)) => AppIcon::Info,
        (_, PageContent::Table(_)) => AppIcon::ListTree,
        (_, PageContent::Options(_)) => AppIcon::SlidersHorizontal,
        (_, PageContent::Usage(_)) => AppIcon::ChartPie,
    }
}

fn value(row: Option<&Row>, ix: usize) -> &str {
    row.and_then(|row| row.get(ix)?.as_deref())
        .unwrap_or_default()
}

fn kilobytes(value: &str) -> String {
    let Ok(mut size) = value.parse::<f64>() else {
        return value.to_owned();
    };
    let mut unit = 0;
    while size.abs() >= 1024. && unit < UNITS.len() - 1 {
        size /= 1024.;
        unit += 1;
    }
    match unit {
        0 => format!("{size:.0} KB"),
        _ => format!("{size:.2} {}", UNITS[unit]),
    }
}

fn text(value: &str, shown: Shown) -> String {
    match shown {
        Shown::Kilobytes => kilobytes(value),
        _ => value.to_owned(),
    }
}

fn checked(value: &str) -> bool {
    matches!(value, "1" | "true" | "t")
}

fn shown(id: impl Into<ElementId>, value: &str, shown: Shown) -> AnyElement {
    match shown {
        Shown::Check => check(id, checked(value), true, |_, _, _| {}).into_any_element(),
        _ => label(text(value, shown)).px_0().into_any_element(),
    }
}

fn render_facts(
    page: usize,
    groups: &'static [(&'static str, &'static [(&'static str, Shown)])],
    row: Option<&Row>,
    cx: &App,
) -> AnyElement {
    // Wide enough for the longest label on one line.
    let longest = groups
        .iter()
        .flat_map(|(_, facts)| facts.iter())
        .map(|(name, _)| name.chars().count() + 1)
        .max()
        .unwrap_or_default();
    let label_width = px((longest as f32 * 7.5 + 16.).max(140.));
    let mut col = 0;
    let mut items: Vec<AnyElement> = Vec::new();
    for (title, facts) in groups {
        if !title.is_empty() {
            items.push(section(title, cx).into_any_element());
        }
        for (name, kind) in *facts {
            let id = SharedString::from(format!("fact-{page}-{col}"));
            items.push(
                h_flex()
                    .gap_3()
                    .child(
                        div()
                            .w(label_width)
                            .flex_none()
                            .text_sm()
                            .child(format!("{name}:")),
                    )
                    .child(shown(id, value(row, col), *kind))
                    .into_any_element(),
            );
            col += 1;
        }
    }
    v_flex()
        .id(("facts", page))
        .size_full()
        .gap_2()
        .overflow_y_scrollbar()
        .children(items)
        .into_any_element()
}

/// Wide enough for the title and the values.
fn width(title: &str, rows: &[Row], col: usize, kind: Shown) -> f32 {
    if kind == Shown::Check {
        return (title.chars().count() as f32 * 7.5 + 24.).max(70.);
    }
    let widest = rows
        .iter()
        .map(|row| text(value(Some(row), col), kind).chars().count())
        .fold(title.chars().count(), usize::max);
    (widest as f32 * 7.5 + 24.).clamp(60., 480.)
}

fn render_table(
    page: usize,
    columns: &'static [(&'static str, Shown)],
    rows: &[Row],
    state: &Entity<GridState>,
) -> EditGrid {
    let cells = rows.iter().enumerate().map(|(r, row)| {
        columns
            .iter()
            .enumerate()
            .map(|(c, (_, kind))| {
                let value = value(Some(row), c);
                match kind {
                    Shown::Check => Cell::check(
                        SharedString::from(format!("cell-{page}-{r}-{c}")),
                        checked(value),
                        true,
                        |_, _, _| {},
                    ),
                    _ => Cell::text(text(value, *kind)),
                }
            })
            .collect()
    });
    columns
        .iter()
        .enumerate()
        .fold(
            EditGrid::new(("table", page), state),
            |grid, (c, (title, kind))| grid.column(*title, width(title, rows, c, *kind)),
        )
        .rows(cells.collect::<Vec<_>>())
        .editable(false)
        .size_full()
}

fn render_options(
    options: &'static [DatabaseOption],
    row: Option<&Row>,
    state: &Entity<PropertyGridState>,
) -> AnyElement {
    let mut grid = PropertyGrid::new("database-options", state).label_width(280.);
    let mut start = 0;
    while start < options.len() {
        let group = options[start].group;
        let end = options[start..]
            .iter()
            .position(|option| option.group != group)
            .map_or(options.len(), |len| start + len);
        let properties = (start..end).map(|ix| {
            let option = &options[ix];
            let id = SharedString::from(format!("option-{ix}"));
            Property::new(
                option.label,
                option.description,
                shown(id, value(row, ix), option.shown),
            )
        });
        grid = grid.group(group, properties.collect::<Vec<_>>());
        start = end;
    }
    grid.size_full().into_any_element()
}

fn render_usage(
    charts: &'static [(&'static str, &'static [&'static str])],
    row: Option<&Row>,
    appear: bool,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let colors = [
        theme.blue,
        theme.green,
        theme.yellow,
        theme.magenta,
        theme.cyan,
    ];
    let free = theme.muted_foreground.opacity(0.4);
    let mut col = 0;
    let mut panels: Vec<AnyElement> = Vec::new();
    for (title, parts) in charts {
        let slices: Vec<(&'static str, f64, Hsla)> = parts
            .iter()
            .enumerate()
            .map(|(ix, part)| {
                let size = value(row, col + ix).parse::<f64>().unwrap_or(0.).max(0.);
                let color = if ix + 1 == parts.len() {
                    free
                } else {
                    colors[ix % colors.len()]
                };
                (*part, size, color)
            })
            .collect();
        col += parts.len();
        let total: f64 = slices.iter().map(|(_, size, _)| size).sum();
        let legend_row = |swatch: Option<Hsla>, name: &'static str, size: f64| {
            let share = if total > 0. && swatch.is_some() {
                format!("{:.0}%", size / total * 100.)
            } else {
                String::new()
            };
            h_flex()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .size_3()
                        .flex_none()
                        .rounded_sm()
                        .when_some(swatch, |swatch, color| swatch.bg(color)),
                )
                .child(div().w(px(150.)).child(name))
                .child(
                    div()
                        .w(px(90.))
                        .text_right()
                        .child(kilobytes(&size.to_string())),
                )
                .child(
                    div()
                        .w(px(48.))
                        .text_right()
                        .text_color(theme.muted_foreground)
                        .child(share),
                )
        };
        let legend = v_flex()
            .gap_2()
            .children(
                slices
                    .iter()
                    .map(|(name, size, color)| legend_row(Some(*color), name, *size)),
            )
            .child(div().h(px(1.)).bg(theme.border))
            .child(legend_row(None, "Total", total));
        let pie = PieChart::new(slices.clone())
            .value(|(_, size, _)| *size as f32)
            .color(|(_, _, color)| *color)
            .inner_radius(CHART_SIZE / 4.)
            .appear(appear);
        panels.push(
            v_flex()
                .gap_3()
                .child(section(title, cx))
                .child(
                    h_flex()
                        .gap_6()
                        .items_center()
                        .flex_wrap()
                        .child(legend)
                        .child(div().size(px(CHART_SIZE)).flex_none().child(pie)),
                )
                .into_any_element(),
        );
    }
    v_flex()
        .id("usage")
        .size_full()
        .gap_6()
        .overflow_y_scrollbar()
        .children(panels)
        .into_any_element()
}

impl EventEmitter<DocumentEvent> for DatabaseProperties {}

impl Focusable for DatabaseProperties {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for DatabaseProperties {
    fn server(&self) -> Option<&ServerId> {
        Some(&self.server)
    }

    fn title(&self, _: &App) -> SharedString {
        format!("Properties: Database: {}", self.name).into()
    }

    fn has_changes(&self, _: &App) -> bool {
        false
    }
}

impl Render for DatabaseProperties {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(self.pages[self.page].content, PageContent::Usage(_)) {
            self.charts_shown
                .get_or_insert_with(std::time::Instant::now);
        }
        let tabs = self.pages.iter().map(|page| {
            Tab::new()
                .prefix(Icon::new(icon(page)).small())
                .label(page.title)
        });
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .gap_3()
                    .child(
                        TabBar::new("database-properties")
                            .underline()
                            .selected_index(self.page)
                            .children(tabs)
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                this.page = *ix;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(self.render_page(self.page, cx)),
                    ),
            )
            .child(
                button_bar(cx).child(
                    Button::new("close")
                        .outline()
                        .label("Close")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(DocumentEvent::Close))),
                ),
            )
    }
}

pub fn open(
    target: TreeTarget,
    servers: &Entity<Connections>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(dialect) = target.dialect() else {
        return;
    };
    let (server, Node::Database { db }) = (target.server, target.node) else {
        return;
    };
    let Some(reg) = servers.read(cx).registration(&server).cloned() else {
        return;
    };
    let properties = dialect.forms().database_pages(&reg.database, &db);
    let (pages, local) = (properties.pages, properties.local);
    let (mut shared, mut own) = (Vec::new(), Vec::new());
    for (ix, read) in properties.reads.into_iter().enumerate() {
        if local.contains(&ix) {
            own.push(read);
        } else {
            shared.push(read);
        }
    }
    let (shared, own) = servers.update(cx, |servers, _| {
        let shared = servers.query_all(&server, &properties.run_in, shared);
        let own = (!own.is_empty()).then(|| servers.query_all(&server, &db, own));
        (shared, own)
    });
    let work_area = work_area.downgrade();
    window
        .spawn(cx, async move |cx| {
            let shared = shared.await;
            let own = match own {
                Some(own) => own.await,
                None => Ok(Vec::new()),
            };
            let _ = cx.update(|window, cx| {
                let shared = match shared {
                    Ok(rows) => rows,
                    Err(err) => {
                        return Message::error("Database Properties", err).show(window, cx);
                    }
                };
                let rows = in_page_order(pages.len(), &local, shared, own);
                let view = cx.new(|cx| DatabaseProperties::new(server, db, pages, rows, cx));
                let _ = work_area.update(cx, |area, cx| area.open(view, window, cx));
            });
        })
        .detach();
}
