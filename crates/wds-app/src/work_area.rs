//! The work area: documents in tabs.

use std::collections::HashMap;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::icons::AppIcon;
use crate::message::Message;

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

pub enum DocumentEvent {
    /// Asks first when there are unsaved changes.
    Close,
    Done,
}

/// The user moves a tab to another window; the owner takes it.
pub struct MoveTab(pub EntityId);

pub trait Document: Render + Focusable + EventEmitter<DocumentEvent> {
    fn title(&self, cx: &App) -> SharedString;

    /// Whether the tab can move to another window.
    fn movable(&self) -> bool {
        false
    }

    fn has_changes(&self, _: &App) -> bool {
        false
    }

    fn discard_text(&self) -> &'static str {
        "Closing the dialog will discard changes you've made."
    }
}

trait DocumentHandle {
    fn id(&self) -> EntityId;
    fn view(&self) -> AnyView;
    fn title(&self, cx: &App) -> SharedString;
    fn has_changes(&self, cx: &App) -> bool;
    fn movable(&self, cx: &App) -> bool;
    fn discard_text(&self, cx: &App) -> &'static str;
    fn focus(&self, window: &mut Window, cx: &mut App);
}

impl<T: Document> DocumentHandle for Entity<T> {
    fn id(&self) -> EntityId {
        self.entity_id()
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

    fn movable(&self, cx: &App) -> bool {
        self.read(cx).movable()
    }

    fn discard_text(&self, cx: &App) -> &'static str {
        self.read(cx).discard_text()
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.read(cx).focus_handle(cx).focus(window, cx);
    }
}

pub struct WorkArea {
    tabs: Vec<Box<dyn DocumentHandle>>,
    active: usize,
    subscriptions: HashMap<EntityId, [Subscription; 2]>,
    /// The tab menu's item that moves a tab to the other window.
    move_label: &'static str,
    /// The tab last right-clicked, which its menu acts on.
    menu_tab: Option<EntityId>,
}

impl EventEmitter<MoveTab> for WorkArea {}

impl WorkArea {
    pub fn new(move_label: &'static str) -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
            subscriptions: HashMap::new(),
            move_label,
            menu_tab: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// Removes the tab without asking, to move it elsewhere.
    pub fn take(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyView> {
        let view = self.tabs.iter().find(|tab| tab.id() == id)?.view();
        self.close(id, window, cx);
        Some(view)
    }

    pub fn open<T: Document>(
        &mut self,
        document: Entity<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = document.entity_id();
        let subscriptions = [
            cx.subscribe_in(
                &document,
                window,
                move |this, _, event, window, cx| match event {
                    DocumentEvent::Close => this.ask_close(id, window, cx),
                    DocumentEvent::Done => this.close(id, window, cx),
                },
            ),
            cx.observe(&document, |_, _, cx| cx.notify()),
        ];
        self.subscriptions.insert(id, subscriptions);
        self.tabs.push(Box::new(document));
        self.activate(self.tabs.len() - 1, window, cx);
    }

    pub fn current<T: 'static>(&self) -> Option<Entity<T>> {
        self.tabs.get(self.active)?.view().downcast::<T>().ok()
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else {
            return;
        };
        self.active = ix;
        tab.focus(window, cx);
        cx.notify();
    }

    fn ask_close(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id() == id) else {
            return;
        };
        if !tab.has_changes(cx) {
            return self.close(id, window, cx);
        }
        let this = cx.entity().downgrade();
        Message::warning(tab.title(cx), tab.discard_text(cx))
            .buttons(&["Discard", "Cancel"], 1)
            .ask(window, cx, move |answer, window, cx| {
                if answer == Some(0) {
                    let _ = this.update(cx, |this, cx| this.close(id, window, cx));
                }
            });
    }

    fn close(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.tabs.iter().position(|tab| tab.id() == id) else {
            return;
        };
        self.tabs.remove(ix);
        self.subscriptions.remove(&id);
        if self.tabs.is_empty() {
            self.active = 0;
            return cx.notify();
        }
        let next = if ix < self.active {
            self.active - 1
        } else {
            self.active.min(self.tabs.len() - 1)
        };
        self.activate(next, window, cx);
    }
}

impl Render for WorkArea {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.tabs.get(self.active).map(|tab| tab.view());
        let tabs: Vec<Tab> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, tab)| {
                let id = tab.id();
                let title = tab.title(cx);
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
                    .child(div().text_sm().child(title))
                    .suffix(
                        Button::new(("close-tab", ix))
                            .ghost()
                            .xsmall()
                            .icon(AppIcon::X)
                            // Not a click on the tab too, which would select it.
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_close(id, window, cx)
                            })),
                    )
            })
            .collect();
        // A document wider than the area scrolls inside it.
        v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(cx.theme().background)
            .when(!tabs.is_empty(), |el| {
                let area = cx.entity().downgrade();
                el.child(
                    div()
                        .child(
                            TabBar::new("documents")
                                .segmented()
                                .large()
                                .selected_index(self.active)
                                .children(tabs)
                                .on_click(cx.listener(|this, ix: &usize, window, cx| {
                                    this.activate(*ix, window, cx)
                                })),
                        )
                        .context_menu(move |menu, _, cx| tab_menu(&area, menu, cx)),
                )
            })
            .when_some(content, |el, content| {
                el.child(div().flex_1().min_h_0().min_w_0().child(content))
            })
    }
}

/// The right-clicked tab's menu: move it to the other window, close it.
fn tab_menu(area: &WeakEntity<WorkArea>, menu: PopupMenu, cx: &mut App) -> PopupMenu {
    let Some(this) = area.upgrade() else {
        return menu;
    };
    let (label, tab) = {
        let this = this.read(cx);
        let tab = this
            .menu_tab
            .and_then(|id| this.tabs.iter().find(|tab| tab.id() == id));
        (this.move_label, tab.map(|tab| (tab.id(), tab.movable(cx))))
    };
    let Some((id, movable)) = tab else {
        return menu;
    };
    let mover = area.clone();
    let closer = area.clone();
    menu.when(movable, |menu| {
        menu.item(
            PopupMenuItem::new(label)
                .icon(Icon::new(AppIcon::AppWindow))
                .on_click(move |_, _, cx| {
                    let _ = mover.update(cx, |_, cx| cx.emit(MoveTab(id)));
                }),
        )
        .separator()
    })
    .item(
        PopupMenuItem::new("Close")
            .icon(Icon::new(AppIcon::X))
            .on_click(move |_, window, cx| {
                let _ = closer.update(cx, |this, cx| this.ask_close(id, window, cx));
            }),
    )
}
