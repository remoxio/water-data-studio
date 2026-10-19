//! The Storage Parameters dialog of a PostgreSQL table.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{ActiveTheme, IndexPath, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::*;

use crate::property_grid::{Property, PropertyGrid, PropertyGridState};

const WIDTH: f32 = 820.;
const BODY_HEIGHT: f32 = 560.;
const DEFAULT: &str = "<DEFAULT>";

#[derive(Clone, Copy)]
enum Kind {
    Number,
    Switch,
    Cleanup,
}

impl Kind {
    fn choices(self) -> &'static [&'static str] {
        match self {
            Kind::Number => &[],
            Kind::Switch => &[DEFAULT, "true", "false"],
            Kind::Cleanup => &[DEFAULT, "auto", "on", "off"],
        }
    }
}

struct Parameter {
    group: &'static str,
    name: &'static str,
    kind: Kind,
    description: &'static str,
}

const fn table(name: &'static str, kind: Kind, description: &'static str) -> Parameter {
    Parameter {
        group: "Table",
        name,
        kind,
        description,
    }
}

const fn vacuum(name: &'static str, kind: Kind, description: &'static str) -> Parameter {
    Parameter {
        group: "Vacuum",
        name,
        kind,
        description,
    }
}

const fn autovacuum(name: &'static str, description: &'static str) -> Parameter {
    Parameter {
        group: "Autovacuum",
        name,
        kind: Kind::Number,
        description,
    }
}

const TOAST: &str = "The setting of the same name without \"toast.\", for the table's TOAST \
                     table, which holds its long values.";

macro_rules! toast {
    ($name:literal, $kind:expr) => {
        Parameter {
            group: "TOAST Table",
            name: concat!("toast.", $name),
            kind: $kind,
            description: TOAST,
        }
    };
}

