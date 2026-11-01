//! The main window: menu bar, the Servers / Files / Projects side panels and
//! the work areas side by side.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::AppMenuBar;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme, Icon, ResizablePanelEvent, ResizableState, Sizable, WindowExt, h_flex,
    h_resizable, resizable_panel, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
use wds_catalog::tree::Layout;
use wds_catalog::{Dialect, Folder, Kind, Node, TablePart};

use crate::account_form::{self, AccountForm, Place as AccountPlace};
use crate::ads_import;
use crate::ads_import_dialog;
use crate::aggregate_form::{self, AggregateTarget};
use crate::ai_panel::{self, AiPanel};
use crate::alter_database_form::AlterDatabaseForm;
use crate::appearance;
use crate::bound_form::{self, BoundTarget};
use crate::connections::{Connections, error_text};
use crate::data_compare;
use crate::database_form::DatabaseForm;
use crate::database_properties;
use crate::datatype_form::{self, DatatypeTarget};
use crate::db_admin;
use crate::desktop_entry;
use crate::detach_dialog;
use crate::domain_form::{self, DomainTarget};
use crate::er_view;
use crate::event_form::{self, EventTarget};
use crate::fields_form::{self, FieldsTarget};
use crate::files_panel::{self, FileKind, FilesEvent, FilesPanel};
use crate::icons::AppIcon;
use crate::index_form::{self, IndexForm};
use crate::keymap::Keymap;
use crate::login_dialog::{self, Login};
use crate::menus::{
    About, CloseTab, CloseWindow, Connect, DataCompare, DataMasking, DatabaseSynchronization,
    Disconnect, DisconnectAllQueries, ErDiagramGenerator, Execute, ExportData, ImportData,
    ImportFromAds, KeyboardShortcuts, NextTab, Open, OpenRecent, Pending, PreviousTab,
    QueryAnalyzer, QueryAnalyzerAs, QueryBuilder, RandomDataGenerator, Reconnect,
    ReconnectAllQueries, RegisterServer, RegisterServerClone, RestorePanelLayout, Save, SaveAs,
    SaveResults, SchemaCompare, SchemaScriptGenerator, ServerProperties, ServerScriptGenerator,
    ServerSupportInformation, ShowSettings, ToggleAiPanel, ToggleAllPanels, ToggleFilePanel,
    ToggleProjectPanel, ToggleServerPanel, UnregisterServer,
};
use crate::message::{Message, SQL_FAILED};
use crate::name_dialog;
use crate::operator_form::{self, OperatorTarget};
use crate::options::{self, Options};
use crate::options_dialog;
use crate::pick_dialog::{self, Pick};
use crate::query_window::QueryWindow;
use crate::register_dialog::{self, Opening};
use crate::routine_form::{self, RoutineTarget};
use crate::schema_forms;
use crate::script_generator;
use crate::sequence_form::{self, SequenceTarget};
use crate::server_info;
use crate::servers::ServerId;
use crate::servers::{Registration, name_of};
use crate::servers_panel::ServersPanel;
use crate::session::{self, Session};
use crate::shortcuts::keys_text;
use crate::sql_open_dialog::{self, Choice};
use crate::synonym_form::{self, SynonymTarget};
use crate::table_data::{TableAt, TableData};
use crate::table_form::{Lists, TableForm};
use crate::tablespace_form::{self, TablespaceTarget};
use crate::text_editor::{self, TextEditor};
use crate::text_file::TextFile;
use crate::tree_menu::{
    AggregateProperties, AlterAccount, AlterAggregate, AlterBound, AlterDatabase, AlterDatatype,
    AlterDomain, AlterIndex, AlterOperator, AlterRoutine, AlterRule, AlterSequence, AlterSynonym,
    AlterTable, AlterTablespace, AlterTrigger, AlterView, BoundProperties, CreateAggregate,
    CreateBound, CreateDatabase, CreateDatatype, CreateDomain, CreateIndex, CreateOperator,
    CreateRole, CreateRoutine, CreateRule, CreateSchema, CreateSequence, CreateSynonym,
    CreateTable, CreateTablespace, CreateTrigger, CreateUser, CreateView, DatabaseProperties,
    DatatypeProperties, DebugProcedure, DeleteServerGroup, DomainProperties, DropAccount,
    DropAggregate, DropBound, DropConstraint, DropDatabase, DropDatatype, DropDomain, DropIndex,
    DropOperator, DropRoutine, DropRule, DropSchema, DropSequence, DropSynonym, DropTable,
    DropTablespace, DropTrigger, DropView, EditTableData, IndexProperties, MoveToServerGroup,
    NewServerGroup, OperatorProperties, RenameServerGroup, RoutineProperties, RuleProperties,
    RunCommand, SchemaProperties, ScriptObject, ScriptTo, ScriptingOptions, SelectRows,
    SequenceProperties, SynonymProperties, TableProperties, TablespaceProperties, Target,
    TriggerProperties, ViewProperties,
};
use crate::tree_menu::{AlterEvent, CreateEvent, DropEvent, EventProperties};
use crate::tree_menu::{AlterWithFields, CreateWithFields, DropWithFields, FieldsProperties};
use crate::tree_menu::{
    AttachDatabase, BackUpDatabase, BringOnline, DetachDatabase, RestoreDatabase, ShrinkDatabase,
    ShrinkFiles, TakeOffline,
};
use crate::trigger_form::{self, TriggerTarget};
use crate::value_viewer;
use crate::view_form::{self, ViewForm};
use crate::work_area::{self, Document, WorkArea};
use wds_servers::registry::ServerRegistry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidePanel {
    Servers,
    Files,
    Projects,
    /// When Options put its tab on the left.
    Ai,
}

/// Each panel's tab and title.
const SIDE_TABS: [(SidePanel, &str, AppIcon); 4] = [
    (SidePanel::Servers, "Servers", AppIcon::Server),
    (SidePanel::Files, "Files", AppIcon::Files),
    (SidePanel::Projects, "Projects", AppIcon::FolderKanban),
    (SidePanel::Ai, "AI Assist", AppIcon::Sparkles),
];

/// The first key that shows or hides `panel`.
fn panel_key(panel: SidePanel, cx: &App) -> Option<String> {
    let keymap = cx.global::<Keymap>();
    let keys = match panel {
        SidePanel::Servers => keymap.keys_of(&ToggleServerPanel),
        SidePanel::Files => keymap.keys_of(&ToggleFilePanel),
        SidePanel::Projects => keymap.keys_of(&ToggleProjectPanel),
        SidePanel::Ai => keymap.keys_of(&ToggleAiPanel),
    };
    keys.first().map(|keys| keys_text(keys))
}

/// Where the AI Assist tab is: nowhere until a provider and its key are set.
#[derive(Clone, Copy, PartialEq)]
enum AiPlace {
    Left,
    Right,
}

fn ai_place(cx: &App) -> Option<AiPlace> {
    if !ai_panel::enabled(cx) {
        return None;
    }
    Some(
        match cx.global::<Options>().text(options::AI_SIDE).as_str() {
            "Left" => AiPlace::Left,
            _ => AiPlace::Right,
        },
    )
}

/// A panel's tab on the edge strips.
fn side_tab(
    id: &'static str,
    label: &'static str,
    key: Option<String>,
    icon: AppIcon,
    active: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let tip: SharedString = match key {
        Some(key) => format!("{label} ({key})").into(),
        None => label.into(),
    };
    v_flex()
        .id(id)
        .mx_1()
        .py_2()
        .gap_1()
        .items_center()
        .rounded(theme.radius)
        .cursor_pointer()
        .text_xs()
        .when(active, |el| el.bg(appearance::highlight(cx)))
        .when(!active, |el| el.text_color(theme.muted_foreground))
        .child(
            Icon::new(icon)
                .large()
                .when(active, |icon| icon.text_color(theme.primary)),
        )
        .child(label)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
}

pub struct Workspace {
    focus: FocusHandle,
    menu_bar: Entity<AppMenuBar>,
    registry: Entity<ServerRegistry>,
    /// The servers' connections, which the tools run on.
    servers: Entity<Connections>,
    server_tree: Entity<ServersPanel>,
    files: Entity<FilesPanel>,
    _files: Subscription,
    ai: Entity<AiPanel>,
    /// The AI Assist panel on the right.
    ai_shown: bool,
    /// Side by side; new documents open in the active one.
    areas: Vec<Area>,
    active_area: EntityId,
    /// Splits the areas evenly anew when one comes or goes.
    area_split: Entity<ResizableState>,
    /// The side panel beside the areas.
    side_split: Entity<ResizableState>,
    /// Whether the side panel was shown when last drawn.
    side_shown: bool,
    _side_split: Subscription,
    side: Option<SidePanel>,
    /// The panel "Restore/Hide All Panels" brings back.
    last_side: SidePanel,
    /// What the last Data Compare compared, for the next one.
    pub(crate) last_compare: Option<data_compare::Settings>,
    last_script: Option<script_generator::Settings>,
    last_server_script: Option<script_generator::Settings>,
    last_diagram: Option<script_generator::Settings>,
    last_export: Option<script_generator::Settings>,
    last_schema_compare: Option<crate::schema_compare::Settings>,
    /// Where Script Object to File last saved.
    last_script_folder: Option<PathBuf>,
    /// Re-applies the desktop's look when it switches between light and dark.
    _appearance: Subscription,
    /// Menus with checked items follow the options.
    _options: Subscription,
    _server_type: Subscription,
    _auto_commit: Subscription,
}

struct Area {
    view: Entity<WorkArea>,
    _activated: Subscription,
}

/// With `restore`, the Query Analyzers kept at the last quit open again in it.
pub fn open(
    registry: Entity<ServerRegistry>,
    load_error: Option<String>,
    restore: bool,
    cx: &mut App,
) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(size(px(1400.), px(900.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some("Water Data Studio".into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(800.), px(500.))),
        app_id: Some(desktop_entry::APP_ID.into()),
        icon: desktop_entry::window_icon(),
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        let workspace = cx.new(|cx| Workspace::new(registry.clone(), window, cx));
        if restore {
            let workspace = workspace.clone();
            window.defer(cx, move |window, cx| {
                workspace.update(cx, |workspace, cx| workspace.restore_history(window, cx))
            });
        }
        // Once the window's root is there to show it.
        if let Some(err) = load_error {
            window.defer(cx, move |window, cx| {
                window.push_notification(Notification::error(err).autohide(false), cx)
            });
        }
        window.defer(cx, move |window, cx| offer_ads_import(registry, window, cx));
        workspace
    })
    .expect("open the main window");
}

const ADS_IMPORT_OFFERED: &str = "ads_import.offered";
/// The server an SQL file last opened on.
const SQL_SERVER: &str = "files.sql_server";
/// The largest picture file the picture viewer shows.
const PICTURE_LIMIT: u64 = 32 << 20;

/// Where Aqua Data Studio has registered servers, its import opens once.
fn offer_ads_import(registry: Entity<ServerRegistry>, window: &mut Window, cx: &mut App) {
    let options = cx.global::<Options>();
    if options.flag(ADS_IMPORT_OFFERED)
        || !ads_import::default_folder().is_some_and(|folder| folder.is_dir())
    {
        return;
    }
    let mut options = options.clone();
    options.raise_flag(ADS_IMPORT_OFFERED);
    if let Err(err) = options.save() {
        let text = format!("Could not save the settings: {err}");
        window.push_notification(Notification::error(text), cx);
    }
    cx.set_global(options);
    ads_import_dialog::open(registry, window, cx);
}

impl Workspace {
    fn new(registry: Entity<ServerRegistry>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let appearance = appearance::follow_system(window, cx);
        let menu_bar = AppMenuBar::new(cx);
        let options = cx.observe_global_in::<Options>(window, |this, window, cx| {
            appearance::apply(window, cx);
            this.menu_bar.update(cx, |menu_bar, cx| menu_bar.reload(cx));
            // The AI Assist tab shows once a provider is chosen, on its side.
            this.follow_ai_side(cx);
        });
        // Server › DBA Tools follows the server selected, Query's checked
        // items the Query Analyzer.
        let server_type = cx.observe_global::<crate::menus::MenuServer>(|this, cx| {
            this.menu_bar.update(cx, |menu_bar, cx| menu_bar.reload(cx))
        });
        let auto_commit = cx.observe_global::<crate::menus::MenuQuery>(|this, cx| {
            this.menu_bar.update(cx, |menu_bar, cx| menu_bar.reload(cx))
        });
        let area = Self::new_area(&registry, cx);
        let side_split = cx.new(|_| ResizableState::default());
        let side_resized = cx.subscribe(&side_split, |this, _, _: &ResizablePanelEvent, cx| {
            this.keep_side_width(cx)
        });
        cx.on_next_frame(window, |this, _, cx| this.keep_side_width(cx));
        let servers = cx.new(|cx| Connections::new(registry.clone(), cx));
        let server_tree = cx.new(|cx| ServersPanel::new(servers.clone(), window, cx));
        let files = cx.new(|cx| FilesPanel::new(window, cx));
        let files_opened =
            cx.subscribe_in(&files, window, |this, _, event, window, cx| match event {
                FilesEvent::Open(path) => this.open_file(path.clone(), window, cx),
                FilesEvent::Moved { from, to } => {
                    for area in &this.areas {
                        area.view
                            .update(cx, |area, cx| area.file_moved(from, to, cx));
                    }
                }
            });
        let services = data_compare::Services {
            servers: servers.downgrade(),
            workspace: cx.weak_entity(),
            registry: registry.clone(),
        };
        Self {
            focus,
            menu_bar,
            servers,
            server_tree,
            files,
            _files: files_opened,
            ai: cx.new(|cx| AiPanel::new(services, window, cx)),
            ai_shown: false,
            active_area: area.view.entity_id(),
            areas: vec![area],
            area_split: cx.new(|_| ResizableState::default()),
            side_split,
            side_shown: true,
            _side_split: side_resized,
            registry,
            side: Some(SidePanel::Servers),
            last_side: SidePanel::Servers,
            last_compare: None,
            last_script: None,
            last_server_script: None,
            last_diagram: None,
            last_export: None,
            last_schema_compare: None,
            last_script_folder: None,
            _appearance: appearance,
            _options: options,
            _server_type: server_type,
            _auto_commit: auto_commit,
        }
    }

    /// Once laid out or dragged, the splitter scales every panel with the
    /// window; the areas without a width take what it gains or loses.
    fn keep_side_width(&mut self, cx: &mut Context<Self>) {
        self.side_split
            .update(cx, |split, cx| split.reset_panel(1, cx));
    }

    /// The areas take the room the side panel leaves or takes back: one
    /// fills it, several share it evenly anew. Scaled to the new room, they
    /// keep the width they had while it changed.
    fn refit_areas(&mut self, cx: &mut Context<Self>) {
        if self.areas.len() == 1 && !self.area_split.read(cx).sizes().is_empty() {
            self.area_split
                .update(cx, |split, cx| split.reset_panel(0, cx));
        } else {
            self.area_split = cx.new(|_| ResizableState::default());
        }
    }

    fn new_area(registry: &Entity<ServerRegistry>, cx: &mut Context<Self>) -> Area {
        let registry = registry.clone();
        let view = cx.new(|cx| WorkArea::new(registry, cx));
        let _activated = cx.subscribe(&view, |this, area, _: &work_area::Activated, cx| {
            this.activate_area(area.entity_id(), cx)
        });
        Area { view, _activated }
    }

    /// The area new documents open in.
    fn work_area(&self) -> Entity<WorkArea> {
        self.areas
            .iter()
            .find(|area| area.view.entity_id() == self.active_area)
            .unwrap_or(&self.areas[0])
            .view
            .clone()
    }

    fn activate_area(&mut self, id: EntityId, cx: &mut Context<Self>) {
        if self.active_area != id {
            self.active_area = id;
            cx.notify();
        }
    }

