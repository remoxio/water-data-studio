//! The work area: documents in tabs.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme, Icon, ResizablePanelEvent, ResizableState, Sizable, h_flex, h_resizable,
    resizable_panel, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::icons::AppIcon;
use crate::message::Message;
use crate::options::{Options, TAB_POSITION};
use crate::servers::{self, ServerId};
use wds_servers::registry::ServerRegistry;

const STRIPE: Pixels = px(6.);

/// A tab's mark in its server's colour, on the left edge of the box a
/// segmented tab draws, rounded as that is.
fn stripe(color: Hsla, cx: &App) -> Div {
    div()
        .absolute()
        .left_0()
        .top_0()
        .bottom_0()
        .w(STRIPE)
        .rounded_l((cx.theme().radius_lg - px(3.)).max(px(0.)))
        .bg(color)
}

/// A form's fixed bottom line of buttons, aligned left.
pub fn button_bar(cx: &App) -> Div {
    h_flex()
        .flex_none()
        .gap_2()
        .px_2()
        .py_2()
        .border_t_1()
        .border_color(cx.theme().border)
}

pub type AfterClose = Box<dyn FnOnce(&mut Window, &mut App)>;

pub enum DocumentEvent {
    /// Asks first when there are unsaved changes.
    Close,
    Done,
}

pub trait Document: Render + Focusable + EventEmitter<DocumentEvent> {
    fn title(&self, cx: &App) -> SharedString;

    fn has_changes(&self, _: &App) -> bool {
        false
    }

    /// The server the document works on, whose tab colour marks its tab.
    fn server(&self) -> Option<&ServerId> {
        None
    }

    fn discard_text(&self) -> &'static str {
        "Closing the dialog will discard changes you've made."
    }

    /// Its tab is closed, not moved to another area.
    fn closed(&mut self, _: &mut Context<Self>)
    where
        Self: Sized,
    {
    }

    /// Its tab became the area's active one.
    fn activated(&mut self, _: &mut Context<Self>)
    where
        Self: Sized,
    {
    }

    /// The file it edits.
    fn file(&self) -> Option<&std::path::Path> {
        None
    }

    /// Its file, or a folder holding it, was renamed from `from` to `to`.
    fn file_moved(&mut self, _from: &std::path::Path, _to: &std::path::Path, _: &mut Context<Self>)
    where
        Self: Sized,
    {
    }
}

/// Where `path` is once `from` is renamed to `to`; `None` when it is not
/// `from` or within it.
pub fn moved(
    path: &std::path::Path,
    from: &std::path::Path,
    to: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let within = path.strip_prefix(from).ok()?;
    Some(match within.as_os_str().is_empty() {
        true => to.to_path_buf(),
        false => to.join(within),
    })
}

trait DocumentHandle {
    fn id(&self) -> EntityId;
    fn subscribe(&self, window: &mut Window, cx: &mut Context<WorkArea>) -> [Subscription; 2];
    fn view(&self) -> AnyView;
    fn title(&self, cx: &App) -> SharedString;
    fn has_changes(&self, cx: &App) -> bool;
    fn server(&self, cx: &App) -> Option<ServerId>;
    fn discard_text(&self, cx: &App) -> &'static str;
    fn closed(&self, cx: &mut App);
    fn activated(&self, cx: &mut App);
    fn edits(&self, path: &std::path::Path, cx: &App) -> bool;
    fn file_moved(&self, from: &std::path::Path, to: &std::path::Path, cx: &mut App);
    fn focus(&self, window: &mut Window, cx: &mut App);
    fn contains_focus(&self, window: &Window, cx: &App) -> bool;
}

impl<T: Document> DocumentHandle for Entity<T> {
    fn id(&self) -> EntityId {
        self.entity_id()
    }

    fn subscribe(&self, window: &mut Window, cx: &mut Context<WorkArea>) -> [Subscription; 2] {
        let id = self.entity_id();
        [
            cx.subscribe_in(
                self,
                window,
                move |this, _, event, window, cx| match event {
                    DocumentEvent::Close => this.ask_close(id, window, cx),
                    DocumentEvent::Done => this.close(id, window, cx),
                },
            ),
            cx.observe(self, |_, _, cx| cx.notify()),
        ]
    }

    fn view(&self) -> AnyView {
        self.clone().into()
    }

    fn title(&self, cx: &App) -> SharedString {
        self.read(cx).title(cx)
    }

