//! Right-click menus of the server tree; commands act on the selected node.

use gpui_kit::component::Icon;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{Action, Context, SharedString, Styled, Window, actions, rems};
use wds_catalog::{Folder, Kind, Node, TablePart};

use crate::icons::AppIcon;
use crate::menus::{
    Connect, Disconnect, POSTGRES_DBA_TOOLS, Pending, QueryAnalyzer, QueryAnalyzerAs, QueryBuilder,
    Reconnect, Refresh, RegisterServer, RegisterServerClone, ServerProperties,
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
        DropTable,
        TableProperties,
        CreateIndex,
        AlterIndex,
        DropIndex,
        IndexProperties,
        DropConstraint,
        CreateDatabase,
        DropDatabase,
        DatabaseProperties,
        TakeOffline,
        BringOnline,
        ShrinkDatabase,
        ShrinkFiles,
        BackUpDatabase,
        RestoreDatabase,
        DetachDatabase,
        AttachDatabase,
        CreateView,
        AlterView,
        DropView,
        ViewProperties,
        CreateRole,
        CreateUser,
        AlterAccount,
        DropAccount,
        CreateTrigger,
        AlterTrigger,
        DropTrigger,
        CreateRule,
        AlterRule,
        DropRule,
        CreateRoutine,
        AlterRoutine,
        DropRoutine,
        CreateDatatype,
        AlterDatatype,
        DropDatatype,
        CreateDomain,
        AlterDomain,
        DropDomain,
        CreateOperator,
        AlterOperator,
        DropOperator,
        CreateAggregate,
        AlterAggregate,
        DropAggregate,
        AggregateProperties,
        RoutineProperties,
        DebugProcedure,
        OperatorProperties,
        SequenceProperties,
        DomainProperties,
        DatatypeProperties,
        TriggerProperties,
        RuleProperties,
        CreateSequence,
        AlterSequence,
        DropSequence,
        CreateSynonym,
        AlterSynonym,
        DropSynonym,
        SynonymProperties,
        CreateBound,
        AlterBound,
        DropBound,
        BoundProperties,
        AlterDatabase,
        CreateWithFields,
        AlterWithFields,
        DropWithFields,
        FieldsProperties,
        CreateEvent,
        AlterEvent,
        DropEvent,
        EventProperties,
        CreateTablespace,
        AlterTablespace,
        DropTablespace,
        TablespaceProperties,
        NewServerGroup,
        RenameServerGroup,
        DeleteServerGroup,
        MoveToServerGroup
    ]
);

/// One of the dialect's commands on the selected object, by its place.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = wds, no_json)]
pub struct RunCommand {
    pub index: usize,
}

/// Where Script Object puts what it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptTo {
    /// The current query window, or a new one when there is none.
    Window,
    NewWindow,
    File,
}

#[derive(Action, Clone, PartialEq)]
#[action(namespace = wds, no_json)]
pub struct ScriptObject {
    pub verb: Verb,
    pub to: ScriptTo,
}

pub struct Target {
    pub server: String,
    pub node: Node,
    pub server_type: String,
    /// A database's state when not the usual one: Offline.
    pub state: Option<String>,
}

impl Target {
    pub fn dialect(&self) -> Option<wds_catalog::Dialect> {
        crate::servers::dialect(&self.server_type)
    }
}

pub use wds_catalog::scripts::Verb;

fn verb_icon(verb: Verb) -> AppIcon {
    match verb {
        Verb::SelectAll => AppIcon::Asterisk,
        Verb::Select => AppIcon::Rows3,
        Verb::Insert => AppIcon::ListPlus,
        Verb::Update => AppIcon::PenLine,
        Verb::Delete => AppIcon::ListX,
        Verb::Create => AppIcon::Plus,
        Verb::CreateFull => AppIcon::CopyPlus,
        Verb::CreateOrReplace => AppIcon::Replace,
        Verb::Alter => AppIcon::Pencil,
        Verb::Drop => AppIcon::Trash,
        Verb::Grant => AppIcon::ShieldCheck,
        Verb::Revoke => AppIcon::ShieldX,
        Verb::Execute => AppIcon::Play,
        Verb::ExecuteBind => AppIcon::Variable,
    }
}

const SCRIPT_TO: [(&str, ScriptTo); 3] = [
    ("Script Object to Window As", ScriptTo::Window),
    ("Script Object to New Window As", ScriptTo::NewWindow),
    ("Script Object to File As", ScriptTo::File),
];

