//! Picks one name from a list filled in the background, searching by name:
//! a collation, a table, a driver property with what it is for.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, IndexPath, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{footer, line_over, ok_cancel};

use crate::message::Message;

const WIDTH: f32 = 460.;
const BODY_HEIGHT: f32 = 480.;

type Done = Rc<RefCell<Option<Box<dyn FnOnce(String, &mut Window, &mut App)>>>>;

pub struct Pick {
    pub title: &'static str,
    /// An entry first in the list that stands for none: picking it gives "".
    pub none: Option<&'static str>,
    pub current: String,
}

/// `done` gets the name picked.
pub fn open(
    pick: Pick,
    names: impl Future<Output = Result<Vec<SharedString>, String>> + 'static,
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(String, &mut Window, &mut App) + 'static,
) {
    let described = async move {
        let names = names.await?;
        Ok(names
            .into_iter()
            .map(|name| (name, SharedString::default()))
            .collect())
    };
    open_described(pick, described, window, cx, done);
}

/// As [`open`], each name with what it is, shown below the list for the
/// one selected.
pub fn open_described(
    pick: Pick,
    names: impl Future<Output = Result<Vec<(SharedString, SharedString)>, String>> + 'static,
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(String, &mut Window, &mut App) + 'static,
) {
    // The opener's window takes the name, after this dialog closed.
    let main = Main::of(window);
    let done: Done = Rc::new(RefCell::new(Some(Box::new(
        move |picked: String, _: &mut Window, cx: &mut App| {
            main.run(cx, move |window, cx| done(picked, window, cx))
        },
    ))));
    let title = pick.title;
    let build = move |_, window: &mut Window, cx: &mut App| {
        // A click selects, so the description can be read first.
        let list = cx.new(|cx| {
            ListState::new(Names::new(pick, done.clone()), window, cx)
                .searchable(true)
                .confirm_on_double_click(true)
        });
        // Typing searches.
        list.update(cx, |list, cx| list.focus(window, cx));
        let filled = list.clone();
        window
            .spawn(cx, async move |cx| {
                let result = names.await;
                let _ = cx.update(|window, cx| match result {
                    Ok(names) => filled.update(cx, |list, cx| {
                        list.delegate_mut().fill(names);
                        let selected = list.delegate().selected.map(IndexPath::new);
                        list.set_selected_index(selected, window, cx);
                        cx.notify();
                    }),
                    Err(err) => Message::error(title, err).show(window, cx),
                });
            })
            .detach();
        cx.new(|cx| {
            cx.observe(&list, |_, _, cx| cx.notify()).detach();
            PickDialog { list, done }
        })
    };
    let size = size(px(WIDTH), px(BODY_HEIGHT + 60.));
    dialog_window::show(title.into(), size, window, cx, build, |_, _, _| false);
}

struct Names {
    /// The entry for none, then the names loaded.
    all: Vec<SharedString>,
    /// What each of `all` is; empty for none.
    details: Vec<SharedString>,
    /// What the search keeps: indexes into `all`.
    shown: Vec<usize>,
    /// Into `shown`.
    selected: Option<usize>,
    none: Option<&'static str>,
    current: String,
    loading: bool,
    done: Done,
}

impl Names {
    fn new(pick: Pick, done: Done) -> Self {
        Self {
            all: Vec::new(),
            details: Vec::new(),
            shown: Vec::new(),
            selected: None,
            none: pick.none,
            current: pick.current,
            loading: true,
            done,
        }
    }

    fn fill(&mut self, names: Vec<(SharedString, SharedString)>) {
        let none = self
            .none
            .map(|none| (SharedString::from(none), SharedString::default()));
        (self.all, self.details) = none.into_iter().chain(names).unzip();
        self.shown = (0..self.all.len()).collect();
        let current = match self.none {
            Some(none) if self.current.is_empty() => none,
            _ => &self.current,
        };
        self.selected = self
            .all
            .iter()
            .position(|name| name.eq_ignore_ascii_case(current));
        self.loading = false;
    }

    fn detail(&self) -> Option<&SharedString> {
        self.details
            .get(*self.shown.get(self.selected?)?)
            .filter(|detail| !detail.is_empty())
    }

    fn picked(&self) -> Option<String> {
        let name = &self.all[*self.shown.get(self.selected?)?];
        Some(if self.none == Some(name.as_ref()) {
            String::new()
        } else {
            name.to_string()
        })
    }
}

impl ListDelegate for Names {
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
        // The name typed in full first, then names starting with it.
        self.shown.sort_by_key(|&ix| {
            let name = self.all[ix].to_lowercase();
            (name != query, !name.starts_with(&query))
        });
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
            ListItem::new(("name", ix.row))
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
    dialog_window::close(window, cx);
}

struct PickDialog {
    list: Entity<ListState<Names>>,
    done: Done,
}

impl Render for PickDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let names = self.list.read(cx).delegate();
        let described = names.details.iter().any(|detail| !detail.is_empty());
        let detail = names.detail().cloned();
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
            .when(described, |dialog| {
                dialog.child(
                    div()
                        .id("pick-detail")
                        .flex_none()
                        .h(px(96.))
                        .p_2()
                        .text_sm()
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded(cx.theme().radius)
                        .overflow_y_scrollbar()
                        .children(detail),
                )
            })
            .child(
                line_over(footer(cx), px(12.), cx).children(ok_cancel(
                    Button::new("pick-ok")
                        .primary()
                        .label("OK")
                        .min_w(px(80.))
                        .on_click(cx.listener(|this, _, window, cx| {
                            let picked = this.list.read(cx).delegate().picked();
                            if let Some(picked) = picked {
                                finish(&this.done, picked, window, cx);
                            }
                        })),
                    Button::new("pick-cancel")
                        .outline()
                        .label("Cancel")
                        .min_w(px(80.))
                        .on_click(|_, window, cx| dialog_window::close(window, cx)),
                )),
            )
    }
}
