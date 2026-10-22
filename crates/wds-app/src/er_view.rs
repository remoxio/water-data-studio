//! The ER Diagram Generator's tab: the tables and views chosen as boxes of
//! their columns, their foreign keys as lines with a crow's foot at the
//! referring table. Boxes are dragged into place, the view zoomed and
//! panned, and the diagram saved as SVG or PNG.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::progress::Progress as Bar;
use gpui_kit::component::scroll::{ScrollableElement, ScrollbarAxis};
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::er::{self, Attribute, Diagram, Entity, Metrics, Rect};
use wds_catalog::scripts::{Reads, Scripted};
use wds_catalog::{Dialect, Expand, Folder, Node, Row, TablePart};

use crate::data_compare::Services;
use crate::grid::tool_button;
use crate::icons::AppIcon;
use crate::message::Message;
use crate::script_generator::{self as setup, Progress, Report, Settings, Tab};
use crate::toolbar::separator;
use crate::work_area::{Document, DocumentEvent};

const TEXT: f32 = 12.;
const METRICS: Metrics = Metrics {
    header: 26.,
    row: 20.,
    pad: 10.,
    mark: 18.,
};
/// Between a column's name and its type.
const SPACE: f32 = 24.;
const MIN_WIDTH: f32 = 120.;
/// Around the drawing.
const MARGIN: f32 = 40.;
const ZOOMS: (f32, f32) = (0.2, 3.);
const ZOOM_STEP: f32 = 1.2;

/// The diagram of `settings`: the definitions of their tables and the
/// columns of their views, with `progress` told how far it is.
pub fn read<F: Fn(Progress, &mut AsyncApp) + 'static>(
    services: &Services,
    settings: Settings,
    progress: F,
    cx: &mut App,
) -> impl Future<Output = Result<Diagram, String>> + use<F> {
    let progress: Report = Rc::new(progress);
    let dialect = services.dialect(&settings.server, cx);
    let servers = services.servers.clone();
    let listing = {
        let progress = progress.clone();
        move |done: usize, total: usize, cx: &mut AsyncApp| {
            let percent = 20. * done as f32 / total.max(1) as f32;
            setup::report(&progress, "Listing the tables…", percent, cx);
        }
    };
    let folders = settings.folders.clone();
    let listed = dialect.map(|d| setup::list(services, &settings, d, folders, listing, cx));
    let mut cx = cx.to_async();
    async move {
        let (Some(dialect), Some(listed)) = (dialect, listed) else {
            return Err(format!("{} cannot be drawn yet.", settings.server));
        };
        let objects: Vec<Scripted> = listed
            .await?
            .into_iter()
            .filter(|o| !settings.excluded.contains(&setup::key(o)))
            .collect();
        let database = settings.database.as_str();
        let reads: Vec<(String, Reads)> = objects
            .iter()
            .map(|o| reads_of(dialect, database, o))
            .collect();
        let doing = format!("Reading {} tables and views…", objects.len());
        let (mut tables, mut views) = (Vec::new(), Vec::new());
        let mut at = 0;
        while at < objects.len() {
            // Those after it in the same database, a round trip's worth.
            let db = reads[at].0.clone();
            let end = at
                + reads[at..]
                    .iter()
                    .take(setup::READS_AT_ONCE)
                    .take_while(|(of, _)| *of == db)
                    .count();
            let percent = 20. + 80. * at as f32 / objects.len() as f32;
            setup::report(&progress, doing.as_str(), percent, &mut cx);
            let batch: Reads = reads[at..end]
                .iter()
                .flat_map(|(_, reads)| reads.iter().cloned())
                .collect();
            let rows = match batch.is_empty() {
                true => Vec::new(),
                false => {
                    servers
                        .update(&mut cx, |servers, _| {
                            let login = settings.login.as_ref();
                            servers.query_all_as(&settings.server, &db, login, batch)
                        })
                        .map_err(|_| "The window was closed.".to_owned())?
                        .await?
                }
            };
            let mut rows = rows.into_iter();
            for (object, (_, reads)) in objects[at..end].iter().zip(&reads[at..end]) {
                let own: Vec<Vec<Row>> = rows.by_ref().take(reads.len()).collect();
                match object.folder {
                    Some(Folder::Views) => views.push(view(dialect, database, object, &own)),
                    _ => tables.push(
                        dialect
                            .forms()
                            .table_def(&object.schema, &object.name, &own),
                    ),
                }
            }
            at = end;
        }
        Ok(er::diagram(dialect.forms(), &tables, views))
    }
}

