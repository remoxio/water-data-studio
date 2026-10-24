//! The main menu bar. Structure, order and shortcuts follow Aqua Data
//! Studio's menus as seen in the running application. Items without an
//! implementation dispatch [`Pending`], which says so.
//!
//! Shortcuts use `secondary` (Ctrl, or Cmd on macOS) for Aqua Data Studio's Ctrl.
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
    Action, App, KeyBinding, Menu, MenuItem, SharedString, SystemMenuType, Window, actions,
};
use serde_json::Value;

use crate::options::{self, Options};
use crate::shortcuts::{self, Shortcut, Shortcuts};

/// Edit › Code Folding's commands and keys.
const CODE_FOLDING: [(&str, &str); 6] = [
    ("Collapse", "secondary-shift-["),
    ("Expand", "secondary-shift-]"),
    ("Collapse All", "secondary-k secondary-0"),
    ("Expand All", "secondary-k secondary-j"),
    ("Collapse Selection", "secondary-k secondary-,"),
    ("Expand Selection", "secondary-k secondary-."),
];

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
        ExecuteExplain,
        ExecuteExplainAnalyze,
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
        SchemaCompare,
        DatabaseSynchronization,
        RandomDataGenerator,
        CopyWithHeaders,
        ResultsGrid,
        ResultsText,
        ResultsToggle,
        SaveResults,
        ImportFromAds,
        NewWindow,
        CloseWindow,
        Quit,
        About,
        Hide,
        HideOthers,
        ShowAll
    ]
);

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

/// Builds menu items and collects the key bindings their shortcuts need.
#[derive(Default)]
struct Builder {
    bindings: Vec<KeyBinding>,
    shortcuts: Vec<Shortcut>,
    /// The item being built is not available yet: its keys are not listed.
    pending: bool,
    /// Path of the menu being built, e.g. "File › New".
    menu: SharedString,
    auto_complete: bool,
    /// Aqua Data Studio has registered servers here, to import.
    ads: bool,
}

impl Builder {
    fn bind<A: Action + Clone>(
        &mut self,
        label: &'static str,
        keys: &str,
        action: A,
        context: Option<&str>,
    ) -> MenuItem {
        if !keys.is_empty() {
            self.bindings
                .push(KeyBinding::new(keys, action.clone(), context));
        }
        if !self.pending {
            self.shortcuts.push(Shortcut {
                group: self.menu.clone(),
                label: label.into(),
                keys: keys.to_owned(),
                context: match context {
                    Some(QUERY_WINDOW) => Some(QUERY_WINDOW),
                    Some(SERVER_TREE) => Some(SERVER_TREE),
                    Some(_) => Some("Input"),
                    None => None,
                },
                action: Some(action.boxed_clone()),
            });
        }
        MenuItem::action(label, action)
    }

    fn action<A: Action + Clone>(
        &mut self,
        label: &'static str,
        keys: &str,
        action: A,
    ) -> MenuItem {
        self.bind(label, keys, action, None)
    }

    fn pending(&mut self, label: &'static str, keys: &str) -> MenuItem {
        let menu = self.menu.clone();
        let item = label.into();
        self.pending = true;
        let pending = self.action(label, keys, Pending { menu, item });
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
        self.bind(label, keys, action, Some(QUERY_WINDOW))
    }

    /// Keys of an editor's own, which the panels' F-keys leave to it.
    fn editor_pending(&mut self, label: &'static str, keys: &str) -> MenuItem {
        let menu = self.menu.clone();
        let item = label.into();
        self.pending = true;
        let pending = self.bind(label, keys, Pending { menu, item }, Some("Input"));
        self.pending = false;
        pending
    }

    /// A command on the server tree's selection. Its keys (Delete, Insert, …)
    /// also edit text, so they work only while the tree has focus.
    fn tree_action<A: Action + Clone>(
        &mut self,
        label: &'static str,
        keys: &str,
        action: A,
    ) -> MenuItem {
        self.bind(label, keys, action, Some(SERVER_TREE))
    }