    /// A new, empty area right of the one at `ix`, active.
    fn add_area(&mut self, ix: usize, cx: &mut Context<Self>) {
        let area = Self::new_area(&self.registry, cx);
        self.active_area = area.view.entity_id();
        self.areas.insert(ix + 1, area);
        self.area_split = cx.new(|_| ResizableState::default());
        cx.notify();
    }

    /// Closes the area's documents, asking about changes, then the area.
    fn close_area(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(area) = self.areas.iter().find(|area| area.view.entity_id() == id) else {
            return;
        };
        let this = cx.entity().downgrade();
        // Nothing to ask about, it runs while the workspace is still busy.
        let done = Box::new(move |window: &mut Window, cx: &mut App| {
            window.defer(cx, move |window, cx| {
                let _ = this.update(cx, |this, cx| this.remove_area(id, window, cx));
            });
        });
        area.view
            .update(cx, |area, cx| area.close_all(window, cx, done));
    }

    fn remove_area(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self
            .areas
            .iter()
            .position(|area| area.view.entity_id() == id)
        else {
            return;
        };
        if ix == 0 {
            return;
        }
        self.areas.remove(ix);
        if self.active_area == id {
            self.active_area = self.areas[ix - 1].view.entity_id();
        }
        self.area_split = cx.new(|_| ResizableState::default());
        self.work_area()
            .update(cx, |area, cx| area.focus(window, cx));
        cx.notify();
    }

