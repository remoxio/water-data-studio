//! Right-click menus of the server tree; commands act on the selected node.

use gpui_kit::component::Icon;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{Action, Context, SharedString, Styled, Window, actions, rems};
use wds_catalog::{Folder, Kind, Node};

use crate::icons::AppIcon;
use crate::menus::{
    Connect, Disconnect, POSTGRES_DBA_TOOLS, Pending, QueryAnalyzer, QueryAnalyzerAs,
    QueryAnalyzerWindow, Reconnect, Refresh, RegisterServer, RegisterServerClone, ServerProperties,
    ServerSupportInformation, UnregisterServer,
};

actions!(
    wds,
    [
        CreateSchema,
        DropSchema,
        SchemaProperties,
        ScriptingOptions,
        SelectTopRows,
        CreateTable,
        AlterTable,
        TableProperties,
        CreateIndex,
        AlterIndex,
        DropIndex,
        IndexProperties,
        DropConstraint,
        CreateDatabase,
        DropDatabase,
        DatabaseProperties,
        CreateView,
        AlterView,
        DropView
    ]
);

#[derive(Action, Clone, PartialEq)]
#[action(namespace = wds, no_json)]
pub struct ScriptObject {
    pub verb: Verb,
    pub new_window: bool,
}

pub struct Target {
    pub server: String,
    pub node: Node,
    pub server_type: String,
}

impl Target {
    pub fn dialect(&self) -> Option<wds_catalog::Dialect> {
        crate::servers::dialect(&self.server_type)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Verb {
    SelectAll,
    Select,
    Insert,
    Update,
    Delete,
    Create,
    CreateFull,
    CreateOrReplace,
    Alter,
    Drop,
    Grant,
    Revoke,
}

use Verb::*;

const DATA: &[Verb] = &[SelectAll, Select, Insert, Update, Delete];
const READ: &[Verb] = &[SelectAll, Select];
const DDL_FULL: &[Verb] = &[Create, CreateFull, Alter, Drop];
const DDL: &[Verb] = &[Create, Alter, Drop];
const PRIVILEGES: &[Verb] = &[Grant, Revoke];

impl Verb {
    fn label(self) -> &'static str {
        match self {
            SelectAll => "SELECT (*)",
            Select => "SELECT",
            Insert => "INSERT",
            Update => "UPDATE",
            Delete => "DELETE",
            Create => "CREATE",
            CreateFull => "CREATE (Full)",
            CreateOrReplace => "CREATE OR REPLACE",
            Alter => "ALTER",
            Drop => "DROP",
            Grant => "GRANT",
            Revoke => "REVOKE",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            SelectAll => AppIcon::Asterisk,
            Select => AppIcon::Rows3,
            Insert => AppIcon::ListPlus,
            Update => AppIcon::PenLine,
            Delete => AppIcon::ListX,
            Create => AppIcon::Plus,
            CreateFull => AppIcon::CopyPlus,
            CreateOrReplace => AppIcon::Replace,
            Alter => AppIcon::Pencil,
            Drop => AppIcon::Trash,
            Grant => AppIcon::ShieldCheck,
            Revoke => AppIcon::ShieldX,
        }
    }
}

/// `None`: a schema.
fn verbs(folder: Option<Folder>) -> &'static [&'static [Verb]] {
    match folder {
        None => &[&[Create, Drop]],
        Some(Folder::Tables) => &[DATA, DDL_FULL, PRIVILEGES],
        Some(Folder::Views) => &[&[Select], &[Create, CreateOrReplace, Drop], PRIVILEGES],
        Some(Folder::MaterializedViews) => &[READ, &[Create, Drop], PRIVILEGES],
        // DROP is scripted, not on the menu.
        Some(Folder::SystemTables) => &[READ, &[Create, Drop]],
        Some(Folder::SystemViews) => &[READ, &[Create]],
        Some(Folder::SystemFunctions | Folder::SystemProcedures) => &[&[Create]],
        Some(Folder::Synonyms) => &[&[Create, Drop], PRIVILEGES],
        Some(Folder::Defaults) => &[&[Create, Drop]],
        Some(
            Folder::Sequences
            | Folder::Procedures
            | Folder::Functions
            | Folder::Languages
            | Folder::Aggregates
            | Folder::Domains
            | Folder::Datatypes,
        ) => &[DDL, PRIVILEGES],
        Some(Folder::Indexes) => &[&[Create, CreateFull, Drop]],
        Some(Folder::Constraints) => &[&[Create, Drop]],
        Some(Folder::Triggers | Folder::Operators | Folder::Rules) => &[DDL],
    }
}

