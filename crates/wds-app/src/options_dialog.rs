//! The Options dialog: pages in a tree on the left, the selected page's
//! settings in an editable grid on the right.

use std::collections::{HashMap, HashSet};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{SearchableVec, Select, SelectState};
use gpui_kit::component::tree::{Tree, TreeItem, TreeState};
use gpui_kit::component::{ActiveTheme, IndexPath, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use wds_catalog::admin::Client;

use crate::client_tools::{self, Found};
use crate::icons::AppIcon;
use crate::message::Message;
use crate::options::{Kind, Options, PAGES};
use crate::tree_row::{Click, tree_row};

const WIDTH: f32 = 1000.;
const BODY_HEIGHT: f32 = 600.;
const ROW_HEIGHT: f32 = 26.;

type Choice = Entity<SelectState<SearchableVec<&'static str>>>;

/// Opens the dialog on page `page` of [`PAGES`].
pub fn open(page: usize, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| OptionsDialog::new(page, window, cx));
    window.open_dialog(cx, move |dialog, window, _| {
        let ok = view.clone();
        let free = window.viewport_size().height - px(BODY_HEIGHT + 80.);
        dialog
            .title("Settings")
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
            .on_ok(move |_, window, cx| ok.update(cx, |this, cx| this.try_save(window, cx)))
    });
}

/// A client's tools, as their folder setting finds them.
enum Finding {
    Looking,
    Found(Found),
    Missing(String),
}

struct OptionsDialog {
    options: Options,
    page: usize,
    search: Entity<InputState>,
    tree: Entity<TreeState>,
    texts: HashMap<&'static str, Entity<InputState>>,
    choices: HashMap<&'static str, Choice>,
    findings: HashMap<&'static str, Finding>,
    collapsed: HashSet<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl OptionsDialog {
    fn new(page: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let options = cx.global::<Options>().clone();
        let mut texts = HashMap::new();
        let mut choices = HashMap::new();
        for setting in PAGES.iter().flat_map(|page| page.settings) {
            let value = options.text(setting.key);
            match setting.kind {
                Kind::Text(_) | Kind::Number(_) => {
                    let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
                    texts.insert(setting.key, input);
                }
                Kind::Choice(items, default) => {
                    let selected = [value.as_str(), default]
                        .iter()
                        .find_map(|value| items.iter().position(|item| item == value))
                        .unwrap_or(0);
                    let select = cx.new(|cx| {
                        SelectState::new(
                            SearchableVec::new(items.to_vec()),
                            Some(IndexPath::new(selected)),
                            window,
                            cx,
                        )
                    });
                    choices.insert(setting.key, select);
                }
                Kind::Secret => {
                    let value = options.secret(setting.key).unwrap_or_default();
                    let input = cx.new(|cx| {
                        InputState::new(window, cx)
                            .masked(true)
                            .default_value(value)
                    });
                    texts.insert(setting.key, input);
                }
                Kind::Folder(_) => {
                    let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
                    texts.insert(setting.key, input);
                }
                Kind::Check(_) => {}
            }
        }
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let tree = cx.new(|cx| TreeState::new(cx));
        let mut subscriptions = vec![
            cx.subscribe(&search, |this, _, event, cx| {
                if let InputEvent::Change = event {
                    this.filter(cx);
                }
            }),
            cx.observe(&tree, |this, tree, cx| {
                let selected = tree.read(cx).selected_item().map(|item| item.id.clone());
                if let Some(ix) = selected.and_then(|id| page_of(&id)) {
                    this.page = ix;
                    cx.notify();
                }
            }),
        ];
        let folders: Vec<(&'static str, Client)> = PAGES
            .iter()
            .flat_map(|page| page.settings)
            .filter_map(|setting| match setting.kind {
                Kind::Folder(client) => Some((setting.key, client)),
                _ => None,
            })
            .collect();
        for (key, client) in &folders {
            let (key, client) = (*key, *client);
            subscriptions.push(cx.subscribe_in(
                &texts[key],
                window,
                move |this, _, event, window, cx| {
                    if let InputEvent::Change = event {
                        this.find(key, client, window, cx);
                    }
                },
            ));
        }
        let mut this = Self {
            options,
            page,
            search,
            tree,
            texts,
            choices,
            findings: HashMap::new(),
            collapsed: HashSet::new(),
            _subscriptions: subscriptions,
        };
        for (key, client) in folders {
            this.find(key, client, window, cx);
        }
        this.filter(cx);
        this
    }

    /// Finds a client's tools where its folder setting says, off the UI
    /// thread; an empty one shows the folder they were found in.
    fn find(
        &mut self,
        key: &'static str,
        client: Client,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.texts[key].clone();
        let folder = input.read(cx).value().to_string();
        self.findings.insert(key, Finding::Looking);
        cx.notify();
        let finding = {
            let folder = folder.clone();
            cx.background_spawn(async move { client_tools::find(client, &folder) })
        };
        cx.spawn_in(window, async move |this, cx| {
            let found = finding.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if input.read(cx).value() != folder.as_str() {
                    return;
                }
                let placeholder = match (&found, folder.trim().is_empty()) {
                    (Ok(found), true) => found.folder.display().to_string(),
                    _ => String::new(),
                };
                input.update(cx, |input, cx| {
                    input.set_placeholder(placeholder, window, cx)
                });
                let finding = match found {
                    Ok(found) => Finding::Found(found),
                    Err(reason) => Finding::Missing(reason),
                };
                this.findings.insert(key, finding);
                cx.notify();
            });
        })
        .detach();
    }

