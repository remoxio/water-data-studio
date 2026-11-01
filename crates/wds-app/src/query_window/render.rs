//! How a Query Analyzer draws: its toolbars, the editor and results split,
//! the grids, forms and charts.

use super::*;

pub(super) enum Tool {
    Button {
        icon: AppIcon,
        tint: Tint,
        label: &'static str,
        action: Box<dyn Action>,
        /// Key context of the action's shortcut.
        context: Option<&'static str>,
        disabled: bool,
    },
    /// A button that stays pressed while `on`.
    Toggle {
        icon: AppIcon,
        tint: Tint,
        label: &'static str,
        action: Box<dyn Action>,
        on: bool,
    },
    Separator,
}

impl Tool {
    fn tint(mut self, to: Tint) -> Self {
        if let Tool::Button { tint, .. } | Tool::Toggle { tint, .. } = &mut self {
            *tint = to;
        }
        self
    }

    fn disabled(mut self, to: bool) -> Self {
        if let Tool::Button { disabled, .. } = &mut self {
            *disabled = to;
        }
        self
    }
}

/// The colour of a tool's icon, from the theme; Neutral keeps the
/// foreground.
#[derive(Clone, Copy)]
pub(super) enum Tint {
    Neutral,
    Blue,
    Cyan,
    Green,
    Red,
    Orange,
    BlueGreen,
    Amber,
    Purple,
}

impl Tint {
    fn color(self, cx: &App) -> Option<Hsla> {
        let theme = cx.theme();
        let hue = |color: Hsla, degrees: f32| Hsla {
            h: degrees / 360.,
            ..color
        };
        Some(match self {
            Tint::Neutral => return None,
            Tint::Blue => theme.blue,
            Tint::Cyan => theme.cyan,
            Tint::Green => theme.green,
            Tint::Red => theme.red,
            Tint::Orange => hue(theme.yellow, 30.),
            Tint::BlueGreen => hue(theme.cyan, 165.),
            Tint::Amber => theme.yellow,
            Tint::Purple => hue(theme.magenta, 270.),
        })
    }
}

pub(super) fn tool(icon: AppIcon, label: &'static str, action: impl Action) -> Tool {
    Tool::Button {
        icon,
        tint: Tint::Neutral,
        label,
        action: Box::new(action),
        context: None,
        disabled: false,
    }
}

/// An editor action, bound in the editor's key context.
pub(super) fn edit(icon: AppIcon, label: &'static str, action: impl Action) -> Tool {
    Tool::Button {
        icon,
        tint: Tint::Neutral,
        label,
        action: Box::new(action),
        context: Some("Input"),
        disabled: false,
    }
}

/// The menu bar's item `menu › item`, so it shows the same shortcut.
pub(super) fn pending(
    icon: AppIcon,
    label: &'static str,
    menu: &'static str,
    item: &'static str,
) -> Tool {
    tool(
        icon,
        label,
        Pending {
            menu: menu.into(),
            item: item.into(),
        },
    )
}

pub(super) fn first_row() -> Vec<Tool> {
    use AppIcon as I;
    use Tint::*;
    use Tool::Separator as Sep;
    vec![
        pending(I::FilePlus, "New Query", "File", "New in Current Window").tint(Blue),
        pending(
            I::FolderOpen,
            "Open Script",
            "File",
            "Open in Current Window",
        ),
        pending(I::Save, "Save Query", "File", "Save"),
        pending(I::FileExport, "Save Query As", "File", "Save As..."),
        tool(I::FileDown, "Save Results", SaveResults).tint(Cyan),
        Sep,
        pending(I::Printer, "Print", "File", "Print"),
        Sep,
        pending(
            I::SelectAll,
            "Select Block",
            "Query Analyzer",
            "Select Block",
        )
        .tint(Blue),
        edit(I::Scissors, "Cut", Cut),
        edit(I::Copy, "Copy", Copy),
        edit(I::ClipboardText, "Paste", Paste),
        Sep,
        edit(I::Undo2, "Undo", Undo),
        tool(I::Redo2, "Redo", Redo),
        Sep,
        tool(I::Search, "Find", Search),
        tool(I::Replace, "Replace", Replace).tint(Blue),
        Sep,
        tool(I::CaseLower, "Text to Lower Case", ToLowerCase).tint(Orange),
        tool(I::CaseUpper, "Text to Upper Case", ToUpperCase).tint(Orange),
    ]
}

/// What the run row's buttons show of the window.
pub(super) struct RunState {
    pub(super) auto_complete: bool,
    pub(super) auto_commit: bool,
    /// Something runs that Stop stops.
    pub(super) busy: bool,
    pub(super) transaction: bool,
    /// The window has a connection to close.
    pub(super) connected: bool,
    pub(super) parameters: bool,
}

