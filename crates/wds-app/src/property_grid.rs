//! Grouped property grid with a description panel.

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::component::button::{Button, Toggle, ToggleVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::appearance;
use crate::grid::{HEADER_HEIGHT, ROW_HEIGHT, header_highlight};
use crate::icons::AppIcon;
use crate::toolbar::{separator, toolbar};

const LABEL_WIDTH: f32 = 180.;

type Open = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct Property {
    label: SharedString,
    description: SharedString,
    editor: AnyElement,
    disabled: bool,
    open: Option<Open>,
}

impl Property {
    pub fn new(
        label: impl Into<SharedString>,
        description: impl Into<SharedString>,
        editor: impl IntoElement,
    ) -> Self {
        Self {
            label: label.into(),
            description: description.into(),
            editor: editor.into_any_element(),
            disabled: false,
            open: None,
        }
    }

    /// What a double click on the row does.
    pub fn on_open(mut self, open: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.open = Some(Rc::new(open));
        self
    }

    /// A property that does not apply: its label is dimmed.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

pub struct PropertyGridState {
    alphabetical: bool,
    descriptions: bool,
    collapsed: HashSet<SharedString>,
    /// The selected property's group and label.
    selected: Option<(SharedString, SharedString)>,
}

impl PropertyGridState {
    pub fn new(descriptions: bool) -> Self {
        Self {
            alphabetical: false,
            descriptions,
            collapsed: HashSet::new(),
            selected: None,
        }
    }
}

#[derive(IntoElement)]
pub struct PropertyGrid {
    id: ElementId,
    state: Entity<PropertyGridState>,
    groups: Vec<(SharedString, Vec<Property>)>,
    label_width: f32,
    style: StyleRefinement,
}

impl PropertyGrid {
    pub fn new(id: impl Into<ElementId>, state: &Entity<PropertyGridState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            groups: Vec::new(),
            label_width: LABEL_WIDTH,
            style: StyleRefinement::default(),
        }
    }

    pub fn label_width(mut self, width: f32) -> Self {
        self.label_width = width;
        self
    }

    pub fn group(
        mut self,
        title: impl Into<SharedString>,
        properties: impl IntoIterator<Item = Property>,
    ) -> Self {
        self.groups
            .push((title.into(), properties.into_iter().collect()));
        self
    }
}

impl Styled for PropertyGrid {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for PropertyGrid {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = &self.state;
        let this = state.read(cx);
        let theme = cx.theme();
        let update = |change: fn(&mut PropertyGridState)| {
            let state = state.clone();
            move |cx: &mut App| {
                state.update(cx, |grid, cx| {
                    change(grid);
                    cx.notify();
                })
            }
        };
        let toggle = |change: fn(&mut PropertyGridState)| {
            let update = update(change);
            move |_: &bool, _: &mut Window, cx: &mut App| update(cx)
        };
        let titles: Vec<SharedString> =
            self.groups.iter().map(|(title, _)| title.clone()).collect();
        let bar = toolbar("properties-toolbar")
            .child(
                Toggle::new("by-group")
                    .ghost()
                    .icon(AppIcon::ListTree)
                    .tooltip("By Group")
                    .checked(!this.alphabetical)
                    .on_click(toggle(|grid| grid.alphabetical = false)),
            )
            .child(
                Toggle::new("by-name")
                    .ghost()
                    .icon(AppIcon::ArrowDownAZ)
                    .tooltip("By Name")
                    .checked(this.alphabetical)
                    .on_click(toggle(|grid| grid.alphabetical = true)),
            )
            .content(separator(cx))
            .child(
                Toggle::new("descriptions")
                    .ghost()
                    .icon(AppIcon::Info)
                    .tooltip("Description")
                    .checked(this.descriptions)
                    .on_click(toggle(|grid| grid.descriptions = !grid.descriptions)),
            )
            .content(separator(cx))
            .child({
                let expand = update(|grid| grid.collapsed.clear());
                Button::new("expand-all")
                    .icon(AppIcon::ChevronsDown)
                    .tooltip("Expand All")
                    .disabled(this.alphabetical)
                    .on_click(move |_, _, cx| expand(cx))
            })
            .child({
                let state = state.clone();
                Button::new("collapse-all")
                    .icon(AppIcon::ChevronsUp)
                    .tooltip("Collapse All")
                    .disabled(this.alphabetical)
                    .on_click(move |_, _, cx| {
                        state.update(cx, |grid, cx| {
                            grid.collapsed.extend(titles.iter().cloned());
                            cx.notify();
                        })
                    })
            });

        let description = this.selected.as_ref().and_then(|(group, label)| {
            self.groups
                .iter()
                .filter(|(title, _)| title == group)
                .flat_map(|(_, properties)| properties)
                .find(|property| property.label == *label)
                .map(|property| (property.label.clone(), property.description.clone()))
        });
        let label_width = self.label_width;
        let property_row = |group: SharedString, property: Property, indent: bool, ix: usize| {
            let key = (group, property.label.clone());
            let selected = this.selected.as_ref() == Some(&key);
            let state = state.clone();
            let label = property.label;
            let disabled = property.disabled;
            let open = property.open;
            h_flex()
                .id(SharedString::from(format!("{}/{label}", key.0)))
                .flex_none()
                .h(px(ROW_HEIGHT))
                .text_sm()
                .border_b_1()
                .border_color(theme.table_row_border)
                .when(ix % 2 == 1, |row| row.bg(theme.table_even))
                .capture_any_mouse_down(move |_, _, cx| {
                    state.update(cx, |grid, cx| {
                        if grid.selected.as_ref() != Some(&key) {
                            grid.selected = Some(key.clone());
                            cx.notify();
                        }
                    })
                })
                .when_some(open, |row, open| {
                    row.on_click(move |event, window, cx| {
                        if event.click_count() == 2 {
                            open(window, cx);
                        }
                    })
                })
                .child(
                    div()
                        .w(px(label_width))
                        .h_full()
                        .flex_none()
                        .flex()
                        .items_center()
                        .px_2()
                        .when(indent, |label| label.pl_6())
                        .border_r_1()
                        .border_color(theme.table_row_border)
                        .when(selected, |label| label.bg(header_highlight(cx)))
                        .when(disabled, |label| label.text_color(theme.muted_foreground))
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .px_1()
                        .when(selected, |value| value.bg(appearance::highlight(cx)))
                        .child(property.editor),
                )
                .into_any_element()
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        if this.alphabetical {
            let mut properties: Vec<(SharedString, Property)> = self
                .groups
                .into_iter()
                .flat_map(|(title, properties)| {
                    properties
                        .into_iter()
                        .map(move |property| (title.clone(), property))
                })
                .collect();
            properties.sort_by_key(|(_, property)| property.label.to_lowercase());
            for (title, property) in properties {
                rows.push(property_row(title, property, false, rows.len()));
            }
        } else {
            for (title, properties) in self.groups {
                let collapsed = this.collapsed.contains(&title);
                let state = state.clone();
                let toggled = title.clone();
                rows.push(
                    h_flex()
                        .id(SharedString::from(format!("group-{title}")))
                        .flex_none()
                        .h(px(HEADER_HEIGHT))
                        .px_1()
                        .gap_1()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .bg(theme.table_head)
                        .border_b_1()
                        .border_color(theme.table_row_border)
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            state.update(cx, |grid, cx| {
                                if !grid.collapsed.remove(&toggled) {
                                    grid.collapsed.insert(toggled.clone());
                                }
                                cx.notify();
                            })
                        })
                        .child(
                            Icon::new(if collapsed {
                                AppIcon::ChevronRight
                            } else {
                                AppIcon::ChevronDown
                            })
                            .small(),
                        )
                        .child(title.clone())
                        .into_any_element(),
                );
                if !collapsed {
                    for property in properties {
                        rows.push(property_row(title.clone(), property, true, rows.len()));
                    }
                }
            }
        }

        v_flex()
            .id(self.id)
            .min_h_0()
            .border_1()
            .border_color(theme.border)
            .child(bar.border_b_1().border_color(theme.border))
            .child(
                v_flex()
                    .id("properties")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .children(rows),
            )
            .when(this.descriptions, |grid| {
                grid.child(
                    v_flex()
                        .flex_none()
                        .min_h(px(64.))
                        .p_2()
                        .gap_1()
                        .text_sm()
                        .border_t_1()
                        .border_color(theme.border)
                        .when_some(description, |panel, (label, description)| {
                            panel
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                                .child(div().child(description))
                        }),
                )
            })
            .refine_style(&self.style)
    }
}
