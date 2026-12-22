//! The Files panel: folders mounted from the file system, each read as it
//! is opened. Double click or Enter opens a file by its [`kind`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::tree::{Tree, TreeEvent, TreeItem, TreeState};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::*;
use serde_json::Value;

use crate::icons::AppIcon;
use crate::menus::Refresh;
use crate::message::Message;
use crate::name_dialog;
use crate::options::Options;
use crate::tree_menu::MenuIcon;
use crate::tree_row::{Click, DraggedObjects, tree_row};
use crate::tree_search::{QuickSearch, Typed};

actions!(
    files_panel,
    [
        OpenFile,
        OpenWithSystemApp,
        ShowInFileManager,
        NewFile,
        NewFolder,
        RenameFile,
        DeleteFile,
        MountFolder,
        UnmountFolder
    ]
);

pub const CONTEXT: &str = "FileTree";
const MOUNTS: &str = "files.mounts";
const ROOT: &str = "files";

const SQL: &[&str] = &["sql", "ddl", "dml"];
const TEXT: &[&str] = &[
    "txt",
    "text",
    "log",
    "md",
    "csv",
    "tsv",
    "json",
    "xml",
    "xsd",
    "yaml",
    "yml",
    "ini",
    "conf",
    "cfg",
    "properties",
    "toml",
];
const PICTURES: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "ico",
];
/// What the system would run rather than show.
const PROGRAMS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "csh", "ksh", "command", "run", "bin", "appimage", "desktop",
    "exe", "com", "bat", "cmd", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msi",
    "msp", "scr", "lnk", "reg", "app", "pkg", "dmg", "jar", "py", "pyw", "pl", "rb", "php",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileKind {
    /// Opens in a Query Analyzer, on a server picked for it.
    Sql,
    /// An ER diagram.
    Diagram,
    /// A task: opens its wizard.
    Task,
    /// Opens in a text editor tab.
    Text,
    Picture,
    /// Never started: a program or a script.
    Program,
    /// Opens in the system's application for it.
    Other,
}

pub fn kind(path: &Path) -> FileKind {
    match named_kind(path) {
        FileKind::Other if path.extension().is_none() && executable(path) => FileKind::Program,
        kind => kind,
    }
}

/// By the name alone: no disk read, for listing many.
fn named_kind(path: &Path) -> FileKind {
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let is = |list: &[&str]| list.contains(&extension.as_str());
    match () {
        _ if is(SQL) => FileKind::Sql,
        _ if extension == crate::er_view::EXTENSION => FileKind::Diagram,
        _ if extension == wds_service::task::EXTENSION => FileKind::Task,
        _ if is(TEXT) => FileKind::Text,
        _ if is(PICTURES) => FileKind::Picture,
        _ if is(PROGRAMS) => FileKind::Program,
        _ => FileKind::Other,
    }
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(_: &Path) -> bool {
    false
}

pub enum FilesEvent {
    Open(PathBuf),
    /// A file or folder was renamed.
    Moved {
        from: PathBuf,
        to: PathBuf,
    },
}

/// A folder's entry.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    name: String,
    folder: bool,
}

/// Folders first, then files, by name in any case; hidden ones left out.
fn list(folder: &Path) -> Result<Vec<Entry>, String> {
    let mut entries: Vec<Entry> = std::fs::read_dir(folder)
        .map_err(|err| err.to_string())?
        .filter_map(Result::ok)
        .map(|entry| Entry {
            name: entry.file_name().to_string_lossy().into_owned(),
            folder: entry.path().is_dir(),
        })
        .filter(|entry| !entry.name.starts_with('.'))
        .collect();
    entries.sort_by_key(|entry| (!entry.folder, entry.name.to_lowercase()));
    Ok(entries)
}

#[derive(Clone)]
enum Row {
    Root,
    Mount(PathBuf),
    Folder(PathBuf),
    File(PathBuf),
    Note,
}

impl Row {
    fn path(&self) -> Option<&Path> {
        match self {
            Row::Mount(path) | Row::Folder(path) | Row::File(path) => Some(path),
            Row::Root | Row::Note => None,
        }
    }

    /// The folder new files go in.
    fn folder(&self) -> Option<&Path> {
        match self {
            Row::Mount(path) | Row::Folder(path) => Some(path),
            Row::File(path) => path.parent(),
            Row::Root | Row::Note => None,
        }
    }
}