    fn browse(&mut self, key: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.texts[key].clone();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select".into()),
        });
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(folder) = paths.into_iter().next()
            {
                let _ = input.update_in(cx, |input, window, cx| {
                    input.set_value(folder.display().to_string(), window, cx)
                });
            }
        })
        .detach();
    }

    /// Shows the pages whose name or settings contain the search text.
    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().to_lowercase();
        let matches = |ix: usize| {
            let page = &PAGES[ix];
            query.is_empty()
                || page
                    .path
                    .iter()
                    .chain(page.settings.iter().map(|setting| &setting.label))
                    .any(|text| text.to_lowercase().contains(&query))
        };
        let visible: Vec<usize> = (0..PAGES.len()).filter(|ix| matches(*ix)).collect();
        if !visible.contains(&self.page)
            && let Some(first) = visible.first()
        {
            self.page = *first;
        }
        let mut groups: Vec<TreeItem> = Vec::new();
        for (ix, page) in visible.into_iter().map(|ix| (ix, &PAGES[ix])) {
            let [group, name] = page.path;
            let leaf = TreeItem::new(format!("page:{ix}"), name);
            match groups.iter_mut().find(|item| item.label.as_ref() == group) {
                Some(item) => item.children.push(leaf),
                None => groups.push(
                    TreeItem::new(format!("group:{group}"), group)
                        .expanded(!query.is_empty() || !self.collapsed.contains(group))
                        .child(leaf),
                ),
            }
        }
        let current: SharedString = format!("page:{}", self.page).into();
        self.tree.update(cx, |tree, cx| {
            tree.set_items(groups, cx);
            let ix = tree.index_of(&current);
            tree.set_selected_index(ix, cx);
        });
    }

    fn row_clicked(&mut self, ix: usize, id: &str, click: Click, cx: &mut Context<Self>) {
        match click {
            Click::Select(_) => self
                .tree
                .update(cx, |tree, cx| tree.set_selected_index(Some(ix), cx)),
            Click::Release | Click::Open => {}
            Click::Toggle(expand) => {
                let Some(group) = PAGES
                    .iter()
                    .map(|page| page.path[0])
                    .find(|group| id.strip_prefix("group:") == Some(*group))
                else {
                    return;
                };
                if expand {
                    self.collapsed.remove(group);
                } else {
                    self.collapsed.insert(group);
                }
                self.filter(cx);
            }
        }
    }

    /// Takes the edited values; on a bad one, says so and keeps the dialog open.
    fn try_save(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut options = self.options.clone();
        for setting in PAGES.iter().flat_map(|page| page.settings) {
            let value = match setting.kind {
                Kind::Check(_) => continue,
                Kind::Text(_) => Value::String(self.texts[setting.key].read(cx).value().into()),
                Kind::Number(_) => {
                    let text = self.texts[setting.key].read(cx).value();
                    match text.trim().parse::<u32>() {
                        Ok(number) => Value::from(number),
                        Err(_) => {
                            let text = format!("{} must be a whole number.", setting.label);
                            Message::warning("Settings", text).show(window, cx);
                            return false;
                        }
                    }
                }
                Kind::Choice(..) => match self.choices[setting.key].read(cx).selected_value() {
                    Some(choice) => Value::String((*choice).to_owned()),
                    None => continue,
                },
                Kind::Folder(_) => {
                    Value::String(self.texts[setting.key].read(cx).value().trim().into())
                }
                Kind::Secret => {
                    let text = self.texts[setting.key].read(cx).value().trim().to_owned();
                    if Some(&text) == options.secret(setting.key).as_ref() {
                        continue;
                    }
                    match text.is_empty() {
                        true => Value::String(text),
                        false => match wds_servers::secret::seal(
                            &wds_servers::registry::config_dir(),
                            &text,
                        ) {
                            Ok(sealed) => Value::String(sealed),
                            Err(err) => {
                                let text = format!("{} could not be kept: {err}", setting.label);
                                Message::error("Settings", text).show(window, cx);
                                return false;
                            }
                        },
                    }
                }
            };
            options.set(setting.key, value);
        }
        if let Err(err) = options.save() {
            Message::error("Settings", format!("Could not save the settings: {err}"))
                .show(window, cx);
            return false;
        }
        cx.set_global(options);
        true
    }

    fn render_tree(&self, cx: &mut Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        v_flex()
            .w(px(260.))
            .flex_none()
            .gap_2()
            .child(
                Input::new(&self.search)
                    .small()
                    .prefix(gpui_kit::component::Icon::new(AppIcon::Search).small()),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .child(Tree::new(&self.tree, move |ix, entry, selected, _, cx| {
                        let content = div()
                            .text_sm()
                            .when(entry.depth() == 0, |el| {
                                el.font_weight(FontWeight::SEMIBOLD)
                            })
                            .child(entry.item().label.clone());
                        let (id, this) = (entry.item().id.clone(), this.clone());
                        let on_click = move |click, _: &mut Window, cx: &mut App| {
                            let _ =
                                this.update(cx, |this, cx| this.row_clicked(ix, &id, click, cx));
                        };
                        tree_row(ix, entry, selected, content, None, None, on_click, cx)
                    })),
            )
    }

    fn render_grid(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let page = &PAGES[self.page];
        let rows = page.settings.iter().enumerate().map(|(ix, setting)| {
            let value = match setting.kind {
                Kind::Check(_) => {
                    let key = setting.key;
                    Checkbox::new(("option", ix))
                        .checked(self.options.check(key))
                        .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                            this.options.set(key, Value::Bool(*checked));
                            cx.notify();
                        }))
                        .into_any_element()
                }
                Kind::Text(_) | Kind::Number(_) => Input::new(&self.texts[setting.key])
                    .small()
                    .appearance(false)
                    .into_any_element(),
                Kind::Choice(..) => Select::new(&self.choices[setting.key])
                    .small()
                    .appearance(false)
                    .into_any_element(),
                Kind::Secret => Input::new(&self.texts[setting.key])
                    .small()
                    .appearance(false)
                    .mask_toggle()
                    .into_any_element(),
                Kind::Folder(client) => {
                    let key = setting.key;
                    let (status, missing) = match self.findings.get(key) {
                        Some(Finding::Found(found)) => (
                            format!("{} {}", client_tools::dump_program(client), found.version),
                            false,
                        ),
                        Some(Finding::Missing(_)) => ("Not found".to_owned(), true),
                        Some(Finding::Looking) | None => ("Looking…".to_owned(), false),
                    };
                    h_flex()
                        .w_full()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.texts[key]).small().appearance(false)),
                        )
                        .child(
                            Button::new(("option-browse", ix))
                                .ghost()
                                .xsmall()
                                .label("…")
                                .tooltip("Browse")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.browse(key, window, cx)
                                })),
                        )
                        .child(
                            div()
                                .w(px(150.))
                                .flex_none()
                                .px_1()
                                .text_color(if missing {
                                    theme.danger
                                } else {
                                    theme.muted_foreground
                                })
                                .child(status),
                        )
                        .into_any_element()
                }
            };
            h_flex()
                .h(px(ROW_HEIGHT))
                .text_sm()
                .border_b_1()
                .border_color(theme.table_row_border)
                .when(ix % 2 == 1, |row| row.bg(theme.table_even))
                .child(
                    div()
                        .w(px(320.))
                        .h_full()
                        .flex_none()
                        .flex()
                        .items_center()
                        .px_2()
                        .border_r_1()
                        .border_color(theme.table_row_border)
                        .child(setting.label),
                )
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .flex()
                        .items_center()
                        .px_1()
                        .child(value),
                )
        });
        let grid = v_flex()
            .id("options-grid")
            .border_1()
            .border_color(theme.border)
            .bg(theme.table)
            .children(rows);
        // A page with notes has a few rows, the notes right below them.
        let notes = self.client_notes(cx);
        let grid = match notes {
            Some(_) => grid.into_any_element(),
            None => grid
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .into_any_element(),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(page.path.join(" › ")),
            )
            .child(grid)
            .children(notes)
    }

    /// What the client tools do, and how to get those not found.
    fn client_notes(&self, cx: &App) -> Option<Div> {
        let clients: Vec<(&'static str, Client)> = PAGES[self.page]
            .settings
            .iter()
            .filter_map(|setting| match setting.kind {
                Kind::Folder(client) => Some((setting.key, client)),
                _ => None,
            })
            .collect();
        if clients.is_empty() {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let missing = clients.into_iter().filter_map(|(key, client)| {
            let Some(Finding::Missing(reason)) = self.findings.get(key) else {
                return None;
            };
            Some(
                v_flex()
                    .gap_0p5()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(client.name()))
                    .child(div().text_color(muted).child(reason.clone()))
                    .child(
                        div()
                            .text_color(muted)
                            .child(client_tools::install_hint(client)),
                    ),
            )
        });
        Some(
            v_flex()
                .gap_3()
                .text_sm()
                .child(div().text_color(muted).child(
                    "PostgreSQL, MySQL and MariaDB databases are backed up and restored with \
                     their client tools: pg_dump, pg_restore and psql; mysqldump and mysql; \
                     mariadb-dump and mariadb. Leave a folder empty to use the newest found \
                     on this computer.",
                ))
                .children(missing),
        )
    }
}

fn page_of(id: &str) -> Option<usize> {
    id.strip_prefix("page:")?.parse().ok()
}

impl Render for OptionsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .h(px(BODY_HEIGHT))
            .gap_3()
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .gap_3()
                    .child(self.render_tree(cx).h_full())
                    .child(self.render_grid(cx).h_full()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1())
                    .child(
                        Button::new("options-ok")
                            .primary()
                            .label("OK")
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.try_save(window, cx) {
                                    window.close_dialog(cx);
                                }
                            })),
                    )
                    .child(
                        Button::new("options-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