/// A table's or view's columns, as the tree lists them.
fn columns_node(database: &str, schema: &str, table: &str) -> Node {
    Node::TablePart {
        db: database.to_owned(),
        schema: schema.to_owned(),
        table: table.to_owned(),
        part: TablePart::Columns,
    }
}

/// What reads the columns of `table`, and the database it runs in.
pub(crate) fn columns_read(
    dialect: Dialect,
    database: &str,
    schema: &str,
    table: &str,
) -> (String, Reads) {
    match dialect.expand(&columns_node(database, schema, table)) {
        Expand::Query(query) => (
            query
                .database
                .clone()
                .unwrap_or_else(|| database.to_owned()),
            vec![(query.sql, query.params.clone())],
        ),
        _ => (database.to_owned(), Vec::new()),
    }
}

/// The (name, type) of the columns of `table`, from the rows of
/// [`columns_read`].
pub(crate) fn columns_of(
    dialect: Dialect,
    database: &str,
    schema: &str,
    table: &str,
    rows: &[Vec<Row>],
) -> Vec<(String, String)> {
    let node = columns_node(database, schema, table);
    let columns = match (dialect.expand(&node), rows.first()) {
        (Expand::Query(query), Some(rows)) => query.children.list(&node, rows),
        _ => Vec::new(),
    };
    columns
        .into_iter()
        .filter_map(|child| match child.node {
            Node::Item { name, label, .. } => Some((er::labelled_type(&name, &label), name)),
            _ => None,
        })
        .map(|(data_type, name)| (name, data_type))
        .collect()
}

/// What an object's box is read by, and the database they run in.
fn reads_of(dialect: Dialect, database: &str, object: &Scripted) -> (String, Reads) {
    match object.folder {
        Some(Folder::Views) => columns_read(dialect, database, &object.schema, &object.name),
        _ => (
            database.to_owned(),
            dialect.forms().table_reads(&object.schema, &object.name),
        ),
    }
}

fn view(dialect: Dialect, database: &str, object: &Scripted, rows: &[Vec<Row>]) -> Entity {
    let columns = columns_of(dialect, database, &object.schema, &object.name, rows);
    Entity {
        schema: object.schema.clone(),
        name: object.name.clone(),
        view: true,
        attributes: columns
            .into_iter()
            .map(|(name, data_type)| Attribute {
                name,
                data_type,
                key: false,
                foreign: false,
                nullable: true,
            })
            .collect(),
        comment: String::new(),
    }
}

/// The diagram as `settings` show it: names with their schema or not, the
/// key columns alone or all, types or none.
fn shown(diagram: &Diagram, settings: &Settings) -> Diagram {
    let mut shown = diagram.clone();
    for entity in &mut shown.entities {
        if settings.qualify && !entity.schema.is_empty() {
            entity.name = format!("{}.{}", entity.schema, entity.name);
        }
        if settings.keys_only {
            entity.attributes.retain(|a| a.key || a.foreign);
        }
        if !settings.types {
            for attribute in &mut entity.attributes {
                attribute.data_type.clear();
            }
        }
    }
    shown
}