pub fn build(
    target: Option<&Target>,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(target) = target else {
        return group_menu(true, menu);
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
        Node::Object {
            folder: Folder::Triggers,
            table,
            ..
        } if !table.is_empty() => trigger_menu(Kind::Trigger, target, menu, window, cx),
        Node::Object {
            folder: Folder::Rules,
            table,
            ..
        } if has_rules(target) && !table.is_empty() => {
            trigger_menu(Kind::Rule, target, menu, window, cx)
        }
        Node::Object {
            folder: Folder::DatabaseTriggers,
            ..
        } => {
            let owner = Folder::DatabaseTriggers.singular();
            let menu = scripting(
                menu,
                owner,
                Some(Folder::DatabaseTriggers),
                target,
                window,
                cx,
            );
            refresh(queries(menu.separator()).separator())
        }
        Node::Object { folder, .. } => object_menu(*folder, target, menu, window, cx),
        Node::Item {
            kind: Kind::Index, ..
        } => index_menu(target, menu, window, cx),
        Node::Item {
            kind: Kind::Constraint,
            ..
        } => constraint_menu(target, menu, window, cx),
        Node::Item {
            kind: kind @ (Kind::Trigger | Kind::Rule),
            ..
        } => trigger_menu(*kind, target, menu, window, cx),
        Node::TablePart { part, .. } => part_menu(*part, target, menu),
        Node::Member { function, .. } => {
            let menu = if target
                .dialect()
                .and_then(|d| d.debugger())
                .is_some_and(|debugger| debugger.debugs_members())
            {
                let label = if *function {
                    "Debug Function"
                } else {
                    "Debug Procedure"
                };
                menu.menu_icon(label, AppIcon::Bolt, Box::new(DebugProcedure))
                    .separator()
            } else {
                menu
            };
            refresh(queries(menu).separator())
        }
        Node::Roles { db, logins }
            if has_accounts(target) && (db.is_none() || has_database_accounts(target)) =>
        {
            roles_menu(*logins, account_noun(target, !logins), menu)
        }
        Node::Role { login, .. } if has_accounts(target) => {
            account_menu(account_noun(target, !login), menu, window, cx)
        }
        Node::Process { .. } => {
            let menu = scripting(menu, "Process", Some(Folder::Processes), target, window, cx);
            default_menu(menu, target, window, cx)
        }
        Node::Tablespaces if has_fields(target, Folder::Tablespaces) => {
            let menu = menu
                .menu_icon(
                    "Create Tablespace",
                    AppIcon::Plus,
                    Box::new(CreateWithFields),
                )
                .separator();
            default_menu(menu, target, window, cx)
        }
        Node::Tablespaces if has_tablespace_form(target) => {
            let menu = menu
                .menu_icon(
                    "Create Tablespace",
                    AppIcon::Plus,
                    Box::new(CreateTablespace),
                )
                .separator();
            default_menu(menu, target, window, cx)
        }
        Node::Tablespace { .. } => {
            let menu = if has_fields(target, Folder::Tablespaces) {
                menu.menu_icon(
                    "Alter Tablespace",
                    AppIcon::Pencil,
                    Box::new(AlterWithFields),
                )
                .menu_icon("Drop Tablespace", AppIcon::Trash, Box::new(DropWithFields))
                .separator()
                .menu_icon(
                    "Tablespace Properties",
                    AppIcon::SlidersHorizontal,
                    Box::new(FieldsProperties),
                )
            } else if has_tablespace_form(target) {
                menu.menu_icon(
                    "Alter Tablespace",
                    AppIcon::Pencil,
                    Box::new(AlterTablespace),
                )
                .menu_icon("Drop Tablespace", AppIcon::Trash, Box::new(DropTablespace))
                .separator()
                .menu_icon(
                    "Tablespace Properties",
                    AppIcon::SlidersHorizontal,
                    Box::new(TablespaceProperties),
                )
            } else {
                menu
            };
            let menu = scripting(
                menu,
                "Tablespace",
                Some(Folder::Tablespaces),
                target,
                window,
                cx,
            );
            default_menu(menu, target, window, cx)
        }
        _ => default_menu(menu, target, window, cx),
    }
}

fn has_accounts(target: &Target) -> bool {
    target.dialect().is_some_and(|d| d.accounts().is_some())
}