    /// The area under its header: the active one's in the active tab's
    /// colours.
    fn render_area(&self, ix: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.areas[ix].view.clone();
        let id = view.entity_id();
        let theme = cx.theme();
        let (background, foreground) = if id == self.active_area {
            (theme.tab_active, theme.tab_active_foreground)
        } else {
            (theme.muted, theme.muted_foreground)
        };
        v_flex()
            .id(("work-area", id.as_u64()))
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(move |this, _, _, cx| this.activate_area(id, cx)))
            .child(
                h_flex()
                    .flex_none()
                    .h(px(40.))
                    .pl_3()
                    .pr_1()
                    .gap_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(background)
                    .text_color(foreground)
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().flex_1().child(if self.areas.len() == 1 {
                        "Workspace".to_owned()
                    } else {
                        format!("Workspace #{}", ix + 1)
                    }))
                    .child(
                        Button::new(("add-area", ix))
                            .ghost()
                            .icon(AppIcon::Plus)
                            .tooltip("New Workspace")
                            .on_click(cx.listener(move |this, _, _, cx| this.add_area(ix, cx))),
                    )
                    .when(ix > 0, |header| {
                        header.child(
                            Button::new(("close-area", ix))
                                .ghost()
                                .icon(AppIcon::X)
                                .tooltip("Close Workspace")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.close_area(id, window, cx)
                                })),
                        )
                    }),
            )
            .child(div().flex_1().min_h_0().min_w_0().child(view))
    }

    /// What the user has open, for the AI assistant.
    pub(crate) fn ai_context(&self, cx: &App) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(target) = self.server_tree.read(cx).selected_target(cx) {
            let path = match &target.node {
                Node::Server => String::new(),
                Node::Databases => "Databases".into(),
                Node::Database { db } => db.clone(),
                Node::Schema { db, schema } => format!("{db} › {schema}"),
                Node::Folder { db, schema, folder } => {
                    format!("{db} › {schema} › {}", folder.label())
                }
                Node::Object {
                    db,
                    schema,
                    folder,
                    name,
                    table,
                } => match table.is_empty() {
                    true => format!("{db} › {schema} › {} {name}", folder.singular()),
                    false => format!("{db} › {schema} › {} {name} on {table}", folder.singular()),
                },
                other => format!("{other:?}"),
            };
            lines.push(format!(
                "Selected in the Servers panel: server \"{}\" ({}){}",
                name_of(&self.registry, &target.server, cx),
                target.server_type,
                match path.is_empty() {
                    true => String::new(),
                    false => format!(" › {path}"),
                }
            ));
        }
        if let Some(query) = self.work_area().read(cx).current::<QueryWindow>() {
            lines.extend(query.read(cx).ai_context(cx));
        }
        lines
    }

    /// Without a provider, opens the settings that choose one.
    fn toggle_ai_panel(&mut self, _: &ToggleAiPanel, window: &mut Window, cx: &mut Context<Self>) {
        match ai_place(cx) {
            None => options_dialog::open(options::AI_ASSISTANT, window, cx),
            Some(AiPlace::Left) => self.toggle(SidePanel::Ai, window, cx),
            Some(AiPlace::Right) => {
                if self.ai_shown {
                    self.keep_focus(window, cx);
                }
                self.ai_shown = !self.ai_shown;
                cx.notify();
            }
        }
    }

    /// An open AI Assist panel stays open on the side Settings moved it to.
    fn follow_ai_side(&mut self, cx: &mut Context<Self>) {
        match ai_place(cx) {
            Some(AiPlace::Left) if self.ai_shown => {
                self.ai_shown = false;
                self.side = Some(SidePanel::Ai);
            }
            Some(AiPlace::Right) if self.side == Some(SidePanel::Ai) => {
                self.side = None;
                self.ai_shown = true;
            }
            _ => return,
        }
        cx.notify();
    }

    /// The AI Assist panel under its title, on the right.
    fn render_ai_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .size_full()
            .border_l_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .flex_none()
                    .h(px(40.))
                    .pl_3()
                    .pr_1()
                    .gap_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(theme.muted)
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().flex_1().child("AI Assist"))
                    .child(
                        Button::new("close-ai-panel")
                            .ghost()
                            .icon(AppIcon::X)
                            .tooltip("Close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ai_shown = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.ai.clone()))
    }

    /// The right edge's tab, as the left edge has its panels'.
    fn render_right_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .w(px(68.))
            .flex_none()
            .h_full()
            .py_1()
            .gap_1()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .child(
                side_tab(
                    "ai-assist-tab",
                    "AI Assist",
                    panel_key(SidePanel::Ai, cx),
                    AppIcon::Sparkles,
                    self.ai_shown,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ai_shown = !this.ai_shown;
                    cx.notify();
                })),
            )
    }

    /// Clicking the open panel's tab hides it, as in Aqua Data Studio.
    fn toggle(&mut self, panel: SidePanel, window: &mut Window, cx: &mut Context<Self>) {
        let hidden = self.side;
        self.side = if self.side == Some(panel) {
            None
        } else {
            Some(panel)
        };
        self.last_side = panel;
        if hidden.is_some() {
            self.keep_focus(window, cx);
        }
        cx.notify();
    }

    fn toggle_all_panels(
        &mut self,
        _: &ToggleAllPanels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.side = match self.side {
            Some(_) => {
                self.keep_focus(window, cx);
                None
            }
            None => Some(self.last_side),
        };
        cx.notify();
    }

    /// Keys go only where the focus is: from a panel about to hide, it moves
    /// to the document.
    fn keep_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let area = self.work_area();
        if !area.read(cx).contains_focus(window, cx) {
            window.focus(&self.focus, cx);
            area.update(cx, |area, cx| area.focus(window, cx));
        }
    }

    fn restore_panel_layout(
        &mut self,
        _: &RestorePanelLayout,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.side = Some(SidePanel::Servers);
        self.last_side = SidePanel::Servers;
        cx.notify();
    }

    fn register_server(&mut self, _: &RegisterServer, window: &mut Window, cx: &mut Context<Self>) {
        let group = self.server_tree.read(cx).group_for_new_server(cx);
        register_dialog::open(self.registry.clone(), Opening::Register(group), window, cx);
    }

    fn server_properties(
        &mut self,
        _: &ServerProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.server_tree.read(cx).selected_server(cx) {
            Some(name) => {
                register_dialog::open(self.registry.clone(), Opening::Edit(name), window, cx)
            }
            None => window.push_notification(
                Notification::info("Select a server in the Servers panel first."),
                cx,
            ),
        }
    }

    fn disconnect(&mut self, _: &Disconnect, window: &mut Window, cx: &mut Context<Self>) {
        let tree = self.server_tree.clone();
        match tree.read(cx).selected_server(cx) {
            Some(server) => tree.update(cx, |tree, cx| tree.disconnect(&server, cx)),
            None => window.push_notification(
                Notification::info("Select a server in the Servers panel first."),
                cx,
            ),
        }
    }

    /// The selected node's server, else a note to select one.
    fn server_or_note(&self, window: &mut Window, cx: &mut App) -> Option<ServerId> {
        let name = self.server_tree.read(cx).selected_server(cx);
        if name.is_none() {
            window.push_notification(
                Notification::info("Select a server in the Servers panel first."),
                cx,
            );
        }
        name
    }

    fn connect(&mut self, _: &Connect, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = self.server_or_note(window, cx) {
            self.server_tree
                .update(cx, |panel, cx| panel.connect(&name, window, cx));
        }
    }

    fn reconnect(&mut self, _: &Reconnect, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = self.server_or_note(window, cx) {
            self.server_tree
                .update(cx, |panel, cx| panel.reconnect(&name, window, cx));
        }
    }

    /// Query › Reconnect All Windows and Disconnect All Windows: every Query
    /// Analyzer of this window.
    fn disconnect_queries(&mut self, reconnect: bool, window: &mut Window, cx: &mut Context<Self>) {
        let queries: Vec<Entity<QueryWindow>> = self
            .areas
            .iter()
            .flat_map(|area| area.view.read(cx).all::<QueryWindow>())
            .collect();
        for query in queries {
            query.update(cx, |query, cx| query.disconnect(reconnect, window, cx));
        }
    }

    fn register_server_clone(
        &mut self,
        _: &RegisterServerClone,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(name) = self.server_or_note(window, cx) {
            register_dialog::open(self.registry.clone(), Opening::Clone(name), window, cx);
        }
    }

    /// Only with the server itself selected: Delete on its objects must not
    /// unregister it.
    fn unregister_server(
        &mut self,
        _: &UnregisterServer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Target {
            server,
            node: Node::Server,
            ..
        }) = self.server_tree.read(cx).selected_target(cx)
        else {
            return window.push_notification(
                Notification::info(
                    "Select the server itself in the Servers panel to unregister it.",
                ),
                cx,
            );
        };
        let registry = self.registry.clone();
        let server = name_of(&registry, &server, cx);
        let question = format!("Are you sure you want to unregister the server {server}?");
        Message::question("Unregister Server", question).ask(
            window,
            cx,
            move |answer, window, cx| {
                if answer != Some(0) {
                    return;
                }
                let removed = registry.update(cx, |registry, cx| {
                    let removed = registry.remove(&server);
                    cx.notify();
                    removed
                });
                if let Err(err) = removed {
                    window.push_notification(Notification::error(err).autohide(false), cx);
                }
            },
        );
    }

    /// In the selected group, or the selected server's.
    fn new_server_group(
        &mut self,
        _: &NewServerGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let parent = self.server_tree.read(cx).group_for_new_server(cx);
        let registry = self.registry.clone();
        name_dialog::open(
            "New Server Group",
            "Name:",
            "",
            window,
            cx,
            move |name, _, cx| {
                registry.update(cx, |registry, cx| {
                    let created = registry.create_group(&parent, &name);
                    cx.notify();
                    created
                })
            },
        );
    }

    fn rename_server_group(
        &mut self,
        _: &RenameServerGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self
            .server_tree
            .read(cx)
            .selected_group(cx)
            .filter(|g| !g.is_empty())
        else {
            return;
        };
        let name = group.rsplit('/').next().unwrap_or(&group).to_owned();
        let registry = self.registry.clone();
        name_dialog::open(
            "Rename Server Group",
            "Name:",
            &name,
            window,
            cx,
            move |name, _, cx| {
                registry.update(cx, |registry, cx| {
                    let renamed = registry.rename_group(&group, &name);
                    cx.notify();
                    renamed
                })
            },
        );
    }

    /// Only an empty group: its servers are moved out or unregistered first.
    fn delete_server_group(
        &mut self,
        _: &DeleteServerGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self
            .server_tree
            .read(cx)
            .selected_group(cx)
            .filter(|g| !g.is_empty())
        else {
            return;
        };
        let registry = self.registry.clone();
        let question = format!("Are you sure you want to delete the server group {group}?");
        Message::question("Delete Server Group", question).ask(
            window,
            cx,
            move |answer, window, cx| {
                if answer != Some(0) {
                    return;
                }
                let deleted = registry.update(cx, |registry, cx| {
                    let deleted = registry.delete_group(&group);
                    cx.notify();
                    deleted
                });
                if let Err(err) = deleted {
                    Message::error("Delete Server Group", err).show(window, cx);
                }
            },
        );
    }

    fn move_to_server_group(
        &mut self,
        _: &MoveToServerGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(server) = self.server_tree.read(cx).selected_server(cx) else {
            return;
        };
        let registry = self.registry.read(cx);
        let current = registry
            .get(&server)
            .map(|reg| reg.group.clone())
            .unwrap_or_default();
        let groups: Vec<SharedString> = registry.groups().iter().map(|g| g.into()).collect();
        let pick = Pick {
            title: "Move to Server Group",
            none: Some("(None)"),
            current,
        };
        let registry = self.registry.clone();
        pick_dialog::open(
            pick,
            async move { Ok(groups) },
            window,
            cx,
            move |group, window, cx| {
                let moved = registry.update(cx, |registry, cx| {
                    let name = registry.get(&server).map(|reg| reg.name.clone());
                    let moved = registry.move_server(&name.unwrap_or_default(), &group);
                    cx.notify();
                    moved
                });
                if let Err(err) = moved {
                    Message::error("Move to Server Group", err).show(window, cx);
                }
            },
        );
    }

    fn server_support_information(
        &mut self,
        _: &ServerSupportInformation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self.server_or_note(window, cx) else {
            return;
        };
        let Some(reg) = self.registry.read(cx).get(&name).cloned() else {
            return;
        };
        let sql = crate::servers::dialect(&reg.server_type).map(Dialect::version);
        let done = self
            .servers
            .update(cx, |servers, _| servers.server_info(&name, sql));
        let driver_class = reg
            .jdbc_url()
            .and_then(|url| wds_jdbc::drivers::for_url(&url))
            .map(|spec| spec.class.to_owned())
            .unwrap_or_default();
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| {
                    let (info, description) = match result {
                        Ok(found) => found,
                        Err(err) => {
                            return Message::error("Server Information", err).show(window, cx);
                        }
                    };
                    let mut lines = vec![
                        ("Registered Server Name", reg.name),
                        ("Registered Server Type", reg.server_type),
                        ("Server Product Name", info.product_name),
                        ("Server Product Version", info.product_version),
                        (
                            "Server Product Major Version",
                            info.major_version.to_string(),
                        ),
                        (
                            "Server Product Minor Version",
                            info.minor_version.to_string(),
                        ),
                        ("Driver Name", info.driver_name),
                        ("Driver Version", info.driver_version),
                        ("Driver Class", driver_class),
                    ];
                    if let Some(description) = description {
                        lines.push(("Server Description", description));
                    }
                    server_info::open(lines, window, cx);
                });
            })
            .detach();
    }

    fn pending(&mut self, action: &Pending, window: &mut Window, cx: &mut Context<Self>) {
        action.notify(window, cx);
    }

    fn keyboard_shortcuts(
        &mut self,
        _: &KeyboardShortcuts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| crate::shortcuts::ShortcutsView::new(window, cx));
        self.open_document(view, window, cx);
    }

    fn about(&mut self, _: &About, window: &mut Window, cx: &mut Context<Self>) {
        crate::about_dialog::open(window, cx);
    }

    fn render_side_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ai_left = ai_place(cx) == Some(AiPlace::Left);
        let theme = cx.theme();
        v_flex()
            .w(px(68.))
            // Not squeezed when the panel beside it opens.
            .flex_none()
            .h_full()
            .py_1()
            .gap_1()
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .children(
                SIDE_TABS
                    .into_iter()
                    .filter(|(panel, ..)| *panel != SidePanel::Ai || ai_left)
                    .map(|(panel, label, icon)| {
                        let key = panel_key(panel, cx);
                        side_tab(label, label, key, icon, self.side == Some(panel), cx).on_click(
                            cx.listener(move |this, _, window, cx| this.toggle(panel, window, cx)),
                        )
                    }),
            )
    }

    /// The panel under its title; closing it gives its room to the work area.
    fn render_side_panel(&self, panel: SidePanel, cx: &mut Context<Self>) -> impl IntoElement {
        let (_, title, _) = SIDE_TABS
            .into_iter()
            .find(|(side, ..)| *side == panel)
            .expect("every panel has a tab");
        let content = match panel {
            SidePanel::Servers => self.server_tree.clone().into_any_element(),
            SidePanel::Files => self.files.clone().into_any_element(),
            SidePanel::Projects => placeholder_panel("Projects are not available yet.", cx),
            SidePanel::Ai => self.ai.clone().into_any_element(),
        };
        let theme = cx.theme();
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(40.))
                    .pl_3()
                    .pr_1()
                    .gap_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(theme.muted)
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().flex_1().child(title))
                    .child(
                        Button::new("close-panel")
                            .ghost()
                            .icon(AppIcon::X)
                            .tooltip("Close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.side = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(div().flex_1().min_h_0().child(content))
    }

    /// (server, database, schema)
    fn selected_schema(&self, cx: &App) -> Option<(ServerId, String, String)> {
        match self.server_tree.read(cx).selected_target(cx)? {
            Target {
                server,
                node: Node::Schema { db, schema },
                ..
            } => Some((server, db, schema)),
            _ => None,
        }
    }

    /// Reads the dropdowns' choices, then opens the form.
    fn create_database(&mut self, _: &CreateDatabase, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let Some(reg) = self.registry.read(cx).get(&target.server).cloned() else {
            return;
        };
        let Some(dialect) = target.dialect() else {
            return;
        };
        let queries = dialect.forms().database_lists();
        let done = self.servers.update(cx, |servers, _| {
            servers.query_all(&reg.id, &reg.database, queries)
        });
        let servers = self.servers.downgrade();
        let work_area = self.work_area().downgrade();
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| {
                    let rows = match result {
                        Ok(rows) => rows,
                        Err(err) => {
                            return Message::error("Create: Database", err).show(window, cx);
                        }
                    };
                    let form = cx.new(|cx| {
                        DatabaseForm::new(servers, dialect, reg.id, reg.database, rows, window, cx)
                    });
                    let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
                });
            })
            .detach();
    }

    /// Reads the settings from the registered database, then opens the
    /// form; its statements run in another than the one altered.
    fn alter_database(&mut self, _: &AlterDatabase, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let Some(dialect) = target.dialect() else {
            return;
        };
        let (server, Node::Database { db }) = (target.server, target.node) else {
            return;
        };
        let Some(reg) = self.registry.read(cx).get(&server).cloned() else {
            return;
        };
        let forms = dialect.forms();
        let reads = forms.database_setting_reads(&db);
        let run_in = forms.other_database(&reg.database, &db);
        let done = self.servers.update(cx, |servers, _| {
            servers.query_all(&server, &reg.database, reads)
        });
        let servers = self.servers.downgrade();
        let work_area = self.work_area().downgrade();
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| {
                    let rows = match result {
                        Ok(rows) => rows,
                        Err(err) => return Message::error("Alter Database", err).show(window, cx),
                    };
                    let form = cx.new(|cx| {
                        AlterDatabaseForm::new(
                            servers, dialect, server, db, run_in, rows, window, cx,
                        )
                    });
                    let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
                });
            })
            .detach();
    }

    fn database_properties(
        &mut self,
        _: &DatabaseProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let Some(dialect) = target.dialect() else {
            return;
        };
        let (server, Node::Database { db }) = (target.server, target.node) else {
            return;
        };
        let Some(reg) = self.registry.read(cx).get(&server).cloned() else {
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
        let (shared, own) = self.servers.update(cx, |servers, _| {
            let shared = servers.query_all(&server, &properties.run_in, shared);
            let own = (!own.is_empty()).then(|| servers.query_all(&server, &db, own));
            (shared, own)
        });
        let work_area = self.work_area().downgrade();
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
                    let rows = database_properties::in_page_order(pages.len(), &local, shared, own);
                    let view = cx.new(|cx| {
                        database_properties::DatabaseProperties::new(server, db, pages, rows, cx)
                    });
                    let _ = work_area.update(cx, |area, cx| area.open(view, window, cx));
                });
            })
            .detach();
    }

    /// A database's task, on the database selected in the tree, or the
    /// schema where the dialect's tasks are a schema's; Restore and Attach
    /// also on the folder listing them.
    fn database_task(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        task: fn(db_admin::Place, &mut Window, &mut App),
        on_folder: bool,
    ) {
        let target = self.server_tree.read(cx).selected_target(cx);
        let schemas = target
            .as_ref()
            .and_then(|t| t.dialect())
            .and_then(|d| d.admin())
            .is_some_and(|admin| admin.exports());
        let place = match target.as_ref().map(|t| &t.node) {
            Some(Node::Database { db }) if !schemas => Some((db.clone(), db.clone())),
            Some(Node::Databases) if on_folder && !schemas => Some((String::new(), String::new())),
            Some(Node::Schema { db, schema }) if schemas => Some((schema.clone(), db.clone())),
            Some(Node::Folder {
                db,
                folder: wds_catalog::Folder::Schemas,
                ..
            }) if on_folder && schemas => Some((String::new(), db.clone())),
            _ => None,
        };
        let (Some(target), Some((database, db))) = (target, place) else {
            let text = match schemas {
                true => "Select a schema in the Servers panel first.",
                false => "Select a database in the Servers panel first.",
            };
            return window.push_notification(Notification::info(text), cx);
        };
        let Some(dialect) = target.dialect().filter(|d| d.admin().is_some()) else {
            return;
        };
        let Some(registered) = self.registry.read(cx).get(&target.server).cloned() else {
            return;
        };
        let other = dialect
            .forms()
            .other_database(&registered.database, &database);
        // A schema's tasks run in its database.
        let own = if database.is_empty() || schemas {
            &other
        } else {
            &database
        };
        let regs = self.servers.update(cx, |servers, _| {
            (
                servers.registration_for(&target.server, &other),
                servers.registration_for(&target.server, own),
            )
        });
        let (Some(reg), Some(own)) = regs else {
            let text = format!(
                "Not connected to {}; expand it in the Servers panel first.",
                name_of(&self.registry, &target.server, cx)
            );
            return window.push_notification(Notification::info(text), cx);
        };
        let place = db_admin::Place {
            server: target.server,
            database,
            db,
            dialect,
            reg,
            own,
            workspace: cx.weak_entity(),
            servers: self.servers.downgrade(),
        };
        task(place, window, cx);
    }

    fn drop_database(&mut self, _: &DropDatabase, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let Some(dialect) = target.dialect() else {
            return;
        };
        let (server, Node::Database { db }) = (target.server, target.node) else {
            return;
        };
        let Some(reg) = self.registry.read(cx).get(&server).cloned() else {
            return;
        };
        let connect_to = dialect.forms().other_database(&reg.database, &db);
        let servers = self.servers.downgrade();
        let mut question = format!("Are you sure you want to DROP the database {db}?");
        if dialect == Dialect::SqlServer && target.state.as_deref() == Some("Offline") {
            question.push_str(
                "\n\nIt is offline: SQL Server keeps the files of an offline database it drops. Bring it online first to delete them too.",
            );
        }
        Message::question("Drop Database", question).ask(window, cx, move |answer, window, cx| {
            if answer != Some(0) {
                return;
            }
            let quote = cx.global::<Options>().quote(dialect);
            let Ok(closed) = servers.update(cx, |servers, _| servers.close_database(&server, &db))
            else {
                return;
            };
            window
                .spawn(cx, async move |cx| {
                    closed.await;
                    let sql = dialect.forms().drop_database(&db, quote);
                    let Ok(done) = cx.update(|_, cx| {
                        servers.update(cx, |servers, _| servers.execute(&server, &connect_to, sql))
                    }) else {
                        return;
                    };
                    let Ok(done) = done else {
                        return;
                    };
                    let result = done.await;
                    let _ = cx.update(|window, cx| match result {
                        Ok(()) => {
                            let _ = servers.update(cx, |servers, cx| {
                                servers.reload(&server, &Node::Databases, cx)
                            });
                        }
                        Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                    });
                })
                .detach();
        });
    }

    /// In the selected node's schema; reads the schemas first.
    fn create_view(&mut self, _: &CreateView, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let (Some(db), Some(schema)) = (target.node.database(), target.node.schema()) else {
            return;
        };
        let materialized = matches!(
            target.node,
            Node::Folder {
                folder: Folder::MaterializedViews,
                ..
            }
        );
        let Some(dialect) = target.dialect() else {
            return;
        };
        let (server, db, schema) = (target.server, db.to_owned(), schema.to_owned());
        let queries = dialect.forms().table_lists(&schema)[..1].to_vec();
        let done = self
            .servers
            .update(cx, |servers, _| servers.query_all(&server, &db, queries));
        let servers = self.servers.downgrade();
        let work_area = self.work_area().downgrade();
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| {
                    let rows = match result {
                        Ok(rows) => rows,
                        Err(err) => return Message::error("Create View", err).show(window, cx),
                    };
                    let schemas = rows[0]
                        .iter()
                        .map(|row| row.first().cloned().flatten().unwrap_or_default().into())
                        .collect();
                    let form = cx.new(|cx| {
                        ViewForm::create(
                            servers,
                            dialect,
                            server,
                            db,
                            &schema,
                            schemas,
                            materialized,
                            window,
                            cx,
                        )
                    });
                    let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
                });
            })
            .detach();
    }

    /// The selected view.
    fn selected_view(&self, cx: &App) -> Option<SelectedView> {
        let target = self.server_tree.read(cx).selected_target(cx)?;
        let dialect = target.dialect()?;
        match target.node {
            Node::Object {
                db,
                schema,
                folder: folder @ (Folder::Views | Folder::MaterializedViews | Folder::SystemViews),
                name,
                ..
            } => Some(SelectedView {
                server: target.server,
                db,
                schema,
                name,
                materialized: folder == Folder::MaterializedViews,
                dialect,
            }),
            _ => None,
        }
    }

    fn alter_view(&mut self, _: &AlterView, window: &mut Window, cx: &mut Context<Self>) {
        self.open_view(false, window, cx);
    }

    fn view_properties(&mut self, _: &ViewProperties, window: &mut Window, cx: &mut Context<Self>) {
        self.open_view(true, window, cx);
    }

    fn open_view(&mut self, read_only: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.selected_view(cx) {
            let SelectedView {
                server,
                db,
                schema,
                name,
                ..
            } = view;
            self.open_view_form(server, db, schema, name, read_only, window, cx);
        }
    }

    /// Reads the view, its grants and the roles, then opens the form;
    /// `read_only` also reads what depends on it and what it depends on.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open_view_form(
        &mut self,
        server: ServerId,
        db: String,
        schema: String,
        name: String,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialect) = crate::servers::dialect(
            self.servers
                .read(cx)
                .server_type(&server)
                .unwrap_or_default(),
        ) else {
            return;
        };
        let forms = dialect.forms();
        let mut queries = forms.view_reads(&schema, &name);
        let reads = queries.len();
        queries.push(forms.table_lists(&schema).swap_remove(2));
        if read_only {
            let catalog = dialect.catalog();
            let params = vec![schema.clone(), name.clone()];
            queries.push((catalog.referenced_by(), params.clone()));
            queries.push((catalog.depends_on(), params));
        }
        let title = if read_only {
            "View Properties"
        } else {
            "Alter View"
        };
        let done = self
            .servers
            .update(cx, |servers, _| servers.query_all(&server, &db, queries));
        let quote = cx.global::<Options>().quote(dialect);
        let servers = self.servers.downgrade();
        let work_area = self.work_area().downgrade();
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| {
                    let rows = match result {
                        Ok(rows) => rows,
                        Err(err) => return Message::error(title, err).show(window, cx),
                    };
                    let def = forms.view_def(&schema, &name, &rows[..reads], quote);
                    let Some(def) = def else {
                        let text = format!("The view {schema}.{name} no longer exists.");
                        return Message::error(title, text).show(window, cx);
                    };
                    let text = |row: &wds_catalog::Row, ix: usize| {
                        row.get(ix).cloned().flatten().unwrap_or_default()
                    };
                    let roles = rows[reads]
                        .iter()
                        .map(|row| (text(row, 0).into(), text(row, 1) == "1"))
                        .collect();
                    let form = cx.new(|cx| {
                        let form = ViewForm::alter(
                            servers, dialect, server, db, def, roles, read_only, window, cx,
                        );
                        match rows.get(reads + 1..reads + 3) {
                            Some([referenced_by, depends_on]) if read_only => {
                                form.with_dependencies(referenced_by, depends_on)
                            }
                            _ => form,
                        }
                    });
                    let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
                });
            })
            .detach();
    }

    fn drop_view(&mut self, _: &DropView, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SelectedView {
            server,
            db,
            schema,
            name,
            materialized,
            dialect,
        }) = self.selected_view(cx)
        else {
            return;
        };
        let servers = self.servers.downgrade();
        let (title, kind) = if materialized {
            ("Drop Materialized View", "materialized view")
        } else {
            ("Drop View", "view")
        };
        let question = format!("Are you sure you want to DROP the {kind} {schema}.{name}?");
        Message::question(title, question).ask(window, cx, move |answer, window, cx| {
            if answer != Some(0) {
                return;
            }
            let quote = cx.global::<Options>().quote(dialect);
            let sql = dialect
                .forms()
                .drop_view(&schema, &name, materialized, quote);
            let Ok(done) = servers.update(cx, |servers, _| servers.execute(&server, &db, sql))
            else {
                return;
            };
            window
                .spawn(cx, async move |cx| {
                    let result = done.await;
                    let _ = cx.update(|window, cx| match result {
                        Ok(()) => {
                            let _ = servers.update(cx, |servers, cx| {
                                servers.reload_matching(
                                    &server,
                                    move |node| view_form::lists_views(node, &db),
                                    cx,
                                )
                            });
                        }
                        Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                    });
                })
                .detach();
        });
    }

    fn selected_datatype(&self, cx: &App) -> Option<DatatypeTarget> {
        DatatypeTarget::of(self.server_tree.read(cx).selected_target(cx)?)
    }

    fn create_datatype(&mut self, _: &CreateDatatype, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_datatype(cx) {
            let servers = self.servers.clone();
            datatype_form::create(target, servers, &self.work_area(), window, cx);
        }
    }

    fn alter_datatype(&mut self, _: &AlterDatatype, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_datatype(cx) {
            let servers = self.servers.clone();
            datatype_form::alter(target, servers, &self.work_area(), window, cx);
        }
    }

    fn datatype_properties(
        &mut self,
        _: &DatatypeProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_datatype(cx) {
            let servers = self.servers.clone();
            datatype_form::properties(target, servers, &self.work_area(), window, cx);
        }
    }

    fn drop_datatype(&mut self, _: &DropDatatype, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_datatype(cx) {
            datatype_form::drop(target, self.servers.downgrade(), window, cx);
        }
    }

    fn selected_domain(&self, cx: &App) -> Option<DomainTarget> {
        DomainTarget::of(self.server_tree.read(cx).selected_target(cx)?)
    }

    fn create_domain(&mut self, _: &CreateDomain, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_domain(cx) {
            let servers = self.servers.clone();
            domain_form::create(target, servers, &self.work_area(), window, cx);
        }
    }

    fn alter_domain(&mut self, _: &AlterDomain, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_domain(cx) {
            let servers = self.servers.clone();
            domain_form::alter(target, servers, &self.work_area(), window, cx);
        }
    }

    fn domain_properties(
        &mut self,
        _: &DomainProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_domain(cx) {
            let servers = self.servers.clone();
            domain_form::properties(target, servers, &self.work_area(), window, cx);
        }
    }

    fn drop_domain(&mut self, _: &DropDomain, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_domain(cx) {
            domain_form::drop(target, self.servers.downgrade(), window, cx);
        }
    }

    fn selected_sequence(&self, cx: &App) -> Option<SequenceTarget> {
        SequenceTarget::of(self.server_tree.read(cx).selected_target(cx)?)
    }

    fn create_sequence(&mut self, _: &CreateSequence, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_sequence(cx) {
            let servers = self.servers.clone();
            sequence_form::create(target, servers, &self.work_area(), window, cx);
        }
    }

    fn alter_sequence(&mut self, _: &AlterSequence, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_sequence(cx) {
            let servers = self.servers.clone();
            sequence_form::alter(target, servers, &self.work_area(), window, cx);
        }
    }

    fn sequence_properties(
        &mut self,
        _: &SequenceProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_sequence(cx) {
            let servers = self.servers.clone();
            sequence_form::properties(target, servers, &self.work_area(), window, cx);
        }
    }

    fn drop_sequence(&mut self, _: &DropSequence, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_sequence(cx) {
            sequence_form::drop(target, self.servers.downgrade(), window, cx);
        }
    }

    /// The selected tablespace or Tablespaces folder, worked on in the
    /// registered database.
    fn selected_tablespace(&self, cx: &App) -> Option<TablespaceTarget> {
        let target = self.server_tree.read(cx).selected_target(cx)?;
        let dialect = target
            .dialect()
            .filter(|d| d.forms().has_tablespace_form())?;
        let name = match &target.node {
            Node::Tablespace { name } => Some(name.clone()),
            Node::Tablespaces => None,
            _ => return None,
        };
        let db = self.registry.read(cx).get(&target.server)?.database.clone();
        Some(TablespaceTarget {
            server: target.server,
            dialect,
            db,
            name,
        })
    }

    fn create_tablespace(
        &mut self,
        _: &CreateTablespace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self
            .selected_tablespace(cx)
            .map(|t| TablespaceTarget { name: None, ..t })
        {
            let servers = self.servers.clone();
            tablespace_form::open(target, servers, &self.work_area(), false, window, cx);
        }
    }

    fn alter_tablespace(
        &mut self,
        _: &AlterTablespace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_tablespace(cx).filter(|t| t.name.is_some()) {
            let servers = self.servers.clone();
            tablespace_form::open(target, servers, &self.work_area(), false, window, cx);
        }
    }

    fn tablespace_properties(
        &mut self,
        _: &TablespaceProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_tablespace(cx).filter(|t| t.name.is_some()) {
            let servers = self.servers.clone();
            tablespace_form::open(target, servers, &self.work_area(), true, window, cx);
        }
    }

    fn drop_tablespace(&mut self, _: &DropTablespace, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_tablespace(cx) {
            tablespace_form::drop(target, self.servers.downgrade(), window, cx);
        }
    }

    fn selected_bound(&self, cx: &App) -> Option<BoundTarget> {
        BoundTarget::of(self.server_tree.read(cx).selected_target(cx)?)
    }

    fn create_bound(&mut self, _: &CreateBound, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_bound(cx) {
            let servers = self.servers.clone();
            bound_form::create(target, servers, &self.work_area(), window, cx);
        }
    }

    fn alter_bound(&mut self, _: &AlterBound, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_bound(cx) {
            let servers = self.servers.clone();
            bound_form::alter(target, servers, &self.work_area(), window, cx);
        }
    }

    fn bound_properties(
        &mut self,
        _: &BoundProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_bound(cx) {
            let servers = self.servers.clone();
            bound_form::properties(target, servers, &self.work_area(), window, cx);
        }
    }

    fn drop_bound(&mut self, _: &DropBound, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_bound(cx) {
            bound_form::drop(target, self.servers.downgrade(), window, cx);
        }
    }

    /// The selected object, or folder, that a form of fields makes; a
    /// server's folders work in the registered database.
    fn selected_fields(&self, cx: &App) -> Option<FieldsTarget> {
        let target = self.server_tree.read(cx).selected_target(cx)?;
        let dialect = target.dialect()?;
        let (db, schema, folder, name) = match target.node {
            Node::Object {
                db,
                schema,
                folder,
                name,
                ..
            } => (db, schema, folder, Some(name)),
            Node::Folder { db, schema, folder } => (db, schema, folder, None),
            Node::Tablespace { name } => (
                String::new(),
                String::new(),
                Folder::Tablespaces,
                Some(name),
            ),
            Node::Tablespaces => (String::new(), String::new(), Folder::Tablespaces, None),
            _ => return None,
        };
        if dialect.forms().fields(folder).is_empty() {
            return None;
        }
        let db = if db.is_empty() {
            self.registry.read(cx).get(&target.server)?.database.clone()
        } else {
            db
        };
        Some(FieldsTarget {
            server: target.server,
            dialect,
            db,
            folder,
            schema,
            name,
        })
    }

    fn drop_with_fields(
        &mut self,
        _: &DropWithFields,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_fields(cx).filter(|t| t.name.is_some()) {
            fields_form::drop(target, self.servers.downgrade(), window, cx);
        }
    }

    fn create_with_fields(
        &mut self,
        _: &CreateWithFields,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_fields(cx) {
            let target = FieldsTarget {
                name: None,
                ..target
            };
            let servers = self.servers.clone();
            fields_form::open(target, servers, &self.work_area(), false, window, cx);
        }
    }

    fn alter_with_fields(
        &mut self,
        _: &AlterWithFields,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_fields(cx).filter(|t| t.name.is_some()) {
            let servers = self.servers.clone();
            fields_form::open(target, servers, &self.work_area(), false, window, cx);
        }
    }

    fn fields_properties(
        &mut self,
        _: &FieldsProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_fields(cx).filter(|t| t.name.is_some()) {
            let servers = self.servers.clone();
            fields_form::open(target, servers, &self.work_area(), true, window, cx);
        }
    }

    fn selected_event(&self, cx: &App) -> Option<EventTarget> {
        EventTarget::of(self.server_tree.read(cx).selected_target(cx)?)
    }

    fn create_event(&mut self, _: &CreateEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_event(cx) {
            let servers = self.servers.clone();
            event_form::create(target, servers, &self.work_area(), window, cx);
        }
    }

    fn alter_event(&mut self, _: &AlterEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_event(cx) {
            let servers = self.servers.clone();
            event_form::alter(target, servers, &self.work_area(), window, cx);
        }
    }

    fn event_properties(
        &mut self,
        _: &EventProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_event(cx) {
            let servers = self.servers.clone();
            event_form::properties(target, servers, &self.work_area(), window, cx);
        }
    }

    fn drop_event(&mut self, _: &DropEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_event(cx) {
            event_form::drop(target, self.servers.downgrade(), window, cx);
        }
    }

    fn selected_synonym(&self, cx: &App) -> Option<SynonymTarget> {
        SynonymTarget::of(self.server_tree.read(cx).selected_target(cx)?)
    }

    fn create_synonym(&mut self, _: &CreateSynonym, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_synonym(cx) {
            let servers = self.servers.clone();
            synonym_form::create(target, servers, &self.work_area(), window, cx);
        }
    }

    fn alter_synonym(&mut self, _: &AlterSynonym, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_synonym(cx) {
            let servers = self.servers.clone();
            synonym_form::alter(target, servers, &self.work_area(), window, cx);
        }
    }

    fn synonym_properties(
        &mut self,
        _: &SynonymProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_synonym(cx) {
            let servers = self.servers.clone();
            synonym_form::properties(target, servers, &self.work_area(), window, cx);
        }
    }

    fn drop_synonym(&mut self, _: &DropSynonym, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_synonym(cx) {
            synonym_form::drop(target, self.servers.downgrade(), window, cx);
        }
    }

    fn selected_operator(&self, cx: &App) -> Option<OperatorTarget> {
        OperatorTarget::of(self.server_tree.read(cx).selected_target(cx)?)
    }

    fn create_operator(&mut self, _: &CreateOperator, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_operator(cx) {
            let servers = self.servers.clone();
            operator_form::create(target, servers, &self.work_area(), window, cx);
        }
    }

    fn alter_operator(&mut self, _: &AlterOperator, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_operator(cx) {
            let servers = self.servers.clone();
            operator_form::alter(target, servers, &self.work_area(), window, cx);
        }
    }

    fn operator_properties(
        &mut self,
        _: &OperatorProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_operator(cx) {
            let servers = self.servers.clone();
            operator_form::properties(target, servers, &self.work_area(), window, cx);
        }
    }

    fn drop_operator(&mut self, _: &DropOperator, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_operator(cx) {
            operator_form::drop(target, self.servers.clone(), window, cx);
        }
    }

    fn selected_aggregate(&self, cx: &App) -> Option<AggregateTarget> {
        AggregateTarget::of(self.server_tree.read(cx).selected_target(cx)?)
    }

    fn create_aggregate(
        &mut self,
        _: &CreateAggregate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_aggregate(cx) {
            let servers = self.servers.clone();
            aggregate_form::create(target, servers, &self.work_area(), window, cx);
        }
    }

    fn alter_aggregate(&mut self, _: &AlterAggregate, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_aggregate(cx) {
            let servers = self.servers.clone();
            aggregate_form::alter(target, servers, &self.work_area(), window, cx);
        }
    }

    fn aggregate_properties(
        &mut self,
        _: &AggregateProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_aggregate(cx) {
            let servers = self.servers.clone();
            aggregate_form::properties(target, servers, &self.work_area(), window, cx);
        }
    }

    fn drop_aggregate(&mut self, _: &DropAggregate, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_aggregate(cx) {
            aggregate_form::drop(target, self.servers.clone(), window, cx);
        }
    }

    fn selected_routine(&self, cx: &App) -> Option<RoutineTarget> {
        RoutineTarget::of(self.server_tree.read(cx).selected_target(cx)?)
    }

    fn create_routine(&mut self, _: &CreateRoutine, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_routine(cx) {
            let servers = self.servers.clone();
            routine_form::create(target, servers, &self.work_area(), window, cx);
        }
    }

    fn alter_routine(&mut self, _: &AlterRoutine, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_routine(cx) {
            let servers = self.servers.clone();
            routine_form::alter(target, servers, &self.work_area(), window, cx);
        }
    }

    fn routine_properties(
        &mut self,
        _: &RoutineProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_routine(cx) {
            let servers = self.servers.clone();
            routine_form::properties(target, servers, &self.work_area(), window, cx);
        }
    }

    fn debug_procedure(&mut self, _: &DebugProcedure, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.server_tree.read(cx).selected_target(cx);
        if let Some(target) = selected.and_then(crate::debugger_window::DebugTarget::of) {
            let servers = self.servers.clone();
            crate::debugger_window::open(target, servers, &self.work_area(), window, cx);
        }
    }

    fn drop_routine(&mut self, _: &DropRoutine, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_routine(cx) {
            routine_form::drop(target, self.servers.downgrade(), window, cx);
        }
    }

    fn create_schema(&mut self, _: &CreateSchema, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let Some(db) = target.node.database().map(str::to_owned) else {
            return;
        };
        let Some(dialect) = target.dialect() else {
            return;
        };
        let servers = self.servers.downgrade();
        let form = cx.new(|cx| {
            schema_forms::CreateForm::new(servers, dialect, target.server, db, window, cx)
        });
        self.work_area()
            .update(cx, |area, cx| area.open(form, window, cx));
    }

    fn drop_schema(&mut self, _: &DropSchema, window: &mut Window, cx: &mut Context<Self>) {
        let Some((server, db, schema)) = self.selected_schema(cx) else {
            return;
        };
        let Some(dialect) = crate::servers::dialect(
            self.servers
                .read(cx)
                .server_type(&server)
                .unwrap_or_default(),
        ) else {
            return;
        };
        let servers = self.servers.downgrade();
        let question = format!("Are you sure you want to DROP the schema {schema}?");
        Message::question("Drop Schema", question).ask(window, cx, move |answer, window, cx| {
            if answer != Some(0) {
                return;
            }
            let quote = cx.global::<Options>().quote(dialect);
            let sql = dialect.forms().drop_schema(&schema, quote);
            let Ok(done) = servers.update(cx, |servers, _| servers.execute(&server, &db, sql))
            else {
                return;
            };
            window
                .spawn(cx, async move |cx| {
                    let result = done.await;
                    let _ = cx.update(|window, cx| match result {
                        Ok(()) => {
                            let schemas = dialect.schemas_node(&db);
                            let _ = servers
                                .update(cx, |servers, cx| servers.reload(&server, &schemas, cx));
                        }
                        Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                    });
                })
                .detach();
        });
    }

    /// On the selected node's server, database and schema.
    /// Where a query window opened on the selected node connects.
    fn query_place(&self, window: &mut Window, cx: &mut App) -> Option<Place> {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            window.push_notification(
                Notification::info("Select a server in the Servers panel first."),
                cx,
            );
            return None;
        };
        let reg = self.registry.read(cx).get(&target.server)?.clone();
        Some(Place {
            database: target.node.database().unwrap_or(&reg.database).to_owned(),
            schema: target.node.schema().map(str::to_owned),
            reg,
        })
    }

    /// On the selected node's server, database and schema.
    fn query_analyzer(&mut self, _: &QueryAnalyzer, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(place) = self.query_place(window, cx) {
            self.open_query(&place.reg.id, place.database, place.schema, "", window, cx);
        }
    }

    /// The same, logged in as another user.
    fn query_analyzer_as(
        &mut self,
        _: &QueryAnalyzerAs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(place) = self.query_place(window, cx) {
            self.authenticate(place, String::new(), None, window, cx);
        }
    }

    /// Asks for the login, starting with `login`; `error` says why the last
    /// one failed.
    fn authenticate(
        &mut self,
        place: Place,
        login: String,
        error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        let reg = Registration {
            database: place.database.clone(),
            login,
            ..place.reg.clone()
        };
        login_dialog::authenticate(&reg, error, window, cx, move |login, window, cx| {
            if let Some(login) = login {
                let _ = this.update(cx, |this, cx| this.connect_as(place, login, window, cx));
            }
        });
    }

    /// Connects with the login first, so a wrong one is asked again.
    fn connect_as(
        &mut self,
        place: Place,
        login: Login,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reg = Registration {
            database: place.database.clone(),
            login: login.login.clone(),
            password: login.password.clone(),
            ..place.reg.clone()
        };
        let session = Session::new();
        let done = session.run(move |conn| {
            session::connect(conn, &reg).map_err(|err| error_text(&err.to_string()))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = done
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(()) => {
                    let servers = this.servers.downgrade();
                    let title = place.reg.tab_title(&login.login);
                    let query = cx.new(|cx| {
                        let mut query = QueryWindow::new(
                            servers,
                            place.reg.id,
                            title,
                            login.login,
                            place.database,
                            place.schema,
                            "",
                            window,
                            cx,
                        );
                        query.run_as(login.password, session);
                        query.load_databases(false, None, window, cx);
                        query
                    });
                    this.work_area()
                        .update(cx, |area, cx| area.open(query, window, cx));
                }
                Err(err) => this.authenticate(place, login.login, Some(err), window, cx),
            });
        })
        .detach();
    }

    /// Opens the selected table or view's query, without running it.
    fn select_rows(&mut self, _: &SelectRows, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let Some(dialect) = target.dialect() else {
            return;
        };
        let Node::Object {
            db, schema, name, ..
        } = target.node
        else {
            return;
        };
        let server = target.server;
        let options = cx.global::<Options>();
        let qualify = options.qualify(dialect).then_some(schema.as_str());
        let select = dialect.select_all(qualify, &name, options.quote(dialect));
        let script = wds_catalog::script(&[select], &options.separator(dialect));
        self.open_query(&server, db, Some(schema), &script, window, cx);
    }

    /// Opens the selected table's rows in a tab of their own.
    fn edit_table_data(&mut self, _: &EditTableData, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let Some(dialect) = target.dialect() else {
            return;
        };
        let Node::Object {
            db, schema, name, ..
        } = target.node
        else {
            return;
        };
        let reg = self.servers.update(cx, |servers, _| {
            servers.registration_for(&target.server, &db)
        });
        let Some(reg) = reg else {
            let text = format!(
                "Not connected to {}; expand it in the Servers panel first.",
                name_of(&self.registry, &target.server, cx)
            );
            return window.push_notification(Notification::info(text), cx);
        };
        let at = TableAt {
            server: target.server,
            database: db,
            schema,
            table: name,
        };
        let servers = self.servers.downgrade();
        let view = cx.new(|cx| TableData::new(at, dialect, reg, servers, window, cx));
        self.open_document(view, window, cx);
    }

    fn create_table(&mut self, _: &CreateTable, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let (Some(db), Some(schema)) = (target.node.database(), target.node.schema()) else {
            return;
        };
        let (db, schema) = (db.to_owned(), schema.to_owned());
        self.open_table_form(target.server, db, schema, None, false, window, cx);
    }

    fn alter_table(&mut self, _: &AlterTable, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Target {
            server,
            node: Node::Object {
                db, schema, name, ..
            },
            ..
        }) = self.server_tree.read(cx).selected_target(cx)
        else {
            return;
        };
        self.open_table_form(server, db, schema, Some(name), false, window, cx);
    }

    fn drop_table(&mut self, _: &DropTable, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let Some(dialect) = target.dialect() else {
            return;
        };
        let Target {
            server,
            node:
                Node::Object {
                    db,
                    schema,
                    folder: Folder::Tables,
                    name,
                    ..
                },
            ..
        } = target
        else {
            return;
        };
        let servers = self.servers.downgrade();
        let question = format!("Are you sure you want to DROP the table {schema}.{name}?");
        Message::question("Drop Table", question).ask(window, cx, move |answer, window, cx| {
            if answer != Some(0) {
                return;
            }
            let quote = cx.global::<Options>().quote(dialect);
            let sql = dialect.forms().drop_table(&schema, &name, quote);
            let Ok(done) = servers.update(cx, |servers, _| servers.execute(&server, &db, sql))
            else {
                return;
            };
            window
                .spawn(cx, async move |cx| {
                    let result = done.await;
                    let _ = cx.update(|window, cx| match result {
                        Ok(()) => {
                            let _ = servers.update(cx, |servers, cx| {
                                servers.reload_matching(
                                    &server,
                                    move |node| lists_table_objects(node, &db),
                                    cx,
                                )
                            });
                        }
                        Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                    });
                })
                .detach();
        });
    }

    fn table_properties(
        &mut self,
        _: &TableProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Target {
            server,
            node: Node::Object {
                db, schema, name, ..
            },
            ..
        }) = self.server_tree.read(cx).selected_target(cx)
        else {
            return;
        };
        self.open_table_form(server, db, schema, Some(name), true, window, cx);
    }

    /// Reads the dropdowns' choices and, to alter or show, the table; then
    /// opens the form.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open_table_form(
        &mut self,
        server: ServerId,
        db: String,
        schema: String,
        table: Option<String>,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialect) = crate::servers::dialect(
            self.servers
                .read(cx)
                .server_type(&server)
                .unwrap_or_default(),
        ) else {
            return;
        };
        let forms = dialect.forms();
        let mut queries = forms.table_lists(&schema);
        let lists_len = queries.len();
        let mut reads_len = 0;
        if let Some(name) = &table {
            let reads = forms.table_reads(&schema, name);
            reads_len = reads.len();
            queries.extend(reads);
            if read_only {
                let dependents = dialect.catalog().referenced_by();
                queries.push((dependents, vec![schema.clone(), name.clone()]));
            }
        }
        let done = self
            .servers
            .update(cx, |servers, _| servers.query_all(&server, &db, queries));
        let servers = self.servers.downgrade();
        let work_area = self.work_area().downgrade();
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| {
                    let rows = match result {
                        Ok(rows) => rows,
                        Err(err) => return Message::error("Table", err).show(window, cx),
                    };
                    let text = |row: &wds_catalog::Row, ix: usize| {
                        row.get(ix).cloned().flatten().unwrap_or_default()
                    };
                    let names = |rows: &[wds_catalog::Row]| -> Vec<SharedString> {
                        rows.iter().map(|row| text(row, 0).into()).collect()
                    };
                    // `schema.name` of (schema, name) rows, quoted where needed.
                    let qualified = |rows: Option<&Vec<wds_catalog::Row>>| -> Vec<SharedString> {
                        let quote = wds_catalog::Quote::Needed;
                        let name = |row, ix| dialect.name(&text(row, ix), quote);
                        rows.map(|rows| {
                            rows.iter()
                                .map(|row| format!("{}.{}", name(row, 0), name(row, 1)).into())
                                .collect()
                        })
                        .unwrap_or_default()
                    };
                    let lists = Lists {
                        schemas: names(&rows[0]),
                        tablespaces: names(&rows[1]),
                        roles: rows[2]
                            .iter()
                            .map(|row| (text(row, 0).into(), text(row, 1) == "1"))
                            .collect(),
                        data_types: names(&rows[3]),
                        named_not_null: rows[4].first().is_some_and(|row| text(row, 0) == "1"),
                        rules: qualified(rows[..lists_len].get(5)),
                        bound_defaults: qualified(rows[..lists_len].get(6)),
                    };
                    let reads = &rows[lists_len..lists_len + reads_len];
                    let original = table.map(|name| forms.table_def(&schema, &name, reads));
                    let dependents = rows
                        .get(lists_len + reads_len)
                        .map_or(&[][..], Vec::as_slice);
                    let form = cx.new(|cx| {
                        TableForm::new(
                            servers,
                            work_area.clone(),
                            dialect,
                            server,
                            db,
                            schema,
                            original,
                            lists,
                            read_only,
                            window,
                            cx,
                        )
                        .with_dependencies(dependents)
                    });
                    let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
                });
            })
            .detach();
    }

    /// The selected trigger or rule (`kind`), or what lists them.
    fn trigger_target(&self, kind: Kind, cx: &App) -> Option<TriggerTarget> {
        TriggerTarget::of(self.server_tree.read(cx).selected_target(cx)?, kind)
    }

    fn create_trigger(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.trigger_target(kind, cx) {
            let servers = self.servers.clone();
            trigger_form::create(target, servers, &self.work_area(), window, cx);
        }
    }

    fn alter_trigger(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.trigger_target(kind, cx) {
            let servers = self.servers.clone();
            trigger_form::alter(target, servers, &self.work_area(), window, cx);
        }
    }

    fn trigger_properties(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.trigger_target(kind, cx) {
            let servers = self.servers.clone();
            trigger_form::properties(target, servers, &self.work_area(), window, cx);
        }
    }

    fn drop_trigger(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.trigger_target(kind, cx) {
            trigger_form::drop(target, self.servers.downgrade(), window, cx);
        }
    }

    /// The selected index, or the schema of the selected Indexes folder.
    /// A table's Indexes node picks the table.
    fn selected_index(&self, cx: &App) -> Option<IndexTarget> {
        let Target { server, node, .. } = self.server_tree.read(cx).selected_target(cx)?;
        let (db, schema, table, index) = match node {
            Node::Item {
                db,
                schema,
                table,
                kind: Kind::Index,
                name,
                ..
            } => (db, schema, Some(table), Some(name)),
            Node::Object {
                db,
                schema,
                folder: Folder::Indexes,
                name,
                table,
            } => (
                db,
                schema,
                Some(table).filter(|t| !t.is_empty()),
                Some(name),
            ),
            Node::Folder {
                db,
                schema,
                folder: Folder::Indexes,
            } => (db, schema, None, None),
            Node::TablePart {
                db,
                schema,
                table,
                part: TablePart::Indexes,
            } => (db, schema, Some(table), None),
            _ => return None,
        };
        Some(IndexTarget {
            server,
            db,
            schema,
            table,
            index,
        })
    }

    fn create_index(&mut self, _: &CreateIndex, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_index(cx) {
            self.open_index_form(target, index_form::Mode::Create, window, cx);
        }
    }

    fn alter_index(&mut self, _: &AlterIndex, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_index(cx) {
            self.open_index_form(target, index_form::Mode::Alter, window, cx);
        }
    }

    fn index_properties(
        &mut self,
        _: &IndexProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.selected_index(cx) {
            self.open_index_form(target, index_form::Mode::Properties, window, cx);
        }
    }

    /// Reads the dropdowns' choices and the index, then opens the form. A new
    /// index is on the selected one's table, else on the schema's first.
    fn open_index_form(
        &mut self,
        target: IndexTarget,
        mode: index_form::Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let IndexTarget {
            server,
            db,
            schema,
            table: table_name,
            index,
        } = target;
        let Some(dialect) = crate::servers::dialect(
            self.servers
                .read(cx)
                .server_type(&server)
                .unwrap_or_default(),
        ) else {
            return;
        };
        let forms = dialect.forms();
        let mut queries = forms.index_lists(&schema);
        if let Some(name) = &index {
            let table = table_name.clone().unwrap_or_default();
            queries.extend(forms.index_reads(&schema, &table, name));
        }
        let done = self
            .servers
            .update(cx, |servers, _| servers.query_all(&server, &db, queries));
        let servers = self.servers.downgrade();
        let work_area = self.work_area().downgrade();
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| {
                    let rows = match result {
                        Ok(rows) => rows,
                        Err(err) => return Message::error("Index", err).show(window, cx),
                    };
                    let text = |row: &wds_catalog::Row, ix: usize| {
                        row.get(ix).cloned().flatten().unwrap_or_default()
                    };
                    let names = |rows: &[wds_catalog::Row]| -> Vec<SharedString> {
                        rows.iter().map(|row| text(row, 0).into()).collect()
                    };
                    let original = match &index {
                        Some(name) => {
                            let table = table_name.clone().unwrap_or_default();
                            forms.index_def(&schema, &table, name, &rows[5..])
                        }
                        None => None,
                    };
                    if original.is_none() && mode != index_form::Mode::Create {
                        let name = index.unwrap_or_default();
                        let text = format!("The index {schema}.{name} no longer exists.");
                        return Message::error("Index", text).show(window, cx);
                    }
                    let lists = index_form::Lists {
                        schemas: names(&rows[0]),
                        tables: names(&rows[1]),
                        tablespaces: names(&rows[2]),
                        methods: names(&rows[3]),
                        default_tablespace: rows[4]
                            .first()
                            .map(|row| text(row, 0))
                            .unwrap_or_default(),
                    };
                    let table = table_name
                        .or_else(|| original.as_ref().map(|def| def.table.clone()))
                        .or_else(|| lists.tables.first().map(ToString::to_string))
                        .unwrap_or_default();
                    let original = original.filter(|_| mode != index_form::Mode::Create);
                    let form = cx.new(|cx| {
                        IndexForm::new(
                            servers, dialect, server, db, schema, table, mode, original, lists,
                            window, cx,
                        )
                    });
                    let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
                });
            })
            .detach();
    }

    /// The selected constraint: (server, database, schema, table, name).
    fn selected_constraint(&self, cx: &App) -> Option<(ServerId, String, String, String, String)> {
        let Target { server, node, .. } = self.server_tree.read(cx).selected_target(cx)?;
        match node {
            Node::Item {
                db,
                schema,
                table,
                kind: Kind::Constraint,
                name,
                ..
            }
            | Node::Object {
                db,
                schema,
                folder: Folder::Constraints,
                name,
                table,
            } if !table.is_empty() => Some((server, db, schema, table, name)),
            _ => None,
        }
    }

    fn drop_constraint(&mut self, _: &DropConstraint, window: &mut Window, cx: &mut Context<Self>) {
        let Some((server, db, schema, table, name)) = self.selected_constraint(cx) else {
            return;
        };
        let Some(dialect) = crate::servers::dialect(
            self.servers
                .read(cx)
                .server_type(&server)
                .unwrap_or_default(),
        ) else {
            return;
        };
        let servers = self.servers.downgrade();
        let question =
            format!("Are you sure you want to DROP the constraint {name} of {schema}.{table}?");
        Message::question("Drop Constraint", question).ask(
            window,
            cx,
            move |answer, window, cx| {
                if answer != Some(0) {
                    return;
                }
                let quote = cx.global::<Options>().quote(dialect);
                let sql = dialect
                    .forms()
                    .drop_constraint(&schema, &table, &name, quote);
                let Ok(done) = servers.update(cx, |servers, _| servers.execute(&server, &db, sql))
                else {
                    return;
                };
                window
                    .spawn(cx, async move |cx| {
                        let result = done.await;
                        let _ = cx.update(|window, cx| match result {
                            Ok(()) => {
                                let _ = servers.update(cx, |servers, cx| {
                                    servers.reload_matching(
                                        &server,
                                        move |node| lists_constraints(node, &db, &schema, &table),
                                        cx,
                                    )
                                });
                            }
                            Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                        });
                    })
                    .detach();
            },
        );
    }

    fn drop_index(&mut self, _: &DropIndex, window: &mut Window, cx: &mut Context<Self>) {
        let Some(IndexTarget {
            server,
            db,
            schema,
            table,
            index: Some(name),
        }) = self.selected_index(cx)
        else {
            return;
        };
        let Some(dialect) = crate::servers::dialect(
            self.servers
                .read(cx)
                .server_type(&server)
                .unwrap_or_default(),
        ) else {
            return;
        };
        let servers = self.servers.downgrade();
        let question = format!("Are you sure you want to DROP the index {schema}.{name}?");
        Message::question("Drop Index", question).ask(window, cx, move |answer, window, cx| {
            if answer != Some(0) {
                return;
            }
            let quote = cx.global::<Options>().quote(dialect);
            let table = table.clone().unwrap_or_default();
            let sql = dialect.forms().drop_index(&schema, &table, &name, quote);
            let Ok(done) = servers.update(cx, |servers, _| servers.execute(&server, &db, sql))
            else {
                return;
            };
            window
                .spawn(cx, async move |cx| {
                    let result = done.await;
                    let _ = cx.update(|window, cx| match result {
                        Ok(()) => {
                            let _ = servers.update(cx, |servers, cx| {
                                servers.reload_matching(
                                    &server,
                                    move |node| index_form::lists_indexes(node, &db, &schema),
                                    cx,
                                )
                            });
                        }
                        Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                    });
                })
                .detach();
        });
    }

    pub(crate) fn open_document<T: Document>(
        &mut self,
        document: Entity<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.work_area()
            .update(cx, |area, cx| area.open(document, window, cx));
    }

    /// Opens with the last compare's settings, or with the table selected in
    /// the server tree as the source.
    fn data_compare(&mut self, _: &DataCompare, window: &mut Window, cx: &mut Context<Self>) {
        let mut settings = self.last_compare.clone().unwrap_or_default();
        let target = self.server_tree.read(cx).selected_target(cx);
        if let Some(Target {
            server,
            node:
                Node::Object {
                    db,
                    schema,
                    folder: Folder::Tables | Folder::Views,
                    name,
                    ..
                },
            ..
        }) = target
        {
            let table = Some((schema, name));
            if settings.source.table != table || settings.source.server != server {
                settings.source = data_compare::SideSettings {
                    server: server.clone(),
                    database: db,
                    table,
                    ..Default::default()
                };
                if settings.target.server.is_empty() {
                    settings.target.server = server;
                }
            }
        }
        let services = data_compare::Services {
            servers: self.servers.downgrade(),
            workspace: cx.entity().downgrade(),
            registry: self.registry.clone(),
        };
        data_compare::open(services, settings, None, window, cx);
    }

    /// Tools › Schema Script Generator, at the objects of the server, database
    /// or schema chosen in the tree, else as it was last; no kind of object is
    /// chosen yet.
    fn schema_script_generator(
        &mut self,
        _: &SchemaScriptGenerator,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.server_tree.read(cx).selected_target(cx);
        let place = target.map(|t| match t.node {
            Node::Database { db } => (t.server, db, None),
            Node::Schema { db, schema }
            | Node::Folder { db, schema, .. }
            | Node::Object { db, schema, .. } => (t.server, db, Some(schema)),
            _ => (t.server, String::new(), None),
        });
        let chosen = place.is_some();
        let dialect = |server: &ServerId, cx: &App| {
            self.registry
                .read(cx)
                .get(server)
                .and_then(|reg| crate::servers::dialect(&reg.server_type))
        };
        let settings = match (place, self.last_script.clone()) {
            (Some((server, db, schema)), last) => {
                let found = dialect(&server, cx);
                let mut settings = script_generator::Settings::new(server, db, schema, found, cx);
                if let Some(last) = last {
                    settings.create = last.create;
                    settings.drop = last.drop;
                    settings.conditional_drop = last.conditional_drop;
                    settings.full_tables = last.full_tables;
                    settings.grants = last.grants;
                    settings.qualify = last.qualify;
                    settings.header = last.header;
                }
                settings
            }
            (None, Some(last)) => script_generator::Settings {
                folders: Vec::new(),
                excluded: Default::default(),
                ..last
            },
            (None, None) => {
                script_generator::Settings::new(ServerId::default(), String::new(), None, None, cx)
            }
        };
        let services = data_compare::Services {
            servers: self.servers.downgrade(),
            workspace: cx.entity().downgrade(),
            registry: self.registry.clone(),
        };
        script_generator::open(services, settings, chosen, None, window, cx);
    }

    /// Tools › Server Script Generator, at the objects of the server chosen
    /// in the tree with the kind of the node chosen in it, or that one
    /// object; else as it was last.
    fn server_script_generator(
        &mut self,
        _: &ServerScriptGenerator,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use script_generator::Settings;
        let target = self.server_tree.read(cx).selected_target(cx);
        let dialect = |server: &ServerId, cx: &App| {
            self.registry
                .read(cx)
                .get(server)
                .and_then(|reg| crate::servers::dialect(&reg.server_type))
                .filter(|d| !wds_catalog::server_script::kinds(*d).is_empty())
        };
        let found = target.as_ref().and_then(|t| dialect(&t.server, cx));
        let settings = match (target, self.last_server_script.clone()) {
            (Some(target), last) if found.is_some() => {
                let mut settings = Settings::of_server(target.server.clone(), found, cx);
                if let Some(last) = last {
                    settings.create = last.create;
                    settings.drop = last.drop;
                    settings.grants = last.grants;
                    settings.header = last.header;
                }
                let (folder, name) = server_object(&target.node);
                let offered = |f: &Folder| {
                    found.is_some_and(|d| wds_catalog::server_script::kind(d, *f).is_some())
                };
                if let Some(folder) = folder.filter(offered) {
                    settings.folders = vec![folder];
                    settings.only = name.map(|name| (folder, name));
                }
                settings
            }
            (_, Some(last)) => Settings {
                folders: Vec::new(),
                excluded: Default::default(),
                ..last
            },
            (_, None) => Settings::of_server(ServerId::default(), None, cx),
        };
        let services = data_compare::Services {
            servers: self.servers.downgrade(),
            workspace: cx.entity().downgrade(),
            registry: self.registry.clone(),
        };
        script_generator::open(services, settings, found.is_some(), None, window, cx);
    }

    fn services(&self, cx: &Context<Self>) -> data_compare::Services {
        data_compare::Services {
            servers: self.servers.downgrade(),
            workspace: cx.entity().downgrade(),
            registry: self.registry.clone(),
        }
    }

    /// File › Open: an ER diagram, or SQL into a new Query Analyzer on the
    /// server chosen in the tree.
    fn open(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| this.open_file(path, window, cx));
        })
        .detach();
    }

    fn open_recent(&mut self, recent: &OpenRecent, window: &mut Window, cx: &mut Context<Self>) {
        self.open_file(PathBuf::from(recent.path.as_ref()), window, cx);
    }

    /// Opens a file by its kind; one open in a tab already shows there.
    pub(crate) fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let areas: Vec<Entity<WorkArea>> =
            self.areas.iter().map(|area| area.view.clone()).collect();
        for area in areas {
            if area.update(cx, |area, cx| area.show_file(&path, window, cx)) {
                self.active_area = area.entity_id();
                return;
            }
        }
        if !path.exists() {
            crate::recent::remove(&path, cx);
            let text = format!("{} is not there.", path.display());
            return Message::error("Open", text).show(window, cx);
        }
        match files_panel::kind(&path) {
            FileKind::Diagram => {
                if let Some(view) = er_view::open_file(self.services(cx), path, window, cx) {
                    self.open_document(view, window, cx);
                }
            }
            FileKind::Sql => self.open_sql(path, window, cx),
            FileKind::Text => self.open_text(path, window, cx),
            FileKind::Picture => {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let shown = std::fs::metadata(&path).is_ok_and(|m| m.len() <= PICTURE_LIMIT)
                    && std::fs::read(&path)
                        .is_ok_and(|bytes| value_viewer::open_picture(name, bytes, window, cx));
                if !shown {
                    files_panel::open_with_system(&path, window, cx);
                }
            }
            FileKind::Program | FileKind::Other => files_panel::open_with_system(&path, window, cx),
        }
    }

    /// An SQL file, in a Query Analyzer on the server picked for it or in a
    /// text editor.
    fn open_sql(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let (file, text) = match TextFile::read(&path, None) {
            Ok(read) => read,
            Err(text) => return Message::error("Open", text).show(window, cx),
        };
        // Kept by ID, or by name before IDs.
        let kept = match cx.global::<Options>().kept(SQL_SERVER) {
            Some(serde_json::Value::String(kept)) => kept.clone(),
            _ => String::new(),
        };
        let selected = self
            .server_tree
            .read(cx)
            .selected_server(cx)
            .or_else(|| {
                let registry = self.registry.read(cx);
                let mut servers = registry.servers().iter();
                let reg = servers.find(|reg| reg.id.as_str() == kept || reg.name == kept)?;
                Some(reg.id.clone())
            })
            .unwrap_or_default();
        let this = cx.entity().downgrade();
        let name = file.name();
        sql_open_dialog::open(
            name,
            self.registry.clone(),
            &selected,
            window,
            cx,
            move |choice, window, cx| {
                let _ = this.update(cx, |this, cx| match choice {
                    Choice::Query(server) => {
                        let options = cx.global_mut::<Options>();
                        options.keep(SQL_SERVER, server.as_str().into());
                        let _ = options.save();
                        let Some(reg) = this.registry.read(cx).get(&server).cloned() else {
                            return;
                        };
                        let opened =
                            this.open_query(&server, reg.database, None, &text, window, cx);
                        if let Some(query) = opened {
                            query.update(cx, |query, cx| query.set_file(file, cx));
                        }
                    }
                    Choice::Text => this.open_text_editor(file, text, window, cx),
                });
            },
        );
    }

    fn open_text(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match TextFile::read(&path, Some(text_editor::LIMIT)) {
            Ok((file, text)) => self.open_text_editor(file, text, window, cx),
            Err(text) => Message::error("Open", text).show(window, cx),
        }
    }

    fn open_text_editor(
        &mut self,
        file: TextFile,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::recent::add(&file.path, cx);
        let editor = cx.new(|cx| TextEditor::new(file, text, window, cx));
        self.open_document(editor, window, cx);
    }

    /// File › Save and Save As where the document does not save itself.
    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        let text = "File › Save is not available for this tab yet.";
        window.push_notification(Notification::info(text), cx);
    }

    fn save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        let text = "File › Save As is not available for this tab yet.";
        window.push_notification(Notification::info(text), cx);
    }

    /// File › New › ER Diagram and Tools › ER Diagram Generator, at the
    /// tables of the database, schema or folder chosen in the tree, else as
    /// it was last.
    fn er_diagram_generator(
        &mut self,
        _: &ErDiagramGenerator,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use script_generator::Settings;
        let target = self.server_tree.read(cx).selected_target(cx);
        let place = target.map(|t| match t.node {
            Node::Database { db } => (t.server, db, None, None),
            Node::Folder { db, schema, folder } => (t.server, db, Some(schema), Some(folder)),
            Node::Schema { db, schema } | Node::Object { db, schema, .. } => {
                (t.server, db, Some(schema), None)
            }
            _ => (t.server, String::new(), None, None),
        });
        let chosen = place.is_some();
        let settings = match (place, self.last_diagram.clone()) {
            (Some((server, db, schema, folder)), last) => {
                let found = self
                    .registry
                    .read(cx)
                    .get(&server)
                    .and_then(|reg| crate::servers::dialect(&reg.server_type));
                let mut settings = Settings::of_diagram(server, db, schema, found, cx);
                if let Some(last) = last {
                    settings.types = last.types;
                    settings.keys_only = last.keys_only;
                    settings.qualify = last.qualify;
                    if !last.folders.is_empty() {
                        settings.folders = last.folders;
                    }
                }
                if let Some(folder @ (Folder::Tables | Folder::Views)) = folder {
                    settings.folders = vec![folder];
                }
                settings
            }
            (None, Some(last)) => Settings {
                excluded: Default::default(),
                ..last
            },
            (None, None) => {
                Settings::of_diagram(ServerId::default(), String::new(), None, None, cx)
            }
        };
        let services = data_compare::Services {
            servers: self.servers.downgrade(),
            workspace: cx.entity().downgrade(),
            registry: self.registry.clone(),
        };
        script_generator::open(services, settings, chosen, None, window, cx);
    }

    /// Tools › Random Table and Data Generator, at the server, database and
    /// schema chosen in the tree.
    fn random_data_generator(
        &mut self,
        _: &RandomDataGenerator,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (server, near) = self.chosen_place(cx);
        let services = data_compare::Services {
            servers: self.servers.downgrade(),
            workspace: cx.entity().downgrade(),
            registry: self.registry.clone(),
        };
        crate::random_data_view::open(services, server, near, window, cx);
    }

    /// Tools › Import Data, into the table chosen in the tree, or at its
    /// database and schema.
    fn import_data(&mut self, _: &ImportData, window: &mut Window, cx: &mut Context<Self>) {
        let (server, near) = self.chosen_place(cx);
        let table = match self
            .server_tree
            .read(cx)
            .selected_target(cx)
            .map(|t| t.node)
        {
            Some(Node::Object {
                folder: Folder::Tables,
                name,
                ..
            }) => Some(name),
            _ => None,
        };
        let services = data_compare::Services {
            servers: self.servers.downgrade(),
            workspace: cx.entity().downgrade(),
            registry: self.registry.clone(),
        };
        crate::import_data::open(services, server, near, table, window, cx);
    }

    /// Query Builder on the database, schema or table chosen in the tree.
    fn query_builder(&mut self, _: &QueryBuilder, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return Message::information(
                "Query Builder",
                "Choose a server, a database or a table in the Servers panel first.",
            )
            .show(window, cx);
        };
        let table = match &target.node {
            Node::Object {
                schema,
                folder: folder @ (Folder::Tables | Folder::Views),
                name,
                ..
            } => Some((schema.clone(), name.clone(), *folder == Folder::Views)),
            _ => None,
        };
        let (_, near) = self.chosen_place(cx);
        let (database, schema) = near.unwrap_or_default();
        let database = match database.is_empty() {
            true => self
                .registry
                .read(cx)
                .get(&target.server)
                .map(|reg| reg.database.clone())
                .unwrap_or_default(),
            false => database,
        };
        let services = data_compare::Services {
            servers: self.servers.downgrade(),
            workspace: cx.entity().downgrade(),
            registry: self.registry.clone(),
        };
        crate::query_builder_view::open(
            services,
            target.server,
            (database, schema),
            table,
            window,
            cx,
        );
    }

    /// The server chosen in the tree, and its database and schema.
    fn chosen_place(&self, cx: &App) -> (Option<ServerId>, Option<crate::data_masking::Near>) {
        let target = self.server_tree.read(cx).selected_target(cx);
        let near = target.as_ref().and_then(|t| match &t.node {
            Node::Database { db } => Some((db.clone(), None)),
            Node::Schema { db, schema }
            | Node::Folder { db, schema, .. }
            | Node::Object { db, schema, .. } => Some((db.clone(), Some(schema.clone()))),
            _ => None,
        });
        (target.map(|t| t.server), near)
    }

    /// Tools › Export Data, at the tables and views of what is chosen in
    /// the tree: a table or view alone, a folder's kind, or a schema's or
    /// database's; else as it was last.
    fn export_data(&mut self, _: &ExportData, window: &mut Window, cx: &mut Context<Self>) {
        use script_generator::Settings;
        let target = self.server_tree.read(cx).selected_target(cx);
        let place = target.map(|t| match t.node {
            Node::Database { db } => (t.server, db, None, None),
            Node::Schema { db, schema } => (t.server, db, Some(schema), None),
            Node::Folder { db, schema, folder } => {
                (t.server, db, Some(schema), Some((folder, None)))
            }
            Node::Object {
                db,
                schema,
                folder,
                name,
                ..
            } => (t.server, db, Some(schema), Some((folder, Some(name)))),
            _ => (t.server, String::new(), None, None),
        });
        let chosen = place.is_some();
        let settings = match (place, self.last_export.clone()) {
            (Some((server, db, schema, kind)), _) => {
                let found = self
                    .registry
                    .read(cx)
                    .get(&server)
                    .and_then(|reg| crate::servers::dialect(&reg.server_type));
                // SQL Server's folders hold every schema's objects.
                let every = found.is_some_and(|d| d.layout() == Layout::Folders);
                let schema = match kind {
                    Some((_, None)) if every => None,
                    _ => schema,
                };
                let mut settings = Settings::of_export(server, db, schema, found, cx);
                if let Some((folder @ (Folder::Tables | Folder::Views), name)) = kind {
                    settings.folders = vec![folder];
                    settings.only = name.map(|name| (folder, name));
                }
                settings
            }
            (None, Some(last)) => Settings {
                excluded: Default::default(),
                ..last
            },
            (None, None) => Settings::of_export(ServerId::default(), String::new(), None, None, cx),
        };
        let services = data_compare::Services {
            servers: self.servers.downgrade(),
            workspace: cx.entity().downgrade(),
            registry: self.registry.clone(),
        };
        script_generator::open(services, settings, chosen, None, window, cx);
    }

    pub(crate) fn remember_compare(&mut self, settings: crate::schema_compare::Settings) {
        self.last_schema_compare = Some(settings);
    }

    fn schema_compare(&mut self, _: &SchemaCompare, window: &mut Window, cx: &mut Context<Self>) {
        self.open_compare(crate::schema_compare::Tool::Compare, window, cx);
    }

    fn database_synchronization(
        &mut self,
        _: &DatabaseSynchronization,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_compare(crate::schema_compare::Tool::Synchronize, window, cx);
    }

    /// Schema Compare or Database Synchronization, the source being the
    /// database or schema chosen in the tree; else as it was last.
    fn open_compare(
        &mut self,
        tool: crate::schema_compare::Tool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::schema_compare::Settings;
        let mut settings = match self.last_schema_compare.clone() {
            Some(last) => Settings { tool, ..last },
            None => Settings::new(tool),
        };
        if let Some(target) = self.server_tree.read(cx).selected_target(cx) {
            let place = match target.node {
                Node::Database { db } => Some((db, None)),
                Node::Schema { db, schema } => Some((db, Some(schema))),
                _ => None,
            };
            if let Some((db, schema)) = place {
                if settings.source.server != target.server || settings.source.database != db {
                    settings.source.schemas.clear();
                }
                if settings.target.server.is_empty() {
                    settings.target.server = target.server.clone();
                }
                settings.source.server = target.server;
                settings.source.database = db;
                if let Some(schema) = schema {
                    settings.source.schemas = vec![schema];
                }
            }
        }
        let services = data_compare::Services {
            servers: self.servers.downgrade(),
            workspace: cx.entity().downgrade(),
            registry: self.registry.clone(),
        };
        crate::schema_compare::open(services, settings, None, window, cx);
    }

    /// Tools › Data Masking, at the rules of the server chosen in the tree.
    fn data_masking(&mut self, _: &DataMasking, window: &mut Window, cx: &mut Context<Self>) {
        let (server, near) = self.chosen_place(cx);
        let services = data_compare::Services {
            servers: self.servers.downgrade(),
            workspace: cx.entity().downgrade(),
            registry: self.registry.clone(),
        };
        crate::data_masking::open(services, server, near, window, cx);
    }

    pub(crate) fn remember_script(&mut self, settings: script_generator::Settings) {
        match settings.generator {
            script_generator::Generator::Schema => self.last_script = Some(settings),
            script_generator::Generator::Server => self.last_server_script = Some(settings),
            script_generator::Generator::Er => self.last_diagram = Some(settings),
            script_generator::Generator::Data => self.last_export = Some(settings),
        }
    }

    pub(crate) fn open_query(
        &mut self,
        server: &ServerId,
        database: String,
        schema: Option<String>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<QueryWindow>> {
        let (title, login) = self.query_title(server, cx)?;
        let servers = self.servers.downgrade();
        let server = server.to_owned();
        let query = cx.new(|cx| {
            let mut query = QueryWindow::new(
                servers, server, title, login, database, schema, text, window, cx,
            );
            query.load_databases(true, None, window, cx);
            query
        });
        self.work_area()
            .update(cx, |area, cx| area.open(query.clone(), window, cx));
        Some(query)
    }

    fn scripting_options(
        &mut self,
        _: &ScriptingOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.server_tree.read(cx).selected_target(cx);
        let page = match target.and_then(|target| target.dialect()) {
            Some(dialect) => options::script_keys(dialect).page,
            None => options::GENERAL_SCRIPTING,
        };
        options_dialog::open(page, window, cx);
    }

    fn schema_properties(
        &mut self,
        _: &SchemaProperties,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((server, db, schema)) = self.selected_schema(cx) else {
            return;
        };
        let form = cx.new(|cx| schema_forms::PropertiesForm::new(server, &db, &schema, window, cx));
        self.work_area()
            .update(cx, |area, cx| area.open(form, window, cx));
    }

    /// Reads what the dialect needs, then puts the script into the current
    /// query window, else into a new one.
    /// Where the Security forms of the selected server work.
    fn account_place(&self, target: &Target, cx: &App) -> Option<AccountPlace> {
        let dialect = target.dialect()?;
        let reg = self.registry.read(cx).get(&target.server)?;
        let in_database =
            database_account(&target.node).filter(|_| dialect.database_accounts().is_some());
        let (accounts, database, listed_in) = match in_database {
            Some(db) => (dialect.database_accounts()?, db.clone(), Some(db)),
            None => {
                let accounts = dialect.accounts()?;
                let database = accounts
                    .home_database()
                    .map_or_else(|| reg.database.clone(), str::to_owned);
                (accounts, database, None)
            }
        };
        Some(AccountPlace {
            servers: self.servers.downgrade(),
            work_area: self.work_area().downgrade(),
            dialect,
            accounts,
            server: target.server.clone(),
            database,
            listed_in,
        })
    }

    fn create_role(&mut self, _: &CreateRole, window: &mut Window, cx: &mut Context<Self>) {
        self.open_account(true, None, window, cx);
    }

    fn create_user(&mut self, _: &CreateUser, window: &mut Window, cx: &mut Context<Self>) {
        self.open_account(false, None, window, cx);
    }

    fn alter_account(&mut self, _: &AlterAccount, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        if let Some((name, role)) = account_of(&target.node) {
            self.open_account(role, Some(name), window, cx);
        }
    }

    /// Reads the roles, databases and the account, then opens its form.
    fn open_account(
        &mut self,
        role: bool,
        account: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let Some(place) = self.account_place(&target, cx) else {
            return;
        };
        let accounts = place.accounts();
        let mut reads = accounts.lists();
        if let Some(account) = &account {
            reads.extend(accounts.reads(account));
        }
        let done = self.servers.update(cx, |servers, _| {
            servers.query_all(&place.server, &place.database, reads)
        });
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| {
                    let rows = match result {
                        Ok(rows) => rows,
                        Err(err) => return Message::error("Security", err).show(window, cx),
                    };
                    let count = accounts.lists().len();
                    let lists = account_form::lists(&rows[..count]);
                    let original = account.map(|a| accounts.account_def(&a, role, &rows[count..]));
                    let form = cx.new(|cx| {
                        AccountForm::new(place.clone(), role, original, lists, window, cx)
                    });
                    let _ = place
                        .work_area
                        .update(cx, |area, cx| area.open(form, window, cx));
                });
            })
            .detach();
    }

    fn drop_account(&mut self, _: &DropAccount, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let Some((name, role)) = account_of(&target.node) else {
            return;
        };
        let Some(place) = self.account_place(&target, cx) else {
            return;
        };
        let login = !role;
        let noun = place.accounts().noun(role);
        let question = format!(
            "Are you sure you want to DROP the {} {name}?",
            noun.to_lowercase()
        );
        let title = format!("Drop {noun}");
        Message::question(title, question).ask(window, cx, move |answer, window, cx| {
            if answer != Some(0) {
                return;
            }
            let sql = place.accounts().drop(&name, !login);
            let Ok(done) = place.servers.update(cx, |servers, _| {
                servers.execute(&place.server, &place.database, sql)
            }) else {
                return;
            };
            let place = place.clone();
            window
                .spawn(cx, async move |cx| {
                    let result = done.await;
                    let _ = cx.update(|window, cx| match result {
                        Ok(()) => account_form::reload_security(&place, cx),
                        Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                    });
                })
                .detach();
        });
    }

    fn script_object(
        &mut self,
        action: &ScriptObject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let Some(dialect) = target.dialect() else {
            return;
        };
        if let Some((name, role)) = account_of(&target.node)
            && self.account_place(&target, cx).is_some()
        {
            return self.script_account(&target, name, role, action, window, cx);
        }
        let Some((mut db, object)) = scripted(&target.node) else {
            return;
        };
        if db.is_empty() {
            let Some(reg) = self.registry.read(cx).get(&target.server) else {
                return;
            };
            db = reg.database.clone();
        }
        let (verb, to) = (action.verb, action.to);
        let o = script_options(cx.global::<Options>(), dialect);
        let reads = dialect.scripts().reads(&object, verb, &o);
        let server = target.server;
        let done = self
            .servers
            .update(cx, |servers, _| servers.query_all(&server, &db, reads));
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let statements =
                    result.and_then(|rows| dialect.scripts().script(&object, verb, &rows, &o));
                let statements = match statements {
                    Ok(statements) if statements.is_empty() => {
                        vec![format!(
                            "/* No privileges are granted on {} */",
                            object.name
                        )]
                    }
                    Ok(statements) => statements,
                    Err(err) => return Message::error("Script Object", err).show(window, cx),
                };
                let place = ScriptPlace {
                    server: &server,
                    dialect,
                    db,
                    schema: object.schema.clone(),
                    name: &object.name,
                };
                this.show_script(place, &statements, to, window, cx);
            });
        })
        .detach();
    }

    /// A command of the dialect's on the selected object: runs it, asking
    /// first when it is a DROP, and reads its folder again; or shows its
    /// rows in a query window.
    fn run_command(&mut self, action: &RunCommand, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.server_tree.read(cx).selected_target(cx) else {
            return;
        };
        let Some(dialect) = target.dialect() else {
            return;
        };
        let Some((mut db, object)) = scripted(&target.node) else {
            return;
        };
        let Some(folder) = object.folder else {
            return;
        };
        let Some(command) = dialect
            .scripts()
            .commands(folder)
            .get(action.index)
            .copied()
        else {
            return;
        };
        // Read again where the tree lists it: the server's in its own folder.
        let listed = Node::Folder {
            db: db.clone(),
            schema: if folder.is_server_level() {
                String::new()
            } else {
                object.schema.clone()
            },
            folder,
        };
        if db.is_empty() {
            let Some(reg) = self.registry.read(cx).get(&target.server) else {
                return;
            };
            db = reg.database.clone();
        }
        let quote = cx.global::<Options>().quote(dialect);
        let sql = dialect.scripts().command(&object, &command, quote);
        let server = target.server.clone();
        if command.shows {
            let script = wds_catalog::script(&[sql], &cx.global::<Options>().separator(dialect));
            if let Some(query) = self.open_query(&server, db, None, &script, window, cx) {
                query.update(cx, |query, cx| query.run(window, cx));
            }
            return;
        }
        let servers = self.servers.clone();
        let run = move |window: &mut Window, cx: &mut App| {
            let done = servers.update(cx, |servers, _| servers.execute(&server, &db, sql));
            let servers = servers.clone();
            window
                .spawn(cx, async move |cx| {
                    let result = done.await;
                    let _ = cx.update(|window, cx| match result {
                        Ok(()) => {
                            servers.update(cx, |servers, cx| servers.reload(&server, &listed, cx))
                        }
                        Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                    });
                })
                .detach();
        };
        if command.confirm {
            let noun = folder.singular();
            let question = format!(
                "Are you sure you want to DROP the {} {}?",
                noun.to_lowercase(),
                object.name
            );
            Message::question(format!("Drop {noun}"), question).ask(
                window,
                cx,
                move |answer, window, cx| {
                    if answer == Some(0) {
                        run(window, cx);
                    }
                },
            );
        } else {
            run(window, cx);
        }
    }

    /// Script Object of a user or role: what its forms would write, with
    /// a placeholder for a user's password.
    fn script_account(
        &mut self,
        target: &Target,
        name: String,
        role: bool,
        action: &ScriptObject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(place) = self.account_place(target, cx) else {
            return;
        };
        let accounts = place.accounts();
        let (verb, to) = (action.verb, action.to);
        if verb == Verb::Drop {
            let statements = [accounts.drop(&name, role)];
            let at = ScriptPlace {
                server: &place.server,
                dialect: place.dialect,
                db: place.database.clone(),
                schema: String::new(),
                name: &name,
            };
            return self.show_script(at, &statements, to, window, cx);
        }
        let quote = cx.global::<Options>().quote(place.dialect);
        let reads = accounts.reads(&name);
        let done = self.servers.update(cx, |servers, _| {
            servers.query_all(&place.server, &place.database, reads)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => return Message::error("Script Object", err).show(window, cx),
                };
                let mut def = accounts.account_def(&name, role, &rows);
                if !role {
                    def.password = "<password>".into();
                }
                let statements = accounts.create(&def, quote);
                let at = ScriptPlace {
                    server: &place.server,
                    dialect: place.dialect,
                    db: place.database.clone(),
                    schema: String::new(),
                    name: &name,
                };
                this.show_script(at, &statements, to, window, cx);
            });
        })
        .detach();
    }

    /// Into the current query window, a new one, or a file.
    fn show_script(
        &mut self,
        place: ScriptPlace,
        statements: &[String],
        to: ScriptTo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let separator = cx.global::<Options>().separator(place.dialect);
        let script = wds_catalog::script(statements, &separator);
        let current = match to {
            ScriptTo::File => {
                return self.save_script(place.server, place.name, script, window, cx, |_, _| {});
            }
            ScriptTo::NewWindow => None,
            ScriptTo::Window => self.work_area().read(cx).current::<QueryWindow>(),
        };
        if let Some(query) = current {
            return query.update(cx, |query, cx| query.insert_script(&script, window, cx));
        }
        self.open_query(
            place.server,
            place.db,
            Some(place.schema),
            &script,
            window,
            cx,
        );
    }

    /// Asks with the platform's dialog where to save `script`, named after
    /// `name`, and saves it there; it opens in the server's script folder,
    /// else where the last one was saved.
    /// Asks where to save `script`, then writes it; `saved` runs once it is
    /// written.
    pub(crate) fn save_script(
        &mut self,
        server: &ServerId,
        name: &str,
        script: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        saved: impl FnOnce(&mut Window, &mut App) + 'static,
    ) {
        let scripts = self
            .registry
            .read(cx)
            .get(server)
            .map(|reg| PathBuf::from(reg.scripts_folder.trim()))
            .filter(|folder| !folder.as_os_str().is_empty() && folder.is_dir());
        let folder = scripts
            .or_else(|| self.last_script_folder.clone())
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let picked = cx.prompt_for_new_path(&folder, Some(&script_file_name(name)));
        cx.spawn_in(window, async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(err)) => {
                    let text = format!("The save dialog did not open: {err}");
                    let _ = this.update_in(cx, |_, window, cx| {
                        Message::error(SCRIPT_TO_FILE, text).show(window, cx)
                    });
                    return;
                }
            };
            let mut text = script;
            if !text.ends_with('\n') {
                text.push('\n');
            }
            let written = wds_servers::files::write_atomic(&path, text.as_bytes());
            let _ = this.update_in(cx, |this, window, cx| match written {
                Ok(()) => {
                    this.last_script_folder = path.parent().map(Path::to_path_buf);
                    let text = format!("Saved to {}", path.display());
                    window.push_notification(Notification::info(text), cx);
                    saved(window, cx);
                }
                Err(err) => {
                    let text = format!("{} could not be saved: {err}", path.display());
                    Message::error(SCRIPT_TO_FILE, text).show(window, cx)
                }
            });
        })
        .detach();
    }

    /// Opens the Query Analyzers the history kept, as they were; those of
    /// servers no longer registered stay kept. A server is found by its ID,
    /// or, kept before IDs, by its name.
    fn restore_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (id, kept) in crate::history::all() {
            let registry = self.registry.read(cx);
            let Some(server) = kept.server_in(registry.servers()).map(|reg| reg.id.clone()) else {
                continue;
            };
            let Some((title, login)) = self.query_title(&server, cx) else {
                continue;
            };
            let read = kept.file.as_deref().map(|path| TextFile::read(path, None));
            let (file, text) = match (kept.file, read) {
                (Some(_), Some(Ok((file, text)))) if !kept.edited => (Some(file), text),
                (Some(_), Some(Ok((file, _)))) => (Some(file), kept.text),
                (Some(path), _) => (Some(TextFile::new(path)), kept.text),
                (None, _) => (None, kept.text),
            };
            let servers = self.servers.downgrade();
            let query = cx.new(|cx| {
                let mut query = QueryWindow::new(
                    servers,
                    server,
                    title,
                    login,
                    kept.database,
                    kept.schema,
                    &text,
                    window,
                    cx,
                );
                query.restored(id, file, kept.edited, cx);
                query.load_databases(false, None, window, cx);
                query
            });
            self.work_area()
                .update(cx, |area, cx| area.open(query, window, cx));
        }
    }

    /// (title, login)
    fn query_title(&self, server: &ServerId, cx: &App) -> Option<(String, String)> {
        self.servers.read(cx).query_title(server)
    }
}

