//! The main menu bar. Structure and order follow Aqua Data Studio's menus
//! as seen in the running application; the keys are Water Data Studio's,
//! which [`keymap`]'s profiles change. Items without an implementation
//! dispatch [`Pending`], which says so.
//!
//! On macOS the menu bar starts with the application menu, as macOS apps'
//! does: About, Settings, Services, Hide and Quit. Elsewhere Settings and
//! Exit are in File, and About in Help.

use gpui_kit::component::GlobalState;
use gpui_kit::component::WindowExt;
use gpui_kit::component::input::{
    Copy, Cut, Paste, Redo, Replace, Search, SelectAll, ShowCompletions, Undo,
};
use gpui_kit::component::notification::Notification;
use gpui_kit::{
    Action, App, Global, Menu, MenuItem, SharedString, SystemMenuType, Window, actions,
};
use serde_json::Value;

use crate::keymap::{self, Command, Place};
use crate::options::{self, Options};

actions!(
    wds,
    [
        RegisterServer,
        RegisterServerClone,
        UnregisterServer,
        ServerProperties,
        ServerSupportInformation,
        Connect,
        Disconnect,
        Reconnect,
        Refresh,
        ShowSettings,
        QueryAnalyzer,
        QueryAnalyzerAs,
        QueryBuilder,
        Execute,
        ExecuteCurrent,
        ExecuteExplain,
        ExecuteExplainAnalyze,
        StopQuery,
        ToggleAutoCommit,
        CommitTransaction,
        RollbackTransaction,
        ToggleServerOutput,
        ToggleParameters,
        ReconnectQuery,
        DisconnectQuery,
        ChangeServer,
        ReconnectAllQueries,
        DisconnectAllQueries,
        FormatStatement,
        FormatScript,
        Describe,
        FindNext,
        FindPrevious,
        FindWordAtCaret,
        Fold,
        Unfold,
        FoldAll,
        UnfoldAll,
        FoldSelection,
        UnfoldSelection,
        KeyboardShortcuts,
        ToLowerCase,
        ToUpperCase,
        NewSelect,
        NewInsert,
        NewUpdate,
        NewDelete,
        FillInColumns,
        FillInAliasedColumns,
        FillInValues,
        ToggleLineComment,
        ToggleBlockComment,
        ToggleStatementComment,
        SqlToUpperCase,
        SqlToLowerCase,
        KeywordsUpperNamesLower,
        ConvertToValueList,
        ToggleAutoComplete,
        RefreshAutoSchema,
        ToggleServerPanel,
        ToggleFilePanel,
        ToggleProjectPanel,
        ToggleAllPanels,
        ToggleAiPanel,
        RestorePanelLayout,
        NextTab,
        PreviousTab,
        CloseTab,
        DataCompare,
        SchemaScriptGenerator,
        ServerScriptGenerator,
        ErDiagramGenerator,
        DataMasking,
        ExportData,
        ImportData,
        SchemaCompare,
        DatabaseSynchronization,
        RandomDataGenerator,
        CopyWithHeaders,
        ResultsGrid,
        ResultsText,
        ResultsToggle,
        SaveResults,
        ImportFromAds,
        Open,
        ClearRecent,
        Save,
        SaveAs,
        ResultsForm,
        OnlineDocumentation,
        ViewValue,
        NewWindow,
        CloseWindow,
        Quit,
        About,
        Hide,
        HideOthers,
        ShowAll
    ]
);

/// File › Open Recent's file.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = wds, no_json)]
pub struct OpenRecent {
    pub path: SharedString,
}

/// The type of the server selected in the tree, whose tools Server › DBA
/// Tools shows.
#[derive(Default)]
pub struct MenuServer(Option<String>);

impl Global for MenuServer {}

/// Shows the DBA Tools of `server_type` in the Server menu.
pub fn set_server_type(server_type: Option<String>, cx: &mut App) {
    if cx.try_global::<MenuServer>().map(|m| &m.0) != Some(&server_type) {
        cx.set_global(MenuServer(server_type));
        refresh(cx);
    }
}