/// SQL Server's users and roles of a database.
fn has_database_accounts(target: &Target) -> bool {
    target
        .dialect()
        .is_some_and(|d| d.database_accounts().is_some())
}

fn has_domains(target: &Target) -> bool {
    target.dialect().is_some_and(|d| d.forms().has_domains())
}

fn has_datatypes(target: &Target) -> bool {
    target.dialect().is_some_and(|d| d.forms().has_datatypes())
}

fn has_sequences(target: &Target) -> bool {
    target.dialect().is_some_and(|d| d.forms().has_sequences())
}

/// Whether a form of fields makes the objects of `folder` (Oracle's
/// directories, profiles and jobs).
fn has_fields(target: &Target, folder: Folder) -> bool {
    target
        .dialect()
        .is_some_and(|d| !d.forms().fields(folder).is_empty())
}

/// Whether the dialect drops the objects of `folder` with a command.
fn drops_by_command(target: &Target, folder: Folder) -> bool {
    target.dialect().is_some_and(|d| {
        d.scripts()
            .commands(folder)
            .iter()
            .any(|c| c.label == "Drop")
    })
}

fn has_events(target: &Target) -> bool {
    target.dialect().is_some_and(|d| d.forms().has_events())
}

fn has_tablespace_form(target: &Target) -> bool {
    target
        .dialect()
        .is_some_and(|d| d.forms().has_tablespace_form())
}

/// SQL Server's Defaults and Rules, bound to columns.
fn has_bound(target: &Target) -> bool {
    target.dialect().is_some_and(|d| d.forms().has_bound())
}

fn has_synonyms(target: &Target) -> bool {
    target
        .dialect()
        .is_some_and(|d| !d.forms().synonym_parts().is_empty())
}

fn has_operators(target: &Target) -> bool {
    target.dialect().is_some_and(|d| d.forms().has_operators())
}

fn has_aggregates(target: &Target) -> bool {
    target.dialect().is_some_and(|d| d.forms().has_aggregates())
}

/// Whether the routine forms make the objects of `folder` with a body
/// (Oracle's packages and types).
fn has_body(target: &Target, folder: Folder) -> bool {
    target.dialect().is_some_and(|d| d.forms().has_body(folder))
}

/// Whether the forms make procedures and functions.
fn has_routines(target: &Target) -> bool {
    target
        .dialect()
        .is_some_and(|d| d.forms().new_routine_source(Folder::Procedures).is_some())
}

/// PostgreSQL's table rules; SQL Server's Rules are another thing.
fn has_rules(target: &Target) -> bool {
    target.dialect().is_some_and(|d| d.forms().has_rules())
}

/// A table's Columns, Constraints, Indexes, Rules or Triggers.
fn part_menu(part: TablePart, target: &Target, menu: PopupMenu) -> PopupMenu {
    let create: Option<(_, Box<dyn Action>)> = match part {
        TablePart::Indexes => Some((
            "Create Index",
            form(
                target,
                Folder::Indexes,
                "Indexes",
                "Create Index",
                CreateIndex,
            ),
        )),
        TablePart::Triggers => Some((
            "Create Trigger",
            form(
                target,
                Folder::Triggers,
                "Triggers",
                "Create Trigger",
                CreateTrigger,
            ),
        )),
        TablePart::Rules if has_rules(target) => Some(("Create Rule", Box::new(CreateRule))),
        _ => None,
    };
    let menu = match create {
        Some((label, action)) => menu.menu_icon(label, AppIcon::Plus, action).separator(),
        None => menu,
    };
    refresh(queries(menu).separator())
}

/// A table's trigger or rule.
fn trigger_menu(
    kind: Kind,
    target: &Target,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    type Actions = (Box<dyn Action>, Box<dyn Action>, Box<dyn Action>);
    let (noun, folder, (alter, drop, properties)): (_, _, Actions) = match kind {
        Kind::Rule => (
            "Rule",
            Folder::Rules,
            (
                Box::new(AlterRule),
                Box::new(DropRule),
                Box::new(RuleProperties),
            ),
        ),
        _ => (
            "Trigger",
            Folder::Triggers,
            (
                form(
                    target,
                    Folder::Triggers,
                    "Trigger",
                    "Alter Trigger",
                    AlterTrigger,
                ),
                Box::new(DropTrigger),
                form(
                    target,
                    Folder::Triggers,
                    "Trigger",
                    "Trigger Properties",
                    TriggerProperties,
                ),
            ),
        ),
    };
    let menu = menu
        .menu_icon(format!("Alter {noun}"), AppIcon::Pencil, alter)
        .menu_icon(format!("Drop {noun}"), AppIcon::Trash, drop)
        .separator()
        .menu_icon(
            format!("{noun} Properties"),
            AppIcon::SlidersHorizontal,
            properties,
        );
    let menu = scripting(menu, noun, Some(folder), target, window, cx);
    refresh(queries(menu.separator()).separator())
}