const PARAMETERS: &[Parameter] = &[
    table(
        "fillfactor",
        Kind::Number,
        "How full inserts fill each page, in percent from 10 to 100 (the default). The \
         space left lets an update put the new row version on the same page.",
    ),
    table(
        "toast_tuple_target",
        Kind::Number,
        "The row size in bytes, from 128 to 8160, above which long values are compressed \
         or moved out to the TOAST table. The default is 2032.",
    ),
    table(
        "parallel_workers",
        Kind::Number,
        "How many workers a parallel scan of the table may use. When unset, the planner \
         decides from the table's size.",
    ),
    table(
        "user_catalog_table",
        Kind::Switch,
        "Logical decoding output plugins may read the table as they read the system \
         catalogs.",
    ),
    vacuum(
        "vacuum_index_cleanup",
        Kind::Cleanup,
        "Whether VACUUM also cleans the table's indexes: auto skips it when there is \
         little to clean, on always cleans them, off never does.",
    ),
    vacuum(
        "vacuum_truncate",
        Kind::Switch,
        "Whether VACUUM gives the empty pages at the end of the table back to the \
         operating system.",
    ),
    Parameter {
        group: "Autovacuum",
        name: "autovacuum_enabled",
        kind: Kind::Switch,
        description: "Whether autovacuum vacuums and analyzes the table. When off, it \
                      still vacuums to prevent transaction ID wraparound.",
    },
    autovacuum(
        "autovacuum_vacuum_threshold",
        "How many rows must be dead, beyond the scale factor's share of the table, before \
         autovacuum vacuums it.",
    ),
    autovacuum(
        "autovacuum_vacuum_max_threshold",
        "The most dead rows autovacuum waits for, however large the table is; -1 for no \
         limit.",
    ),
    autovacuum(
        "autovacuum_vacuum_scale_factor",
        "The share of the table's rows, such as 0.2, that must be dead, beyond the \
         threshold, before autovacuum vacuums it.",
    ),
    autovacuum(
        "autovacuum_vacuum_insert_threshold",
        "How many rows must be inserted, beyond the insert scale factor's share, before \
         autovacuum vacuums the table; -1 stops vacuums after inserts.",
    ),
    autovacuum(
        "autovacuum_vacuum_insert_scale_factor",
        "The share of the table's rows that must be inserted, beyond the insert \
         threshold, before autovacuum vacuums it.",
    ),
    autovacuum(
        "autovacuum_analyze_threshold",
        "How many rows must change, beyond the analyze scale factor's share, before \
         autovacuum analyzes the table.",
    ),
    autovacuum(
        "autovacuum_analyze_scale_factor",
        "The share of the table's rows that must change, beyond the analyze threshold, \
         before autovacuum analyzes it.",
    ),
    autovacuum(
        "autovacuum_vacuum_cost_delay",
        "How many milliseconds autovacuum pauses on this table each time it has used up \
         its cost limit.",
    ),
    autovacuum(
        "autovacuum_vacuum_cost_limit",
        "How much work autovacuum does on this table before it pauses for the cost \
         delay.",
    ),
    autovacuum(
        "autovacuum_freeze_min_age",
        "How many transactions old a row version must be before vacuum freezes it.",
    ),
    autovacuum(
        "autovacuum_freeze_max_age",
        "The age, in transactions, at which autovacuum vacuums the table to prevent \
         wraparound, even when it is turned off.",
    ),
    autovacuum(
        "autovacuum_freeze_table_age",
        "The age, in transactions, at which vacuum reads the whole table to freeze its \
         rows, not only the changed pages.",
    ),
    autovacuum(
        "autovacuum_multixact_freeze_min_age",
        "How many multixacts old a row's multixact ID must be before vacuum replaces it.",
    ),
    autovacuum(
        "autovacuum_multixact_freeze_max_age",
        "The age, in multixacts, at which autovacuum vacuums the table to prevent \
         multixact wraparound, even when it is turned off.",
    ),
    autovacuum(
        "autovacuum_multixact_freeze_table_age",
        "The age, in multixacts, at which vacuum reads the whole table to freeze its \
         rows.",
    ),
    autovacuum(
        "log_autovacuum_min_duration",
        "Logs each autovacuum run on the table that takes at least this many \
         milliseconds; 0 logs every run, -1 none.",
    ),
    toast!("autovacuum_enabled", Kind::Switch),
    toast!("vacuum_index_cleanup", Kind::Cleanup),
    toast!("vacuum_truncate", Kind::Switch),
    toast!("autovacuum_vacuum_threshold", Kind::Number),
    toast!("autovacuum_vacuum_max_threshold", Kind::Number),
    toast!("autovacuum_vacuum_scale_factor", Kind::Number),
    toast!("autovacuum_vacuum_insert_threshold", Kind::Number),
    toast!("autovacuum_vacuum_insert_scale_factor", Kind::Number),
    toast!("autovacuum_vacuum_cost_delay", Kind::Number),
    toast!("autovacuum_vacuum_cost_limit", Kind::Number),
    toast!("autovacuum_freeze_min_age", Kind::Number),
    toast!("autovacuum_freeze_max_age", Kind::Number),
    toast!("autovacuum_freeze_table_age", Kind::Number),
    toast!("autovacuum_multixact_freeze_min_age", Kind::Number),
    toast!("autovacuum_multixact_freeze_max_age", Kind::Number),
    toast!("autovacuum_multixact_freeze_table_age", Kind::Number),
    toast!("log_autovacuum_min_duration", Kind::Number),
];

const GROUPS: [&str; 4] = ["Table", "Vacuum", "Autovacuum", "TOAST Table"];

enum Editor {
    Text(Entity<InputState>),
    Choice(Entity<SelectState<Vec<SharedString>>>),
}

type Done = Box<dyn FnOnce(String, &mut Window, &mut App)>;

pub fn open(
    parameters: &str,
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(String, &mut Window, &mut App) + 'static,
) {
    let done: Rc<RefCell<Option<Done>>> = Rc::new(RefCell::new(Some(Box::new(done))));
    let view = cx.new(|cx| StorageDialog::new(parameters, done, window, cx));
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(BODY_HEIGHT + 80.);
        dialog
            .title("Storage Parameters")
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
    });
}

struct StorageDialog {
    editors: Vec<Editor>,
    /// Unlisted ones, kept as they are.
    others: Vec<(String, String)>,
    grid: Entity<PropertyGridState>,
    done: Rc<RefCell<Option<Done>>>,
}