    fn has_changes(&self, cx: &App) -> bool {
        self.read(cx).has_changes(cx)
    }

    fn server(&self, cx: &App) -> Option<ServerId> {
        self.read(cx).server().cloned()
    }

    fn discard_text(&self, cx: &App) -> &'static str {
        self.read(cx).discard_text()
    }

    fn closed(&self, cx: &mut App) {
        self.update(cx, |document, cx| document.closed(cx));
    }

    fn activated(&self, cx: &mut App) {
        self.update(cx, |document, cx| document.activated(cx));
    }

    fn edits(&self, path: &std::path::Path, cx: &App) -> bool {
        self.read(cx).file() == Some(path)
    }

    fn file_moved(&self, from: &std::path::Path, to: &std::path::Path, cx: &mut App) {
        self.update(cx, |document, cx| document.file_moved(from, to, cx));
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.read(cx).focus_handle(cx).contains_focused(window, cx)
    }
}

pub struct WorkArea {
    tabs: Vec<Box<dyn DocumentHandle>>,
    active: usize,
    subscriptions: HashMap<EntityId, [Subscription; 2]>,
    /// The tab last right-clicked, which its menu acts on.
    menu_tab: Option<EntityId>,
    /// The side tab list beside the document, for the side it was laid out
    /// on; `None` until it has been.
    split: Entity<ResizableState>,
    split_side: Option<Position>,
    /// Where each side tab's title is drawn, and whether it is cut short.
    titles: Rc<RefCell<HashMap<EntityId, TitleBox>>>,
    /// The side tab under the mouse, and whether the mouse is in the strip
    /// with its close button, which the whole title would cover.
    hovered_tab: Option<EntityId>,
    near_close: bool,
    /// Where the area was drawn, for its messages to show over.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    registry: Entity<ServerRegistry>,
    _options: Subscription,
    _registry: Subscription,
    _split: Subscription,
}

/// A tab dropped in from another area made this one the active area.
pub struct Activated;

impl EventEmitter<Activated> for WorkArea {}

/// A document opened in the area, or came over from another.
pub struct Opened;

impl EventEmitter<Opened> for WorkArea {}

/// A tab being dragged to another place, in its area or another.
#[derive(Clone)]
struct DraggedTab {
    id: EntityId,
    title: SharedString,
    area: WeakEntity<WorkArea>,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .text_sm()
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .shadow_md()
            .child(self.title.clone())
    }
}

const WHOLE_TITLE_PADDING: f32 = 6.;
/// The strip at a side tab's end with its close button.
const CLOSE_STRIP: f32 = 35.;

/// Where a side tab's title is drawn, whether it is cut short, and where its
/// row ends.
#[derive(Clone, Copy, Default)]
struct TitleBox {
    title: Bounds<Pixels>,
    cut: bool,
    row_end: Pixels,
}