const SCRIPT_TO: [&str; 3] = [
    "Script Object to Window As",
    "Script Object to New Window As",
    "Script Object to File As",
];

pub fn build(
    target: Option<&Target>,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(target) = target else {
        return menu.menu_icon("Register Server", AppIcon::Plus, Box::new(RegisterServer));
    };
    match &target.node {
        Node::Server => server_node_menu(target, menu, window, cx),
        Node::Databases => databases_menu(target, menu, window, cx),
        Node::Database { .. } => database_menu(target, menu, window, cx),
        Node::Schema { .. } => schema_menu(target, menu, window, cx),
        Node::Folder { folder, .. } => folder_menu(*folder, target, menu, window, cx),
        Node::Object {
            folder: Folder::Indexes,
            ..
        } => index_menu(target, menu, window, cx),
        Node::Object {
            folder: Folder::Constraints,
            ..
        } => constraint_menu(target, menu, window, cx),
        Node::Object { folder, .. } => object_menu(*folder, target, menu, window, cx),
        Node::Item {
            kind: Kind::Index, ..
        } => index_menu(target, menu, window, cx),
        Node::Item {
            kind: Kind::Constraint,
            ..
        } => constraint_menu(target, menu, window, cx),
        _ => server_menu(menu),
    }
}

fn database_menu(
    target: &Target,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let menu = menu
        .menu_icon("Create Schema", AppIcon::Plus, Box::new(CreateSchema))
        .separator()
        .menu_icon("Drop Database", AppIcon::Trash, Box::new(DropDatabase))
        .separator()
        .menu_icon(
            "Database Properties",
            AppIcon::SlidersHorizontal,
            Box::new(DatabaseProperties),
        );
    let menu = tools(menu, target, window, cx);
    refresh(queries(menu).separator())
}

/// The server's Databases folder.
fn databases_menu(
    target: &Target,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let menu = menu.menu_icon("Create Database", AppIcon::Plus, Box::new(CreateDatabase));
    let menu = tools(menu, target, window, cx);
    refresh(queries(menu).separator())
}

fn schema_menu(
    target: &Target,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let owner = "Schema";
    let menu = menu
        .menu_icon("Drop Schema", AppIcon::Trash, Box::new(DropSchema))
        .separator()
        .menu_icon(
            "Schema Properties",
            AppIcon::SlidersHorizontal,
            Box::new(SchemaProperties),
        );
    let menu = scripting(menu, owner, verbs(None), &[Create, Drop], window, cx);
    let menu = tools(menu, target, window, cx);
    queries(menu)
}

fn folder_menu(
    folder: Folder,
    target: &Target,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let menu = if folder.is_system() {
        menu
    } else {
        let create = format!("Create {}", folder.singular());
        let action: Box<dyn Action> = match folder {
            Folder::Tables => Box::new(CreateTable),
            Folder::Views | Folder::MaterializedViews => Box::new(CreateView),
            Folder::Indexes => Box::new(CreateIndex),
            _ => pending(folder.label(), create.clone()),
        };
        menu.menu_icon(create, AppIcon::Plus, action).separator()
    };
    let menu = tools(menu, target, window, cx);
    refresh(queries(menu).separator())
}

fn object_menu(
    folder: Folder,
    target: &Target,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let owner = folder.singular();
    let mut menu = menu;
    // Create is on the folder.
    if !folder.is_system() {
        // A materialized view cannot be replaced, so it has no Alter.
        let alters = folder != Folder::MaterializedViews;
        for (verb, icon) in [("Alter", AppIcon::Pencil), ("Drop", AppIcon::Trash)]
            .into_iter()
            .filter(|(verb, _)| alters || *verb != "Alter")
        {
            let label = format!("{verb} {owner}");
            let views = matches!(folder, Folder::Views | Folder::MaterializedViews);
            let action: Box<dyn Action> = match (folder, verb) {
                (Folder::Tables, "Alter") => Box::new(AlterTable),
                (_, "Alter") if views => Box::new(AlterView),
                (_, "Drop") if views => Box::new(DropView),
                _ => pending(owner, label.clone()),
            };
            menu = menu.menu_icon(label, icon, action);
        }
        menu = menu.separator();
    }
    if folder == Folder::Tables {
        menu = menu.menu_icon(
            "Edit Table Data (Top 1000)",
            AppIcon::SquarePen,
            pending(owner, "Edit Table Data (Top 1000)"),
        );
    }
    if matches!(
        folder,
        Folder::Tables
            | Folder::Views
            | Folder::MaterializedViews
            | Folder::SystemTables
            | Folder::SystemViews
    ) {
        menu = menu
            .menu_icon(
                "Select Top 1000 Rows",
                AppIcon::Table2,
                Box::new(SelectTopRows),
            )
            .separator();
    }
    let properties = match folder {
        Folder::SystemTables => "Table Properties".to_owned(),
        _ => format!("{owner} Properties"),
    };
    let action: Box<dyn Action> = match folder {
        Folder::Tables | Folder::SystemTables => Box::new(TableProperties),
        _ => pending(owner, properties.clone()),
    };
    let menu = menu.menu_icon(properties, AppIcon::SlidersHorizontal, action);
    let scripted: &'static [Verb] = match folder {
        Folder::Tables => &[
            SelectAll, Select, Insert, Update, Delete, Create, CreateFull, Alter, Drop, Grant,
            Revoke,
        ],
        Folder::SystemTables => &[SelectAll, Select, Create, Drop],
        Folder::Views => &[Select, Create, CreateOrReplace, Drop, Grant, Revoke],
        Folder::MaterializedViews => &[SelectAll, Select, Create, Drop, Grant, Revoke],
        _ => &[],
    };
    let menu = scripting(menu, owner, verbs(Some(folder)), scripted, window, cx);
    let menu = tools(menu, target, window, cx);
    refresh(queries(menu).separator())
}