pub(super) fn second_row(state: RunState) -> Vec<Tool> {
    use AppIcon as I;
    use Tint::*;
    use Tool::Separator as Sep;
    vec![
        pending(I::Brackets, "Parse", "Query", "Parse").tint(Blue),
        tool(I::Play, "Execute", Execute).tint(Green),
        tool(I::PlayerSkipForward, "Execute Current", ExecuteCurrent).tint(Green),
        tool(I::BinaryTree, "Execute Explain", ExecuteExplain).tint(Cyan),
        tool(I::PlayerStop, "Stop", StopQuery)
            .tint(Red)
            .disabled(!state.busy),
        Sep,
        Tool::Toggle {
            icon: I::Bolt,
            tint: BlueGreen,
            label: "Auto Commit",
            action: Box::new(ToggleAutoCommit),
            on: state.auto_commit,
        },
        tool(I::CircleCheck, "Commit", CommitTransaction)
            .tint(Green)
            .disabled(!state.transaction),
        tool(I::Rotate2, "Rollback", RollbackTransaction)
            .tint(Orange)
            .disabled(!state.transaction),
        Sep,
        tool(I::RefreshCw, "Reconnect", ReconnectQuery).tint(Blue),
        tool(I::PlugOff, "Disconnect", DisconnectQuery)
            .tint(Red)
            .disabled(!state.connected),
        tool(I::Database, "Change Server Connection", ChangeServer).tint(Blue),
        Sep,
        Tool::Toggle {
            icon: I::Wand,
            tint: Cyan,
            label: "Auto Complete",
            action: Box::new(ToggleAutoComplete),
            on: state.auto_complete,
        },
        pending(
            I::LayersLinked,
            "Auto Complete On All Schemas",
            "Query",
            "Auto On All Schemas",
        )
        .tint(Cyan),
        tool(I::Schema, "Refresh Auto Schema", RefreshAutoSchema).tint(Blue),
        Sep,
        Tool::Toggle {
            icon: I::Variable,
            tint: Blue,
            label: "Ask for Parameters",
            action: Box::new(ToggleParameters),
            on: state.parameters,
        },
        Sep,
        pending(I::ShieldLock, "Data Masking", "Tools", "Data Masking").tint(Amber),
        Sep,
        pending(
            I::Sparkles,
            "Generate SQL With AI",
            "Query Analyzer",
            "Generate SQL With AI",
        )
        .tint(Purple),
    ]
}

/// A result's Save Results.
/// Shows the result as a chart instead of its grid, and back.
pub(super) fn chart_button(
    ix: usize,
    on: bool,
    window: WeakEntity<QueryWindow>,
) -> impl IntoElement {
    let button = px((toolbar::ICON / 0.75).round());
    Button::new(("chart", ix))
        .ghost()
        .with_size(gpui_kit::component::Size::Size(button))
        .icon(Icon::new(AppIcon::ChartBar))
        .tooltip("Chart")
        .selected(on)
        .on_click(move |_, _, cx| {
            let _ = window.update(cx, |this, cx| this.toggle_chart(ix, cx));
        })
}

pub(super) fn export_button(ix: usize, window: WeakEntity<QueryWindow>) -> impl IntoElement {
    let button = px((toolbar::ICON / 0.75).round());
    Button::new(("export", ix))
        .ghost()
        .with_size(gpui_kit::component::Size::Size(button))
        .icon(Icon::new(AppIcon::FileExport))
        .tooltip("Export")
        .on_click(move |_, win, cx| {
            let _ = window.update(cx, |this, cx| this.save_results(Some(ix), win, cx));
        })
}

/// A result's filters, each taken off by a click.
pub(super) fn filter_buttons(
    ix: usize,
    grid: &ResultGrid,
    window: WeakEntity<QueryWindow>,
) -> Vec<Button> {
    grid.filters()
        .iter()
        .enumerate()
        .map(|(filter, condition)| {
            let window = window.clone();
            Button::new(("filter", ix * 1000 + filter))
                .outline()
                .xsmall()
                .label(grid.condition(condition))
                .child(Icon::new(AppIcon::X).xsmall())
                .tooltip("Remove this filter")
                .on_click(move |_, win, cx| {
                    let _ = window.update(cx, |this, cx| {
                        this.refilter(ix, |grid| grid.remove_filter(filter), win, cx)
                    });
                })
        })
        .collect()
}

pub(super) fn tinted(icon: AppIcon, tint: Tint, cx: &App) -> Icon {
    let icon = Icon::new(icon);
    match tint.color(cx) {
        Some(color) => icon.text_color(color),
        None => icon,
    }
}

/// The least room the status keeps, ending in "…", before the output switch
/// drops its labels.
pub(super) const STATUS_ROOM: f32 = 120.;

/// The output switch shows icons alone where, with its labels, it would
/// leave the status less than [`STATUS_ROOM`], or not fit at all. The row's
/// padding and gap take 1.5 rem.
pub(super) fn switch_compact(row: f32, switch: f32, has_status: bool, rem: Pixels) -> bool {
    let room = if has_status { STATUS_ROOM } else { 0. };
    row > 0. && switch > 0. && row - f32::from(rem) * 1.5 - switch < room
}