/// How wide `text` is in the side tabs' small text.
fn text_width(text: &SharedString, window: &mut Window) -> Pixels {
    let style = window.text_style();
    let run = TextRun {
        len: text.len(),
        font: style.font(),
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let size = rems(0.875).to_pixels(window.rem_size());
    window
        .text_system()
        .shape_line(text.clone(), size, &[run], None)
        .width
}

#[derive(Clone, Copy, PartialEq)]
enum Position {
    Top,
    Bottom,
    Left,
    Right,
}

impl WorkArea {
    pub fn new(registry: Entity<ServerRegistry>, cx: &mut Context<Self>) -> Self {
        let split = cx.new(|_| ResizableState::default());
        Self {
            tabs: Vec::new(),
            active: 0,
            subscriptions: HashMap::new(),
            menu_tab: None,
            _split: Self::observe_split(&split, cx),
            split,
            split_side: None,
            titles: Rc::default(),
            hovered_tab: None,
            near_close: false,
            bounds: Rc::default(),
            _options: cx.observe_global::<Options>(|_, cx| cx.notify()),
            _registry: cx.observe(&registry, |_, _, cx| cx.notify()),
            registry,
        }
    }

    fn observe_split(split: &Entity<ResizableState>, cx: &mut Context<Self>) -> Subscription {
        cx.subscribe(split, |this, _, _: &ResizablePanelEvent, cx| {
            this.keep_list_width(cx)
        })
    }

    /// The splitter gives every panel a width once laid out or dragged,
    /// and then scales them all with the area; a document without one
    /// takes what the area gains or loses, and the list keeps its width.
    fn keep_list_width(&mut self, cx: &mut Context<Self>) {
        let document = match self.split_side {
            Some(Position::Left) => 1,
            Some(Position::Right) => 0,
            _ => return,
        };
        self.split
            .update(cx, |split, cx| split.reset_panel(document, cx));
    }

    fn position(cx: &App) -> Position {
        match cx.global::<Options>().text(TAB_POSITION).as_str() {
            "Bottom" => Position::Bottom,
            "Left" => Position::Left,
            "Right" => Position::Right,
            _ => Position::Top,
        }
    }

    /// Moves the tab to `to`, before the tab there; past the last, at the
    /// end. The active document stays active.
    fn move_tab(&mut self, id: EntityId, to: usize, cx: &mut Context<Self>) {
        let Some(from) = self.tabs.iter().position(|tab| tab.id() == id) else {
            return;
        };
        let active = self.tabs.get(self.active).map(|tab| tab.id());
        let tab = self.tabs.remove(from);
        let to = if from < to { to - 1 } else { to }.min(self.tabs.len());
        self.tabs.insert(to, tab);
        if let Some(active) = active {
            self.active = self
                .tabs
                .iter()
                .position(|tab| tab.id() == active)
                .unwrap_or(0);
        }
        cx.notify();
    }

    /// A tab dropped before the tab at `to`: one from another area comes
    /// over.
    fn drop_tab(
        &mut self,
        drag: &DraggedTab,
        to: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if drag.area.entity_id() == cx.entity_id() {
            return self.move_tab(drag.id, to, cx);
        }
        let tab = drag
            .area
            .upgrade()
            .and_then(|from| from.update(cx, |from, cx| from.take(drag.id, window, cx)));
        if let Some(tab) = tab {
            self.insert(tab, to, window, cx);
            cx.emit(Activated);
        }
    }

    pub fn open<T: Document>(
        &mut self,
        document: Entity<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.insert(Box::new(document), self.tabs.len(), window, cx);
    }

    fn insert(
        &mut self,
        tab: Box<dyn DocumentHandle>,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.subscriptions
            .insert(tab.id(), tab.subscribe(window, cx));
        let at = at.min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.activate(at, window, cx);
        cx.emit(Opened);
    }

    /// Its documents of type `T`.
    pub fn all<T: 'static>(&self) -> Vec<Entity<T>> {
        self.tabs
            .iter()
            .filter_map(|tab| tab.view().downcast::<T>().ok())
            .collect()
    }

    pub fn current<T: 'static>(&self) -> Option<Entity<T>> {
        self.tabs.get(self.active)?.view().downcast::<T>().ok()
    }

    /// Shows the tab editing `path`; whether there is one.
    pub fn show_file(
        &mut self,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ix = self.tabs.iter().position(|tab| tab.edits(path, cx));
        self.show_at(ix, window, cx)
    }

    /// Shows the tab of the document `id`; whether there is one.
    pub fn show(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ix = self.tabs.iter().position(|tab| tab.id() == id);
        self.show_at(ix, window, cx)
    }

    fn show_at(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match ix {
            Some(ix) => {
                self.activate(ix, window, cx);
                true
            }
            None => false,
        }
    }

    /// Tells the tabs a file or folder was renamed.
    pub fn file_moved(
        &mut self,
        from: &std::path::Path,
        to: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        for tab in &self.tabs {
            tab.file_moved(from, to, cx);
        }
    }

    /// The tab `step` places after the active one, round the ends.
    pub fn cycle(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.len() as isize;
        if count > 1 {
            let ix = (self.active as isize + step).rem_euclid(count);
            self.activate(ix as usize, window, cx);
        }
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else {
            return;
        };
        self.active = ix;
        tab.focus(window, cx);
        tab.activated(cx);
        cx.notify();
    }

    pub fn ask_close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.get(self.active).map(|tab| tab.id()) {
            self.ask_close(id, window, cx);
        }
    }

    fn ask_close(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.tabs.iter().position(|tab| tab.id() == id) else {
            return;
        };
        let tab = &self.tabs[ix];
        if !tab.has_changes(cx) {
            return self.close(id, window, cx);
        }
        let (title, text) = (tab.title(cx), tab.discard_text(cx));
        // Shown first, so what would be discarded is in view.
        self.activate(ix, window, cx);
        let this = cx.entity().downgrade();
        Message::warning(title, text)
            .over(self.message_place())
            .buttons(&["Discard", "Cancel"], 1)
            .ask(window, cx, move |answer, window, cx| {
                if answer == Some(0) {
                    let _ = this.update(cx, |this, cx| this.close(id, window, cx));
                }
            });
    }

    /// Closes every tab, asking about each one with changes. `done` runs
    /// once all are closed; a tab kept stops it there.
    pub fn close_all(&mut self, window: &mut Window, cx: &mut Context<Self>, done: AfterClose) {
        while let Some(tab) = self.tabs.first() {
            let id = tab.id();
            if !tab.has_changes(cx) {
                self.close(id, window, cx);
                continue;
            }
            let (title, text) = (tab.title(cx), tab.discard_text(cx));
            self.activate(0, window, cx);
            let this = cx.entity().downgrade();
            return Message::warning(title, text)
                .over(self.message_place())
                .buttons(&["Discard", "Cancel"], 1)
                .ask(window, cx, move |answer, window, cx| {
                    if answer == Some(0) {
                        let _ = this.update(cx, |this, cx| {
                            this.close(id, window, cx);
                            this.close_all(window, cx, done);
                        });
                    }
                });
        }
        done(window, cx);
    }

    fn close(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter().find(|tab| tab.id() == id) {
            tab.closed(cx);
        }
        self.take(id, window, cx);
    }

    /// Takes the tab out, for another area or to close it.
    fn take(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Box<dyn DocumentHandle>> {
        let ix = self.tabs.iter().position(|tab| tab.id() == id)?;
        let tab = self.tabs.remove(ix);
        self.subscriptions.remove(&id);
        self.titles.borrow_mut().remove(&id);
        if self.hovered_tab == Some(id) {
            self.hovered_tab = None;
        }
        if self.tabs.is_empty() {
            self.active = 0;
            cx.notify();
            return Some(tab);
        }
        let next = if ix < self.active {
            self.active - 1
        } else {
            self.active.min(self.tabs.len() - 1)
        };
        self.activate(next, window, cx);
        Some(tab)
    }

    /// The tab colour of the document's server.
    fn tab_color(&self, tab: &dyn DocumentHandle, cx: &App) -> Option<Hsla> {
        let server = tab.server(cx)?;
        servers::tab_color(&self.registry.read(cx).get(&server)?.tab_color)
    }

    fn message_place(&self) -> Option<Bounds<Pixels>> {
        Some(self.bounds.get()).filter(|bounds| !bounds.size.is_zero())
    }

    /// Focuses the active tab.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(tab) = self.tabs.get(self.active) {
            tab.focus(window, cx);
        }
    }

    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.tabs
            .get(self.active)
            .is_some_and(|tab| tab.contains_focus(window, cx))
    }
}