impl StorageDialog {
    fn new(
        parameters: &str,
        done: Rc<RefCell<Option<Done>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut values = split(parameters);
        let editors = PARAMETERS
            .iter()
            .map(|parameter| {
                let value = values
                    .iter()
                    .position(|(name, _)| name.eq_ignore_ascii_case(parameter.name))
                    .map(|ix| values.remove(ix).1)
                    .unwrap_or_default();
                match parameter.kind {
                    Kind::Number => {
                        Editor::Text(cx.new(|cx| InputState::new(window, cx).default_value(value)))
                    }
                    kind => {
                        let mut items: Vec<SharedString> =
                            kind.choices().iter().map(|&item| item.into()).collect();
                        let value = value.to_lowercase();
                        let selected = match items.iter().position(|item| *item == value) {
                            Some(ix) => ix,
                            None if value.is_empty() => 0,
                            None => {
                                items.push(value.into());
                                items.len() - 1
                            }
                        };
                        Editor::Choice(cx.new(|cx| {
                            SelectState::new(items, Some(IndexPath::new(selected)), window, cx)
                        }))
                    }
                }
            })
            .collect();
        Self {
            editors,
            others: values,
            grid: cx.new(|_| PropertyGridState::new(true)),
            done,
        }
    }

    fn text(&self, cx: &App) -> String {
        let set = PARAMETERS
            .iter()
            .zip(&self.editors)
            .filter_map(|(parameter, editor)| {
                let value = match editor {
                    Editor::Text(input) => input.read(cx).value().trim().to_owned(),
                    Editor::Choice(select) => select
                        .read(cx)
                        .selected_value()
                        .map(|value| value.to_string())
                        .filter(|value| value != DEFAULT)
                        .unwrap_or_default(),
                };
                (!value.is_empty()).then(|| format!("{}={value}", parameter.name))
            });
        let others = self
            .others
            .iter()
            .map(|(name, value)| format!("{name}={value}"));
        set.chain(others).collect::<Vec<_>>().join(", ")
    }

    fn ok(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text(cx);
        window.close_dialog(cx);
        if let Some(done) = self.done.borrow_mut().take() {
            done(text, window, cx);
        }
    }
}

fn split(text: &str) -> Vec<(String, String)> {
    text.split(',')
        .filter_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            Some((name.trim().to_owned(), value.trim().to_owned()))
        })
        .filter(|(name, _)| !name.is_empty())
        .collect()
}

impl Render for StorageDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut grid = PropertyGrid::new("storage-parameters", &self.grid).label_width(330.);
        for group in GROUPS {
            let properties = PARAMETERS
                .iter()
                .zip(&self.editors)
                .filter(|(parameter, _)| parameter.group == group)
                .map(|(parameter, editor)| {
                    let editor = match editor {
                        Editor::Text(input) => Input::new(input)
                            .appearance(false)
                            .small()
                            .into_any_element(),
                        Editor::Choice(select) => Select::new(select)
                            .appearance(false)
                            .small()
                            .into_any_element(),
                    };
                    Property::new(parameter.name, parameter.description, editor)
                });
            grid = grid.group(group, properties);
        }
        v_flex()
            .w_full()
            .h(px(BODY_HEIGHT))
            .gap_3()
            .child(grid.flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1())
                    .child(
                        Button::new("storage-ok")
                            .primary()
                            .label("OK")
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| this.ok(window, cx))),
                    )
                    .child(
                        Button::new("storage-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{GROUPS, PARAMETERS, split};

    #[test]
    fn splits_parameters() {
        assert_eq!(
            split("fillfactor=70, toast.autovacuum_enabled = false,,"),
            [
                ("fillfactor".to_owned(), "70".to_owned()),
                ("toast.autovacuum_enabled".to_owned(), "false".to_owned()),
            ]
        );
        assert!(split("").is_empty());
    }

    #[test]
    fn names_are_unique() {
        let mut names: Vec<&str> = PARAMETERS.iter().map(|p| p.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), PARAMETERS.len());
        assert!(PARAMETERS.iter().all(|p| GROUPS.contains(&p.group)));
    }
}