struct Look {
    row: Row,
    icon: AppIcon,
    /// Muted after the name: a mount's folder.
    after: Option<String>,
    error: bool,
}

pub struct FilesPanel {
    tree: Entity<TreeState>,
    focus_handle: FocusHandle,
    mounts: Vec<PathBuf>,
    looks: Rc<HashMap<SharedString, Look>>,
    /// Open folders, by row.
    expanded: HashSet<SharedString>,
    /// Folders as last read.
    listed: HashMap<PathBuf, Result<Vec<Entry>, String>>,
    quick: QuickSearch,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FilesEvent> for FilesPanel {}

/// A row's ID: its mount, and its path within.
fn id_of(mount: &Path, path: &Path) -> SharedString {
    let within = path.strip_prefix(mount).unwrap_or(path);
    format!("{}\u{1}{}", mount.display(), within.display()).into()
}

/// `~` for the home folder.
fn home_relative(path: &Path) -> String {
    match dirs::home_dir().and_then(|home| path.strip_prefix(&home).ok().map(Path::to_path_buf)) {
        Some(within) if within.as_os_str().is_empty() => "~".into(),
        Some(within) => format!("~/{}", within.display()),
        None => path.display().to_string(),
    }
}

impl FilesPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| TreeState::new(cx));
        let focus_handle = cx.focus_handle();
        let mounts = match cx.global::<Options>().kept(MOUNTS) {
            Some(Value::Array(mounts)) => mounts
                .iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect(),
            _ => Vec::new(),
        };
        let subscriptions = vec![
            cx.on_focus(&focus_handle, window, |this, window, cx| {
                this.tree.update(cx, |tree, cx| tree.focus(window, cx))
            }),
            cx.observe(&tree, |this, tree, cx| {
                if this.quick.follow(tree.read(cx)) {
                    cx.notify();
                }
            }),
            cx.on_focus_out(&focus_handle, window, |this, _, _, cx| {
                if this.quick.end() {
                    cx.notify();
                }
            }),
            cx.subscribe(&tree, |this, _, event: &TreeEvent, cx| match event {
                TreeEvent::Expanded(id) => this.set_expanded(id.clone(), true, cx),
                TreeEvent::Collapsed(id) => this.set_expanded(id.clone(), false, cx),
            }),
        ];
        let mut this = Self {
            tree,
            focus_handle,
            mounts,
            looks: Rc::default(),
            expanded: HashSet::from([SharedString::from(ROOT)]),
            listed: HashMap::new(),
            quick: QuickSearch::default(),
            _subscriptions: subscriptions,
        };
        this.rebuild(cx);
        this
    }

    fn selected(&self, cx: &App) -> Option<Row> {
        let item = self.tree.read(cx).selected_item()?;
        Some(self.looks.get(&item.id)?.row.clone())
    }

    fn set_expanded(&mut self, id: SharedString, expanded: bool, cx: &mut Context<Self>) {
        if !expanded {
            self.expanded.remove(&id);
            return;
        }
        let folder = self.looks.get(&id).and_then(|look| match &look.row {
            Row::Mount(path) | Row::Folder(path) => Some(path.clone()),
            _ => None,
        });
        self.expanded.insert(id);
        if let Some(folder) = folder
            && !matches!(self.listed.get(&folder), Some(Ok(_)))
        {
            self.read(folder, cx);
        }
    }

    /// Reads a folder off the UI thread: a network share may be slow.
    fn read(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let reading = folder.clone();
        let task = cx.background_spawn(async move { list(&reading) });
        cx.spawn(async move |this, cx| {
            let listed = task.await;
            let _ = this.update(cx, |this, cx| {
                this.listed.insert(folder, listed);
                this.rebuild(cx);
            });
        })
        .detach();
    }

    /// Reads every open folder again; closed ones are read when opened.
    fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        let open: Vec<PathBuf> = self
            .looks
            .iter()
            .filter(|(id, _)| self.expanded.contains(*id))
            .filter_map(|(_, look)| match &look.row {
                Row::Mount(path) | Row::Folder(path) => Some(path.clone()),
                _ => None,
            })
            .collect();
        self.listed.retain(|folder, _| open.contains(folder));
        for folder in open {
            self.read(folder, cx);
        }
    }

    /// Reads `folder` again, if it was read, and selects `select` once it
    /// shows.
    fn reread(&mut self, folder: &Path, select: Option<PathBuf>, cx: &mut Context<Self>) {
        let folder = folder.to_path_buf();
        let reading = folder.clone();
        let task = cx.background_spawn(async move { list(&reading) });
        cx.spawn(async move |this, cx| {
            let listed = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(entries) = listed {
                    this.listed.insert(folder, Ok(entries));
                }
                this.rebuild(cx);
                this.select(select, cx);
            });
        })
        .detach();
    }

    fn select(&mut self, select: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(select) = select else {
            return;
        };
        let id = self
            .mounts
            .iter()
            .find(|mount| select.starts_with(mount))
            .map(|mount| id_of(mount, &select));
        if let Some(id) = id {
            self.tree.update(cx, |tree, cx| {
                let ix = tree.index_of(&id);
                tree.set_selected_index(ix, cx);
                if let Some(ix) = ix {
                    tree.scroll_to_item(ix, ScrollStrategy::Center);
                }
            });
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let mut looks = HashMap::new();
        looks.insert(
            SharedString::from(ROOT),
            Look {
                row: Row::Root,
                icon: AppIcon::Files,
                after: None,
                error: false,
            },
        );
        let mounts: Vec<TreeItem> = self
            .mounts
            .iter()
            .map(|mount| self.folder_item(mount, mount, &mut looks))
            .collect();
        let root = TreeItem::new(ROOT, "File System")
            .expanded(self.expanded.contains(ROOT))
            .children(mounts);
        self.looks = Rc::new(looks);
        let selected = self
            .tree
            .read(cx)
            .selected_item()
            .map(|item| item.id.clone());
        self.tree.update(cx, |tree, cx| {
            tree.set_items(vec![root], cx);
            let ix = selected.and_then(|id| tree.index_of(&id));
            tree.set_selected_index(ix, cx);
        });
        cx.notify();
    }

    fn folder_item(
        &self,
        mount: &Path,
        folder: &Path,
        looks: &mut HashMap<SharedString, Look>,
    ) -> TreeItem {
        let id = id_of(mount, folder);
        let expanded = self.expanded.contains(&id);
        let note = |text: &str, icon, error, looks: &mut HashMap<SharedString, Look>| {
            let id = SharedString::from(format!("{id}\u{2}"));
            looks.insert(
                id.clone(),
                Look {
                    row: Row::Note,
                    icon,
                    after: None,
                    error,
                },
            );
            TreeItem::new(id, text.to_owned())
        };
        let children: Vec<TreeItem> = match self.listed.get(folder) {
            None => vec![note("Loading…", AppIcon::Loader, false, looks)],
            Some(Err(err)) => vec![note(err, AppIcon::TriangleAlert, true, looks)],
            Some(Ok(entries)) => entries
                .iter()
                .map(|entry| {
                    let path = folder.join(&entry.name);
                    if entry.folder {
                        return self.folder_item(mount, &path, looks);
                    }
                    let id = id_of(mount, &path);
                    let icon = match named_kind(&path) {
                        FileKind::Sql => AppIcon::FileTypeSql,
                        FileKind::Diagram => AppIcon::FileCode,
                        FileKind::Task => AppIcon::Wand,
                        FileKind::Text => AppIcon::FileText,
                        FileKind::Picture => AppIcon::Photo,
                        FileKind::Program | FileKind::Other => AppIcon::File,
                    };
                    looks.insert(
                        id.clone(),
                        Look {
                            row: Row::File(path),
                            icon,
                            after: None,
                            error: false,
                        },
                    );
                    TreeItem::new(id, entry.name.clone())
                })
                .collect(),
        };
        let is_mount = folder == mount;
        let label = match folder.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => folder.display().to_string(),
        };
        looks.insert(
            id.clone(),
            Look {
                row: match is_mount {
                    true => Row::Mount(folder.to_path_buf()),
                    false => Row::Folder(folder.to_path_buf()),
                },
                icon: match expanded {
                    true => AppIcon::FolderOpen,
                    false => AppIcon::FolderClosed,
                },
                after: is_mount
                    .then(|| folder.parent().map(home_relative))
                    .flatten(),
                error: false,
            },
        );
        TreeItem::new(id, label)
            .expanded(expanded)
            .children(children)
    }

    fn keep_mounts(&self, cx: &mut App) {
        let mounts: Vec<String> = self
            .mounts
            .iter()
            .map(|mount| mount.to_string_lossy().into_owned())
            .collect();
        let options = cx.global_mut::<Options>();
        options.keep(MOUNTS, Value::from(mounts));
        let _ = options.save();
    }

    fn mount(&mut self, _: &MountFolder, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Mount".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if !this.mounts.contains(&folder) {
                    this.mounts.push(folder.clone());
                    this.keep_mounts(cx);
                }
                this.expanded.insert(id_of(&folder, &folder));
                this.reread(&folder, Some(folder.clone()), cx);
            });
        })
        .detach();
    }

    fn unmount(&mut self, _: &UnmountFolder, _: &mut Window, cx: &mut Context<Self>) {
        let Some(Row::Mount(mount)) = self.selected(cx) else {
            return;
        };
        self.mounts.retain(|m| *m != mount);
        self.keep_mounts(cx);
        self.listed
            .retain(|folder, _| self.mounts.iter().any(|m| folder.starts_with(m)));
        self.rebuild(cx);
    }

    fn open(&mut self, _: &OpenFile, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(Row::File(path)) = self.selected(cx) {
            cx.emit(FilesEvent::Open(path));
        }
    }

    fn open_with_system(
        &mut self,
        _: &OpenWithSystemApp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(Row::File(path)) = self.selected(cx) {
            open_with_system(&path, window, cx);
        }
    }

    fn show_in_file_manager(
        &mut self,
        _: &ShowInFileManager,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.selected(cx).as_ref().and_then(Row::path) {
            cx.reveal_path(path);
        }
    }

    fn new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        self.create(false, window, cx);
    }

    fn new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        self.create(true, window, cx);
    }

    fn create(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parent) = self
            .selected(cx)
            .as_ref()
            .and_then(Row::folder)
            .map(Path::to_path_buf)
        else {
            return;
        };
        let (title, name) = match folder {
            true => ("New Folder", "New Folder"),
            false => ("New File", "Untitled.sql"),
        };
        let this = cx.entity().downgrade();
        name_dialog::open(title, "Name", name, window, cx, move |name, _, cx| {
            let path = parent.join(checked(&name)?);
            let made = match folder {
                true => std::fs::create_dir(&path),
                false => std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .map(|_| ()),
            };
            made.map_err(|err| format!("{} could not be made: {err}", path.display()))?;
            let _ = this.update(cx, |this, cx| {
                this.expand_folder(&parent);
                this.reread(&parent, Some(path.clone()), cx);
                if !folder {
                    cx.emit(FilesEvent::Open(path));
                }
            });
            Ok(())
        });
    }

    /// Opens a folder's row, as it is about to show something new.
    fn expand_folder(&mut self, folder: &Path) {
        if let Some(mount) = self.mounts.iter().find(|mount| folder.starts_with(mount)) {
            self.expanded.insert(id_of(mount, folder));
        }
    }

    fn rename(&mut self, _: &RenameFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Row::Folder(path) | Row::File(path)) = self.selected(cx) else {
            return;
        };
        let (Some(parent), Some(old)) = (path.parent().map(Path::to_path_buf), path.file_name())
        else {
            return;
        };
        let old = old.to_string_lossy().into_owned();
        let shown = old.clone();
        let this = cx.entity().downgrade();
        name_dialog::open("Rename", "Name", &shown, window, cx, move |name, _, cx| {
            if name == old {
                return Ok(());
            }
            let to = parent.join(checked(&name)?);
            if to.exists() {
                return Err(format!("{name} is there already."));
            }
            std::fs::rename(&path, &to)
                .map_err(|err| format!("{old} could not be renamed: {err}"))?;
            let _ = this.update(cx, |this, cx| {
                this.reread(&parent, Some(to.clone()), cx);
                cx.emit(FilesEvent::Moved {
                    from: path.clone(),
                    to: to.clone(),
                });
            });
            Ok(())
        });
    }

    fn delete(&mut self, _: &DeleteFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row @ (Row::Folder(_) | Row::File(_))) = self.selected(cx) else {
            return;
        };
        let Some(path) = row.path().map(Path::to_path_buf) else {
            return;
        };
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let question = match row {
            Row::Folder(_) => {
                format!("Delete the folder {name} and everything in it? This cannot be undone.")
            }
            _ => format!("Delete {name}? This cannot be undone."),
        };
        let this = cx.entity().downgrade();
        Message::question("Delete", question).ask(window, cx, move |answer, window, cx| {
            if answer != Some(0) {
                return;
            }
            let deleted = match path.is_dir() {
                true => std::fs::remove_dir_all(&path),
                false => std::fs::remove_file(&path),
            };
            if let Err(err) = deleted {
                let text = format!("{name} could not be deleted: {err}");
                return Message::error("Delete", text).show(window, cx);
            }
            if let Some(parent) = path.parent() {
                let parent = parent.to_path_buf();
                let _ = this.update(cx, |this, cx| this.reread(&parent, None, cx));
            }
        });
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match self.quick.key(event, &self.tree, cx) {
            Typed::Ignored => {}
            Typed::Kept | Typed::Moved(_) => {
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        if event.keystroke.key == "enter" && !event.keystroke.modifiers.modified() {
            match self.selected(cx) {
                Some(Row::File(path)) => cx.emit(FilesEvent::Open(path)),
                Some(Row::Root | Row::Mount(_) | Row::Folder(_)) => self.toggle_selected(cx),
                _ => return,
            }
            cx.stop_propagation();
        }
    }

    fn toggle_selected(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.tree.read(cx).selected_item() else {
            return;
        };
        let id = item.id.clone();
        let open = !self.expanded.contains(&id);
        self.set_expanded(id, open, cx);
        self.rebuild(cx);
    }

    fn row_clicked(&mut self, ix: usize, id: &SharedString, click: Click, cx: &mut Context<Self>) {
        match click {
            Click::Select(_) => {
                if self.quick.end() {
                    cx.notify();
                }
                self.tree
                    .update(cx, |tree, cx| tree.set_selected_index(Some(ix), cx));
            }
            Click::Toggle(open) => {
                self.set_expanded(id.clone(), open, cx);
                self.rebuild(cx);
            }
            Click::Open => {
                if let Some(Look {
                    row: Row::File(path),
                    ..
                }) = self.looks.get(id)
                {
                    cx.emit(FilesEvent::Open(path.clone()));
                }
            }
            Click::Release => {}
        }
    }

    fn menu(&self, row: &Row, menu: PopupMenu) -> PopupMenu {
        let menu = menu.action_context(self.focus_handle.clone());
        let mount = |menu: PopupMenu| {
            menu.menu_icon("Mount Folder…", AppIcon::FolderPlus, Box::new(MountFolder))
        };
        let new = |menu: PopupMenu| {
            menu.menu_icon("New File…", AppIcon::FilePlus, Box::new(NewFile))
                .menu_icon("New Folder…", AppIcon::FolderPlus, Box::new(NewFolder))
        };
        let show = |menu: PopupMenu| {
            menu.menu_icon(
                "Show in File Manager",
                AppIcon::FolderOpen,
                Box::new(ShowInFileManager),
            )
        };
        let refresh = |menu: PopupMenu| {
            menu.separator()
                .menu_icon("Refresh", AppIcon::RefreshCw, Box::new(Refresh))
        };
        match row {
            Row::Root => refresh(mount(menu)),
            Row::Mount(_) => {
                let menu = show(new(menu)).separator();
                let menu = mount(menu).menu("Unmount Folder", Box::new(UnmountFolder));
                refresh(menu)
            }
            Row::Folder(_) => {
                let menu = new(menu)
                    .separator()
                    .menu_icon("Rename…", AppIcon::Pencil, Box::new(RenameFile))
                    .menu_icon("Delete", AppIcon::Trash, Box::new(DeleteFile))
                    .separator();
                refresh(show(menu))
            }
            Row::File(path) => {
                let menu = menu.menu("Open", Box::new(OpenFile));
                let menu = match kind(path) {
                    FileKind::Program | FileKind::Other => menu,
                    _ => menu.menu_icon(
                        "Open with System App",
                        AppIcon::ExternalLink,
                        Box::new(OpenWithSystemApp),
                    ),
                };
                let menu = new(menu.separator())
                    .separator()
                    .menu_icon("Rename…", AppIcon::Pencil, Box::new(RenameFile))
                    .menu_icon("Delete", AppIcon::Trash, Box::new(DeleteFile))
                    .separator();
                show(menu)
            }
            Row::Note => menu,
        }
    }
}