impl Render for WorkArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.tabs.get(self.active).map(|tab| tab.view());
        let content = content.map(|content| div().size_full().min_h_0().min_w_0().child(content));
        let position = Self::position(cx);
        let count = self.tabs.len();
        // Dropped on the document or an empty area, a tab goes last.
        let root = div()
            .id("work-area")
            .size_full()
            .min_w_0()
            // A document wider than the area scrolls inside it.
            .overflow_hidden()
            .bg(cx.theme().background)
            .on_drop(cx.listener(move |this, drag: &DraggedTab, window, cx| {
                this.drop_tab(drag, count, window, cx)
            }))
            .child({
                let place = self.bounds.clone();
                canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full()
            });
        if self.tabs.is_empty() {
            return root
                .drag_over::<DraggedTab>(|style, _, _, cx| style.bg(cx.theme().drop_target));
        }
        let area = cx.entity().downgrade();
        match position {
            Position::Top | Position::Bottom => {
                let bar = div()
                    .capture_any_mouse_down(cx.listener(Self::forget_menu_tab))
                    .child(self.tab_bar(cx))
                    .context_menu(move |menu, _, cx| tab_menu(&area, menu, cx));
                let content = div().flex_1().min_h_0().min_w_0().children(content);
                let column = v_flex().size_full();
                let column = if position == Position::Top {
                    column.child(bar).child(content)
                } else {
                    column.child(content).child(bar)
                };
                root.child(column)
            }
            Position::Left | Position::Right => {
                if self.split_side != Some(position) {
                    self.split = cx.new(|_| ResizableState::default());
                    self._split = Self::observe_split(&self.split, cx);
                    self.split_side = Some(position);
                    cx.on_next_frame(window, |this, _, cx| this.keep_list_width(cx));
                }
                let list = resizable_panel().size(px(150.)).flex_none().child(
                    div()
                        .size_full()
                        .capture_any_mouse_down(cx.listener(Self::forget_menu_tab))
                        .child(self.tab_list(window, cx))
                        .context_menu(move |menu, _, cx| tab_menu(&area, menu, cx)),
                );
                let content = resizable_panel().children(content);
                let row = h_resizable("document-tabs").with_state(&self.split);
                let row = if position == Position::Left {
                    row.child(list).child(content)
                } else {
                    row.child(content).child(list)
                };
                root.child(row)
            }
        }
    }
}

