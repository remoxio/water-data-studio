// No console window beside the app on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account_form;
mod ads_import;
mod ads_import_dialog;
mod aggregate_form;
mod ai_panel;
mod ai_tools;
mod alter_database_form;
mod appearance;
mod bound_form;
mod collation_dialog;
mod completion;
mod data_compare;
mod data_compare_columns;
mod data_compare_view;
mod data_masking;
mod database_form;
mod database_properties;
mod datatype_form;
mod debug_setup;
mod debugger_window;
mod desktop_entry;
mod domain_form;
mod er_view;
mod event_form;
mod export;
mod fields_form;
mod grid;
mod icons;
mod index_form;
mod login_dialog;
mod menus;
mod message;
mod name_dialog;
mod operator_form;
mod options;
mod options_dialog;
mod output_text;
mod permissions;
mod pick_dialog;
mod properties_dialog;
mod property_grid;
mod query_builder_dialogs;
mod query_builder_view;
mod query_window;
mod random_data_view;
mod register_dialog;
mod registry;
mod result_grid;
mod routine_form;
mod save_results;
mod schema_forms;
mod script_generator;
mod script_generator_view;
mod secret;
mod sequence_form;
mod server_info;
mod server_tree;
mod servers;
mod servers_panel;
mod session;
mod sql_highlighter;
mod storage_dialog;
mod synonym_form;
mod table_form;
mod tablespace_form;
mod toolbar;
mod tree_menu;
mod tree_row;
mod trigger_form;
mod view_form;
mod work_area;
mod workspace;

use std::borrow::Cow;

use gpui_kit::{AppContext, AssetSource, Result, SharedString};

use crate::registry::ServerRegistry;

/// The app's icons, then the component library's own.
struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match icons::load(path) {
            Some(svg) => Ok(Some(Cow::Borrowed(svg))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = icons::list(path);
        paths.extend(gpui_kit::assets::Assets.list(path)?);
        Ok(paths)
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    desktop_entry::install();
    let moved = registry::move_old_settings();
    let app = gpui_kit::application().with_assets(AppAssets);
    // macOS keeps the app running when its last window closes; a click on
    // its Dock icon then opens one again.
    app.on_reopen(|cx| cx.dispatch_action(&menus::NewWindow));
    app.run(|cx| {
        gpui_kit::init(cx);
        #[cfg(target_os = "macos")]
        desktop_entry::set_dock_icon();
        cx.set_global(options::Options::load());
        menus::init(cx);
        debugger_window::bind_keys(cx);

        let (registry, mut load_error) = match ServerRegistry::load() {
            Ok(registry) => (registry, None),
            Err(err) => (
                ServerRegistry::empty(),
                Some(format!("Could not read the registered servers: {err}")),
            ),
        };
        if let Err(err) = moved {
            let text = format!("Could not move the settings to ~/.waterdatastudio: {err}");
            load_error = Some(load_error.map_or(text.clone(), |e| format!("{e}\n{text}")));
        }
        let registry = cx.new(|_| registry);
        cx.on_action({
            let registry = registry.clone();
            move |_: &menus::NewWindow, cx| workspace::open(registry.clone(), None, cx)
        });
        workspace::open(registry, load_error, cx);
    });
}