/// Whether `node` lists tables of `db`, or what goes with a dropped one:
/// its constraints, indexes, triggers and rules, and what it referenced.
/// SQL Server's folders list every schema.
fn lists_table_objects(node: &Node, db: &str) -> bool {
    match node {
        Node::Folder {
            db: d,
            folder:
                Folder::Tables
                | Folder::Constraints
                | Folder::Indexes
                | Folder::Triggers
                | Folder::Rules,
            ..
        }
        | Node::ReferencedBy { db: d, .. } => d == db,
        _ => false,
    }
}

/// Whether `node` lists the constraints of `table`, or what dropping one
/// changes: its index, its column's NOT NULL.
fn lists_constraints(node: &Node, db: &str, schema: &str, table: &str) -> bool {
    match node {
        Node::Folder {
            db: d,
            folder: Folder::Constraints | Folder::Indexes,
            ..
        } => d == db,
        Node::TablePart {
            db: d,
            schema: s,
            table: t,
            ..
        }
        | Node::ReferencedBy {
            db: d,
            schema: s,
            table: t,
        } => d == db && s == schema && t == table,
        _ => false,
    }
}

/// An index, or where to create one.
struct IndexTarget {
    server: ServerId,
    db: String,
    schema: String,
    /// Known when the index is listed under its table.
    table: Option<String>,
    index: Option<String>,
}