/// The Query Analyzer last focused, as the Query menu's checked items
/// show it.
#[derive(Clone, Copy, PartialEq)]
pub struct MenuQuery {
    /// Each statement commits as it ends.
    pub auto_commit: bool,
    /// What the server prints shows, where it has DBMS_OUTPUT.
    pub server_output: Option<bool>,
}

impl Default for MenuQuery {
    fn default() -> Self {
        Self {
            auto_commit: true,
            server_output: None,
        }
    }
}

impl Global for MenuQuery {}

pub fn set_query(query: MenuQuery, cx: &mut App) {
    if cx.try_global::<MenuQuery>() != Some(&query) {
        cx.set_global(query);
        refresh(cx);
    }
}

/// A menu entry that is laid out but not implemented yet. The menu name
/// keeps same-named items (Server › Reconnect, Query › Reconnect) apart,
/// so each gets only its own shortcut.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = wds, no_json)]
pub struct Pending {
    /// Menu path, e.g. "File" or "File › New".
    pub menu: SharedString,
    pub item: SharedString,
}

impl Pending {
    /// Says the item is not available yet.
    pub fn notify(&self, window: &mut Window, cx: &mut App) {
        window.push_notification(
            Notification::info(format!(
                "{} › {} is not available yet.",
                self.menu, self.item
            )),
            cx,
        );
    }
}

/// The server tree's key context.
pub const SERVER_TREE: &str = "ServerTree";
/// The key context of a Query Analyzer.
pub const QUERY_WINDOW: &str = "QueryWindow";

/// Builds menu items and collects their commands, with Water Data Studio's
/// keys; [`keymap`] binds the keys the user's profile gives them.
#[derive(Default)]
struct Builder {
    commands: Vec<Command>,
    /// The menus' paths in their order, a menu before its submenus.
    groups: Vec<SharedString>,
    /// The item being built is not available yet.
    pending: bool,
    /// Path of the menu being built, e.g. "File › New".
    menu: SharedString,
    mac: bool,
    auto_complete: bool,
    /// Runs ask for the values of their parameters.
    parameters: bool,
    query: MenuQuery,
    /// Aqua Data Studio has registered servers here, to import.
    ads: bool,
    /// The files File › Open Recent lists, newest first.
    recent: Vec<String>,
    /// The selected server's type.
    server_type: Option<String>,
}

impl Builder {
    fn bind<A: Action + Clone>(
        &mut self,
        label: &'static str,
        keys: &str,
        action: A,
        place: Place,
    ) -> MenuItem {
        let id = match self.pending {
            true => format!("{} › {label}", self.menu),
            false => action.name().to_owned(),
        };
        self.record(
            id,
            self.menu.clone(),
            label,
            keys,
            action.boxed_clone(),
            place,
        );
        MenuItem::action(label, action)
    }

    /// A command in several menus has the keys of all.
    fn record(
        &mut self,
        id: String,
        group: SharedString,
        label: &'static str,
        keys: &str,
        action: Box<dyn Action>,
        place: Place,
    ) {
        if !self.groups.contains(&group) {
            if let Some((menu, _)) = group.rsplit_once(" › ")
                && !self.groups.iter().any(|known| known == menu)
            {
                self.groups.push(menu.to_owned().into());
            }
            self.groups.push(group.clone());
        }
        let entry = (group, SharedString::from(label));
        match self.commands.iter_mut().find(|command| command.id == id) {
            Some(command) => {
                if !command.entries.contains(&entry) {
                    command.entries.push(entry);
                }
                if !keys.is_empty() {
                    command.spec = match command.spec.is_empty() {
                        true => keys.to_owned(),
                        false => format!("{} | {keys}", command.spec),
                    };
                }
            }
            None => self.commands.push(Command {
                id: id.into(),
                entries: vec![entry],
                place,
                action,
                spec: keys.to_owned(),
                pending: self.pending,
            }),
        }
    }