/// What the dialect calls a user or role where the target is: SQL
/// Server's are logins and server roles on the server.
fn account_noun(target: &Target, role: bool) -> &'static str {
    let in_database = matches!(
        target.node,
        Node::Roles { db: Some(_), .. } | Node::Role { db: Some(_), .. }
    );
    target
        .dialect()
        .and_then(|d| {
            d.database_accounts()
                .filter(|_| in_database)
                .or(d.accounts())
        })
        .map_or(if role { "Role" } else { "User" }, |a| a.noun(role))
}

/// The users or roles; `noun` names one.
fn roles_menu(logins: bool, noun: &str, menu: PopupMenu) -> PopupMenu {
    let action: Box<dyn Action> = if logins {
        Box::new(CreateUser)
    } else {
        Box::new(CreateRole)
    };
    refresh(queries(menu.menu_icon(format!("Create {noun}"), AppIcon::Plus, action)).separator())
}

fn account_menu(
    kind: &str,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let mut menu = menu
        .menu_icon(
            format!("Alter {kind}"),
            AppIcon::Pencil,
            Box::new(AlterAccount),
        )
        .menu_icon(
            format!("Drop {kind}"),
            AppIcon::Trash,
            Box::new(DropAccount),
        )
        .separator();
    // What the account forms write.
    const VERBS: &[Verb] = &[Verb::Create, Verb::Drop];
    for (label, to) in SCRIPT_TO {
        let path: SharedString = format!("{kind} › {label}").into();
        menu = menu.submenu(label, window, cx, move |menu, _, _| {
            verb_items(menu, &path, &[VERBS], VERBS, to)
        });
    }
    refresh(queries(menu).separator())
}

fn database_menu(
    target: &Target,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    // SQL Server creates schemas from its Schemas folder.
    let schemas = target
        .dialect()
        .is_none_or(|d| d.layout() == wds_catalog::tree::Layout::Schemas);
    let menu = menu
        .when(schemas, |menu| {
            menu.menu_icon("Create Schema", AppIcon::Plus, Box::new(CreateSchema))
                .separator()
        })
        .when(
            target
                .dialect()
                .is_some_and(|d| !d.forms().database_settings().is_empty()),
            |menu| menu.menu_icon("Alter Database", AppIcon::Pencil, Box::new(AlterDatabase)),
        )
        .menu_icon("Drop Database", AppIcon::Trash, Box::new(DropDatabase))
        .separator()
        .menu_icon(
            "Database Properties",
            AppIcon::SlidersHorizontal,
            if target
                .dialect()
                .is_none_or(|d| !d.forms().database_pages("", "").pages.is_empty())
            {
                Box::new(DatabaseProperties)
            } else {
                pending("Database", "Database Properties")
            },
        );
    let menu = tasks(menu, target, window, cx);
    let menu = tools(menu, target, window, cx);
    refresh(queries(menu).separator())
}

/// A database's Tasks, as its dialect has them; an offline database is
/// only brought online or restored.
fn tasks(
    menu: PopupMenu,
    target: &Target,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(admin) = target.dialect().and_then(|d| d.admin()) else {
        return menu;
    };
    let tasks = admin.tasks();
    let offline = target.state.as_deref() == Some("Offline");
    menu.separator()
        .submenu("Tasks", window, cx, move |menu, window, cx| {
            let shrink = !offline && (tasks.shrink_database || tasks.shrink_files);
            menu.when(tasks.offline && !offline, |menu| {
                menu.menu("Take Offline…", Box::new(TakeOffline))
            })
            .when(tasks.offline && offline, |menu| {
                menu.menu("Bring Online", Box::new(BringOnline))
            })
            .when(tasks.detach, |menu| {
                menu.menu("Detach…", Box::new(DetachDatabase))
            })
            .when(tasks.offline || tasks.detach, |menu| menu.separator())
            .when(shrink, |menu| {
                menu.submenu("Shrink", window, cx, move |menu, _, _| {
                    menu.when(tasks.shrink_database, |menu| {
                        menu.menu("Database…", Box::new(ShrinkDatabase))
                    })
                    .when(tasks.shrink_files, |menu| {
                        menu.menu("Files…", Box::new(ShrinkFiles))
                    })
                })
                .separator()
            })
            .when(tasks.backup && !offline, |menu| {
                menu.menu_icon(
                    "Back Up…",
                    AppIcon::DatabaseExport,
                    Box::new(BackUpDatabase),
                )
            })
            .when(tasks.restore, |menu| {
                menu.menu_icon(
                    "Restore…",
                    AppIcon::DatabaseImport,
                    Box::new(RestoreDatabase),
                )
            })
        })
}

