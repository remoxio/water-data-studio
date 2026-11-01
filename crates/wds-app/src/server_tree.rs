//! The registered servers in their groups, as the Servers panel shows
//! them, to pick one from.

use std::collections::HashSet;

use gpui_kit::component::tree::{Tree, TreeItem, TreeState};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex};
use gpui_kit::*;

use crate::icons::AppIcon;
use crate::servers::{Registration, ServerId};
use crate::tree_row::{Click, tree_row};
use wds_servers::registry::ServerRegistry;

const ROOT: &str = "Local Database Servers";

/// A server was picked.
pub struct Picked(pub ServerId);

/// A server was double-clicked.
pub struct Chosen(pub ServerId);

pub struct ServerTree {
    tree: Entity<TreeState>,
    registry: Entity<ServerRegistry>,
    /// Which servers are offered.
    offered: fn(&Registration) -> bool,
    collapsed: HashSet<String>,
    selected: ServerId,
}

impl EventEmitter<Picked> for ServerTree {}
impl EventEmitter<Chosen> for ServerTree {}

impl ServerTree {
    pub fn new(
        registry: Entity<ServerRegistry>,
        offered: fn(&Registration) -> bool,
        selected: &ServerId,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            tree: cx.new(|cx| TreeState::new(cx)),
            registry,
            offered,
            collapsed: HashSet::new(),
            selected: selected.clone(),
        };
        this.rebuild(cx);
        this
    }

    /// The groups and servers as items: a group shows only when a server it
    /// holds, or one of a group within it, is offered.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let registry = self.registry.read(cx);
        let servers: Vec<&Registration> = registry
            .servers()
            .iter()
            .filter(|reg| (self.offered)(reg))
            .collect();
        // The registry's groups and every group a server sits in.
        let mut groups: Vec<String> = registry.groups().to_vec();
        for server in &servers {
            let mut path = server.group.as_str();
            while !path.is_empty() {
                groups.push(path.to_owned());
                path = path.rsplit_once('/').map_or("", |(parent, _)| parent);
            }
        }
        groups.sort();
        groups.dedup();
        let root = build("", &servers, &groups, &self.collapsed);
        let selected: SharedString = format!("server:{}", self.selected.as_str()).into();
        self.tree.update(cx, |tree, cx| {
            tree.set_items(vec![root], cx);
            let ix = tree.index_of(&selected);
            tree.set_selected_index(ix, cx);
        });
    }

    /// The server of a row's id.
    fn server_of(&self, id: &str, cx: &App) -> Option<ServerId> {
        let id = id.strip_prefix("server:")?;
        let registry = self.registry.read(cx);
        let reg = registry
            .servers()
            .iter()
            .find(|reg| reg.id.as_str() == id)?;
        Some(reg.id.clone())
    }

    fn clicked(&mut self, ix: usize, id: &str, click: Click, cx: &mut Context<Self>) {
        match click {
            Click::Select(_) => {
                self.tree
                    .update(cx, |tree, cx| tree.set_selected_index(Some(ix), cx));
                if let Some(server) = self.server_of(id, cx) {
                    self.selected = server.clone();
                    cx.emit(Picked(server));
                }
            }
            Click::Release => {}
            Click::Open => {
                if let Some(server) = self.server_of(id, cx) {
                    cx.emit(Chosen(server));
                }
            }
            Click::Toggle(expand) => {
                if let Some(path) = id.strip_prefix("group:") {
                    if expand {
                        self.collapsed.remove(path);
                    } else {
                        self.collapsed.insert(path.to_owned());
                    }
                    self.rebuild(cx);
                }
            }
        }
        cx.notify();
    }
}

/// The item of the group at `path`, "" for the root, with the groups that
/// hold an offered server and its own servers.
fn build(
    path: &str,
    servers: &[&Registration],
    groups: &[String],
    collapsed: &HashSet<String>,
) -> TreeItem {
    let label = if path.is_empty() {
        ROOT
    } else {
        path.rsplit('/').next().unwrap_or(path)
    };
    let mut item = TreeItem::new(format!("group:{path}"), label.to_owned())
        .expanded(!collapsed.contains(path));
    let direct = |group: &str| match path {
        "" => !group.contains('/'),
        _ => group
            .strip_prefix(path)
            .and_then(|rest| rest.strip_prefix('/'))
            .is_some_and(|rest| !rest.is_empty() && !rest.contains('/')),
    };
    let mut children: Vec<&String> = groups
        .iter()
        .filter(|g| !g.is_empty() && direct(g))
        .collect();
    children.sort_by_key(|g| g.to_lowercase());
    for group in children {
        let holds = servers
            .iter()
            .any(|s| s.group == *group || s.group.starts_with(&format!("{group}/")));
        if holds {
            item = item.child(build(group, servers, groups, collapsed));
        }
    }
    let mut own: Vec<&&Registration> = servers.iter().filter(|s| s.group == path).collect();
    own.sort_by_key(|s| s.name.to_lowercase());
    for server in own {
        item = item.child(TreeItem::new(
            format!("server:{}", server.id.as_str()),
            server.name.clone(),
        ));
    }
    item
}

impl Render for ServerTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        Tree::new(&self.tree, move |ix, entry, selected, _, cx| {
            let id = entry.item().id.clone();
            let icon = if id.starts_with("server:") {
                AppIcon::Server
            } else if entry.depth() == 0 {
                AppIcon::ServerCog
            } else if entry.is_expanded() {
                AppIcon::FolderOpen
            } else {
                AppIcon::FolderClosed
            };
            let content = h_flex()
                .gap_1p5()
                .text_sm()
                .child(
                    Icon::new(icon)
                        .small()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(entry.item().label.clone());
            let this = this.clone();
            let on_click = move |click, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.clicked(ix, &id, click, cx));
            };
            tree_row(ix, entry, selected, content, None, None, on_click, cx)
        })
    }
}