/// A constraint, under its schema or its table.
fn constraint_menu(
    target: &Target,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let owner = Folder::Constraints.singular();
    let menu = menu.menu_icon("Drop Constraint", AppIcon::Trash, Box::new(DropConstraint));
    let verbs = verbs(Some(Folder::Constraints));
    let menu = scripting(menu, owner, verbs, verbs[0], window, cx);
    let menu = tools(menu, target, window, cx);
    queries(menu)
}

/// An index, under its schema or its table.
fn index_menu(
    target: &Target,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let owner = Folder::Indexes.singular();
    let menu = menu
        .menu_icon("Create Index", AppIcon::Plus, Box::new(CreateIndex))
        .menu_icon("Alter Index", AppIcon::Pencil, Box::new(AlterIndex))
        .menu_icon("Drop Index", AppIcon::Trash, Box::new(DropIndex))
        .separator()
        .menu_icon(
            "Index Properties",
            AppIcon::SlidersHorizontal,
            Box::new(IndexProperties),
        );
    let verbs = verbs(Some(Folder::Indexes));
    let menu = scripting(menu, owner, verbs, verbs[0], window, cx);
    let menu = tools(menu, target, window, cx);
    queries(menu)
}

/// A registered server.
fn server_node_menu(
    target: &Target,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let menu = menu
        .menu_icon("Connect", AppIcon::PlugZap, Box::new(Connect))
        .menu_icon("Disconnect", AppIcon::Unplug, Box::new(Disconnect))
        .menu_icon("Reconnect", AppIcon::RefreshCcw, Box::new(Reconnect))
        .separator()
        .menu_icon(
            "Register Server Clone",
            AppIcon::CopyPlus,
            Box::new(RegisterServerClone),
        )
        .separator()
        .menu_icon("Unregister Server", AppIcon::X, Box::new(UnregisterServer))
        .menu_icon(
            "Server Properties",
            AppIcon::ServerCog,
            Box::new(ServerProperties),
        )
        .menu_icon(
            "Server Support Information",
            AppIcon::Info,
            Box::new(ServerSupportInformation),
        );
    let menu = tools(menu, target, window, cx);
    refresh(queries(menu).separator())
}

/// The other nodes: the server's folders, roles, ….
fn server_menu(menu: PopupMenu) -> PopupMenu {
    refresh(
        menu.menu_icon("Register Server", AppIcon::Plus, Box::new(RegisterServer))
            .menu_icon(
                "Server Properties",
                AppIcon::ServerCog,
                Box::new(ServerProperties),
            )
            .separator(),
    )
}

/// `scripted`: verbs with an implementation.
fn scripting(
    menu: PopupMenu,
    owner: &str,
    verbs: &'static [&'static [Verb]],
    scripted: &'static [Verb],
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let mut menu = menu.separator();
    for (ix, to) in SCRIPT_TO.into_iter().enumerate() {
        let path: SharedString = format!("{owner} › {to}").into();
        let new_window = [Some(false), Some(true), None][ix];
        menu = menu.submenu(to, window, cx, move |menu, _, _| {
            verb_items(menu, &path, verbs, scripted, new_window)
        });
    }
    menu.separator().menu_icon(
        "Scripting Options",
        AppIcon::FileCog,
        Box::new(ScriptingOptions),
    )
}

