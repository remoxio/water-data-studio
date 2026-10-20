//! Query Analyzer Window: query windows in a window of their own. A tab
//! moves from the main window here and back; the window closes with its last
//! tab.

use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::*;

use crate::menus::Pending;
use crate::query_window::QueryWindow;
use crate::work_area::{MoveTab, WorkArea};
use crate::workspace::Workspace;

pub struct QueryAnalyzerWindow {
    work_area: Entity<WorkArea>,
    main: WeakEntity<Workspace>,
    main_window: AnyWindowHandle,
    _subscriptions: [Subscription; 2],
}

/// Opens a window holding the query window `build` makes in it.
pub fn open(
    main: WeakEntity<Workspace>,
    main_window: AnyWindowHandle,
    build: impl FnOnce(&mut Window, &mut Context<QueryWindow>) -> QueryWindow + 'static,
    cx: &mut App,
) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(size(px(1100.), px(760.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some("Query Analyzer - Water Data Studio".into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(600.), px(400.))),
        app_id: Some("waterdatastudio".into()),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        let query = cx.new(|cx| build(window, cx));
        cx.new(|cx| {
            let work_area = cx.new(|cx| WorkArea::new("Attach to Main Window", cx));
            work_area.update(cx, |area, cx| area.open(query, window, cx));
            let subscriptions = [
                cx.subscribe_in(&work_area, window, QueryAnalyzerWindow::attach),
                cx.observe_in(&work_area, window, |_, area, window, cx| {
                    if area.read(cx).is_empty() {
                        window.remove_window();
                    }
                }),
            ];
            QueryAnalyzerWindow {
                work_area,
                main,
                main_window,
                _subscriptions: subscriptions,
            }
        })
    });
    if let Err(err) = opened {
        eprintln!("Query Analyzer window: {err}");
    }
}

impl QueryAnalyzerWindow {
    /// Moves the tab to the main window.
    fn attach(
        &mut self,
        area: &Entity<WorkArea>,
        MoveTab(id): &MoveTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = area.update(cx, |area, cx| area.take(*id, window, cx)) else {
            return;
        };
        let Ok(query) = view.downcast::<QueryWindow>() else {
            return;
        };
        let state = query.update(cx, |query, cx| query.take_state(cx));
        let main = self.main.clone();
        let _ = self.main_window.update(cx, |_, window, cx| {
            let _ = main.update(cx, |workspace, cx| workspace.attach(state, window, cx));
        });
    }
}

impl Render for QueryAnalyzerWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .on_action(|action: &Pending, window, cx| action.notify(window, cx))
            .child(self.work_area.clone())
    }
}