/// A name for a new or renamed file: one part, no folders.
fn checked(name: &str) -> Result<&str, String> {
    let bad = name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\'])
        || Path::new(name).components().count() != 1;
    match bad {
        true => Err("Type a name without folders.".into()),
        false => Ok(name),
    }
}

/// Opens `path` in the system's application for it; programs and scripts
/// are not started.
pub fn open_with_system(path: &Path, window: &mut Window, cx: &mut App) {
    if kind(path) == FileKind::Program {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let text = format!(
            "{name} is a program or a script. Water Data Studio does not start programs: Show in File Manager opens its folder."
        );
        return Message::information("Open", text).show(window, cx);
    }
    cx.open_with_system(path);
}

impl Focusable for FilesPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FilesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let looks = self.looks.clone();
        let menus = self.looks.clone();
        let panel = cx.entity().downgrade();
        let menu_panel = panel.clone();
        let selected = self
            .tree
            .read(cx)
            .selected_item()
            .map(|item| item.id.clone());
        let tree = self.tree.clone();
        v_flex()
            .size_full()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::mount))
            .on_action(cx.listener(Self::unmount))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::open_with_system))
            .on_action(cx.listener(Self::show_in_file_manager))
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(Self::new_folder))
            .on_action(cx.listener(Self::rename))
            .on_action(cx.listener(Self::delete))
            .on_key_down(cx.listener(Self::key_down))
            .child(
                Tree::new(&self.tree, move |ix, entry, _, _, cx| {
                    let item = entry.item();
                    let look = looks.get(&item.id);
                    let theme = cx.theme();
                    let error = look.is_some_and(|look| look.error);
                    let (icon_color, text_color) = match error {
                        true => (theme.danger, theme.danger),
                        false => (theme.muted_foreground, theme.foreground),
                    };
                    let icon = look.map_or(AppIcon::File, |look| look.icon);
                    let content = h_flex()
                        .gap_1p5()
                        .text_sm()
                        .text_color(text_color)
                        .child(Icon::new(icon).small().text_color(icon_color))
                        .child(item.label.clone())
                        .children(
                            look.and_then(|look| look.after.clone())
                                .map(|after| div().text_color(theme.muted_foreground).child(after)),
                        );
                    let drag = match look.map(|look| &look.row) {
                        Some(Row::File(path)) => Some(DraggedObjects {
                            text: item.label.clone(),
                            servers: Vec::new(),
                            groups: Vec::new(),
                            file: Some(path.clone()),
                        }),
                        _ => None,
                    };
                    let is_selected = selected.as_ref() == Some(&item.id);
                    let (id, panel) = (item.id.clone(), panel.clone());
                    let on_click = move |click, _: &mut Window, cx: &mut App| {
                        let _ = panel.update(cx, |this, cx| this.row_clicked(ix, &id, click, cx));
                    };
                    tree_row(ix, entry, is_selected, content, drag, None, on_click, cx)
                })
                .context_menu(move |ix, entry, menu, _, cx| {
                    // Right-click selects, so the commands act on this row.
                    tree.update(cx, |tree, cx| tree.set_selected_index(Some(ix), cx));
                    let Some(look) = menus.get(&entry.item().id) else {
                        return menu;
                    };
                    match menu_panel.upgrade() {
                        Some(panel) => panel.read(cx).menu(&look.row, menu),
                        None => menu,
                    }
                })
                .flex_1(),
            )
            .children(self.quick.render(cx))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Entry, FileKind, checked, kind, list};

    #[test]
    fn files_open_by_kind() {
        for (name, expected) in [
            ("report.SQL", FileKind::Sql),
            ("model.wdsdiagram", FileKind::Diagram),
            ("nightly.wds", FileKind::Task),
            ("rows.csv", FileKind::Text),
            ("data.json", FileKind::Text),
            ("photo.JPG", FileKind::Picture),
            ("setup.exe", FileKind::Program),
            ("deploy.sh", FileKind::Program),
            ("manual.pdf", FileKind::Other),
        ] {
            assert_eq!(kind(Path::new(name)), expected, "{name}");
        }
    }

    #[test]
    fn folders_first_and_no_hidden_files() {
        let dir = std::env::temp_dir().join(format!("wds-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("b-folder")).unwrap();
        for name in ["a.sql", "C.txt", ".hidden"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        let entry = |name: &str, folder| Entry {
            name: name.into(),
            folder,
        };
        assert_eq!(
            list(&dir).unwrap(),
            [
                entry("b-folder", true),
                entry("a.sql", false),
                entry("C.txt", false)
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert!(list(&dir).is_err());
    }

    #[test]
    fn names_without_folders() {
        assert_eq!(checked("new.sql"), Ok("new.sql"));
        for bad in ["", ".", "..", "a/b", "a\\b"] {
            assert!(checked(bad).is_err(), "{bad}");
        }
    }
}
