//! Picks a column's collation from the server's, searching by name.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::{ActiveTheme, IndexPath, WindowExt, h_flex, v_flex};
use gpui_kit::*;

use crate::message::Message;
use crate::servers_panel::ServersPanel;

/// The database's own collation: the column names none.
const DEFAULT: &str = "<Default>";
const WIDTH: f32 = 460.;
const BODY_HEIGHT: f32 = 480.;

type Done = Rc<RefCell<Option<Box<dyn FnOnce(String, &mut Window, &mut App)>>>>;

/// `done` gets the collation picked, empty for the database's.
#[allow(clippy::too_many_arguments)]
pub fn open(
    servers: WeakEntity<ServersPanel>,
    server: &str,
    database: &str,
    sql: &'static str,
    current: &str,
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(String, &mut Window, &mut App) + 'static,
) {
    let Ok(read) = servers.update(cx, |servers, _| {
        servers.query_all(server, database, vec![(sql, vec![])])
    }) else {
        return;
    };
    let done: Done = Rc::new(RefCell::new(Some(Box::new(done))));
    let current = current.to_owned();
    let list = cx.new(|cx| {
        ListState::new(Collations::new(current, done.clone()), window, cx).searchable(true)
    });
    let view = cx.new(|_| CollationDialog {
        list: list.clone(),
        done,
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(BODY_HEIGHT + 80.);
        dialog
            .title("Collation")
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
    });
    // Typing searches.
    list.update(cx, |list, cx| list.focus(window, cx));
    window
        .spawn(cx, async move |cx| {
            let result = read.await;
            let _ = cx.update(|window, cx| match result {
                Ok(rows) => list.update(cx, |list, cx| {
                    let names = rows[0]
                        .iter()
                        .map(|row| row.first().cloned().flatten().unwrap_or_default().into())
                        .collect();
                    list.delegate_mut().fill(names);
                    let selected = list.delegate().selected.map(IndexPath::new);
                    list.set_selected_index(selected, window, cx);
                    cx.notify();
                }),
                Err(err) => Message::error("Collation", err).show(window, cx),
            });
        })
        .detach();
}

struct Collations {
    /// `<Default>`, then the server's.
    all: Vec<SharedString>,
    /// What the search keeps: indexes into `all`.
    shown: Vec<usize>,
    /// Into `shown`.
    selected: Option<usize>,
    current: String,
    loading: bool,
    done: Done,
}

impl Collations {
    fn new(current: String, done: Done) -> Self {
        Self {
            all: Vec::new(),
            shown: Vec::new(),
            selected: None,
            current,
            loading: true,
            done,
        }
    }

    fn fill(&mut self, names: Vec<SharedString>) {
        self.all = std::iter::once(DEFAULT.into()).chain(names).collect();
        self.shown = (0..self.all.len()).collect();
        let current = if self.current.is_empty() {
            DEFAULT
        } else {
            &self.current
        };
        self.selected = self
            .all
            .iter()
            .position(|name| name.eq_ignore_ascii_case(current));
        self.loading = false;
    }

    fn picked(&self) -> Option<String> {
        let name = &self.all[*self.shown.get(self.selected?)?];
        Some(if name == DEFAULT {
            String::new()
        } else {
            name.to_string()
        })
    }
}

impl ListDelegate for Collations {
    type Item = ListItem;

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        let query = query.to_lowercase();
        self.shown = (0..self.all.len())
            .filter(|&ix| self.all[ix].to_lowercase().contains(&query))
            .collect();
        self.selected = (!self.shown.is_empty()).then_some(0);
        Task::ready(())
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.shown.len()
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<Self::Item> {
        let name = self.all.get(*self.shown.get(ix.row)?)?.clone();
        Some(
            ListItem::new(("collation", ix.row))
                .selected(self.selected == Some(ix.row))
                .child(name),
        )
    }

    fn loading(&self, _: &App) -> bool {
        self.loading
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix.map(|ix| ix.row);
        cx.notify();
    }

    /// Enter, or a double click.
    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        if let Some(picked) = self.picked() {
            finish(&self.done, picked, window, cx);
        }
    }
}

fn finish(done: &Done, picked: String, window: &mut Window, cx: &mut App) {
    if let Some(done) = done.borrow_mut().take() {
        done(picked, window, cx);
    }
    window.close_dialog(cx);
}

struct CollationDialog {
    list: Entity<ListState<Collations>>,
    done: Done,
}

impl Render for CollationDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .h(px(BODY_HEIGHT))
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .child(
                        List::new(&self.list)
                            .search_placeholder("Search")
                            .size_full(),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1())
                    .child(
                        Button::new("collation-ok")
                            .primary()
                            .label("OK")
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let picked = this.list.read(cx).delegate().picked();
                                if let Some(picked) = picked {
                                    finish(&this.done, picked, window, cx);
                                }
                            })),
                    )
                    .child(
                        Button::new("collation-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
