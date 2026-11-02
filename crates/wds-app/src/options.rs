//! The settings as the app keeps them: a global, read once at start.

use std::ops::{Deref, DerefMut};

use gpui_kit::Global;
pub use wds_service::options::*;

#[derive(Clone, Default)]
pub struct Options(wds_service::options::Options);

impl Global for Options {}

impl Options {
    pub fn load() -> (Self, Option<String>) {
        let (options, problem) = wds_service::options::Options::load();
        (Self(options), problem)
    }
}

impl Deref for Options {
    type Target = wds_service::options::Options;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Options {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wds_catalog::admin::Client;

    #[test]
    fn client_tools_have_their_folders() {
        for client in [Client::Postgres, Client::MySql, Client::MariaDb] {
            let key = crate::client_tools::key(client);
            assert!(
                PAGES[CLIENT_TOOLS]
                    .settings
                    .iter()
                    .any(|s| s.key == key && matches!(s.kind, Kind::Folder(c) if c == client)),
                "{key}"
            );
        }
        assert_eq!(PAGES[AI_ASSISTANT].path[1], "AI Assistant");
    }
}