    fn tree_pending(&mut self, label: &'static str, keys: &str) -> MenuItem {
        let menu = self.menu.clone();
        let item = label.into();
        self.pending = true;
        let pending = self.tree_action(label, keys, Pending { menu, item });
        self.pending = false;
        pending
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

    /// Every Open Recent submenu: the recent files, then Clear Recent.
    fn open_recent(&mut self) -> MenuItem {
        self.submenu("Open Recent", |b| vec![b.pending("Clear Recent", "")])
    }

    /// A submenu whose contents are not known yet.
    fn pending_submenu(&mut self, label: &'static str) -> MenuItem {
        self.submenu(label, |b| vec![b.pending("Not available yet", "")])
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

/// Database types with their own DBA Tools submenu.
const DBA_TOOLS: [&str; 9] = [
    "Apache Cloudberry",
    "DB2 - LUW",
    "Informix",
    "MS SQL Server",
    "MariaDB 10.x",
    "MySQL",
    "Oracle",
    "PostgreSQL",
    "Sybase ASE",
];

/// DBA Tools › PostgreSQL, in groups. The server tree's menus offer the same.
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
    let mac = cfg!(target_os = "macos");
    // First, so the menus' own uses of these keys (Edit › Replace takes
    // Cmd+H) are tried before Hide.
    let mut menus: Vec<Menu> = mac.then(|| app_menu(b)).into_iter().collect();
    menus.extend([
        menu(b, "File", |b| {
            vec![
                b.submenu("New", |b| {
                    vec![
                        b.action("Query Analyzer", "", QueryAnalyzer),
                        MenuItem::separator(),
                        b.pending("Text Editor", ""),
                        b.pending("HTML Editor", ""),
                        b.pending("XML Editor", ""),
                        b.pending("JavaScript Editor", ""),
                        b.pending("Java Editor", ""),
                        b.pending("Image Viewer", ""),
                        MenuItem::separator(),
                        b.action("Query Builder", "", QueryBuilder),
                        b.pending("ER Model", ""),
                        b.pending("Project", ""),
                    ]
                }),
                b.pending("Open", ""),
                b.open_recent(),
                sep(),
                b.pending("New in Current Window", "secondary-n"),
                b.pending("Open in Current Window", "secondary-o"),
                sep(),
                b.pending("Save", "secondary-s"),
                b.pending("Save As...", "secondary-shift-s"),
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
                b.action("New Window", "secondary-alt-n", NewWindow),
                b.pending("Set Window Title", ""),
                sep(),
                b.pending("Proxy Settings", ""),
            ])
            .chain((!mac).then(|| b.action("Settings", "secondary-,", ShowSettings)))
            .chain([sep(), b.action("Close Window", "alt-f4", CloseWindow)])
            .chain((!mac).then(|| b.action("Exit", "", Quit)))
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
                b.action("Redo", "secondary-shift-z", Redo),
                sep(),
                b.action("Select All", "", SelectAll),
                sep(),
                b.action("Find", "secondary-f", Search),
                b.query_action("Find Next", "f3", FindNext),
                b.query_action("Find Previous", "shift-f3", FindPrevious),
                b.action("Replace", "secondary-h", Replace),
                b.query_action("Find Word at Caret", "secondary-f3", FindWordAtCaret),
                b.pending("Go to Line...", "secondary-g"),
                sep(),
                b.pending("Toggle Bookmark", "secondary-shift-m"),
                b.pending("Previous Bookmark", "secondary-shift-up"),
                b.pending("Next Bookmark", "secondary-shift-down"),
                sep(),
                b.query_action("Text to Lower Case", "secondary-l", ToLowerCase),
                b.query_action("Text to Upper Case", "secondary-u", ToUpperCase),
                sep(),
                b.submenu("Code Folding", |b| {
                    let [
                        collapse,
                        expand,
                        collapse_all,
                        expand_all,
                        selection,
                        unselection,
                    ] = CODE_FOLDING;
                    vec![
                        b.query_action(collapse.0, collapse.1, Fold),
                        b.query_action(expand.0, expand.1, Unfold),
                        MenuItem::separator(),
                        b.query_action(collapse_all.0, collapse_all.1, FoldAll),
                        b.query_action(expand_all.0, expand_all.1, UnfoldAll),
                        MenuItem::separator(),
                        b.query_action(selection.0, selection.1, FoldSelection),
                        b.query_action(unselection.0, unselection.1, UnfoldSelection),
                    ]
                }),
                sep(),
                b.editor_pending("Next Highlighted Error", "f2"),
                b.pending("Previous Highlighted Error", "shift-f2"),
                sep(),
                b.pending("Next Change", "secondary-alt-shift-down"),
                b.pending("Previous Change", "secondary-alt-shift-up"),
            ]
        }),
        menu(b, "Server", |b| {
            vec![
                b.pending("New Server Group", ""),
                b.tree_pending("Delete Server Group", "delete"),
                sep(),
                b.tree_action("Register Server Clone", "shift-insert", RegisterServerClone),
                sep(),
                b.tree_action("Register Server", "insert", RegisterServer),
                b.pending("Register SSH Server", ""),
                b.tree_action("Unregister Server", "delete", UnregisterServer),
                b.action("Server Properties", "secondary-shift-p", ServerProperties),
                sep(),
                b.tree_action("Connect", "secondary-insert", Connect),
                b.tree_action("Disconnect", "secondary-delete", Disconnect),
                b.action("Reconnect", "", Reconnect),
                sep(),
                b.action("Query Analyzer", "secondary-q", QueryAnalyzer),
                b.pending("Query Analyzer Clone", "secondary-shift-q"),
                b.pending("Query Analyzer Clone with Content", ""),
                b.action("Query Builder", "secondary-alt-q", QueryBuilder),
                b.pending("Shell", "secondary-shift-f"),
                sep(),
                b.action("Execute", "f5", Execute),
            ]
        }),
        menu(b, "Query", |b| {
            vec![
                b.pending("Parse", "secondary-alt-a"),
                b.action("Execute", "secondary-e", Execute),
                b.submenu("Results", |b| {
                    vec![
                        b.bind("Show or Hide", "", ResultsToggle, Some(QUERY_WINDOW)),
                        MenuItem::separator(),
                        b.bind("Grid", "secondary-g", ResultsGrid, Some(QUERY_WINDOW)),
                        b.bind("Text", "secondary-t", ResultsText, Some(QUERY_WINDOW)),
                    ]
                }),
                b.pending("Execute Current", "secondary-enter"),
                b.query_action("Execute Explain", "secondary-shift-enter", ExecuteExplain),
                b.query_action("Execute Explain Analyze", "", ExecuteExplainAnalyze),
                b.pending("Stop", "secondary-alt-backspace"),
                sep(),
                b.query_action("Describe", "secondary-d", Describe),
                sep(),
                b.pending("Auto Commit", "secondary-shift-a"),
                b.pending("Commit", "secondary-shift-c"),
                b.pending("Rollback", "secondary-shift-r"),
                sep(),
                b.pending("Reconnect", "secondary-shift-insert"),
                b.pending("Disconnect", ""),
                b.pending("Change Server", ""),
                b.pending("Reconnect All Windows", ""),
                b.pending("Disconnect All Windows", ""),
                sep(),
                b.action("Auto Complete", "secondary-shift-u", ToggleAutoComplete)
                    .checked(b.auto_complete),
                b.pending("Auto On All Schemas", "secondary-shift-o"),
                b.action(
                    "Refresh Auto Schema",
                    "secondary-shift-e",
                    RefreshAutoSchema,
                ),
                sep(),
                b.pending("SQL History", "secondary-alt-h"),
                sep(),
                b.pending("Show Text", "alt-f7"),
                b.pending("Show Text History", "alt-f8"),
                b.pending("Show DBMS_OUTPUT", "alt-f9"),
                b.pending("Show Grid", "alt-f10"),
                b.pending("Show Pivot Grid", ""),
                b.pending("Show Form", ""),
                b.pending("Show Execution Plan", "alt-f11"),
                b.pending("Show Client Statistics", "alt-f12"),
            ]
        }),
        menu(b, "SQL", |b| {
            vec![
                b.submenu("New Statement", |b| {
                    vec![
                        b.query_action("SELECT", "secondary-alt-s", NewSelect),
                        b.query_action("INSERT", "secondary-alt-i", NewInsert),
                        b.query_action("UPDATE", "secondary-alt-u", NewUpdate),
                        b.query_action("DELETE", "secondary-alt-d", NewDelete),
                    ]
                }),
                sep(),
                b.query_action("Fill In Columns", "secondary-alt-c", FillInColumns),
                b.query_action(
                    "Fill In Columns with Aliases",
                    "secondary-alt-x",
                    FillInAliasedColumns,
                ),
                b.query_action(
                    "Fill In Value Placeholders",
                    "secondary-alt-v",
                    FillInValues,
                ),
                sep(),
                b.query_action("Toggle Line Comment", "secondary-/", ToggleLineComment),
                b.query_action(
                    "Toggle Block Comment",
                    "secondary-shift-/",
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
                    "secondary-alt-p",
                    SqlToUpperCase,
                ),
                b.query_action(
                    "Keywords and Names to Lower Case",
                    "secondary-alt-l",
                    SqlToLowerCase,
                ),
                b.query_action("Keywords Upper, Names Lower", "", KeywordsUpperNamesLower),
                b.query_action(
                    "Convert to Value List...",
                    "secondary-alt-o",
                    ConvertToValueList,
                ),
                sep(),
                b.pending("Format Statement", "secondary-b"),
                b.pending("Format Script", "secondary-shift-b"),
            ]
        }),
        menu(b, "Query Builder", |b| {
            vec![
                b.action("New", "", QueryBuilder),
                b.pending("Open", ""),
                b.open_recent(),
            ]
        }),
        menu(b, "Visual Analytics", |b| {
            vec![b.pending("New", ""), b.pending("Open", ""), b.open_recent()]
        }),
        menu(b, "ER Modeler", |b| {
            vec![
                b.pending("New", ""),
                b.pending("Open", ""),
                b.open_recent(),
                sep(),
                b.action("Generate", "", ErDiagramGenerator),
            ]
        }),
        menu(b, "Tools", |b| {
            vec![
                b.pending("Import Data", ""),
                b.action("Export Data", "", ExportData),
                sep(),
                b.action("Schema Script Generator", "", SchemaScriptGenerator),
                b.action("Server Script Generator", "", ServerScriptGenerator),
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
                b.pending("Compress Tool", ""),
                b.pending("Key Generator", ""),
                sep(),
                b.pending("Explain WhiteBoard", ""),
                b.pending("Execution Monitor", ""),
                b.pending("Connection Monitor", ""),
                sep(),
                b.action("Data Masking", "secondary-alt-k", DataMasking),
                b.action(
                    "Random Table and Data Generator",
                    "secondary-shift-n",
                    RandomDataGenerator,
                ),
                b.pending("Manage Unit Tests", "secondary-alt-m"),
            ]
        }),
        menu(b, "DBA Tools", |b| {
            Vec::from(DBA_TOOLS.map(|db| match db {
                "PostgreSQL" | "Apache Cloudberry" => {
                    b.submenu(db, |b| b.grouped(POSTGRES_DBA_TOOLS))
                }
                _ => b.pending_submenu(db),
            }))
        }),
        menu(b, "Window", |b| {
            vec![
                b.pending("MultiTab/SplitPane Results", "secondary-alt-f7"),
                b.pending("Show/Hide Application Toolbar", "secondary-alt-f8"),
                sep(),
                b.pending("Show/Hide Query Toolbar", "secondary-alt-f10"),
                b.pending("Show/Hide Editor Window", "secondary-alt-f6"),
                b.pending("Show/Hide Query Results", "secondary-alt-f11"),
                sep(),
                b.action(
                    "Restore/Hide All Panels",
                    "secondary-alt-f12",
                    ToggleAllPanels,
                ),
                b.action("Show/Hide Server Panel", "f1", ToggleServerPanel),
                b.action("Show/Hide File Panel", "f2", ToggleFilePanel),
                b.action("Show/Hide Project Panel", "f3", ToggleProjectPanel),
                b.action("Show/Hide AI Assist Panel", "f4", ToggleAiPanel),
                b.pending("Show/Hide Detail Panel", "secondary-alt-f5"),
                b.action("Restore Default Panel Layout", "", RestorePanelLayout),
                sep(),
                b.action("Next Tab", "ctrl-tab", NextTab),
                b.action("Previous Tab", "ctrl-shift-tab", PreviousTab),
                b.pending("Last Tab", "alt-9"),
                b.pending("Next Inner Tab", "secondary-1"),
                sep(),
                b.pending("Rename Current Tab", "secondary-alt-t"),
                sep(),
                b.action("Close Current Tab", "secondary-w", CloseTab),
                b.pending("Close All But Current Tab", ""),
                b.pending("Close All Tabs", "secondary-alt-f4"),
                sep(),
                b.pending("Focus Top/Bottom inside Tab", "secondary-2"),
                b.pending("Focus Tree/Document", "secondary-3"),
            ]
        }),
        menu(b, "Help", |b| {
            vec![
                b.action("Keyboard shortcuts", "secondary-shift-l", KeyboardShortcuts),
                sep(),
                b.pending("Technical Support", ""),
                b.pending("Online Documentation", "shift-f1"),
                sep(),
                b.pending("SQL Log", ""),
                b.pending("View Log", ""),
                b.pending("Memory Monitor", ""),
                sep(),
                b.pending("License", ""),
                b.pending("Support Information", ""),
                b.pending("Kerberos Information", ""),
            ]
            .into_iter()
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
        auto_complete: cx.global::<Options>().check(options::AUTO_COMPLETE),
        ads: crate::ads_import::default_folder().is_some_and(|folder| folder.is_dir()),
        ..Default::default()
    }
}

pub fn init(cx: &mut App) {
    let mut builder = builder(cx);
    let menus = build(&mut builder);
    // Before the menus' own, which they show.
    cx.bind_keys([KeyBinding::new("secondary-f4", CloseTab, None)]);
    // Ctrl+Shift+/ arrives as Ctrl+?, without the Shift; [ and ] as { and }.
    cx.bind_keys([
        KeyBinding::new("secondary-?", ToggleBlockComment, Some(QUERY_WINDOW)),
        KeyBinding::new("secondary-{", Fold, Some(QUERY_WINDOW)),
        KeyBinding::new("secondary-}", Unfold, Some(QUERY_WINDOW)),
    ]);
    cx.bind_keys(builder.bindings);
    // Bound after Server › Execute, so it is tried first: F5 refreshes the
    // server tree when the tree has focus, and runs Execute anywhere else.
    cx.bind_keys([KeyBinding::new("f5", Refresh, None)]);
    cx.bind_keys([KeyBinding::new(
        "ctrl-space",
        ShowCompletions,
        Some("Input"),
    )]);
    cx.bind_keys([
        KeyBinding::new("secondary-c", Copy, Some("DataTable")),
        KeyBinding::new("secondary-shift-c", CopyWithHeaders, Some("DataTable")),
        // Over the Edit menu's Ctrl+G (Go to Line), bound app-wide.
        KeyBinding::new("secondary-g", ResultsGrid, Some("QueryWindow > Input")),
        KeyBinding::new("secondary-t", ResultsText, Some("QueryWindow > Input")),
        // Over the Projects panel's F3.
        KeyBinding::new("f3", FindNext, Some("QueryWindow > Input")),
        KeyBinding::new("shift-f3", FindPrevious, Some("QueryWindow > Input")),
        KeyBinding::new("secondary-f3", FindWordAtCaret, Some("QueryWindow > Input")),
        // Over the editor's Ctrl+[ and Ctrl+] (outdent, indent) and the like.
        KeyBinding::new(CODE_FOLDING[0].1, Fold, Some("QueryWindow > Input")),
        KeyBinding::new(CODE_FOLDING[1].1, Unfold, Some("QueryWindow > Input")),
        KeyBinding::new(CODE_FOLDING[2].1, FoldAll, Some("QueryWindow > Input")),
        KeyBinding::new(CODE_FOLDING[3].1, UnfoldAll, Some("QueryWindow > Input")),
        KeyBinding::new(
            CODE_FOLDING[4].1,
            FoldSelection,
            Some("QueryWindow > Input"),
        ),
        KeyBinding::new(
            CODE_FOLDING[5].1,
            UnfoldSelection,
            Some("QueryWindow > Input"),
        ),
        KeyBinding::new("secondary-a", SelectAll, Some("DataTable")),
    ]);
    let mut listed = std::mem::take(&mut builder.shortcuts);
    // Keys bound beside the menus' own.
    for (group, label, keys) in [
        ("Window", "Close Current Tab", "secondary-f4"),
        ("Edit", "Redo", "ctrl-y"),
    ] {
        listed.push(Shortcut {
            group: group.into(),
            label: label.into(),
            keys: keys.into(),
            context: None,
            action: None,
        });
    }
    listed.extend(
        shortcuts::OTHERS
            .iter()
            .map(|(group, label, keys, context)| Shortcut {
                group: (*group).into(),
                label: (*label).into(),
                keys: (*keys).into(),
                context: *context,
                action: None,
            }),
    );
    cx.set_global(Shortcuts(listed));
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &ToggleAutoComplete, cx| {
        let on = !cx.global::<Options>().check(options::AUTO_COMPLETE);
        cx.global_mut::<Options>()
            .set(options::AUTO_COMPLETE, Value::Bool(on));
        let _ = cx.global::<Options>().save();
        refresh(cx);
    });
    set_menus(menus, cx);
}

/// Builds the menus again, for their checked items.
pub fn refresh(cx: &mut App) {
    let menus = build(&mut builder(cx));
    set_menus(menus, cx);
}

fn set_menus(menus: Vec<Menu>, cx: &mut App) {
    // macOS shows the native menu bar; elsewhere AppMenuBar draws these.
    GlobalState::global_mut(cx).set_app_menus(menus.into_iter().map(Menu::owned).collect());
    cx.set_menus(build(&mut builder(cx)));
}
