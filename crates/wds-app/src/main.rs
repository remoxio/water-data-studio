// No console window beside the app on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod about_dialog;
mod account_form;
mod ads_import;
mod ads_import_dialog;
mod aggregate_form;
mod ai_panel;
mod ai_tools;
mod alter_database_form;
mod appearance;
mod bound_form;
mod client_tools;
mod collation_dialog;
mod completion;
mod connections;
mod data_compare;
mod data_compare_columns;
mod data_compare_view;
mod data_masking;
mod database_form;
mod database_properties;
mod datatype_form;
mod db_admin;
mod debug_setup;
mod debugger_window;
mod desktop_entry;
mod detach_dialog;
mod domain_form;
mod dump_dialog;
mod dumps;
mod editor_colors;
mod er_view;
mod event_form;
mod export;
mod export_data;
mod fields_form;
mod files_panel;
mod find;
mod find_bar;
mod format_options;
mod grid;
mod history;
mod icons;
mod import_data;
mod import_file;
mod index_form;
mod keymap;
mod keys_dialog;
mod large_values;
mod login_dialog;
mod menus;
mod message;
mod minimap;
mod name_dialog;
mod object_form;
mod object_options;
mod operator_form;
mod options;
mod options_dialog;
mod output_text;
mod parameters_dialog;
mod permissions;
mod pick_dialog;
mod plan_view;
mod properties_dialog;
mod property_grid;
mod pump_dialog;
mod query_builder_dialogs;
mod query_builder_view;
mod query_window;
mod random_data_view;
mod recent;
mod register_dialog;
mod result_chart;
mod result_grid;
mod routine_form;
mod save_results;
mod schema_compare;
mod schema_compare_view;
mod schema_forms;
mod schema_sync_dialog;
mod script_generator;
mod script_generator_view;
mod sequence_form;
mod server_info;
mod server_tree;
mod servers;
mod servers_panel;
mod shortcuts;
mod sql_highlighter;
mod sql_open_dialog;
mod sql_preview;
mod sql_task;
mod storage_dialog;
mod synonym_form;
mod table_data;
mod table_form;
mod tablespace_form;
mod task_file;
mod text_editor;
mod text_file;
mod toolbar;
mod tree_menu;
mod tree_row;
mod tree_search;
mod trigger_form;
mod value_format;
mod value_list_dialog;
mod value_viewer;
mod view_form;
mod window_place;
mod wizard;
mod work_area;
mod workspace;

use std::borrow::Cow;
use std::path::Path;
use std::time::Duration;

use futures::StreamExt;
use gpui_kit::{App, AppContext, AssetSource, Entity, Result, SharedString};

use wds_servers::registry::{self, ServerRegistry};
use wds_service::session;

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
        // KDE: the app's icon at the left of a dialog's title bar, as KWin draws it.
        cx.set_global(gpui_kit::component::AlertIcon(
            gpui_kit::ImageSource::Image(std::sync::Arc::new(gpui_kit::Image::from_bytes(
                gpui_kit::ImageFormat::Png,
                include_bytes!("../../../packaging/icons/hicolor/32x32/apps/waterdatastudio.png")
                    .to_vec(),
            ))),
        ));
        // Dialog windows: the app's own, Enter and Escape in them.
        cx.set_global(gpui_look::frame::AppWindow {
            app_id: desktop_entry::APP_ID.into(),
            icon: desktop_entry::window_icon(),
        });
        gpui_look::dialogs::window::bind_keys(cx);
        // KDE and Windows put a dialog's OK before Cancel.
        if desktop_look::theme::button_order() != desktop_look::theme::ButtonOrder::MainLast {
            cx.set_global(gpui_kit::component::dialog::MainButtonFirst);
        }
        #[cfg(target_os = "macos")]
        desktop_entry::set_dock_icon();
        let (options, options_error) = options::Options::load();
        cx.set_global(options);
        menus::init(cx);

        let mut problems: Vec<String> = options_error.into_iter().collect();
        let registry = match ServerRegistry::load() {
            Ok(registry) => {
                if !registry.problems().is_empty() {
                    problems.push(format!(
                        "These registered servers could not be read:\n{}",
                        registry.problems().join("\n")
                    ));
                }
                registry
            }
            Err(err) => {
                problems.push(format!("Could not read the registered servers: {err}"));
                ServerRegistry::empty()
            }
        };
        if let Err(err) = moved {
            problems.push(format!(
                "Could not move the settings to ~/.waterdatastudio: {err}"
            ));
        }
        let load_error = (!problems.is_empty()).then(|| problems.join("\n\n"));
        let registry = cx.new(|_| registry);
        cx.on_action({
            let registry = registry.clone();
            // With none open, as on macOS after the last closed, the
            // history's windows come back.
            move |_: &menus::NewWindow, cx| {
                let restore = cx.windows().is_empty();
                workspace::open(registry.clone(), None, restore, cx)
            }
        });
        watch_connections(&registry, cx);
        workspace::open(registry, load_error, true, cx);
    });
}

/// Reloads the servers when their files change on disk, as `wds conn` does.
fn watch_connections(registry: &Entity<ServerRegistry>, cx: &mut App) {
    use notify::{RecursiveMode, Watcher};
    const SETTLE: Duration = Duration::from_millis(300);

    let Ok(folder) = registry.read(cx).folder().map(Path::to_owned) else {
        return;
    };
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|e| !e.kind.is_access()) {
            let _ = tx.unbounded_send(());
        }
    });
    let Ok(mut watcher) = watcher else {
        return;
    };
    if watcher.watch(&folder, RecursiveMode::Recursive).is_err() {
        return;
    }
    let registry = registry.downgrade();
    cx.spawn(async move |cx| {
        let _watcher = watcher;
        while rx.next().await.is_some() {
            // A save is several events.
            cx.background_executor().timer(SETTLE).await;
            while rx.try_recv().is_ok() {}
            let reloaded = registry.update(cx, |registry, cx| {
                if registry.reload().unwrap_or(false) {
                    cx.notify();
                }
            });
            if reloaded.is_err() {
                break;
            }
        }
    })
    .detach();
}