/// A box's size at zoom 1, wide enough for its text in the theme's font.
fn measure(entity: &Entity, window: &Window, cx: &App) -> (f32, f32) {
    let family = cx.theme().font_family.clone();
    let width = |text: &str, weight: FontWeight| -> f32 {
        if text.is_empty() {
            return 0.;
        }
        let run = TextRun {
            len: text.len(),
            font: Font {
                weight,
                ..font(family.clone())
            },
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(text.to_owned().into(), px(TEXT), &[run], None);
        line.width.into()
    };
    let Metrics {
        header,
        row,
        pad,
        mark,
    } = METRICS;
    let title = pad + 16. + 6. + width(&entity.name, FontWeight::SEMIBOLD) + pad;
    let rows = entity
        .attributes
        .iter()
        .map(|a| {
            let name = width(&a.name, FontWeight::MEDIUM);
            let data_type = match width(&a.data_type, FontWeight::NORMAL) {
                0. => 0.,
                w => SPACE + w,
            };
            // Text scaled by the zoom grows a little wider.
            pad + mark + name * 1.05 + data_type * 1.05 + pad
        })
        .fold(0., f32::max);
    // With its borders.
    let w = (title.max(rows) + 2.).max(MIN_WIDTH).ceil();
    (w, header + row * entity.attributes.len() as f32 + 6.)
}

/// Shows `diagram` in `into`, or in a new tab.
pub fn show(
    services: Services,
    settings: Settings,
    diagram: Diagram,
    into: Option<WeakEntity<ErView>>,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(view) = into.and_then(|view| view.upgrade()) {
        return view.update(cx, |view, cx| {
            view.set_diagram(settings, diagram, window, cx);
            cx.notify();
        });
    }
    let view = cx.new(|cx| ErView::new(services.clone(), settings, diagram, window, cx));
    let _ = services.workspace.update(cx, |workspace, cx| {
        workspace.open_document(view, window, cx)
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Selected {
    Entity(usize),
    Relationship(usize),
}

/// What the pointer drags.
#[derive(Clone, Copy)]
enum Drag {
    /// A box: where the pointer was pressed, and where the box was.
    Entity {
        ix: usize,
        from: Point<Pixels>,
        at: (f32, f32),
    },
    /// The view: where the pointer was pressed, and the scroll then.
    View {
        from: Point<Pixels>,
        offset: Point<Pixels>,
    },
}

/// A relationship as drawn: its line's points at zoom 1, whether the child
/// row may refer to none, and whether it is lit.
struct Line {
    points: Vec<(f32, f32)>,
    optional: bool,
    lit: bool,
}

pub struct ErView {
    services: Services,
    settings: Settings,
    /// As read.
    diagram: Diagram,
    /// As the settings show it, and where its boxes are.
    shown: Diagram,
    rects: Vec<Rect>,
    /// Whether a box was moved since the boxes were laid out.
    moved: bool,
    zoom: f32,
    selected: Option<Selected>,
    drag: Option<Drag>,
    scroll: ScrollHandle,
    /// While the diagram is read again: how far it is.
    progress: Option<Progress>,
    export_folder: Option<PathBuf>,
    focus: FocusHandle,
}

impl ErView {
    pub fn new(
        services: Services,
        settings: Settings,
        diagram: Diagram,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            services,
            settings: settings.clone(),
            diagram: Diagram::default(),
            shown: Diagram::default(),
            rects: Vec::new(),
            moved: false,
            zoom: 1.,
            selected: None,
            drag: None,
            scroll: ScrollHandle::new(),
            progress: None,
            export_folder: None,
            focus: cx.focus_handle(),
        };
        this.set_diagram(settings, diagram, window, cx);
        this
    }

    /// Shows `diagram`; when its boxes are those shown and some were moved,
    /// they stay where they are.
    pub fn set_diagram(
        &mut self,
        settings: Settings,
        diagram: Diagram,
        window: &mut Window,
        cx: &App,
    ) {
        let names = |d: &Diagram| -> Vec<(String, String, bool)> {
            d.entities
                .iter()
                .map(|e| (e.schema.clone(), e.name.clone(), e.view))
                .collect()
        };
        let same = self.moved && names(&self.diagram) == names(&diagram);
        self.settings = settings;
        self.diagram = diagram;
        self.shown = shown(&self.diagram, &self.settings);
        let sizes: Vec<(f32, f32)> = self
            .shown
            .entities
            .iter()
            .map(|e| measure(e, window, cx))
            .collect();
        if same {
            for (rect, (w, h)) in self.rects.iter_mut().zip(sizes) {
                (rect.w, rect.h) = (w, h);
            }
        } else {
            self.rects = er::layout(&self.shown, &sizes);
            self.moved = false;
            self.selected = None;
        }
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let into = Tab::Diagram(cx.entity().downgrade());
        let settings = self.settings.clone();
        setup::open(
            self.services.clone(),
            settings,
            true,
            Some(into),
            window,
            cx,
        );
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.progress.is_some() {
            return;
        }
        self.progress = Some(Progress {
            doing: "Starting…".into(),
            percent: 0.,
        });
        cx.notify();
        let settings = self.settings.clone();
        let this = cx.entity().downgrade();
        let progress = move |progress: Progress, cx: &mut AsyncApp| {
            let _ = this.update(cx, |this, cx| {
                this.progress = Some(progress);
                cx.notify();
            });
        };
        let done = read(&self.services, settings.clone(), progress, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.progress = None;
                match result {
                    Ok(diagram) => this.set_diagram(settings, diagram, window, cx),
                    Err(err) => Message::error(settings.title(), err).show(window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn auto_layout(&mut self, cx: &mut Context<Self>) {
        let sizes: Vec<(f32, f32)> = self.rects.iter().map(|r| (r.w, r.h)).collect();
        self.rects = er::layout(&self.shown, &sizes);
        self.moved = false;
        self.scroll.set_offset(Point::default());
        cx.notify();
    }

    /// The drawing's size at zoom 1.
    fn extent(&self) -> (f32, f32) {
        let right = self.rects.iter().map(|r| r.x + r.w).fold(0., f32::max);
        let bottom = self.rects.iter().map(|r| r.y + r.h).fold(0., f32::max);
        (right + 2. * MARGIN, bottom + 2. * MARGIN)
    }

    /// Zooms to `zoom`, the point of the drawing under `at` staying where
    /// it is; the view's middle when there is none.
    fn zoom_to(&mut self, zoom: f32, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let zoom = zoom.clamp(ZOOMS.0, ZOOMS.1);
        let view = self.scroll.bounds();
        let local = at.unwrap_or_else(|| view.center()) - view.origin;
        let offset = self.scroll.offset();
        let (x, y) = (
            f32::from(local.x - offset.x) / self.zoom,
            f32::from(local.y - offset.y) / self.zoom,
        );
        self.zoom = zoom;
        self.scroll
            .set_offset(point(local.x - px(x * zoom), local.y - px(y * zoom)));
        cx.notify();
    }

    /// The whole drawing in view, at most at its own size.
    fn fit(&mut self, cx: &mut Context<Self>) {
        let view = self.scroll.bounds().size;
        let (width, height) = self.extent();
        let zoom = (f32::from(view.width) / width).min(f32::from(view.height) / height);
        self.zoom = zoom.clamp(ZOOMS.0, 1.);
        self.scroll.set_offset(Point::default());
        cx.notify();
    }

    /// Selects a box and scrolls it to the middle of the view.
    fn reveal(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = Some(Selected::Entity(ix));
        let view = self.scroll.bounds().size;
        let rect = self.rects[ix];
        let middle = |at: f32, size: f32, view: Pixels| {
            px((f32::from(view) / 2. - (at + size / 2. + MARGIN) * self.zoom).min(0.))
        };
        self.scroll.set_offset(point(
            middle(rect.x, rect.w, view.width),
            middle(rect.y, rect.h, view.height),
        ));
        cx.notify();
    }

    /// Moves what is dragged with the pointer; a drag whose button is no
    /// longer `held` ends.
    fn drag_to(&mut self, position: Point<Pixels>, held: bool, cx: &mut Context<Self>) {
        if !held {
            if self.drag.take().is_some() {
                cx.notify();
            }
            return;
        }
        match self.drag {
            Some(Drag::Entity { ix, from, at }) => {
                let moved = position - from;
                let rect = &mut self.rects[ix];
                self.moved = true;
                rect.x = (at.0 + f32::from(moved.x) / self.zoom).max(0.);
                rect.y = (at.1 + f32::from(moved.y) / self.zoom).max(0.);
            }
            Some(Drag::View { from, offset }) => self.scroll.set_offset(offset + (position - from)),
            None => return,
        }
        cx.notify();
    }

    /// Whether the relationship is lit: selected, or of the selected box.
    fn lit(&self, ix: usize) -> bool {
        let r = &self.shown.relationships[ix];
        match self.selected {
            Some(Selected::Entity(e)) => r.child == e || r.parent == e,
            Some(Selected::Relationship(s)) => s == ix,
            None => false,
        }
    }

    fn export(&mut self, png: bool, window: &mut Window, cx: &mut Context<Self>) {
        let s = &self.settings;
        let stem = match &s.schema {
            Some(schema) => format!("{}.{schema}", s.database),
            None => s.database.clone(),
        };
        let name = format!("{stem}.{}", if png { "png" } else { "svg" });
        let folder = self
            .export_folder
            .clone()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let picked = cx.prompt_for_new_path(&folder, Some(&name));
        let svg = er::svg(&self.shown, &self.rects, METRICS);
        cx.spawn_in(window, async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(err)) => {
                    let text = format!("The save dialog did not open: {err}");
                    let _ = this.update_in(cx, |_, window, cx| {
                        Message::error("Export", text).show(window, cx)
                    });
                    return;
                }
            };
            let written = cx
                .background_spawn({
                    let path = path.clone();
                    async move {
                        let bytes = match png {
                            true => png_of(&svg)?,
                            false => svg.into_bytes(),
                        };
                        std::fs::write(&path, bytes).map_err(|err| err.to_string())
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.export_folder = path.parent().map(Path::to_path_buf);
                match written {
                    Ok(()) => {
                        let text = format!("Saved to {}", path.display());
                        window.push_notification(Notification::info(text), cx);
                    }
                    Err(err) => {
                        let text = format!("{} could not be saved: {err}", path.display());
                        Message::error("Export", text).show(window, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.progress.is_some();
        let this = cx.entity().downgrade();
        let zoom = self.zoom;
        h_flex()
            .flex_wrap()
            .gap_1()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                tool_button("edit", AppIcon::SlidersHorizontal, "Change")
                    .ghost()
                    .small()
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
            )
            .child(
                tool_button("generate", AppIcon::RefreshCw, "Generate Again")
                    .ghost()
                    .small()
                    .loading(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.generate(window, cx))),
            )
            .child(separator(cx))
            .child(
                Button::new("zoom-out")
                    .ghost()
                    .small()
                    .icon(AppIcon::ZoomOut)
                    .tooltip("Zoom Out")
                    .on_click(
                        cx.listener(|this, _, _, cx| this.zoom_to(this.zoom / ZOOM_STEP, None, cx)),
                    ),
            )
            .child(
                Button::new("actual")
                    .ghost()
                    .small()
                    .min_w(px(52.))
                    .label(format!("{:.0}%", zoom * 100.))
                    .tooltip("Actual Size")
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_to(1., None, cx))),
            )
            .child(
                Button::new("zoom-in")
                    .ghost()
                    .small()
                    .icon(AppIcon::ZoomIn)
                    .tooltip("Zoom In")
                    .on_click(
                        cx.listener(|this, _, _, cx| this.zoom_to(this.zoom * ZOOM_STEP, None, cx)),
                    ),
            )
            .child(
                tool_button("fit", AppIcon::Maximize, "Fit")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.fit(cx))),
            )
            .child(separator(cx))
            .child(
                tool_button("layout", AppIcon::Hierarchy, "Auto Layout")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.auto_layout(cx))),
            )
            .child(
                tool_button("export", AppIcon::FileExport, "Export")
                    .ghost()
                    .small()
                    .dropdown_menu(move |menu, _, _| {
                        let item = |label: &'static str, png: bool| {
                            let this = this.clone();
                            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| this.export(png, window, cx));
                            })
                        };
                        menu.item(item("Save as SVG…", false))
                            .item(item("Save as PNG…", true))
                    }),
            )
            .when_some(self.progress.clone(), |bar, progress| {
                bar.child(
                    h_flex()
                        .gap_2()
                        .ml_2()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(progress.doing)
                        .child(
                            Bar::new("generating")
                                .small()
                                .w(px(160.))
                                .value(progress.percent),
                        ),
                )
            })
    }

    /// The tables, views and relationships, to find one in the drawing.
    fn render_model(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, active, hover) = (theme.muted_foreground, theme.list_active, theme.list_hover);
        let radius = theme.radius;
        let heading = |title: &'static str, count: usize| {
            div()
                .px_2()
                .pt_2()
                .pb_1()
                .text_sm()
                .text_color(muted)
                .child(format!("{title} ({count})"))
        };
        let item = |id: ElementId, icon: AppIcon, text: String, selected: bool| {
            h_flex()
                .id(id)
                .h(px(24.))
                .mx_1()
                .px_2()
                .gap_1p5()
                .text_sm()
                .rounded(radius)
                .when(selected, |item| item.bg(active))
                .when(!selected, |item| item.hover(|style| style.bg(hover)))
                .child(Icon::new(icon).small().text_color(muted))
                .child(div().min_w_0().truncate().child(text))
        };
        let entities = |views: bool| {
            let mut listed: Vec<(usize, &Entity)> = self
                .shown
                .entities
                .iter()
                .enumerate()
                .filter(|(_, e)| e.view == views)
                .collect();
            listed.sort_by_key(|(_, e)| e.name.to_lowercase());
            let items: Vec<_> = listed
                .into_iter()
                .map(|(ix, entity)| {
                    let icon = if views { AppIcon::Eye } else { AppIcon::Table };
                    let selected = self.selected == Some(Selected::Entity(ix));
                    item(
                        ("er-entity", ix).into(),
                        icon,
                        entity.name.clone(),
                        selected,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.reveal(ix, cx)))
                })
                .collect();
            items
        };
        let (tables, views) = (entities(false), entities(true));
        let relationships: Vec<_> = self
            .shown
            .relationships
            .iter()
            .enumerate()
            .map(|(ix, r)| {
                let selected = self.selected == Some(Selected::Relationship(ix));
                item(
                    ("er-relationship", ix).into(),
                    AppIcon::Link,
                    r.name.clone(),
                    selected,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let child = this.shown.relationships[ix].child;
                    this.reveal(child, cx);
                    this.selected = Some(Selected::Relationship(ix));
                }))
            })
            .collect();
        v_flex()
            .id("er-model")
            .w(px(220.))
            .flex_none()
            .h_full()
            .pb_2()
            .border_r_1()
            .border_color(cx.theme().border)
            .overflow_y_scrollbar()
            .child(heading("Tables", tables.len()))
            .children(tables)
            .when(!views.is_empty(), |model| {
                model.child(heading("Views", views.len())).children(views)
            })
            .child(heading("Relationships", relationships.len()))
            .children(relationships)
    }

    fn render_diagram(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, primary, muted) = (theme.border, theme.primary, theme.muted_foreground);
        let (background, head) = (theme.background, theme.secondary);
        let z = self.zoom;
        let (width, height) = self.extent();
        let at = move |(x, y): (f32, f32)| ((x + MARGIN) * z, (y + MARGIN) * z);
        let lines: Vec<Line> = self
            .shown
            .relationships
            .iter()
            .enumerate()
            .map(|(ix, r)| Line {
                points: er::route(self.rects[r.child], self.rects[r.parent]),
                optional: r.optional,
                lit: self.lit(ix),
            })
            .collect();
        // The names of the lit relationships, beside the line leaving the
        // child, which no other line shares.
        let labels = lines
            .iter()
            .zip(&self.shown.relationships)
            .filter(|(line, _)| line.lit)
            .map(|(line, r)| {
                let (a, b) = (line.points[0], line.points[1]);
                let (x, y) = match a.0 == b.0 {
                    true => at((a.0 + 4., (a.1 + b.1) / 2. - 7.)),
                    false => at((a.0.min(b.0) + 4., a.1 - 16.)),
                };
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .px_1()
                    .text_size(px(11. * z))
                    .whitespace_nowrap()
                    .bg(background)
                    .text_color(primary)
                    .child(r.name.clone())
            })
            .collect::<Vec<_>>();
        let this = cx.entity().downgrade();
        let scroll = self.scroll.clone();
        let drawing = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let (origin, scale) = (bounds.origin, window.scale_factor());
                // On the middle of a device pixel, where a thin line shows
                // whole: on a pixel's edge it can show not at all.
                let middle = |at: Pixels| px(((f32::from(at) * scale).floor() + 0.5) / scale);
                let to = |p: (f32, f32)| {
                    let (x, y) = at(p);
                    point(middle(origin.x + px(x)), middle(origin.y + px(y)))
                };
                let paint = |window: &mut Window,
                             mut path: PathBuilder,
                             points: &[Point<Pixels>],
                             color: Hsla| {
                    path.add_polygon(points, points.len() > 2);
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color);
                    }
                };
                // The lit lines over the rest.
                let mut order: Vec<&Line> = lines.iter().collect();
                order.sort_by_key(|line| line.lit);
                for Line {
                    points,
                    optional,
                    lit,
                } in order
                {
                    let (color, width) = if *lit { (primary, 1.5) } else { (muted, 1.) };
                    let stroke = || PathBuilder::stroke(px(width));
                    for pair in points.windows(2) {
                        paint(window, stroke(), &[to(pair[0]), to(pair[1])], color);
                    }
                    let ends = er::ends(points, *optional);
                    for (a, b) in ends.strokes {
                        paint(window, stroke(), &[to(a), to(b)], color);
                    }
                    if let Some((middle, radius)) = ends.ring {
                        let ring: Vec<Point<Pixels>> = (0..16)
                            .map(|step| {
                                let angle = std::f32::consts::TAU * step as f32 / 16.;
                                let (x, y) = (angle.cos() * radius, angle.sin() * radius);
                                to((middle.0 + x, middle.1 + y))
                            })
                            .collect();
                        paint(window, PathBuilder::fill(), &ring, background);
                        paint(window, stroke(), &ring, color);
                    }
                }
                // Always heard: a click's release can come before the next frame.
                let moving = this.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let held = event.pressed_button == Some(MouseButton::Left);
                        let _ =
                            moving.update(cx, |this, cx| this.drag_to(event.position, held, cx));
                    }
                });
                let released = this.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        let _ = released.update(cx, |this, cx| {
                            if this.drag.take().is_some() {
                                cx.notify();
                            }
                        });
                    }
                });
                // Ctrl and the wheel zoom, before the view scrolls.
                let this = this.clone();
                window.on_mouse_event(move |event: &ScrollWheelEvent, phase, _, cx| {
                    let over = scroll.bounds().contains(&event.position);
                    if phase != DispatchPhase::Capture || !event.modifiers.secondary() || !over {
                        return;
                    }
                    cx.stop_propagation();
                    // A step a notch, however many lines the wheel turns.
                    let steps = match event.delta {
                        ScrollDelta::Lines(lines) => lines.y.signum(),
                        ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / 50.,
                    };
                    let _ = this.update(cx, |this, cx| {
                        let zoom = this.zoom * ZOOM_STEP.powf(steps);
                        this.zoom_to(zoom, Some(event.position), cx)
                    });
                });
            },
        )
        .absolute()
        .inset_0();
        let boxes =
            self.shown
                .entities
                .iter()
                .zip(&self.rects)
                .enumerate()
                .map(|(ix, (entity, rect))| {
                    let lit = match self.selected {
                        Some(Selected::Entity(e)) => e == ix,
                        Some(Selected::Relationship(r)) => {
                            let r = &self.shown.relationships[r];
                            r.child == ix || r.parent == ix
                        }
                        None => false,
                    };
                    let (x, y) = at((rect.x, rect.y));
                    let Metrics {
                        header,
                        row,
                        pad,
                        mark,
                    } = METRICS;
                    let rows = entity.attributes.iter().map(|a| {
                        let icon = match (a.key, a.foreign) {
                            (true, _) => Some(AppIcon::KeyRound),
                            (false, true) => Some(AppIcon::Link),
                            (false, false) => None,
                        };
                        h_flex()
                            .h(px(row * z))
                            .px(px(pad * z))
                            .child(div().w(px(mark * z)).flex_none().when_some(
                                icon,
                                |slot, icon| {
                                    slot.child(Icon::new(icon).size(px(12. * z)).text_color(muted))
                                },
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .when(!a.nullable, |name| name.font_medium())
                                    .child(a.name.clone()),
                            )
                            .when(!a.data_type.is_empty(), |line| {
                                line.child(
                                    div()
                                        .flex_none()
                                        .pl(px(SPACE * z))
                                        .whitespace_nowrap()
                                        .text_color(muted)
                                        .child(a.data_type.clone()),
                                )
                            })
                    });
                    let icon = if entity.view {
                        AppIcon::Eye
                    } else {
                        AppIcon::Table
                    };
                    v_flex()
                        .id(("er-box", ix))
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(rect.w * z))
                        .h(px(rect.h * z))
                        .overflow_hidden()
                        .bg(background)
                        .border_1()
                        .border_color(if lit { primary } else { border })
                        .rounded(px(4. * z))
                        .shadow_sm()
                        .text_size(px(TEXT * z))
                        .child(
                            h_flex()
                                .h(px(header * z))
                                .flex_none()
                                .px(px(pad * z))
                                .gap(px(6. * z))
                                .bg(head)
                                .border_b_1()
                                .border_color(border)
                                .child(Icon::new(icon).size(px(16. * z)).text_color(muted))
                                .child(
                                    div()
                                        .whitespace_nowrap()
                                        .font_semibold()
                                        .child(entity.name.clone()),
                                ),
                        )
                        .children(rows)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let rect = this.rects[ix];
                                this.selected = Some(Selected::Entity(ix));
                                this.drag = Some(Drag::Entity {
                                    ix,
                                    from: event.position,
                                    at: (rect.x, rect.y),
                                });
                                cx.notify();
                            }),
                        )
                })
                .collect::<Vec<_>>();
        let panning = matches!(self.drag, Some(Drag::View { .. }));
        let empty = self.shown.entities.is_empty();
        div()
            .id("er-diagram")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .bg(cx.theme().muted.opacity(0.3))
            .when(panning, |view| view.cursor(CursorStyle::ClosedHand))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.selected = None;
                    this.drag = Some(Drag::View {
                        from: event.position,
                        offset: this.scroll.offset(),
                    });
                    cx.notify();
                }),
            )
            .child(
                div()
                    .relative()
                    .w(px(width * z))
                    .h(px(height * z))
                    .child(drawing)
                    .children(boxes)
                    .children(labels),
            )
            .when(empty, |view| {
                view.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(muted)
                        .child("No tables or views were chosen."),
                )
            })
            .scrollbar(&self.scroll, ScrollbarAxis::Both)
    }
}