/// Where a new query window connects.
#[derive(Clone)]
struct Place {
    reg: Registration,
    database: String,
    schema: Option<String>,
}

fn placeholder_panel(text: &'static str, cx: &App) -> AnyElement {
    div()
        .p_3()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.side.is_some() != self.side_shown {
            self.side_shown = self.side.is_some();
            self.refit_areas(cx);
        }
        let theme = cx.theme();
        let ai = ai_place(cx);
        // The AI panel only where its tab is.
        let side = self
            .side
            .filter(|side| *side != SidePanel::Ai || ai == Some(AiPlace::Left));
        let ai_right = ai == Some(AiPlace::Right);
        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::register_server))
            .on_action(cx.listener(Self::server_properties))
            .on_action(cx.listener(Self::disconnect))
            .on_action(cx.listener(Self::connect))
            .on_action(cx.listener(Self::reconnect))
            .on_action(cx.listener(Self::import_data))
            .on_action(cx.listener(|this, _: &ReconnectAllQueries, window, cx| {
                this.disconnect_queries(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &DisconnectAllQueries, window, cx| {
                this.disconnect_queries(false, window, cx)
            }))
            .on_action(cx.listener(Self::register_server_clone))
            .on_action(cx.listener(Self::unregister_server))
            .on_action(cx.listener(Self::server_support_information))
            .on_action(cx.listener(Self::create_schema))
            .on_action(cx.listener(Self::create_view))
            .on_action(cx.listener(Self::view_properties))
            .on_action(cx.listener(Self::alter_view))
            .on_action(cx.listener(Self::drop_view))
            .on_action(cx.listener(Self::create_database))
            .on_action(cx.listener(Self::drop_database))
            .on_action(cx.listener(|this, _: &TakeOffline, window, cx| {
                this.database_task(window, cx, db_admin::take_offline, false)
            }))
            .on_action(cx.listener(|this, _: &BringOnline, window, cx| {
                this.database_task(window, cx, db_admin::bring_online, false)
            }))
            .on_action(cx.listener(|this, _: &ShrinkDatabase, window, cx| {
                this.database_task(window, cx, db_admin::shrink_database, false)
            }))
            .on_action(cx.listener(|this, _: &ShrinkFiles, window, cx| {
                this.database_task(window, cx, db_admin::shrink_files, false)
            }))
            .on_action(cx.listener(|this, _: &BackUpDatabase, window, cx| {
                this.database_task(window, cx, db_admin::backup, false)
            }))
            .on_action(cx.listener(|this, _: &RestoreDatabase, window, cx| {
                this.database_task(window, cx, db_admin::restore, true)
            }))
            .on_action(cx.listener(|this, _: &DetachDatabase, window, cx| {
                this.database_task(window, cx, detach_dialog::detach, false)
            }))
            .on_action(cx.listener(|this, _: &AttachDatabase, window, cx| {
                this.database_task(window, cx, detach_dialog::attach, true)
            }))
            .on_action(cx.listener(Self::database_properties))
            .on_action(cx.listener(Self::data_compare))
            .on_action(cx.listener(Self::schema_script_generator))
            .on_action(cx.listener(Self::server_script_generator))
            .on_action(cx.listener(Self::er_diagram_generator))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::open_recent))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::data_masking))
            .on_action(cx.listener(Self::export_data))
            .on_action(cx.listener(Self::schema_compare))
            .on_action(cx.listener(Self::database_synchronization))
            .on_action(cx.listener(Self::random_data_generator))
            .on_action(cx.listener(Self::drop_schema))
            .on_action(cx.listener(Self::schema_properties))
            .on_action(cx.listener(Self::script_object))
            .on_action(cx.listener(Self::run_command))
            .on_action(cx.listener(|_, _: &ShowSettings, window, cx| {
                options_dialog::open(options::GENERAL_APPEARANCE, window, cx)
            }))
            .on_action(cx.listener(Self::scripting_options))
            .on_action(cx.listener(Self::query_analyzer))
            .on_action(cx.listener(Self::query_analyzer_as))
            .on_action(cx.listener(Self::select_rows))
            .on_action(cx.listener(Self::edit_table_data))
            .on_action(cx.listener(Self::create_table))
            .on_action(cx.listener(Self::alter_table))
            .on_action(cx.listener(Self::drop_table))
            .on_action(cx.listener(Self::table_properties))
            .on_action(cx.listener(Self::create_index))
            .on_action(cx.listener(Self::alter_index))
            .on_action(cx.listener(Self::drop_index))
            .on_action(cx.listener(Self::index_properties))
            .on_action(cx.listener(Self::drop_constraint))
            .on_action(cx.listener(|this, _: &CreateTrigger, window, cx| {
                this.create_trigger(Kind::Trigger, window, cx)
            }))
            .on_action(cx.listener(|this, _: &AlterTrigger, window, cx| {
                this.alter_trigger(Kind::Trigger, window, cx)
            }))
            .on_action(cx.listener(|this, _: &DropTrigger, window, cx| {
                this.drop_trigger(Kind::Trigger, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CreateRule, window, cx| {
                this.create_trigger(Kind::Rule, window, cx)
            }))
            .on_action(cx.listener(|this, _: &AlterRule, window, cx| {
                this.alter_trigger(Kind::Rule, window, cx)
            }))
            .on_action(cx.listener(|this, _: &DropRule, window, cx| {
                this.drop_trigger(Kind::Rule, window, cx)
            }))
            .on_action(cx.listener(|this, _: &TriggerProperties, window, cx| {
                this.trigger_properties(Kind::Trigger, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RuleProperties, window, cx| {
                this.trigger_properties(Kind::Rule, window, cx)
            }))
            .on_action(cx.listener(Self::routine_properties))
            .on_action(cx.listener(Self::debug_procedure))
            .on_action(cx.listener(Self::operator_properties))
            .on_action(cx.listener(Self::sequence_properties))
            .on_action(cx.listener(Self::domain_properties))
            .on_action(cx.listener(Self::datatype_properties))
            .on_action(cx.listener(Self::create_routine))
            .on_action(cx.listener(Self::create_datatype))
            .on_action(cx.listener(Self::alter_datatype))
            .on_action(cx.listener(Self::drop_datatype))
            .on_action(cx.listener(|this, _: &ImportFromAds, window, cx| {
                ads_import_dialog::open(this.registry.clone(), window, cx)
            }))
            .on_action(cx.listener(Self::new_server_group))
            .on_action(cx.listener(Self::rename_server_group))
            .on_action(cx.listener(Self::delete_server_group))
            .on_action(cx.listener(Self::move_to_server_group))
            .on_action(cx.listener(Self::create_domain))
            .on_action(cx.listener(Self::alter_domain))
            .on_action(cx.listener(Self::drop_domain))
            .on_action(cx.listener(Self::create_sequence))
            .on_action(cx.listener(Self::alter_database))
            .on_action(cx.listener(Self::create_tablespace))
            .on_action(cx.listener(Self::alter_tablespace))
            .on_action(cx.listener(Self::tablespace_properties))
            .on_action(cx.listener(Self::drop_tablespace))
            .on_action(cx.listener(Self::create_bound))
            .on_action(cx.listener(Self::alter_bound))
            .on_action(cx.listener(Self::bound_properties))
            .on_action(cx.listener(Self::drop_bound))
            .on_action(cx.listener(Self::create_with_fields))
            .on_action(cx.listener(Self::drop_with_fields))
            .on_action(cx.listener(Self::alter_with_fields))
            .on_action(cx.listener(Self::fields_properties))
            .on_action(cx.listener(Self::create_event))
            .on_action(cx.listener(Self::alter_event))
            .on_action(cx.listener(Self::event_properties))
            .on_action(cx.listener(Self::drop_event))
            .on_action(cx.listener(Self::create_synonym))
            .on_action(cx.listener(Self::alter_synonym))
            .on_action(cx.listener(Self::synonym_properties))
            .on_action(cx.listener(Self::drop_synonym))
            .on_action(cx.listener(Self::alter_sequence))
            .on_action(cx.listener(Self::drop_sequence))
            .on_action(cx.listener(Self::create_operator))
            .on_action(cx.listener(Self::alter_operator))
            .on_action(cx.listener(Self::drop_operator))
            .on_action(cx.listener(Self::create_aggregate))
            .on_action(cx.listener(Self::alter_aggregate))
            .on_action(cx.listener(Self::drop_aggregate))
            .on_action(cx.listener(Self::aggregate_properties))
            .on_action(cx.listener(Self::alter_routine))
            .on_action(cx.listener(Self::drop_routine))
            .on_action(cx.listener(Self::create_role))
            .on_action(cx.listener(Self::create_user))
            .on_action(cx.listener(Self::alter_account))
            .on_action(cx.listener(Self::drop_account))
            // Without focus in a Query Analyzer, the one showing.
            .on_action(cx.listener(|this, _: &SaveResults, window, cx| {
                match this.work_area().read(cx).current::<QueryWindow>() {
                    Some(query) => {
                        query.update(cx, |query, cx| query.save_results(None, window, cx))
                    }
                    None => window.push_notification(
                        Notification::info("Open a Query Analyzer window with results to save."),
                        cx,
                    ),
                }
            }))
            .on_action(cx.listener(|_, _: &Execute, window, cx| {
                window.push_notification(
                    Notification::info("Open a Query Analyzer window to execute."),
                    cx,
                )
            }))
            .on_action(cx.listener(Self::pending))
            .on_action(cx.listener(Self::about))
            .on_action(cx.listener(Self::keyboard_shortcuts))
            .on_action(cx.listener(Self::toggle_all_panels))
            .on_action(cx.listener(Self::restore_panel_layout))
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| window.remove_window()))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                this.work_area()
                    .update(cx, |area, cx| area.cycle(1, window, cx))
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.work_area()
                    .update(cx, |area, cx| area.ask_close_active(window, cx))
            }))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.work_area()
                    .update(cx, |area, cx| area.cycle(-1, window, cx))
            }))
            .on_action(cx.listener(|this, _: &ToggleServerPanel, window, cx| {
                this.toggle(SidePanel::Servers, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleFilePanel, window, cx| {
                this.toggle(SidePanel::Files, window, cx)
            }))
            .on_action(cx.listener(Self::toggle_ai_panel))
            .on_action(cx.listener(Self::query_builder))
            .on_action(cx.listener(|this, _: &ToggleProjectPanel, window, cx| {
                this.toggle(SidePanel::Projects, window, cx)
            }))
            .when(!cfg!(target_os = "macos"), |el| {
                el.child(
                    div()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(self.menu_bar.clone()),
                )
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_side_tabs(cx))
                    .child(
                        div().flex_1().min_w_0().h_full().child(
                            h_resizable("workspace")
                                .with_state(&self.side_split)
                                .child(
                                    resizable_panel()
                                        .size(px(300.))
                                        .flex_none()
                                        .size_range(px(180.)..Pixels::MAX)
                                        .visible(side.is_some())
                                        .when_some(side, |panel, side| {
                                            panel.child(self.render_side_panel(side, cx))
                                        }),
                                )
                                // A wide document scrolls inside the area, not
                                // past the window.
                                .child(
                                    resizable_panel().min_w_0().overflow_hidden().child(
                                        h_resizable("work-areas")
                                            .with_state(&self.area_split)
                                            .children((0..self.areas.len()).map(|ix| {
                                                resizable_panel()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .child(self.render_area(ix, cx))
                                            })),
                                    ),
                                )
                                .child(
                                    resizable_panel()
                                        .size(px(400.))
                                        .flex_none()
                                        .size_range(px(280.)..Pixels::MAX)
                                        .visible(self.ai_shown && ai_right)
                                        .when(self.ai_shown && ai_right, |panel| {
                                            panel.child(self.render_ai_panel(cx))
                                        }),
                                ),
                        ),
                    )
                    .when(ai_right, |el| el.child(self.render_right_tabs(cx))),
            )
    }
}

