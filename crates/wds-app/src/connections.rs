//! The service's connections as the app's model: it follows the registry,
//! remembers logins in it, and asks the Servers panel, through an event, to
//! read again the objects a tool changed. The work itself is
//! [`wds_service::Connections`]'.

use std::ops::{Deref, DerefMut};
use std::rc::Rc;

use gpui_kit::*;
use wds_catalog::Node;
use wds_servers::registry::ServerRegistry;

use crate::login_dialog::Login;
use crate::servers::ServerId;
pub use wds_service::connections::catalog_for;
pub use wds_service::{Credentials, LoadError, LoginAs, THREAD_STOPPED, error_text, readable};

pub enum ConnectionsEvent {
    /// The registry changed. These servers' connection settings changed,
    /// or they are gone: their sessions and logins are dropped.
    Synced { reset: Vec<ServerId> },
    /// The node of the server changed: read again where it is open.
    Reload { server: ServerId, node: Node },
    /// So did every node `matches` picks.
    ReloadMatching {
        server: ServerId,
        matches: Rc<dyn Fn(&Node) -> bool>,
    },
}

pub struct Connections {
    service: wds_service::Connections,
    registry: Entity<ServerRegistry>,
    _registry: Subscription,
}

impl EventEmitter<ConnectionsEvent> for Connections {}

impl Deref for Connections {
    type Target = wds_service::Connections;

    fn deref(&self) -> &Self::Target {
        &self.service
    }
}

impl DerefMut for Connections {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.service
    }
}

impl Connections {
    pub fn new(registry: Entity<ServerRegistry>, cx: &mut Context<Self>) -> Self {
        let observed = cx.observe(&registry, |this, _, cx| this.sync(cx));
        let service = wds_service::Connections::new(registry.read(cx).servers());
        Self {
            service,
            registry,
            _registry: observed,
        }
    }

    pub fn registry(&self) -> &Entity<ServerRegistry> {
        &self.registry
    }

    /// A server whose connection settings changed starts over.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let reset = self.service.sync(self.registry.read(cx).servers());
        cx.emit(ConnectionsEvent::Synced { reset });
    }

    /// Takes the login given, and remembers it in the registry when asked.
    pub(crate) fn logged_in(
        &mut self,
        server: &ServerId,
        login: Login,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let credentials = Credentials {
            login: login.login,
            password: login.password,
        };
        let Some(reg) = self.service.log_in(server, credentials, login.remember) else {
            return Ok(());
        };
        self.registry.update(cx, |registry, cx| {
            let name = reg.name.clone();
            let saved = registry.save(Some(&name), reg);
            if saved.is_ok() {
                cx.notify();
            }
            saved
        })
    }

    /// The tree reads `node` of `server` again, where it is open.
    pub fn reload(&mut self, server: &ServerId, node: &Node, cx: &mut Context<Self>) {
        cx.emit(ConnectionsEvent::Reload {
            server: server.clone(),
            node: node.clone(),
        });
    }

    /// The tree reads every node of `server` that `matches` picks again.
    pub fn reload_matching(
        &mut self,
        server: &ServerId,
        matches: impl Fn(&Node) -> bool + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.emit(ConnectionsEvent::ReloadMatching {
            server: server.clone(),
            matches: Rc::new(matches),
        });
    }
}