/// The server's Databases folder.
fn databases_menu(
    target: &Target,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let create = form(
        target,
        Folder::Schemas,
        "Databases",
        "Create Database",
        CreateDatabase,
    );
    let menu = menu.menu_icon("Create Database", AppIcon::Plus, create);
    // Restored as a new database: from a server's backup, or a client's.
    let admin = target.dialect().and_then(|d| d.admin());
    let restores = admin.is_some_and(|a| {
        a.tasks().restore
            && (a.backup_files() == wds_catalog::admin::Files::Server || a.client().is_some())
    });
    let attaches = admin.is_some_and(|a| a.tasks().detach);
    let menu = menu
        .when(restores, |menu| {
            menu.menu_icon(
                "Restore Database…",
                AppIcon::DatabaseImport,
                Box::new(RestoreDatabase),
            )
        })
        .when(attaches, |menu| {
            menu.menu("Attach Database…", Box::new(AttachDatabase))
        });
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
            form(
                target,
                Folder::Schemas,
                "Schema",
                "Schema Properties",
                SchemaProperties,
            ),
        );
    let menu = scripting(menu, owner, None, target, window, cx);
    // Where a dialect backs up schemas, not databases.
    let menu = match exports(target) {
        true => tasks(menu, target, window, cx),
        false => menu,
    };
    let menu = tools(menu, target, window, cx);
    refresh(queries(menu).separator())
}

/// The dialect backs up and restores schemas by export jobs.
fn exports(target: &Target) -> bool {
    target
        .dialect()
        .and_then(|d| d.admin())
        .is_some_and(|admin| admin.exports())
}