impl Render for QueryWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let results = self.render_results(cx).into_any_element();
        let has_status = self.status.is_some();
        let (row, switch) = (self.status_width.get(), self.switch_width.get());
        let compact = switch_compact(row, switch, has_status, window.rem_size());
        let switch = self.render_output_switch(compact, cx).into_any_element();
        // The switch's width with its labels.
        let switch_width = self.switch_width.clone();
        let switch_measure = canvas(
            |_, _, _| (),
            move |bounds, _, _, _| switch_width.set(f32::from(bounds.size.width)),
        )
        .absolute()
        .inset_0();
        // Drawn after the switch: with both widths, the row is drawn again
        // when the switch should gain or drop its labels, and once more after
        // it did, as the switch places its selection by its tabs' last sizes.
        let this = cx.entity().downgrade();
        let (status_width, switch_width) = (self.status_width.clone(), self.switch_width.clone());
        let drawn_compact = self.switch_drawn_compact.clone();
        let row_measure = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                status_width.set(f32::from(bounds.size.width));
                let (row, switch) = (status_width.get(), switch_width.get());
                let changed = drawn_compact.replace(Some(compact)) != Some(compact);
                if changed || switch_compact(row, switch, has_status, window.rem_size()) != compact
                {
                    let this = this.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = this.update(cx, |_, cx| cx.notify());
                    });
                }
            },
        )
        .absolute()
        .inset_0();
        let find_open = self.find_bar.read(cx).is_open();
        let theme = cx.theme();
        let editor = v_flex()
            .size_full()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .on_drop(cx.listener(Self::drop_objects))
                    .child(
                        h_flex()
                            .size_full()
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .on_action(cx.listener(Self::escape))
                                    .child(Editor::new(&self.editor).bordered(false).size_full())
                                    .when(find_open, |el| {
                                        el.child(
                                            div()
                                                .absolute()
                                                .top_1()
                                                .right(px(16.))
                                                .child(self.find_bar.clone()),
                                        )
                                    }),
                            )
                            .child(self.minimap.clone()),
                    ),
            )
            .child(
                h_flex()
                    .relative()
                    .px_2()
                    .py_0p5()
                    .gap_2()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .children(self.status.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .relative()
                            .child(switch)
                            .when(!compact, |switch| switch.child(switch_measure)),
                    )
                    .child(row_measure),
            );
        let body = self.render_split(editor.into_any_element(), results, cx);
        let theme = cx.theme();
        code_menu::listen(v_flex().size_full().key_context(QUERY_WINDOW), cx)
            .on_action(cx.listener(|this, _: &ResultsGrid, window, cx| {
                this.show_output(Output::Grid, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ResultsText, window, cx| {
                this.show_output(Output::Text, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ResultsForm, window, cx| {
                this.show_output(Output::Form, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ResultsToggle, window, cx| this.toggle_output(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Save, window, cx| this.save(false, window, cx)))
            .on_action(cx.listener(|this, _: &SaveAs, window, cx| this.save(true, window, cx)))
            .on_action(
                cx.listener(|this, _: &SaveResults, window, cx| {
                    this.save_results(None, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &Execute, window, cx| {
                    this.execute(Scope::Script, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ExecuteCurrent, window, cx| {
                this.execute(Scope::Current, window, cx)
            }))
            .on_action(cx.listener(Self::stop))
            .on_action(
                cx.listener(|this, _: &ReconnectQuery, window, cx| {
                    this.disconnect(true, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &DisconnectQuery, window, cx| {
                this.disconnect(false, window, cx)
            }))
            .on_action(cx.listener(Self::change_server))
            .on_action(cx.listener(Self::toggle_auto_commit))
            .on_action(cx.listener(Self::toggle_server_output))
            .on_action(cx.listener(|this, _: &CommitTransaction, window, cx| {
                this.end_transaction(true, None, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RollbackTransaction, window, cx| {
                this.end_transaction(false, None, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ToLowerCase, window, cx| {
                    this.change_case(false, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ToUpperCase, window, cx| this.change_case(true, window, cx)),
            )
            .on_action(cx.listener(Self::refresh_auto_schema))
            .on_action(cx.listener(|this, _: &Fold, _, cx| this.fold(FoldCommand::Collapse, cx)))
            .on_action(cx.listener(|this, _: &Unfold, _, cx| this.fold(FoldCommand::Expand, cx)))
            .on_action(
                cx.listener(|this, _: &FoldAll, _, cx| this.fold(FoldCommand::CollapseAll, cx)),
            )
            .on_action(
                cx.listener(|this, _: &UnfoldAll, _, cx| this.fold(FoldCommand::ExpandAll, cx)),
            )
            .on_action(cx.listener(|this, _: &FoldSelection, _, cx| {
                this.fold(FoldCommand::CollapseSelection, cx)
            }))
            .on_action(cx.listener(|this, _: &UnfoldSelection, _, cx| {
                this.fold(FoldCommand::ExpandSelection, cx)
            }))
            .on_action(cx.listener(Self::describe))
            .on_action(
                cx.listener(|this, _: &ExecuteExplain, window, cx| this.explain(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &ExecuteExplainAnalyze, window, cx| {
                this.explain(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Search, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.toggle(false, window, cx))
            }))
            .on_action(cx.listener(|this, _: &Replace, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.toggle(true, window, cx))
            }))
            .on_action(cx.listener(|this, _: &FindNext, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.find_again(true, window, cx))
            }))
            .on_action(cx.listener(|this, _: &FindPrevious, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.find_again(false, window, cx))
            }))
            .on_action(cx.listener(|this, _: &FindWordAtCaret, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.find_word_at_caret(window, cx))
            }))
            .child(self.toolbar("query-edit", first_row(), cx))
            .child(self.toolbar(
                "query-run",
                second_row(RunState {
                    auto_complete: cx.global::<Options>().check(options::AUTO_COMPLETE),
                    auto_commit: self.state.auto_commit(),
                    busy: self.busy(),
                    transaction: self.state.transaction(),
                    connected: self.session.is_some(),
                    parameters: cx.global::<Options>().check(options::ASK_PARAMETERS),
                }),
                cx,
            ))
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_4()
                    .text_sm()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .gap_2()
                            .child("Database:")
                            .child(
                                div()
                                    .w(px(200.))
                                    .child(Select::new(&self.databases).small()),
                            )
                            .child(
                                Button::new("refresh-databases")
                                    .ghost()
                                    .small()
                                    .icon(Icon::new(AppIcon::RefreshCw))
                                    .tooltip("Refresh the database list")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.load_databases(true, None, window, cx)
                                    })),
                            ),
                    )
                    .when_some(self.schema.as_ref(), |el, schema| {
                        el.child(format!("Schema: {schema}"))
                    })
                    .child(format!("Username: {}", self.login)),
            )
            .child(body)
    }
}

impl QueryWindow {
    pub(super) fn render_results(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let text = |output: &OutputText| {
            div()
                .flex_1()
                .min_h_0()
                .child(Editor::new(&output.editor).readonly(true).size_full())
                .into_any_element()
        };
        if let Some(sheet) = &self.sheet {
            let (label, page) = match sheet {
                Sheet::Description(description) => ("Describe", text(description)),
                Sheet::Plan(plan) => ("Plan", plan.clone().into_any_element()),
            };
            return v_flex()
                .size_full()
                .child(
                    TabBar::new("results")
                        .underline()
                        .small()
                        .px_2()
                        .selected_index(0)
                        .child(Tab::new().label(label)),
                )
                .child(v_flex().flex_1().min_h_0().child(page))
                .into_any_element();
        }
        if self.messages.is_empty() {
            return div().size_full().bg(theme.muted).into_any_element();
        }
        let as_text = self.output == Output::Text;
        let page = match (as_text, self.result_tab) {
            (true, _) => text(&self.results_text),
            (false, 0) if self.output == Output::Form => self.render_forms(cx),
            (false, 0) => self.render_grids(cx),
            (false, _) => text(&self.messages_text),
        };
        let tabs: &[&str] = if as_text {
            &["Results"]
        } else {
            &["Results", "Messages"]
        };
        v_flex()
            .size_full()
            .child(
                TabBar::new("results")
                    .underline()
                    .small()
                    .px_2()
                    .selected_index(if as_text { 0 } else { self.result_tab })
                    .children(tabs.iter().map(|label| Tab::new().label(*label)))
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.result_tab = *ix;
                        cx.notify();
                    })),
            )
            .child(page)
            .into_any_element()
    }

    /// A result's changes not submitted, with Revert, Preview SQL and
    /// Submit.
    pub(super) fn pending_buttons(&self, ix: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(result) = self.results.get(ix) else {
            return Vec::new();
        };
        let pending = result.grid.read(cx).delegate().pending();
        if !pending.any() {
            return Vec::new();
        }
        let button = |id: &'static str, icon: AppIcon, label: &'static str| {
            Button::new((id, ix))
                .ghost()
                .xsmall()
                .icon(icon)
                .label(label)
        };
        vec![
            div().child(pending.text()).into_any_element(),
            button("revert", AppIcon::Undo2, "Revert")
                .tooltip("Drop the changes not submitted")
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(result) = this.results.get(ix) {
                        result
                            .grid
                            .update(cx, |grid, _| grid.delegate_mut().revert(None));
                    }
                    this.refilter(ix, |_| {}, window, cx);
                }))
                .into_any_element(),
            button("preview", AppIcon::FileCode, "Preview SQL")
                .tooltip("Show the statements Submit runs")
                .on_click(
                    cx.listener(move |this, _, window, cx| this.preview_result(ix, window, cx)),
                )
                .into_any_element(),
            button("submit", AppIcon::Check, "Submit")
                .tooltip("Save the changes in one transaction")
                .loading(result.saving)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.submit_result(ix, window, cx)),
                )
                .into_any_element(),
        ]
    }

    /// The result sets one below the other, each grid as tall as its rows up
    /// to [`STACKED_ROWS`]; one alone fills the page.
    pub(super) fn render_grids(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, radius, muted, muted_bg) = (
            theme.border,
            theme.radius,
            theme.muted_foreground,
            theme.muted,
        );
        let alone = self.results.len() == 1;
        let row = gpui_kit::component::Size::Small.table_row_height();
        let grids = self.results.iter().enumerate().map(|(ix, result)| {
            let rows = result
                .grid
                .read(cx)
                .delegate()
                .rows_count(cx)
                .clamp(1, STACKED_ROWS);
            let grid = DataTable::new(&result.grid)
                .stripe(true)
                .column_lines(true)
                .small();
            v_flex()
                .when(alone, |result| result.flex_1().min_h_0())
                // Framed apart, so its own scrollbar is not the page's.
                .when(!alone, |result| {
                    result
                        .flex_none()
                        .border_1()
                        .border_color(border)
                        .rounded(radius)
                        .overflow_hidden()
                })
                .on_action({
                    let grid = result.grid.clone();
                    move |_: &Copy, _, cx| result_grid::copy(&grid, false, cx)
                })
                .on_action({
                    let grid = result.grid.clone();
                    move |_: &CopyWithHeaders, _, cx| result_grid::copy(&grid, true, cx)
                })
                .on_action({
                    let grid = result.grid.clone();
                    move |_: &SelectAll, _, cx| grid.update(cx, result_grid::select_all)
                })
                .on_action({
                    let grid = result.grid.clone();
                    move |_: &ViewValue, window, cx| result_grid::view_value(&grid, window, cx)
                })
                .on_action(
                    cx.listener(move |this, action: &FilterByValue, window, cx| {
                        let (row, col, only) = (action.row, action.col, action.only);
                        let filter = |grid: &mut ResultGrid| {
                            let value = grid.shown_value(row, col).map(str::to_owned);
                            grid.filter_by(col, value, only);
                        };
                        this.refilter(ix, filter, window, cx);
                    }),
                )
                .on_action(cx.listener(move |this, _: &ClearFilters, window, cx| {
                    this.refilter(ix, ResultGrid::clear_filters, window, cx)
                }))
                .on_action({
                    let grid = result.grid.clone();
                    move |_: &EditCell, window, cx| {
                        grid.update(cx, |grid, cx| ResultGrid::edit_selected(grid, window, cx))
                    }
                })
                .on_action(cx.listener({
                    let grid = result.grid.clone();
                    move |_, _: &SetNull, _, cx| {
                        grid.update(cx, ResultGrid::set_null);
                        cx.notify();
                    }
                }))
                .on_action(cx.listener({
                    let grid = result.grid.clone();
                    move |_, _: &AddRow, window, cx| {
                        grid.update(cx, |grid, cx| {
                            ResultGrid::add_row_after_selection(grid, window, cx)
                        });
                        cx.notify();
                    }
                }))
                .on_action(cx.listener({
                    let grid = result.grid.clone();
                    move |_, _: &RemoveRows, _, cx| {
                        grid.update(cx, ResultGrid::remove_rows);
                        cx.notify();
                    }
                }))
                .on_action(cx.listener({
                    let grid = result.grid.clone();
                    move |_, _: &RevertRows, _, cx| {
                        grid.update(cx, ResultGrid::revert_rows);
                        cx.notify();
                    }
                }))
                .child(
                    h_flex()
                        .px_2()
                        .py_1()
                        .gap_2()
                        .text_sm()
                        .text_color(muted)
                        .when(!alone, |summary| {
                            summary.bg(muted_bg).border_b_1().border_color(border)
                        })
                        .child(div().flex_1().child(result.summary(cx)))
                        .children(self.pending_buttons(ix, cx))
                        .children(filter_buttons(
                            ix,
                            result.grid.read(cx).delegate(),
                            cx.entity().downgrade(),
                        ))
                        .child(chart_button(
                            ix,
                            result.chart.is_some(),
                            cx.entity().downgrade(),
                        ))
                        .child(export_button(ix, cx.entity().downgrade()))
                        .child(
                            div()
                                .w(px(200.))
                                .child(Input::new(&result.filter).small().cleanable(true)),
                        ),
                )
                .child(if let Some(chart) = &result.chart {
                    let chart = self.render_chart(ix, chart, cx);
                    match alone {
                        true => chart,
                        false => div()
                            .flex_none()
                            .h(px(STACKED_CHART))
                            .flex()
                            .flex_col()
                            .child(chart)
                            .into_any_element(),
                    }
                } else if alone {
                    grid.into_any_element()
                } else {
                    // The header, the rows and room for the scrollbar.
                    div()
                        .flex_none()
                        .h(row * (rows + 1) as f32 + px(16.))
                        .child(grid)
                        .into_any_element()
                })
        });
        let page = v_flex().id("grids").flex_1().min_h_0();
        if alone {
            page.children(grids).into_any_element()
        } else {
            // The page's scrollbar keeps a gutter of its own on the right.
            page.gap_3()
                .p_2()
                .pr_5()
                .children(grids)
                .overflow_y_scrollbar()
                .into_any_element()
        }
    }

    /// The result sets one below the other a record at a time: each
    /// column's name and value, under the record's number to go to.
    pub(super) fn render_forms(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let alone = self.results.len() == 1;
        let row = gpui_kit::component::Size::Small.table_row_height();
        let forms = self.results.iter().enumerate().map(|(ix, result)| {
            let rows = result
                .form
                .read(cx)
                .delegate()
                .rows_count(cx)
                .clamp(1, STACKED_ROWS);
            let (records, total) = result.grid.read(cx).delegate().counts();
            let at = result.record;
            let this = cx.entity().downgrade();
            let go = |id: &'static str,
                      icon: AppIcon,
                      tooltip: &'static str,
                      to: fn(usize) -> usize,
                      on: bool| {
                let this = this.clone();
                Button::new((id, ix))
                    .ghost()
                    .small()
                    .icon(icon)
                    .tooltip(tooltip)
                    .disabled(!on)
                    .on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(result) = this.results.get(ix) {
                                let record = to(result.record);
                                this.go_to_record(ix, record, window, cx);
                            }
                        });
                    })
            };
            let unread = result.paging.as_ref();
            let count = result
                .count
                .filter(|count| unread.is_some() && *count > total as u64);
            let of = match (records == total, count) {
                (true, Some(count)) => format!("of {count}"),
                (true, None) => format!("of {total}"),
                (false, _) => format!("of {records} (filtered from {total})"),
            };
            let of = match unread {
                Some(paging) if paging.reading => format!("{of}, reading…"),
                Some(_) if count.is_none() || records != total => format!("{of}, more to read"),
                _ => of,
            };
            let later = at + 1 < records || unread.is_some();
            let form = DataTable::new(&result.form)
                .stripe(true)
                .column_lines(true)
                .small();
            v_flex()
                .when(alone, |result| result.flex_1().min_h_0())
                .when(!alone, |result| {
                    result
                        .flex_none()
                        .border_1()
                        .border_color(theme.border)
                        .rounded(theme.radius)
                        .overflow_hidden()
                })
                .on_action({
                    let form = result.form.clone();
                    move |_: &Copy, _, cx| result_grid::copy(&form, false, cx)
                })
                .on_action({
                    let form = result.form.clone();
                    move |_: &CopyWithHeaders, _, cx| result_grid::copy(&form, true, cx)
                })
                .on_action({
                    let form = result.form.clone();
                    move |_: &SelectAll, _, cx| form.update(cx, result_grid::select_all)
                })
                .on_action({
                    let form = result.form.clone();
                    move |_: &ViewValue, window, cx| result_grid::view_value(&form, window, cx)
                })
                .child(
                    h_flex()
                        .px_2()
                        .py_1()
                        .gap_1()
                        .items_center()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .when(!alone, |bar| {
                            bar.bg(theme.muted).border_b_1().border_color(theme.border)
                        })
                        .child("Record:")
                        .child(go(
                            "first",
                            AppIcon::ChevronLeftPipe,
                            "First",
                            |_| 0,
                            at > 0,
                        ))
                        .child(go(
                            "previous",
                            AppIcon::ChevronLeft,
                            "Previous",
                            |at| at.saturating_sub(1),
                            at > 0,
                        ))
                        .child(
                            div()
                                .w(px(80.))
                                .child(Input::new(&result.record_number).small()),
                        )
                        .child(go(
                            "next",
                            AppIcon::ChevronRight,
                            "Next",
                            |at| at + 1,
                            later,
                        ))
                        .child(go(
                            "last",
                            AppIcon::ChevronRightPipe,
                            "Last",
                            |_| usize::MAX,
                            later,
                        ))
                        .child(div().pl_1().child(of)),
                )
                .child(if alone {
                    form.into_any_element()
                } else {
                    div()
                        .flex_none()
                        .h(row * (rows + 1) as f32 + px(16.))
                        .child(form)
                        .into_any_element()
                })
        });
        let page = v_flex().id("forms").flex_1().min_h_0();
        if alone {
            page.children(forms).into_any_element()
        } else {
            page.gap_3()
                .p_2()
                .pr_5()
                .children(forms)
                .overflow_y_scrollbar()
                .into_any_element()
        }
    }

    /// Result `ix`'s chart, with what it charts above it.
    pub(super) fn render_chart(
        &self,
        ix: usize,
        view: &ChartView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let grid = self.results[ix].grid.read(cx).delegate();
        let (label, value) = result_chart::columns(&view.chart, grid);
        let names: Vec<SharedString> = grid
            .columns()
            .iter()
            .map(|column| column.name.clone().into())
            .collect();
        let numeric: Vec<usize> = (0..names.len()).filter(|col| grid.numeric(*col)).collect();
        let this = cx.entity().downgrade();
        let pick = move |change: Change| {
            let this = this.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.change_chart(ix, &*change, cx));
            }
        };
        let choose = |id: &'static str, text: String, items: Vec<(SharedString, bool, Change)>| {
            let pick = pick.clone();
            Button::new((id, ix))
                .ghost()
                .small()
                .label(text)
                .dropdown_caret(true)
                .disabled(items.is_empty())
                .dropdown_menu(move |mut menu, _, _| {
                    for (label, checked, change) in &items {
                        menu = menu.item(
                            PopupMenuItem::new(label.clone())
                                .checked(*checked)
                                .on_click(pick(change.clone())),
                        );
                    }
                    menu
                })
        };
        let label_items = names
            .iter()
            .enumerate()
            .map(|(col, name)| {
                let change: Change = Rc::new(move |chart| chart.label = Some(col));
                (name.clone(), col == label, change)
            })
            .collect();
        let counting = view.chart.total == Total::Count;
        let value_items = match counting {
            true => Vec::new(),
            false => numeric
                .iter()
                .filter(|col| **col != label)
                .map(|col| {
                    let col = *col;
                    let change: Change = Rc::new(move |chart| chart.value = Some(col));
                    (names[col].clone(), Some(col) == value, change)
                })
                .collect(),
        };
        let total_items = result_chart::TOTALS
            .iter()
            .map(|(total, name)| {
                let total = *total;
                let change: Change = Rc::new(move |chart| chart.total = total);
                (SharedString::from(*name), total == view.chart.total, change)
            })
            .collect();
        let value_text = match (counting, value) {
            (true, _) => "Values: rows".to_owned(),
            (false, Some(col)) => format!("Values: {}", names[col]),
            (false, None) => "Values: none".to_owned(),
        };
        let total_name = result_chart::TOTALS
            .iter()
            .find(|(total, _)| *total == view.chart.total)
            .map_or("Sum", |(_, name)| *name);
        let (points, labels) = (view.points.len(), view.labels);
        let note = match (view.chart.kind, points < labels) {
            (ChartKind::Pie, true) => format!("{points} largest of {labels} labels"),
            (_, true) => format!("First {points} of {labels} labels"),
            (_, false) => format!("{labels} label(s)"),
        };
        let kinds = result_chart::KINDS.iter().map(|(kind, name, icon)| {
            let kind = *kind;
            Button::new((*name, ix))
                .ghost()
                .small()
                .icon(*icon)
                .tooltip(*name)
                .selected(view.chart.kind == kind)
                .on_click(pick(Rc::new(move |chart| chart.kind = kind)))
        });
        let this = cx.entity().downgrade();
        let bar = h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .children(kinds)
            .child(separator(cx))
            .child(choose(
                "chart-labels",
                format!("Labels: {}", names[label]),
                label_items,
            ))
            .child(choose("chart-values", value_text, value_items))
            .child(choose("chart-total", total_name.to_owned(), total_items))
            .child(div().flex_1())
            .child(div().text_sm().text_color(muted).child(note))
            .child(
                Button::new(("chart-export", ix))
                    .ghost()
                    .small()
                    .icon(AppIcon::FileExport)
                    .tooltip("Save Chart")
                    .dropdown_menu(move |menu, _, _| {
                        let item = |label: &'static str, png: bool| {
                            let this = this.clone();
                            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                let _ = this
                                    .update(cx, |this, cx| this.export_chart(ix, png, window, cx));
                            })
                        };
                        menu.item(item("Save as PNG…", true))
                            .item(item("Save as SVG…", false))
                    }),
            );
        let body = match view.points.is_empty() {
            true => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(muted)
                .child(match value {
                    None if !counting => {
                        "The result has no column of numbers: count its rows instead."
                    }
                    _ => "There is nothing to chart.",
                })
                .into_any_element(),
            false => result_chart::render(view.chart.kind, view.points.clone(), cx),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(bar)
            .child(div().flex_1().min_h_0().p_4().child(body))
            .into_any_element()
    }

    /// The editor above the results, with a handle to drag between them;
    /// the results slide in and out as they are shown and hidden.
    pub(super) fn render_split(
        &self,
        editor: AnyElement,
        results: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let hidden = self.output == Output::Hidden;
        let room = self.split_height.get();
        let half = self.results_height.is_none();
        let height = match self.results_height {
            Some(height) if room > 0. => height.min((room - MIN_EDITOR).max(MIN_RESULTS)),
            Some(height) => height,
            None => room / 2.,
        };
        let (from, to) = if hidden { (height, 0.) } else { (0., height) };
        let sized = |panel: Stateful<Div>, height: f32| {
            panel.flex_none().flex_basis(px(height)).h(px(height))
        };
        // Half grows with the editor, as the window is resized.
        let shown = move |panel: Stateful<Div>, height: f32| match half && !hidden {
            true => panel.flex_1().min_h_0(),
            false => sized(panel, height),
        };
        let resizing = self.resizing.clone();
        let panel = div()
            .id(("query-results", cx.entity_id()))
            .relative()
            .w_full();
        let panel = shown(panel, to)
            .overflow_hidden()
            .child(
                div().size_full().p_1().child(
                    div()
                        .size_full()
                        .border_1()
                        .border_color(theme.border)
                        .rounded(theme.radius)
                        .overflow_hidden()
                        .child(results),
                ),
            )
            .when(!hidden, |panel| {
                panel.child(
                    resize_handle::<ResizeResults, ResizeResults>(
                        ("query-results-handle", cx.entity_id()),
                        Axis::Vertical,
                    )
                    .with_appearance(resize_handle_appearance())
                    .inside(HandleEdge::Leading)
                    .on_drag(ResizeResults, move |info, _, _, cx| {
                        cx.stop_propagation();
                        resizing.set(true);
                        cx.new(|_| (*info).clone())
                    }),
                )
            });
        let sliding = self.slid_at.is_some_and(|at| at.elapsed() < SLIDE);
        let panel = match (self.slides, sliding) {
            // As it was left: no slide on opening or on coming back.
            (_, false) => panel.into_any_element(),
            (slide, true) => panel
                .with_animation(
                    ("query-results-slide", slide),
                    Animation::new(SLIDE).with_easing(ease_in_out_cubic),
                    move |panel, delta| match delta < 1. {
                        true => sized(panel, from + (to - from) * delta),
                        false => shown(panel, to),
                    },
                )
                .into_any_element(),
        };
        // The pointer anywhere in the window drives a resize begun on the
        // handle.
        let this = cx.entity().downgrade();
        let (resizing, split_height) = (self.resizing.clone(), self.split_height.clone());
        let tracker = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                split_height.set(f32::from(bounds.size.height));
                let moving = this.clone();
                let held = resizing.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && held.get() {
                        let _ = moving.update(cx, |this, cx| {
                            this.resize_results(event.position.y, bounds, cx)
                        });
                    }
                });
                let held = resizing.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
                    if phase == DispatchPhase::Bubble {
                        held.set(false);
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        v_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .child(tracker)
            .child(div().flex_1().min_h_0().child(editor))
            .when(!self.results_gone, |split| split.child(panel))
            .into_any_element()
    }

    /// Results hidden, as grids or as text; `compact`, icons alone.
    pub(super) fn render_output_switch(
        &self,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let primary = cx.theme().primary;
        let tab = |label: &'static str, icon: AppIcon, on: bool| {
            let icon = Icon::new(icon).size(px(toolbar::ICON));
            Tab::new().child(
                h_flex()
                    .id(label)
                    .gap_1p5()
                    .child(if on { icon.text_color(primary) } else { icon })
                    .when(!compact, |tab| tab.child(label))
                    .when(compact, |tab| {
                        tab.tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                    }),
            )
        };
        TabBar::new("output")
            .segmented()
            .small()
            .selected_index(OUTPUTS.iter().position(|o| *o == self.output).unwrap_or(1))
            .child(tab(
                "Hidden",
                AppIcon::EyeOff,
                self.output == Output::Hidden,
            ))
            .child(tab("Grid", AppIcon::Table, self.output == Output::Grid))
            .child(tab("Form", AppIcon::Form, self.output == Output::Form))
            .child(tab("Text", AppIcon::AlignLeft, self.output == Output::Text))
            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                this.show_output(OUTPUTS[*ix], window, cx)
            }))
    }

    /// Buttons act on the editor: it gets focus before the action runs.
    pub(super) fn toolbar(&self, id: &'static str, tools: Vec<Tool>, cx: &App) -> Toolbar {
        let bar = toolbar(id);
        tools
            .into_iter()
            .enumerate()
            .fold(bar, |bar, (ix, tool)| match tool {
                Tool::Separator => bar.content(separator(cx)),
                Tool::Toggle {
                    icon,
                    tint,
                    label,
                    action,
                    on,
                } => {
                    let editor = self.editor.clone();
                    bar.child(
                        Toggle::new((id, ix))
                            .ghost()
                            .icon(tinted(icon, tint, cx))
                            .tooltip(label)
                            .checked(on)
                            .on_click(move |_, window, cx| {
                                editor.update(cx, |editor, cx| editor.focus(window, cx));
                                window.dispatch_action(action.boxed_clone(), cx);
                            }),
                    )
                }
                Tool::Button {
                    icon,
                    tint,
                    label,
                    action,
                    context,
                    disabled,
                } => {
                    let editor = self.editor.clone();
                    // A disabled button's icon takes the theme's dimmed colour.
                    let tint = if disabled { Tint::Neutral } else { tint };
                    bar.child(
                        Button::new((id, ix))
                            .icon(tinted(icon, tint, cx))
                            .disabled(disabled)
                            .tooltip_with_action(label, action.as_ref(), context)
                            .on_click(move |_, window, cx| {
                                editor.update(cx, |editor, cx| editor.focus(window, cx));
                                window.dispatch_action(action.boxed_clone(), cx);
                            }),
                    )
                }
            })
    }
}