/// The SVG drawn as PNG, at twice its size where that is not too large.
fn png_of(svg: &str) -> Result<Vec<u8>, String> {
    use resvg::{tiny_skia, usvg};
    let mut options = usvg::Options::default();
    let fonts = options.fontdb_mut();
    fonts.load_system_fonts();
    // The SVG asks for sans-serif, which fontdb takes to be Arial.
    let installed = |family: &str| {
        fonts
            .faces()
            .any(|face| face.families.iter().any(|(name, _)| name == family))
    };
    let family = [
        "Arial",
        "Liberation Sans",
        "DejaVu Sans",
        "Noto Sans",
        "Cantarell",
    ]
    .into_iter()
    .find(|family| installed(family));
    if let Some(family) = family {
        fonts.set_sans_serif_family(family);
    }
    let tree = usvg::Tree::from_str(svg, &options).map_err(|err| err.to_string())?;
    let size = tree.size();
    let scale = (40_000_000. / (size.width() * size.height()))
        .sqrt()
        .min(2.);
    let (width, height) = (
        (size.width() * scale).ceil() as u32,
        (size.height() * scale).ceil() as u32,
    );
    let mut pixmap =
        tiny_skia::Pixmap::new(width, height).ok_or("The diagram is too large for a picture.")?;
    pixmap.fill(tiny_skia::Color::WHITE);
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    pixmap.encode_png().map_err(|err| err.to_string())
}

impl EventEmitter<DocumentEvent> for ErView {}

impl Focusable for ErView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for ErView {
    fn title(&self, _: &App) -> SharedString {
        format!("ER Diagram: {}", self.settings.label()).into()
    }

    fn server(&self) -> Option<&str> {
        Some(&self.settings.server)
    }
}

impl Render for ErView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .track_focus(&self.focus)
            .child(self.render_toolbar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_model(cx))
                    .child(self.render_diagram(cx)),
            )
    }
}