fn folder_menu(
    folder: Folder,
    target: &Target,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    // Database triggers are only scripted.
    let fields = has_fields(target, folder);
    let menu = if folder.is_read_only() && !fields || folder == Folder::DatabaseTriggers {
        menu
    } else {
        let create = format!("Create {}", folder.singular());
        let action: Box<dyn Action> = match folder {
            Folder::Tables => form(target, Folder::Tables, folder.label(), &create, CreateTable),
            Folder::Views | Folder::MaterializedViews => {
                form(target, Folder::Views, folder.label(), &create, CreateView)
            }
            Folder::Indexes => form(
                target,
                Folder::Indexes,
                folder.label(),
                &create,
                CreateIndex,
            ),
            Folder::Schemas => Box::new(CreateSchema),
            Folder::Triggers => form(
                target,
                Folder::Triggers,
                folder.label(),
                &create,
                CreateTrigger,
            ),
            Folder::Rules if has_rules(target) => Box::new(CreateRule),
            Folder::Procedures | Folder::Functions if has_routines(target) => {
                Box::new(CreateRoutine)
            }
            Folder::Packages | Folder::Datatypes if has_body(target, folder) => {
                Box::new(CreateRoutine)
            }
            Folder::Datatypes if has_datatypes(target) => Box::new(CreateDatatype),
            Folder::Domains if has_domains(target) => Box::new(CreateDomain),
            Folder::Operators if has_operators(target) => Box::new(CreateOperator),
            Folder::Sequences if has_sequences(target) => Box::new(CreateSequence),
            Folder::Synonyms if has_synonyms(target) => Box::new(CreateSynonym),
            Folder::Events if has_events(target) => Box::new(CreateEvent),
            _ if fields => Box::new(CreateWithFields),
            Folder::Defaults | Folder::Rules if has_bound(target) => Box::new(CreateBound),
            Folder::Aggregates if has_aggregates(target) => Box::new(CreateAggregate),
            _ => pending(folder.label(), create.clone()),
        };
        menu.menu_icon(create, AppIcon::Plus, action).separator()
    };
    let menu = menu.when(folder == Folder::Schemas && exports(target), |menu| {
        menu.menu_icon(
            "Restore Schema…",
            AppIcon::DatabaseImport,
            Box::new(RestoreDatabase),
        )
        .separator()
    });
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
    let fields = has_fields(target, folder);
    if !folder.is_read_only() || fields {
        // A materialized view cannot be replaced, so it has no Alter.
        let alters = folder != Folder::MaterializedViews;
        // Where a command drops them, it is listed with the commands.
        let drops = !drops_by_command(target, folder);
        for (verb, icon) in [("Alter", AppIcon::Pencil), ("Drop", AppIcon::Trash)]
            .into_iter()
            .filter(|(verb, _)| alters || *verb != "Alter")
            .filter(|(verb, _)| drops || *verb != "Drop")
        {
            let label = format!("{verb} {owner}");
            let views = matches!(folder, Folder::Views | Folder::MaterializedViews);
            let routines = matches!(folder, Folder::Procedures | Folder::Functions)
                && has_routines(target)
                || has_body(target, folder);
            let action: Box<dyn Action> = match (folder, verb) {
                (Folder::Tables, "Alter") => {
                    form(target, Folder::Tables, owner, &label, AlterTable)
                }
                (Folder::Tables, "Drop") => Box::new(DropTable),
                (_, "Alter") if views => form(target, Folder::Views, owner, &label, AlterView),
                (_, "Drop") if views => Box::new(DropView),
                (_, "Alter") if routines => Box::new(AlterRoutine),
                (_, "Alter") if fields => Box::new(AlterWithFields),
                (_, "Drop") if fields => Box::new(DropWithFields),
                (_, "Drop") if routines => Box::new(DropRoutine),
                (Folder::Domains, "Alter") if has_domains(target) => Box::new(AlterDomain),
                (Folder::Domains, "Drop") if has_domains(target) => Box::new(DropDomain),
                (Folder::Datatypes, "Alter") if has_datatypes(target) => Box::new(AlterDatatype),
                (Folder::Datatypes, "Drop") if has_datatypes(target) => Box::new(DropDatatype),
                (Folder::Sequences, "Alter") if has_sequences(target) => Box::new(AlterSequence),
                (Folder::Sequences, "Drop") if has_sequences(target) => Box::new(DropSequence),
                (Folder::Synonyms, "Alter") if has_synonyms(target) => Box::new(AlterSynonym),
                (Folder::Synonyms, "Drop") if has_synonyms(target) => Box::new(DropSynonym),
                (Folder::Events, "Alter") if has_events(target) => Box::new(AlterEvent),
                (Folder::Events, "Drop") if has_events(target) => Box::new(DropEvent),
                (Folder::Defaults | Folder::Rules, "Alter") if has_bound(target) => {
                    Box::new(AlterBound)
                }
                (Folder::Defaults | Folder::Rules, "Drop") if has_bound(target) => {
                    Box::new(DropBound)
                }
                (Folder::Operators, "Alter") if has_operators(target) => Box::new(AlterOperator),
                (Folder::Operators, "Drop") if has_operators(target) => Box::new(DropOperator),
                (Folder::Aggregates, "Alter") if has_aggregates(target) => Box::new(AlterAggregate),
                (Folder::Aggregates, "Drop") if has_aggregates(target) => Box::new(DropAggregate),
                _ => pending(owner, label.clone()),
            };
            menu = menu.menu_icon(label, icon, action);
        }
        menu = menu.separator();
    }
    if folder == Folder::SystemFunctions
        && target
            .dialect()
            .is_some_and(|d| d.forms().alters_system_functions())
    {
        menu = menu
            .menu_icon("Alter Function", AppIcon::Pencil, Box::new(AlterRoutine))
            .separator();
    }
    if target
        .dialect()
        .and_then(|d| d.debugger())
        .is_some_and(|debugger| debugger.debugs(folder))
    {
        let label = if folder == Folder::Functions {
            "Debug Function"
        } else {
            "Debug Procedure"
        };
        menu = menu
            .menu_icon(label, AppIcon::Bolt, Box::new(DebugProcedure))
            .separator();
    }
    let commands = target
        .dialect()
        .map(|d| d.scripts().commands(folder))
        .unwrap_or_default();
    if !commands.is_empty() {
        for (index, command) in commands.iter().enumerate() {
            let (label, icon) = match command.label {
                "Drop" => (format!("Drop {owner}"), AppIcon::Trash),
                "Enable" => ("Enable".into(), AppIcon::CircleCheck),
                "Disable" => ("Disable".into(), AppIcon::CircleMinus),
                "Start Job" => ("Start Job".into(), AppIcon::Play),
                "Stop Job" => ("Stop Job".into(), AppIcon::PlayerStop),
                other => (other.to_owned(), AppIcon::ScrollText),
            };
            menu = menu.menu_icon(label, icon, Box::new(RunCommand { index }));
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
    // System objects have none, but for their tables.
    let label = format!("{owner} Properties");
    let properties: Option<(String, Box<dyn Action>)> = match folder {
        Folder::Tables | Folder::SystemTables => Some((
            "Table Properties".into(),
            form(
                target,
                Folder::Tables,
                owner,
                "Table Properties",
                TableProperties,
            ),
        )),
        Folder::Views | Folder::MaterializedViews | Folder::SystemViews => Some((
            "View Properties".into(),
            form(
                target,
                Folder::Views,
                owner,
                "View Properties",
                ViewProperties,
            ),
        )),
        Folder::Aggregates if has_aggregates(target) => {
            Some((label.clone(), Box::new(AggregateProperties)))
        }
        Folder::Procedures | Folder::Functions if has_routines(target) => {
            Some((label.clone(), Box::new(RoutineProperties)))
        }
        Folder::Packages | Folder::Datatypes if has_body(target, folder) => {
            Some((label.clone(), Box::new(RoutineProperties)))
        }
        Folder::SystemFunctions
            if target
                .dialect()
                .is_some_and(|d| d.forms().alters_system_functions()) =>
        {
            Some(("Function Properties".into(), Box::new(RoutineProperties)))
        }
        Folder::Operators if has_operators(target) => {
            Some((label.clone(), Box::new(OperatorProperties)))
        }
        Folder::Sequences if has_sequences(target) => {
            Some((label.clone(), Box::new(SequenceProperties)))
        }
        Folder::Synonyms if has_synonyms(target) => {
            Some((label.clone(), Box::new(SynonymProperties)))
        }
        Folder::Events if has_events(target) => Some((label.clone(), Box::new(EventProperties))),
        Folder::Defaults | Folder::Rules if has_bound(target) => {
            Some((label.clone(), Box::new(BoundProperties)))
        }
        Folder::Domains if has_domains(target) => Some((label.clone(), Box::new(DomainProperties))),
        Folder::Datatypes if has_datatypes(target) => {
            Some((label.clone(), Box::new(DatatypeProperties)))
        }
        _ if has_fields(target, folder) => Some((label.clone(), Box::new(FieldsProperties))),
        folder if folder.is_read_only() => None,
        _ => Some((label.clone(), pending(owner, label))),
    };
    let menu = match properties {
        Some((label, action)) => menu.menu_icon(label, AppIcon::SlidersHorizontal, action),
        None => menu,
    };
    let menu = scripting(menu, owner, Some(folder), target, window, cx);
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
    let menu = scripting(menu, owner, Some(Folder::Constraints), target, window, cx);
    let menu = tools(menu, target, window, cx);
    refresh(queries(menu).separator())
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
        .menu_icon(
            "Alter Index",
            AppIcon::Pencil,
            form(target, Folder::Indexes, owner, "Alter Index", AlterIndex),
        )
        .menu_icon("Drop Index", AppIcon::Trash, Box::new(DropIndex))
        .separator()
        .menu_icon(
            "Index Properties",
            AppIcon::SlidersHorizontal,
            form(
                target,
                Folder::Indexes,
                owner,
                "Index Properties",
                IndexProperties,
            ),
        );
    let menu = scripting(menu, owner, Some(Folder::Indexes), target, window, cx);
    let menu = tools(menu, target, window, cx);
    refresh(queries(menu).separator())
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
        .menu_icon(
            "Move to Server Group...",
            AppIcon::FolderOpen,
            Box::new(MoveToServerGroup),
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

/// The servers' root, or a server group.
pub fn group_menu(root: bool, menu: PopupMenu) -> PopupMenu {
    let menu = menu.menu_icon(
        "New Server Group",
        AppIcon::FolderClosed,
        Box::new(NewServerGroup),
    );
    let menu = if root {
        menu
    } else {
        menu.menu_icon(
            "Rename Server Group",
            AppIcon::Pencil,
            Box::new(RenameServerGroup),
        )
        .menu_icon(
            "Delete Server Group",
            AppIcon::Trash,
            Box::new(DeleteServerGroup),
        )
    };
    menu.separator()
        .menu_icon("Register Server", AppIcon::Plus, Box::new(RegisterServer))
}

/// The other nodes: the server's folders, roles, ….
/// What every node offers, after its own items if it has any.
fn default_menu(
    menu: PopupMenu,
    target: &Target,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let menu = tools(menu, target, window, cx);
    refresh(queries(menu).separator())
}

/// The Script Object submenus of `folder`'s objects (`None`: a schema),
/// with the verbs of the server's dialect.
fn scripting(
    menu: PopupMenu,
    owner: &str,
    folder: Option<Folder>,
    target: &Target,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (verbs, scripted) = match target.dialect() {
        Some(dialect) => (
            dialect.scripts().menu(folder),
            dialect.scripts().scripted(folder),
        ),
        None => (&[][..], &[][..]),
    };
    if verbs.is_empty() {
        return menu;
    }
    let mut menu = menu.separator();
    for (label, to) in SCRIPT_TO {
        let path: SharedString = format!("{owner} › {label}").into();
        menu = menu.submenu(label, window, cx, move |menu, _, _| {
            verb_items(menu, &path, verbs, scripted, to)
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
    to: ScriptTo,
) -> PopupMenu {
    for group in groups {
        menu = menu.separator();
        for &verb in *group {
            let action: Box<dyn Action> = if scripted.contains(&verb) {
                Box::new(ScriptObject { verb, to })
            } else {
                pending(path.clone(), verb.label())
            };
            menu = menu.menu_icon(verb.label(), verb_icon(verb), action);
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
    let synchronize = matches!(target.node, Node::Database { .. } | Node::Schema { .. });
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
                Box::new(crate::menus::ExportData),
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
                Box::new(crate::menus::SchemaScriptGenerator),
            )
            .menu_icon(
                "Server Script Generator",
                AppIcon::ScrollText,
                Box::new(crate::menus::ServerScriptGenerator),
            )
            .menu_icon(
                "ER Diagram Generator",
                AppIcon::Network,
                Box::new(crate::menus::ErDiagramGenerator),
            )
            .separator()
            .when(synchronize, |menu| {
                menu.menu_icon(
                    "Schema Compare",
                    AppIcon::GitCompareArrows,
                    Box::new(crate::menus::SchemaCompare),
                )
                .menu_icon(
                    "Database Synchronization",
                    AppIcon::GitCompareArrows,
                    Box::new(crate::menus::DatabaseSynchronization),
                )
            })
            .when(compare, |menu| {
                menu.menu_icon(
                    "Data Compare",
                    AppIcon::GitCompareArrows,
                    Box::new(crate::menus::DataCompare),
                )
            })
            .menu_icon(
                "Data Masking",
                AppIcon::EyeOff,
                Box::new(crate::menus::DataMasking),
            )
            .menu_icon(
                "Random Table and Data Generator",
                AppIcon::Dices,
                Box::new(crate::menus::RandomDataGenerator),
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
            "Query Analyzer as",
            AppIcon::UserCog,
            Box::new(QueryAnalyzerAs),
        )
        .menu_icon("Query Builder", AppIcon::Workflow, Box::new(QueryBuilder))
        .menu_icon("Shell", AppIcon::Terminal, pending("Server", "Shell"))
}

fn refresh(menu: PopupMenu) -> PopupMenu {
    menu.menu_icon("Refresh", AppIcon::RefreshCw, Box::new(Refresh))
}

pub(crate) trait MenuIcon {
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

/// `action` where the dialect's form of `kind` opens; else it is still to
/// come.
fn form(
    target: &Target,
    kind: Folder,
    owner: &str,
    label: &str,
    action: impl Action,
) -> Box<dyn Action> {
    if target.dialect().is_none_or(|d| d.forms().has_form(kind)) {
        Box::new(action)
    } else {
        pending(owner.to_owned(), label.to_owned())
    }
}

fn pending(menu: impl Into<SharedString>, item: impl Into<SharedString>) -> Box<dyn Action> {
    Box::new(Pending {
        menu: menu.into(),
        item: item.into(),
    })
}