impl WorkArea {
    /// A right-click starts here, before a tab takes it: off the tabs, no
    /// tab menu opens.
    fn forget_menu_tab(&mut self, event: &MouseDownEvent, _: &mut Window, _: &mut Context<Self>) {
        if event.button == MouseButton::Right {
            self.menu_tab = None;
        }
    }

    /// The tabs in a row, above or below the document.
    fn tab_bar(&self, cx: &mut Context<Self>) -> TabBar {
        let count = self.tabs.len();
        let tabs: Vec<Tab> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, tab)| {
                let id = tab.id();
                let title = tab.title(cx);
                let color = self.tab_color(tab.as_ref(), cx);
                // A large tab, with the default size's text.
                Tab::new()
                    .aria_label(title.clone())
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| this.ask_close(id, window, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, _| this.menu_tab = Some(id)),
                    )
                    .on_drag(
                        DraggedTab {
                            id,
                            title: title.clone(),
                            area: cx.entity().downgrade(),
                        },
                        |drag, _, _, cx| cx.new(|_| drag.clone()),
                    )
                    .drag_over::<DraggedTab>(|style, _, _, cx| {
                        style.border_l_2().border_color(cx.theme().drag_border)
                    })
                    .on_drop(cx.listener(move |this, drag: &DraggedTab, window, cx| {
                        this.drop_tab(drag, ix, window, cx)
                    }))
                    .when_some(color, |tab, color| tab.child(stripe(color, cx)))
                    .child(div().text_sm().child(title))
                    .suffix(close_button(cx.entity().downgrade(), ix, id))
            })
            .collect();
        TabBar::new("documents")
            .segmented()
            .large()
            .selected_index(self.active)
            .children(tabs)
            .last_empty_space(
                // Past the last tab: dropped there, a tab goes last.
                div()
                    .id("tabs-end")
                    .h_full()
                    .flex_1()
                    .min_w_16()
                    .drag_over::<DraggedTab>(|style, _, _, cx| style.bg(cx.theme().drop_target))
                    .on_drop(cx.listener(move |this, drag: &DraggedTab, window, cx| {
                        this.drop_tab(drag, count, window, cx)
                    })),
            )
            .on_click(cx.listener(|this, ix: &usize, window, cx| this.activate(*ix, window, cx)))
    }

    fn near_close(&self, mouse: Point<Pixels>) -> bool {
        self.hovered_tab
            .and_then(|id| self.titles.borrow().get(&id).copied())
            .is_some_and(|title| mouse.x >= title.row_end - px(CLOSE_STRIP))
    }

    /// The tabs one under another, beside the document.
    fn tab_list(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let count = self.tabs.len();
        let rows = self.tabs.iter().enumerate().map(|(ix, tab)| {
            let id = tab.id();
            let title = tab.title(cx);
            let color = self.tab_color(tab.as_ref(), cx);
            let area = cx.entity().downgrade();
            let titles = self.titles.clone();
            let row_titles = self.titles.clone();
            let measured = title.clone();
            ListItem::new(("document", ix))
                .rounded(cx.theme().radius)
                .selected(ix == self.active)
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered {
                        this.hovered_tab = Some(id);
                    } else if this.hovered_tab == Some(id) {
                        this.hovered_tab = None;
                    }
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, window, cx| this.activate(ix, window, cx)))
                .on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| this.ask_close(id, window, cx)),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, _| this.menu_tab = Some(id)),
                )
                .on_drag(
                    DraggedTab {
                        id,
                        title: title.clone(),
                        area: cx.entity().downgrade(),
                    },
                    |drag, _, _, cx| cx.new(|_| drag.clone()),
                )
                .drag_over::<DraggedTab>(|style, _, _, cx| {
                    style.border_t_2().border_color(cx.theme().drag_border)
                })
                .on_drop(cx.listener(move |this, drag: &DraggedTab, window, cx| {
                    this.drop_tab(drag, ix, window, cx)
                }))
                .when_some(color, |item, color| {
                    item.border_l(STRIPE).border_color(color)
                })
                // A zero-width title that grows: a long one ends in an
                // ellipsis, and the close buttons line up.
                .child(
                    h_flex()
                        .relative()
                        .w_full()
                        .gap_1()
                        .child(
                            div()
                                .w_0()
                                .flex_1()
                                .text_sm()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(title)
                                .child(
                                    canvas(
                                        move |bounds, window, _| {
                                            let width = text_width(&measured, window);
                                            let mut titles = titles.borrow_mut();
                                            let title = titles.entry(id).or_default();
                                            title.title = bounds;
                                            title.cut = width > bounds.size.width;
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full(),
                                ),
                        )
                        .child(close_button(area, ix, id).flex_none())
                        .child(
                            canvas(
                                move |bounds, _, _| {
                                    row_titles.borrow_mut().entry(id).or_default().row_end =
                                        bounds.right();
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                        ),
                )
        });
        // A title cut short shows whole over its tab, text on text; the
        // window's edge pushes it left.
        let whole = self.hovered_tab.and_then(|id| {
            let title = *self.titles.borrow().get(&id)?;
            let tab = self.tabs.iter().find(|tab| tab.id() == id)?;
            let near_close = self.near_close(window.mouse_position());
            (title.cut && !near_close).then(|| (title.title, tab.title(cx)))
        });
        let whole = whole.map(|(bounds, title)| {
            let theme = cx.theme();
            let inset = px(WHOLE_TITLE_PADDING + 1.);
            deferred(
                anchored()
                    .position(point(bounds.origin.x - inset, bounds.origin.y - px(3.)))
                    .snap_to_window_with_margin(px(4.))
                    .child(
                        div()
                            .px(px(WHOLE_TITLE_PADDING))
                            .py(px(2.))
                            .text_sm()
                            .whitespace_nowrap()
                            .bg(theme.popover)
                            .text_color(theme.popover_foreground)
                            .border_1()
                            .border_color(theme.border)
                            .rounded(theme.radius)
                            .shadow_md()
                            .child(title),
                    ),
            )
            .with_priority(1)
        });
        v_flex()
            .id("document-list")
            .size_full()
            .p_1()
            .gap_px()
            .overflow_y_scroll()
            .bg(cx.theme().sidebar)
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let near_close = this.near_close(e.position);
                if near_close != this.near_close {
                    this.near_close = near_close;
                    cx.notify();
                }
            }))
            .children(rows)
            .children(whole)
            .child(
                // Below the last tab: dropped there, a tab goes last.
                div()
                    .id("list-end")
                    .flex_1()
                    .min_h_8()
                    .drag_over::<DraggedTab>(|style, _, _, cx| style.bg(cx.theme().drop_target))
                    .on_drop(cx.listener(move |this, drag: &DraggedTab, window, cx| {
                        this.drop_tab(drag, count, window, cx)
                    })),
            )
    }
}

fn close_button(area: WeakEntity<WorkArea>, ix: usize, id: EntityId) -> Button {
    Button::new(("close-tab", ix))
        .ghost()
        .xsmall()
        .icon(AppIcon::X)
        // Not a click on the tab too, which would select it.
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let _ = area.update(cx, |this, cx| this.ask_close(id, window, cx));
        })
}

/// The right-clicked tab's menu.
fn tab_menu(area: &WeakEntity<WorkArea>, menu: PopupMenu, cx: &mut App) -> PopupMenu {
    let Some(id) = area.upgrade().and_then(|this| this.read(cx).menu_tab) else {
        return menu;
    };
    let closer = area.clone();
    menu.item(
        PopupMenuItem::new("Close")
            .icon(Icon::new(AppIcon::X))
            .on_click(move |_, window, cx| {
                let _ = closer.update(cx, |this, cx| this.ask_close(id, window, cx));
            }),
    )
}