/// Settings › Scripting, for PostgreSQL.
pub(crate) fn script_options(options: &Options, dialect: Dialect) -> ScriptOptions {
    ScriptOptions {
        quote: options.quote(dialect),
        qualify: options.qualify(dialect),
        indent: options.text("scripting.indentation").parse().unwrap_or(4),
        drop_first: options.check(options::DROP_ON_CREATE),
        conditional_drop: options.check("scripting.conditional_drop_tables"),
        grants: options.check("scripting.grant_on_create"),
        format_select: options.check("scripting.format_select"),
    }
}

/// The database and object a node scripts.
const SCRIPT_TO_FILE: &str = "Script Object to File";

/// Where a script goes, and what it is of.
struct ScriptPlace<'a> {
    server: &'a ServerId,
    dialect: Dialect,
    db: String,
    schema: String,
    /// The object scripted, which names its file.
    name: &'a str,
}

/// `name` as a file name every system takes, with `.sql` after it.
/// The database that lists a Users or Roles folder, or a user or role.
fn database_account(node: &Node) -> Option<String> {
    match node {
        Node::Roles { db, .. } | Node::Role { db, .. } => db.clone(),
        _ => None,
    }
}

/// The user or role a node is, and whether it is a role.
fn account_of(node: &Node) -> Option<(String, bool)> {
    match node {
        Node::Role { name, login, .. } => Some((name.clone(), !login)),
        _ => None,
    }
}