fn verb_items(
    mut menu: PopupMenu,
    path: &SharedString,
    groups: &[&[Verb]],
    scripted: &[Verb],
    new_window: Option<bool>,
) -> PopupMenu {
    for group in groups {
        menu = menu.separator();
        for &verb in *group {
            let action = match new_window {
                Some(new_window) if scripted.contains(&verb) => {
                    Box::new(ScriptObject { verb, new_window })
                }
                _ => pending(path.clone(), verb.label()),
            };
            menu = menu.menu_icon(verb.label(), verb.icon(), action);
        }
    }
    menu
}

fn tools(
    menu: PopupMenu,
    target: &Target,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let dba_path: SharedString = format!("DBA Tools › {}", target.server_type).into();
    let postgres = crate::servers::is_postgres(&target.server_type);
    let compare = !matches!(target.node, Node::Server | Node::Database { .. });
    menu.separator()
        .submenu("Tools", window, cx, move |menu, _, _| {
            menu.menu_icon(
                "Import Data",
                AppIcon::FileInput,
                pending("Tools", "Import Data"),
            )
            .menu_icon(
                "Export Data",
                AppIcon::FileOutput,
                pending("Tools", "Export Data"),
            )
            .separator()
            .menu_icon(
                "Object Search",
                AppIcon::Search,
                pending("Tools", "Object Search"),
            )
            .separator()
            .menu_icon(
                "Schema Script Generator",
                AppIcon::FileCode,
                pending("Tools", "Schema Script Generator"),
            )
            .menu_icon(
                "Server Script Generator",
                AppIcon::ScrollText,
                pending("Tools", "Server Script Generator"),
            )
            .menu_icon(
                "ER Diagram Generator",
                AppIcon::Network,
                pending("Tools", "ER Diagram Generator"),
            )
            .separator()
            .when(compare, |menu| {
                menu.menu_icon(
                    "Data Compare",
                    AppIcon::GitCompareArrows,
                    pending("Tools › Compare Tools", "Data Compare"),
                )
            })
            .menu_icon(
                "Data Masking",
                AppIcon::EyeOff,
                pending("Tools", "Data Masking"),
            )
            .menu_icon(
                "Random Table and Data Generator",
                AppIcon::Dices,
                pending("Tools", "Random Table and Data Generator"),
            )
            .menu_icon(
                "Manage Unit Tests",
                AppIcon::FlaskConical,
                pending("Tools", "Manage Unit Tests"),
            )
        })
        .submenu("DBA Tools", window, cx, move |mut menu, _, _| {
            if !postgres {
                return menu.menu(
                    "Not available yet",
                    pending(dba_path.clone(), "Not available yet"),
                );
            }
            for group in POSTGRES_DBA_TOOLS {
                menu = menu.separator();
                for &tool in *group {
                    menu = menu.menu_icon(tool, dba_icon(tool), pending(dba_path.clone(), tool));
                }
            }
            menu
        })
}

fn dba_icon(tool: &str) -> AppIcon {
    match tool {
        "Instance Manager" => AppIcon::MonitorCog,
        "Storage Manager" => AppIcon::HardDrive,
        "Security Manager" => AppIcon::Shield,
        _ => AppIcon::Users,
    }
}

fn queries(menu: PopupMenu) -> PopupMenu {
    menu.separator()
        .menu_icon(
            "Query Analyzer",
            AppIcon::FileSearch,
            Box::new(QueryAnalyzer),
        )
        .menu_icon(
            "Query Analyzer as ...",
            AppIcon::UserCog,
            Box::new(QueryAnalyzerAs),
        )
        .menu_icon(
            "Query Analyzer Window",
            AppIcon::AppWindow,
            Box::new(QueryAnalyzerWindow),
        )
        .menu_icon(
            "Query Builder",
            AppIcon::Workflow,
            pending("Server", "Query Builder"),
        )
        .menu_icon("Shell", AppIcon::Terminal, pending("Server", "Shell"))
}

fn refresh(menu: PopupMenu) -> PopupMenu {
    menu.menu_icon("Refresh", AppIcon::RefreshCw, Box::new(Refresh))
}

trait MenuIcon {
    fn menu_icon(
        self,
        label: impl Into<SharedString>,
        icon: AppIcon,
        action: Box<dyn Action>,
    ) -> Self;
}

impl MenuIcon for PopupMenu {
    /// Text sits low in its line; the icon follows it to look centred.
    fn menu_icon(
        self,
        label: impl Into<SharedString>,
        icon: AppIcon,
        action: Box<dyn Action>,
    ) -> Self {
        let icon = Icon::new(icon).relative().top(rems(0.125));
        self.menu_with_icon(label, icon, action)
    }
}

fn pending(menu: impl Into<SharedString>, item: impl Into<SharedString>) -> Box<dyn Action> {
    Box::new(Pending {
        menu: menu.into(),
        item: item.into(),
    })
}
