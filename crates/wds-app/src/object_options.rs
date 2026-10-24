//! The settings a dialect has of its own on the table and index forms,
//! shown as properties by their groups.

use std::collections::BTreeMap;

use gpui_kit::component::input::InputState;
use gpui_kit::*;
use wds_catalog::forms::{ObjectOption, OptionKind};

use crate::grid;
use crate::property_grid::Property;
use crate::table_form::{Choice, choice, picked};

/// A choice left to the server.
const DEFAULT: &str = "<DEFAULT>";

enum State {
    Check(bool),
    Choice(Choice),
    Text(Entity<InputState>),
}

pub struct ObjectOptions {
    options: Vec<(ObjectOption, State)>,
}

impl ObjectOptions {
    pub fn new(
        options: &'static [ObjectOption],
        values: &BTreeMap<String, String>,
        tablespaces: &[SharedString],
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let options = options
            .iter()
            .map(|option| {
                let value = values.get(option.key).cloned().unwrap_or_default();
                let current = if value.is_empty() { DEFAULT } else { &value };
                let mut items = vec![SharedString::from(DEFAULT)];
                let state = match option.kind {
                    OptionKind::Check => State::Check(value == "1"),
                    OptionKind::Choice(list) => {
                        items.extend(list.iter().map(|item| SharedString::from(*item)));
                        State::Choice(choice(&items, current, window, cx))
                    }
                    OptionKind::Tablespace => {
                        items.extend(tablespaces.iter().cloned());
                        State::Choice(choice(&items, current, window, cx))
                    }
                    OptionKind::Text(placeholder) => State::Text(cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(placeholder)
                            .default_value(value)
                    })),
                };
                (*option, state)
            })
            .collect();
        Self { options }
    }

    /// The values set, the server's defaults left out.
    pub fn values(&self, cx: &App) -> BTreeMap<String, String> {
        self.options
            .iter()
            .filter_map(|(option, state)| {
                let value = match state {
                    State::Check(on) => if *on { "1" } else { "" }.to_owned(),
                    State::Choice(choice) => picked(choice, cx),
                    State::Text(input) => input.read(cx).value().trim().to_owned(),
                };
                (!value.is_empty() && value != DEFAULT).then(|| (option.key.to_owned(), value))
            })
            .collect()
    }

    /// The properties by group, in the order of each group's first option.
    /// Those Alter does not change are read only unless `create`; `of`
    /// finds these options in the form.
    pub fn properties<T: 'static>(
        &self,
        read_only: bool,
        create: bool,
        of: fn(&mut T) -> &mut ObjectOptions,
        cx: &mut Context<T>,
    ) -> Vec<(&'static str, Vec<Property>)> {
        let mut groups: Vec<(&'static str, Vec<Property>)> = Vec::new();
        for (ix, (option, state)) in self.options.iter().enumerate() {
            let fixed = read_only || (!create && !option.alters);
            let editor = match state {
                State::Check(on) => grid::check(
                    option.key,
                    *on,
                    fixed,
                    cx.listener(move |this, checked: &bool, _, cx| {
                        if let Some((_, State::Check(on))) = of(this).options.get_mut(ix) {
                            *on = *checked;
                        }
                        cx.notify();
                    }),
                )
                .into_any_element(),
                State::Choice(choice) => grid::select(choice, fixed, cx),
                State::Text(input) => grid::input(input, fixed, cx),
            };
            let property = Property::new(option.label, option.description, editor);
            match groups.iter_mut().find(|(group, _)| *group == option.group) {
                Some((_, properties)) => properties.push(property),
                None => groups.push((option.group, vec![property])),
            }
        }
        groups
    }
}

/// `more` added to `groups`, into the group of the same title where there
/// is one.
pub fn merged(
    mut groups: Vec<(&'static str, Vec<Property>)>,
    more: Vec<(&'static str, Vec<Property>)>,
) -> Vec<(&'static str, Vec<Property>)> {
    for (title, properties) in more {
        match groups.iter_mut().find(|(group, _)| *group == title) {
            Some((_, group)) => group.extend(properties),
            None => groups.push((title, properties)),
        }
    }
    groups
}