    /// Keys of no menu item: the server tree's, the grids', the editor's.
    fn others(&mut self) {
        let mut other = |group: &'static str, label, keys, action: Box<dyn Action>, place| {
            let id = format!("{group} › {label}");
            self.record(id, group.into(), label, keys, action, place);
        };
        other(
            "Servers Panel",
            "Refresh",
            "f5",
            Box::new(Refresh),
            Place::ServerTree,
        );
        other(
            "Files Panel",
            "Refresh",
            "f5",
            Box::new(Refresh),
            Place::FileTree,
        );
        other(
            "Files Panel",
            "Delete",
            "pc:delete | mac:cmd-backspace",
            Box::new(crate::files_panel::DeleteFile),
            Place::FileTree,
        );
        other(
            "Editor",
            "Show Completions",
            "ctrl-space | mac:alt-escape",
            Box::new(ShowCompletions),
            Place::Editor,
        );
        other("Grids", "Copy", "secondary-c", Box::new(Copy), Place::Grid);
        other(
            "Grids",
            "Copy with Headers",
            "secondary-shift-c",
            Box::new(CopyWithHeaders),
            Place::Grid,
        );
        other(
            "Grids",
            "Select All",
            "secondary-a",
            Box::new(SelectAll),
            Place::Grid,
        );
        other(
            "Grids",
            "View Value",
            "shift-enter",
            Box::new(ViewValue),
            Place::Grid,
        );
        other(
            "Grids",
            "Edit Cell",
            "f2",
            Box::new(crate::result_grid::EditCell),
            Place::Grid,
        );
        other(
            "Grids",
            "Add Row",
            "pc:insert",
            Box::new(crate::result_grid::AddRow),
            Place::Grid,
        );
        other(
            "Grids",
            "Remove Rows",
            "pc:delete | mac:cmd-backspace",
            Box::new(crate::result_grid::RemoveRows),
            Place::Grid,
        );
        other(
            "ER Diagrams",
            "Remove from Diagram",
            "pc:delete | mac:backspace",
            Box::new(crate::er_view::RemoveFromDiagram),
            Place::Diagram,
        );
    }

    fn action<A: Action + Clone>(
        &mut self,
        label: &'static str,
        keys: &str,
        action: A,
    ) -> MenuItem {
        self.bind(label, keys, action, Place::Anywhere)
    }

    fn pending(&mut self, label: &'static str, keys: &str) -> MenuItem {
        self.pending_in(label, keys, Place::Anywhere)
    }

    fn pending_in(&mut self, label: &'static str, keys: &str, place: Place) -> MenuItem {
        let menu = self.menu.clone();
        let item = label.into();
        self.pending = true;
        let pending = self.bind(label, keys, Pending { menu, item }, place);
        self.pending = false;
        pending
    }

    /// A Query Analyzer command; its keys edit text, so they work only there.
    fn query_action<A: Action + Clone>(
        &mut self,
        label: &'static str,
        keys: &str,
        action: A,
    ) -> MenuItem {
        self.bind(label, keys, action, Place::QueryWindow)
    }

    fn document_action<A: Action + Clone>(
        &mut self,
        label: &'static str,
        keys: &str,
        action: A,
    ) -> MenuItem {
        self.bind(label, keys, action, Place::Documents)
    }

    /// Keys of an editor's own, which the panels' keys leave to it.
    fn editor_pending(&mut self, label: &'static str, keys: &str) -> MenuItem {
        self.pending_in(label, keys, Place::Editor)
    }

    /// A command on the server tree's selection. Its keys (Delete, Insert, …)
    /// also edit text, so they work only while the tree has focus.
    fn tree_action<A: Action + Clone>(
        &mut self,
        label: &'static str,
        keys: &str,
        action: A,
    ) -> MenuItem {
        self.bind(label, keys, action, Place::ServerTree)
    }

    fn tree_pending(&mut self, label: &'static str, keys: &str) -> MenuItem {
        self.pending_in(label, keys, Place::ServerTree)
    }

    fn submenu(
        &mut self,
        label: &'static str,
        items: impl FnOnce(&mut Self) -> Vec<MenuItem>,
    ) -> MenuItem {
        let parent = self.menu.clone();
        self.menu = format!("{parent} › {label}").into();
        let items = items(self);
        self.menu = parent;
        MenuItem::submenu(Menu::new(label).items(items))
    }

    /// The recent files, then Clear Recent.
    fn open_recent(&mut self) -> MenuItem {
        let files: Vec<MenuItem> = self
            .recent
            .iter()
            .map(|path| {
                let name = std::path::Path::new(path)
                    .file_name()
                    .map_or(path.clone(), |name| name.to_string_lossy().into_owned());
                let path = SharedString::from(path.clone());
                MenuItem::action(name, OpenRecent { path })
            })
            .collect();
        let none = files.is_empty();
        self.submenu("Open Recent", move |b| {
            files
                .into_iter()
                .chain((!none).then(MenuItem::separator))
                .chain([b.action("Clear Recent", "", ClearRecent).disabled(none)])
                .collect()
        })
    }

    /// The selected server's DBA tools.
    fn dba_tools(&mut self) -> MenuItem {
        let server_type = self.server_type.clone();
        self.submenu("DBA Tools", move |b| {
            let Some(kind) = server_type else {
                return vec![MenuItem::action("No server selected", About).disabled(true)];
            };
            let mut items = crate::servers::dialect(&kind)
                .and_then(|dialect| dialect.admin())
                .map(|admin| b.database_tasks(admin.tasks()))
                .unwrap_or_default();
            if crate::servers::is_postgres(&kind) {
                if !items.is_empty() {
                    items.push(MenuItem::separator());
                }
                items.extend(b.grouped(POSTGRES_DBA_TOOLS));
            }
            if items.is_empty() {
                items.push(b.pending("Not available yet", ""));
            }
            items
        })
    }

    /// The database tasks a dialect has, as the tree's Tasks menu.
    fn database_tasks(&mut self, tasks: wds_catalog::admin::Tasks) -> Vec<MenuItem> {
        use crate::tree_menu::{
            AttachDatabase, BackUpDatabase, BringOnline, DetachDatabase, RestoreDatabase,
            ShrinkDatabase, ShrinkFiles, TakeOffline,
        };
        let mut groups = vec![Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        if tasks.offline {
            groups[0].push(self.action("Take Offline…", "", TakeOffline));
            groups[0].push(self.action("Bring Online", "", BringOnline));
        }
        if tasks.detach {
            groups[3].push(self.action("Detach…", "", DetachDatabase));
            groups[3].push(self.action("Attach Database…", "", AttachDatabase));
        }
        if tasks.shrink_database {
            groups[1].push(self.action("Shrink Database…", "", ShrinkDatabase));
        }
        if tasks.shrink_files {
            groups[1].push(self.action("Shrink Files…", "", ShrinkFiles));
        }
        if tasks.backup {
            groups[2].push(self.action("Back Up…", "", BackUpDatabase));
        }
        if tasks.restore {
            groups[2].push(self.action("Restore…", "", RestoreDatabase));
        }
        let mut items = Vec::new();
        for group in groups.into_iter().filter(|group| !group.is_empty()) {
            if !items.is_empty() {
                items.push(MenuItem::separator());
            }
            items.extend(group);
        }
        items
    }

    /// Items without shortcuts, with a separator between groups.
    fn grouped(&mut self, groups: &[&[&'static str]]) -> Vec<MenuItem> {
        let mut items = Vec::new();
        for (ix, group) in groups.iter().enumerate() {
            if ix > 0 {
                items.push(MenuItem::separator());
            }
            items.extend(group.iter().map(|label| self.pending(label, "")));
        }
        items
    }
}

fn menu(
    b: &mut Builder,
    name: &'static str,
    items: impl FnOnce(&mut Builder) -> Vec<MenuItem>,
) -> Menu {
    b.menu = name.into();
    Menu::new(name).items(items(b))
}

/// Server › DBA Tools of PostgreSQL, in groups. The server tree's menus
/// offer the same.
pub const POSTGRES_DBA_TOOLS: &[&[&str]] = &[
    &["Instance Manager"],
    &["Storage Manager", "Security Manager", "Session Manager"],
];

/// The application menu, which macOS titles with the app's name.
fn app_menu(b: &mut Builder) -> Menu {
    let sep = MenuItem::separator;
    menu(b, "Water Data Studio", |b| {
        vec![
            b.action("About Water Data Studio", "", About),
            sep(),
            b.action("Settings...", "secondary-,", ShowSettings),
            b.pending("Check for Updates...", ""),
            sep(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            sep(),
            b.action("Hide Water Data Studio", "cmd-h", Hide),
            b.action("Hide Others", "cmd-alt-h", HideOthers),
            b.action("Show All", "", ShowAll),
            sep(),
            b.action("Quit Water Data Studio", "cmd-q", Quit),
        ]
    })
}

fn build(b: &mut Builder) -> Vec<Menu> {
    let sep = MenuItem::separator;
    let mac = b.mac;
    let mut menus: Vec<Menu> = mac.then(|| app_menu(b)).into_iter().collect();
    menus.extend([
        menu(b, "File", |b| {
            vec![
                b.submenu("New", |b| {
                    vec![
                        b.action("Query Analyzer", "secondary-n", QueryAnalyzer),
                        b.pending("Query Analyzer Clone", ""),
                        b.pending("Query Analyzer Clone with Content", ""),
                        MenuItem::separator(),
                        b.action("Query Builder", "secondary-k b", QueryBuilder),
                        b.action("ER Diagram", "", ErDiagramGenerator),
                        b.pending("Project", ""),
                    ]
                }),
                b.action("Open...", "", Open),
                b.open_recent(),
                sep(),
                b.pending("New in Current Window", ""),
                b.pending("Open in Current Window", "secondary-o"),
                sep(),
                b.action("Save", "secondary-s", Save),
                b.action("Save As...", "secondary-shift-s", SaveAs),
                b.pending("Save All", ""),
                b.action("Save Results", "secondary-r", SaveResults),
                sep(),
                b.pending("Print", "secondary-p"),
                sep(),
                b.pending("Mount Directory", ""),
                b.pending("Unmount Directory", ""),
                sep(),
            ]
            .into_iter()
            .chain(
                b.ads
                    .then(|| {
                        [
                            b.action("Import from Aqua Data Studio...", "", ImportFromAds),
                            sep(),
                        ]
                    })
                    .into_iter()
                    .flatten(),
            )
            .chain([
                b.action("New Window", "secondary-shift-n", NewWindow),
                b.pending("Set Window Title", ""),
                sep(),
                b.pending("Proxy Settings", ""),
            ])
            .chain((!mac).then(|| b.action("Settings", "secondary-,", ShowSettings)))
            .chain([
                sep(),
                b.action("Close Window", "pc:alt-f4 | mac:cmd-shift-w", CloseWindow),
            ])
            .chain((!mac).then(|| b.action("Exit", "linux:ctrl-q", Quit)))
            .collect()
        }),
        menu(b, "Edit", |b| {
            vec![
                b.action("Cut", "", Cut),
                b.action("Copy", "", Copy),
                b.action("Paste", "", Paste),
                b.pending("Paste ...", "secondary-shift-v"),
                sep(),
                b.action("Undo", "", Undo),
                b.action("Redo", "secondary-shift-z | pc:ctrl-y", Redo),
                sep(),
                b.action("Select All", "", SelectAll),
                sep(),
                b.action("Find", "secondary-f", Search),
                b.document_action("Find Next", "pc:f3 | mac:cmd-g", FindNext),
                b.document_action(
                    "Find Previous",
                    "pc:shift-f3 | mac:cmd-shift-g",
                    FindPrevious,
                ),
                b.action("Replace", "pc:secondary-h | mac:cmd-alt-f", Replace),
                b.document_action(
                    "Find Word at Caret",
                    "pc:secondary-f3 | mac:cmd-e",
                    FindWordAtCaret,
                ),
                b.pending("Go to Line...", "pc:secondary-g | mac:ctrl-g"),
                sep(),
                b.pending("Toggle Bookmark", "secondary-k secondary-k"),
                b.pending("Previous Bookmark", "secondary-k secondary-p"),
                b.pending("Next Bookmark", "secondary-k secondary-n"),
                sep(),
                b.query_action("Text to Lower Case", "secondary-l", ToLowerCase),
                b.query_action("Text to Upper Case", "secondary-u", ToUpperCase),
                sep(),
                b.submenu("Code Folding", |b| {
                    vec![
                        b.query_action("Collapse", "secondary-shift-[", Fold),
                        b.query_action("Expand", "secondary-shift-]", Unfold),
                        MenuItem::separator(),
                        b.query_action("Collapse All", "secondary-k secondary-0", FoldAll),
                        b.query_action("Expand All", "secondary-k secondary-j", UnfoldAll),
                        MenuItem::separator(),
                        b.query_action(
                            "Collapse Selection",
                            "secondary-k secondary-,",
                            FoldSelection,
                        ),
                        b.query_action(
                            "Expand Selection",
                            "secondary-k secondary-.",
                            UnfoldSelection,
                        ),
                    ]
                }),
                sep(),
                b.editor_pending("Next Highlighted Error", "f8"),
                b.pending("Previous Highlighted Error", "shift-f8"),
                sep(),
                b.pending("Next Change", "alt-f5"),
                b.pending("Previous Change", "shift-alt-f5"),
            ]
        }),
        menu(b, "Server", |b| {
            vec![
                b.pending("New Server Group", ""),
                b.tree_pending("Delete Server Group", "pc:delete | mac:cmd-backspace"),
                sep(),
                b.tree_action("Register Server", "pc:insert", RegisterServer),
                b.tree_action(
                    "Register Server Clone",
                    "pc:shift-insert",
                    RegisterServerClone,
                ),
                b.tree_action(
                    "Unregister Server",
                    "pc:delete | mac:cmd-backspace",
                    UnregisterServer,
                ),
                sep(),
                b.tree_action("Connect", "pc:secondary-insert | mac:cmd-down", Connect),
                b.tree_action("Disconnect", "secondary-delete", Disconnect),
                b.action("Reconnect", "", Reconnect),
                sep(),
                b.action("Server Properties", "secondary-shift-p", ServerProperties),
                b.action("Support Information", "", ServerSupportInformation),
                sep(),
                b.dba_tools(),
            ]
        }),
        menu(b, "Query", |b| {
            vec![
                b.pending("Parse", "pc:secondary-f5"),
                b.action("Execute", "mac:cmd-enter | f5 | pc:secondary-e", Execute),
                b.submenu("Results", |b| {
                    vec![
                        b.query_action("Show or Hide", "secondary-shift-h", ResultsToggle),
                        MenuItem::separator(),
                        b.query_action("Grid", "pc:secondary-shift-g | mac:cmd-alt-g", ResultsGrid),
                        b.query_action("Form", "secondary-shift-f", ResultsForm),
                        b.query_action("Text", "secondary-shift-t", ResultsText),
                    ]
                }),
                b.query_action(
                    "Execute Current",
                    "pc:secondary-enter | mac:ctrl-enter",
                    ExecuteCurrent,
                ),
                b.query_action("Execute Explain", "secondary-shift-enter", ExecuteExplain),
                b.query_action("Execute Explain Analyze", "", ExecuteExplainAnalyze),
                b.query_action("Stop", "mac:cmd-. | shift-f5", StopQuery),
                sep(),
                b.query_action("Describe", "secondary-d", Describe),
                b.action("Ask for Parameters", "", ToggleParameters)
                    .checked(b.parameters),
                sep(),
                b.query_action("Auto Commit", "secondary-shift-a", ToggleAutoCommit)
                    .checked(b.query.auto_commit),
                b.query_action("Commit", "secondary-shift-c", CommitTransaction),
                b.query_action("Rollback", "secondary-shift-r", RollbackTransaction),
                sep(),
                b.query_action("Reconnect", "pc:secondary-shift-insert", ReconnectQuery),
                b.query_action("Disconnect", "", DisconnectQuery),
                b.query_action("Change Server...", "", ChangeServer),
                b.action("Reconnect All Windows", "", ReconnectAllQueries),
                b.action("Disconnect All Windows", "", DisconnectAllQueries),
                sep(),
                b.action("Auto Complete", "", ToggleAutoComplete)
                    .checked(b.auto_complete),
                b.pending("Auto On All Schemas", "secondary-shift-o"),
                b.action(
                    "Refresh Auto Schema",
                    "secondary-shift-e",
                    RefreshAutoSchema,
                ),
                sep(),
                b.pending("SQL History", "secondary-k h"),
                sep(),
                b.pending("Show Text", "secondary-shift-f7"),
                b.pending("Show Text History", "secondary-shift-f8"),
                b.query_action("Show DBMS_OUTPUT", "alt-f9", ToggleServerOutput)
                    .checked(b.query.server_output == Some(true))
                    .disabled(b.query.server_output.is_none()),
                b.pending("Show Grid", "secondary-shift-f10"),
                b.pending("Show Pivot Grid", ""),
                b.pending("Show Form", ""),
                b.pending("Show Execution Plan", "alt-f11"),
                b.pending("Show Client Statistics", "alt-f12"),
            ]
        }),
        menu(b, "Code", |b| {
            vec![
                b.submenu("New Statement", |b| {
                    vec![
                        b.query_action("SELECT", "secondary-k s", NewSelect),
                        b.query_action("INSERT", "secondary-k i", NewInsert),
                        b.query_action("UPDATE", "secondary-k u", NewUpdate),
                        b.query_action("DELETE", "secondary-k d", NewDelete),
                    ]
                }),
                sep(),
                b.query_action("Fill In Columns", "secondary-k c", FillInColumns),
                b.query_action(
                    "Fill In Columns with Aliases",
                    "secondary-k x",
                    FillInAliasedColumns,
                ),
                b.query_action("Fill In Value Placeholders", "secondary-k v", FillInValues),
                sep(),
                b.query_action("Toggle Line Comment", "secondary-/", ToggleLineComment),
                b.query_action(
                    "Toggle Block Comment",
                    "pc:secondary-shift-/ | mac:shift-alt-a",
                    ToggleBlockComment,
                ),
                b.query_action(
                    "Toggle Statement Comment",
                    "secondary-alt-/",
                    ToggleStatementComment,
                ),
                sep(),
                b.query_action(
                    "Keywords and Names to Upper Case",
                    "secondary-k secondary-u",
                    SqlToUpperCase,
                ),
                b.query_action(
                    "Keywords and Names to Lower Case",
                    "secondary-k secondary-l",
                    SqlToLowerCase,
                ),
                b.query_action("Keywords Upper, Names Lower", "", KeywordsUpperNamesLower),
                b.query_action(
                    "Convert to Value List...",
                    "secondary-k o",
                    ConvertToValueList,
                ),
                sep(),
                b.query_action("Format Statement", "secondary-b", FormatStatement),
                b.query_action("Format Script", "secondary-shift-b", FormatScript),
            ]
        }),
        menu(b, "Tools", |b| {
            vec![
                b.action("Import Data", "", ImportData),
                b.action("Export Data", "", ExportData),
                sep(),
                b.action("Schema Script Generator", "", SchemaScriptGenerator),
                b.action("Server Script Generator", "", ServerScriptGenerator),
                b.action("ER Diagram Generator", "", ErDiagramGenerator),
                sep(),
                b.pending("Object Search", ""),
                sep(),
                b.submenu("Compare Tools", |b| {
                    vec![
                        b.action("Data Compare", "", DataCompare),
                        b.action("Schema Compare", "", SchemaCompare),
                        b.action("Database Synchronization", "", DatabaseSynchronization),
                        MenuItem::separator(),
                        b.pending("Tab Compare", ""),
                        b.pending("Directory Compare", ""),
                        b.pending("File Compare", ""),
                        b.pending("Copy Compare", "secondary-shift-d"),
                        b.pending("Results Compare", "secondary-shift-k"),
                    ]
                }),
                sep(),
                b.pending("Explain WhiteBoard", ""),
                b.pending("Execution Monitor", ""),
                b.pending("Connection Monitor", ""),
                sep(),
                b.action("Data Masking", "secondary-k m", DataMasking),
                b.action("Random Table and Data Generator", "", RandomDataGenerator),
                b.pending("Manage Unit Tests", ""),
            ]
        }),
        menu(b, "Window", |b| {
            vec![
                b.pending("Show/Hide Editor Window", ""),
                b.pending("Show/Hide Query Results", ""),
                sep(),
                b.action(
                    "Restore/Hide All Panels",
                    "secondary-shift-f12",
                    ToggleAllPanels,
                ),
                b.action(
                    "Show/Hide Server Panel",
                    "pc:alt-1 | mac:cmd-1",
                    ToggleServerPanel,
                ),
                b.action(
                    "Show/Hide File Panel",
                    "pc:alt-2 | mac:cmd-2",
                    ToggleFilePanel,
                ),
                b.action(
                    "Show/Hide Project Panel",
                    "pc:alt-3 | mac:cmd-3",
                    ToggleProjectPanel,
                ),
                b.action(
                    "Show/Hide AI Assist Panel",
                    "pc:alt-4 | mac:cmd-4",
                    ToggleAiPanel,
                ),
                b.pending("Show/Hide Detail Panel", ""),
                b.action("Restore Default Panel Layout", "", RestorePanelLayout),
                sep(),
                b.action("Next Tab", "ctrl-tab", NextTab),
                b.action("Previous Tab", "ctrl-shift-tab", PreviousTab),
                b.pending("Last Tab", "secondary-9"),
                b.pending("Next Inner Tab", "pc:secondary-1"),
                sep(),
                b.pending("Rename Current Tab", ""),
                sep(),
                b.action(
                    "Close Current Tab",
                    "secondary-w | pc:secondary-f4",
                    CloseTab,
                ),
                b.pending("Close All But Current Tab", ""),
                b.pending("Close All Tabs", "secondary-k secondary-w"),
                sep(),
                b.pending("Focus Top/Bottom inside Tab", "pc:secondary-2"),
                b.pending("Focus Tree/Document", "pc:secondary-3"),
            ]
        }),
        menu(b, "Help", |b| {
            vec![
                b.action("Keyboard shortcuts", "secondary-shift-l", KeyboardShortcuts),
                sep(),
                b.action("Online Documentation", "shift-f1", OnlineDocumentation),
                sep(),
                b.pending("SQL Log", ""),
                b.pending("View Log", ""),
            ]
            .into_iter()
            .chain((!mac).then(sep))
            .chain((!mac).then(|| b.action("About Water Data Studio", "", About)))
            .collect()
        }),
    ]);
    menus
}

/// Import from Aqua Data Studio shows while its folder is there: new
/// users have none, and switchers delete it.
fn builder(cx: &App) -> Builder {
    Builder {
        mac: cfg!(target_os = "macos"),
        auto_complete: cx.global::<Options>().check(options::AUTO_COMPLETE),
        parameters: cx.global::<Options>().check(options::ASK_PARAMETERS),
        query: cx.try_global::<MenuQuery>().copied().unwrap_or_default(),
        ads: crate::ads_import::default_folder().is_some_and(|folder| folder.is_dir()),
        recent: crate::recent::files(cx),
        server_type: cx
            .try_global::<MenuServer>()
            .and_then(|server| server.0.clone()),
        ..Default::default()
    }
}

/// Every command, as on macOS or elsewhere.
#[cfg(test)]
pub fn all_commands(mac: bool) -> Vec<Command> {
    let mut builder = Builder {
        mac,
        ads: true,
        ..Default::default()
    };
    build(&mut builder);
    builder.others();
    builder.commands
}

pub fn init(cx: &mut App) {
    let mut builder = builder(cx);
    let menus = build(&mut builder);
    builder.others();
    keymap::init(builder.commands, builder.groups, cx);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &ClearRecent, cx| crate::recent::clear(cx));
    cx.on_action(|_: &OnlineDocumentation, cx| cx.open_url(crate::about_dialog::HOME));
    cx.on_action(|_: &ToggleAutoComplete, cx| toggle(options::AUTO_COMPLETE, cx));
    cx.on_action(|_: &ToggleParameters, cx| toggle(options::ASK_PARAMETERS, cx));
    set_menus(menus, cx);
}

/// Turns a checked item's setting on or off.
fn toggle(key: &str, cx: &mut App) {
    let on = !cx.global::<Options>().check(key);
    cx.global_mut::<Options>().set(key, Value::Bool(on));
    let _ = cx.global::<Options>().save();
    refresh(cx);
}

/// Builds the menus again, for their checked items and keys.
pub fn refresh(cx: &mut App) {
    let menus = build(&mut builder(cx));
    set_menus(menus, cx);
}

fn set_menus(menus: Vec<Menu>, cx: &mut App) {
    // macOS shows the native menu bar; elsewhere AppMenuBar draws these.
    GlobalState::global_mut(cx).set_app_menus(menus.into_iter().map(Menu::owned).collect());
    cx.set_menus(build(&mut builder(cx)));
}