fn script_file_name(name: &str) -> String {
    let name: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let name = name.trim_matches(['.', ' ']);
    format!("{}.sql", if name.is_empty() { "script" } else { name })
}

/// The kind of the server's own objects a tree node is of, or lists, and
/// the object when it is one.
fn server_object(node: &Node) -> (Option<Folder>, Option<String>) {
    match node {
        Node::Databases => (Some(Folder::Databases), None),
        Node::Database { db } => (Some(Folder::Databases), Some(db.clone())),
        Node::Roles { logins, .. } => (Some(account_folder(*logins)), None),
        Node::Role { name, login, .. } => (Some(account_folder(*login)), Some(name.clone())),
        Node::Tablespaces => (Some(Folder::Tablespaces), None),
        Node::Tablespace { name } => (Some(Folder::Tablespaces), Some(name.clone())),
        Node::Folder { folder, .. } if folder.is_server_level() => (Some(*folder), None),
        Node::Object { folder, name, .. } if folder.is_server_level() => {
            (Some(*folder), Some(name.clone()))
        }
        _ => (None, None),
    }
}

fn account_folder(logins: bool) -> Folder {
    if logins { Folder::Users } else { Folder::Roles }
}

fn scripted(node: &Node) -> Option<(String, Scripted)> {
    let object = |db: &String, folder, schema: &String, name: &String, table: &String| {
        Some((
            db.clone(),
            Scripted {
                folder,
                schema: schema.clone(),
                name: name.clone(),
                table: table.clone(),
            },
        ))
    };
    match node {
        Node::Schema { db, schema } => object(db, None, schema, schema, &String::new()),
        Node::Item {
            db,
            schema,
            table,
            kind: kind @ (Kind::Index | Kind::Constraint | Kind::Trigger | Kind::Rule),
            name,
            ..
        } => {
            let folder = match kind {
                Kind::Index => Folder::Indexes,
                Kind::Constraint => Folder::Constraints,
                Kind::Trigger => Folder::Triggers,
                _ => Folder::Rules,
            };
            object(db, Some(folder), schema, name, table)
        }
        Node::Object {
            db,
            schema,
            folder,
            name,
            table,
        } => object(db, Some(*folder), schema, name, table),
        // Of the server: run in the registered database.
        Node::Tablespace { name } => object(
            &String::new(),
            Some(Folder::Tablespaces),
            &String::new(),
            name,
            &String::new(),
        ),
        Node::Process { pid, .. } => object(
            &String::new(),
            Some(Folder::Processes),
            &String::new(),
            pid,
            &String::new(),
        ),
        _ => None,
    }
}

struct SelectedView {
    server: ServerId,
    db: String,
    schema: String,
    name: String,
    materialized: bool,
    dialect: Dialect,
}

#[cfg(test)]
mod tests {
    use super::script_file_name;

    #[test]
    fn names_script_files() {
        assert_eq!(script_file_name("STATIONS"), "STATIONS.sql");
        assert_eq!(script_file_name("a/b:c*?"), "a_b_c__.sql");
        assert_eq!(script_file_name(" .. "), "script.sql");
    }
}
