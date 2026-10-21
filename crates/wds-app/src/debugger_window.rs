//! Debug Procedure: the procedure's source with its breakpoints and where
//! the run is, the parameters it runs with, its variables, and what it gave.
//! One session runs the debug copy, the other steps it.

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::InputState;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::Dialect;
use wds_catalog::debugger::{Program, Resume, State};
use wds_jdbc::StatementResult;

use crate::appearance;
use crate::grid::{self, Cell, EditGrid, GridState};
use crate::icons::AppIcon;
use crate::message::Message;
use crate::routine_form::RoutineTarget;
use crate::servers::Registration;
use crate::servers_panel::ServersPanel;
use crate::session::{self, Session};
use crate::toolbar::{separator, toolbar};
use crate::work_area::{Document, DocumentEvent, WorkArea};

actions!(
    debugger,
    [DebugContinue, DebugStep, DebugStop, DebugToggleBreakpoint]
);

/// Where the debugger's keys work.
pub const CONTEXT: &str = "Debugger";

/// How often the state is read while the run goes on.
const POLL: Duration = Duration::from_millis(100);

const LINE_HEIGHT: f32 = 20.;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("f5", DebugContinue, Some(CONTEXT)),
        KeyBinding::new("f10", DebugStep, Some(CONTEXT)),
        KeyBinding::new("shift-f5", DebugStop, Some(CONTEXT)),
        KeyBinding::new("f9", DebugToggleBreakpoint, Some(CONTEXT)),
    ]);
}

/// Reads the procedure and makes its debug program, then opens the window.
pub fn open(
    target: RoutineTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    const TITLE: &str = "Debug Procedure";
    let (Some(debugger), Some(name)) = (target.dialect.debugger(), target.name.clone()) else {
        return;
    };
    let reg = servers.update(cx, |servers, _| {
        servers.registration_for(&target.server, &target.db)
    });
    let Some(reg) = reg else {
        let text = format!("Not connected to {}.", target.server);
        return Message::error(TITLE, text).show(window, cx);
    };
    let reads = debugger.reads(&target.schema, &name);
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&target.server, &target.db, reads)
    });
    let work_area = work_area.downgrade();
    window
        .spawn(cx, async move |cx| {
            let rows = done.await;
            let _ = cx.update(|window, cx| {
                let id = run_id();
                let program =
                    rows.and_then(|rows| debugger.program(&target.schema, &name, &rows, &id));
                match program {
                    Err(err) => Message::error(TITLE, err).show(window, cx),
                    Ok(program) => {
                        let title = format!("Debug: {}.{name}", target.schema);
                        let view = cx.new(|cx| {
                            DebuggerWindow::new(title, target.dialect, program, reg, window, cx)
                        });
                        let _ = work_area.update(cx, |area, cx| area.open(view, window, cx));
                    }
                }
            });
        })
        .detach();
}

/// Short, and unique enough for the helpers' names.
fn run_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{:x}{:x}", std::process::id(), nanos % 0xffff_ffff)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Ready,
    Starting,
    Running,
    Paused,
    Stopping,
    Finished,
    Stopped,
}

/// What the run gave back.
struct Outcome {
    results: Vec<StatementResult>,
    error: Option<String>,
    /// The state at the last statement.
    last: Option<Vec<wds_catalog::Row>>,
}

pub struct DebuggerWindow {
    title: String,
    dialect: Dialect,
    program: Program,
    reg: Registration,
    lines: Vec<SharedString>,
    values: Vec<Entity<InputState>>,
    rollback: bool,
    breakpoints: BTreeSet<usize>,
    /// Where F9 sets a breakpoint: the line clicked, or where the run is.
    cursor: Option<usize>,
    phase: Phase,
    state: Option<State>,
    /// The pause last answered, by the hooks' count.
    handled: u64,
    /// Lines of the output, errors marked.
    output: Vec<(String, bool)>,
    run: Option<Session>,
    control: Option<Session>,
    /// Which run the polling belongs to.
    generation: u64,
    scroll: UniformListScrollHandle,
    parameters_grid: Entity<GridState>,
    variables_grid: Entity<GridState>,
    focus: FocusHandle,
}

impl DebuggerWindow {
    fn new(
        title: String,
        dialect: Dialect,
        program: Program,
        reg: Registration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let values = program
            .parameters
            .iter()
            .map(|p| {
                let placeholder = match (p.table, p.has_default) {
                    (true, _) => "a table: empty",
                    (false, true) => "its default",
                    (false, false) => "NULL",
                };
                cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
            })
            .collect();
        let lines = program
            .source
            .replace('\t', "    ")
            .lines()
            .map(|line| SharedString::from(line.to_owned()))
            .collect();
        Self {
            title,
            dialect,
            program,
            reg,
            lines,
            values,
            rollback: true,
            breakpoints: BTreeSet::new(),
            cursor: None,
            phase: Phase::Ready,
            state: None,
            handled: 0,
            output: Vec::new(),
            run: None,
            control: None,
            generation: 0,
            scroll: UniformListScrollHandle::new(),
            parameters_grid: cx.new(GridState::new),
            variables_grid: cx.new(GridState::new),
            focus: cx.focus_handle(),
        }
    }

    fn debugger(&self) -> &'static dyn wds_catalog::debugger::Debugger {
        self.dialect
            .debugger()
            .expect("opened only where it debugs")
    }

    fn running(&self) -> bool {
        matches!(
            self.phase,
            Phase::Starting | Phase::Running | Phase::Paused | Phase::Stopping
        )
    }

    /// Runs the procedure, stopping at the first statement when `how` is a
    /// step, else at the first breakpoint.
    fn start(&mut self, how: Resume, window: &mut Window, cx: &mut Context<Self>) {
        if self.running() {
            return;
        }
        let debugger = self.debugger();
        let values: Vec<Option<String>> = self
            .values
            .iter()
            .map(|value| Some(value.read(cx).value().trim().to_owned()).filter(|v| !v.is_empty()))
            .collect();
        let breakpoints: Vec<usize> = self.breakpoints.iter().copied().collect();
        let mut setup = self.program.setup.clone();
        setup.push(debugger.resume(&self.program, how, 0, &breakpoints));
        let calls = debugger.call(&self.program, &values, self.rollback);
        let cleanup = self.program.cleanup.clone();
        let state = debugger.state(&self.program);
        let reg = self.reg.clone();
        let run = Session::new();
        // The state is there once the setup has run.
        let (set_up, ready) = futures::channel::oneshot::channel::<()>();
        let done = run.run(move |conn| -> Outcome {
            let failed = |error: String| Outcome {
                results: Vec::new(),
                error: Some(error),
                last: None,
            };
            if let Err(err) = session::connect(conn, &reg) {
                return failed(err.to_string());
            }
            let conn = conn.as_ref().expect("connected above");
            for sql in &setup {
                if let Err(err) = conn.execute(sql, None) {
                    for sql in &cleanup {
                        let _ = conn.execute(sql, None);
                    }
                    return failed(err.to_string());
                }
            }
            let _ = set_up.send(());
            let mut outcome = Outcome {
                results: Vec::new(),
                error: None,
                last: None,
            };
            for sql in &calls {
                match conn.execute(sql, None) {
                    Ok(results) => outcome.results.extend(results),
                    Err(err) => {
                        outcome.error.get_or_insert(err.to_string());
                    }
                }
            }
            outcome.last = conn.query(&state, &[]).ok().map(|table| table.rows);
            for sql in &cleanup {
                let _ = conn.execute(sql, None);
            }
            outcome
        });
        self.run = Some(run);
        self.control = Some(Session::new());
        self.generation += 1;
        self.handled = 0;
        self.state = None;
        self.output.clear();
        self.phase = Phase::Starting;
        let generation = self.generation;
        cx.spawn_in(window, async move |this, cx| {
            let outcome = done.await.unwrap_or_else(|_| Outcome {
                results: Vec::new(),
                error: Some("The run's thread stopped unexpectedly.".into()),
                last: None,
            });
            let _ = this.update(cx, |this, cx| this.finish(generation, outcome, cx));
        })
        .detach();
        self.poll(ready, window, cx);
        cx.notify();
    }

    /// Reads the state until the run ends, catching each pause.
    fn poll(
        &mut self,
        ready: futures::channel::oneshot::Receiver<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.generation;
        let sql = self.debugger().state(&self.program);
        let reg = self.reg.clone();
        let Some(control) = self.control.clone() else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            // A failed setup ends the run without it.
            if ready.await.is_err() {
                return;
            }
            loop {
                cx.background_executor().timer(POLL).await;
                let current = this
                    .update(cx, |this, _| {
                        this.generation == generation && this.running()
                    })
                    .unwrap_or(false);
                if !current {
                    break;
                }
                let (sql, reg) = (sql.clone(), reg.clone());
                let rows = control
                    .run(move |conn| {
                        session::connect(conn, &reg).ok()?;
                        conn.as_ref()?.query(&sql, &[]).ok().map(|table| table.rows)
                    })
                    .await
                    .ok()
                    .flatten();
                let _ = this.update(cx, |this, cx| this.observe(generation, rows, cx));
            }
        })
        .detach();
    }

    fn observe(
        &mut self,
        generation: u64,
        rows: Option<Vec<wds_catalog::Row>>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation || !self.running() {
            return;
        }
        let Some(state) = rows.and_then(|rows| self.debugger().parse_state(&rows)) else {
            return;
        };
        if self.phase == Phase::Starting {
            self.phase = Phase::Running;
        }
        if state.paused && state.arrived > self.handled && self.phase != Phase::Stopping {
            self.handled = state.arrived;
            self.phase = Phase::Paused;
            self.cursor = Some(state.line);
            if let Some(ix) = state.line.checked_sub(1) {
                self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
            }
            self.state = Some(state);
            cx.notify();
        }
    }

    fn finish(&mut self, generation: u64, outcome: Outcome, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        self.phase = Phase::Finished;
        self.run = None;
        self.control = None;
        // The variables as the last statement had them.
        if let Some(last) = outcome
            .last
            .as_deref()
            .and_then(|rows| self.debugger().parse_state(rows))
            .filter(|state| state.arrived > 0)
        {
            self.state = Some(last);
        }
        self.output = output(&outcome.results);
        if let Some(error) = outcome.error {
            let stopped = error.contains(self.debugger().stopped());
            if stopped {
                self.phase = Phase::Stopped;
            }
            let text = if stopped {
                "Stopped.".to_owned()
            } else {
                crate::servers_panel::error_text(&error)
            };
            self.output.push((text, !stopped));
        } else {
            self.output.push(("Finished.".into(), false));
        }
        cx.notify();
    }

    /// Steps or continues a paused run, or starts one; stops a running one.
    fn resume(&mut self, how: Resume, window: &mut Window, cx: &mut Context<Self>) {
        match self.phase {
            Phase::Ready | Phase::Finished | Phase::Stopped if how != Resume::Stop => {
                self.start(how, window, cx)
            }
            Phase::Paused | Phase::Running | Phase::Starting => {
                if how != Resume::Stop && self.phase != Phase::Paused {
                    return;
                }
                let breakpoints: Vec<usize> = self.breakpoints.iter().copied().collect();
                let sql = self
                    .debugger()
                    .resume(&self.program, how, self.handled, &breakpoints);
                self.send(sql);
                self.phase = match how {
                    Resume::Stop => Phase::Stopping,
                    _ => Phase::Running,
                };
                cx.notify();
            }
            _ => {}
        }
    }

    /// Runs `sql` on the controlling session, not waiting for it.
    fn send(&self, sql: String) {
        if let Some(control) = &self.control {
            let reg = self.reg.clone();
            // The job runs whatever becomes of its answer.
            drop(control.run(move |conn| {
                if session::connect(conn, &reg).is_ok()
                    && let Some(conn) = conn.as_ref()
                {
                    let _ = conn.execute(&sql, None);
                }
            }));
        }
    }

    /// A breakpoint on `line`, or on the first statement after it.
    fn toggle_breakpoint(&mut self, line: usize, cx: &mut Context<Self>) {
        let Some(&stop) = self.program.stops.iter().find(|&&stop| stop >= line) else {
            return;
        };
        if !self.breakpoints.remove(&stop) {
            self.breakpoints.insert(stop);
        }
        self.cursor = Some(stop);
        if self.running() {
            let breakpoints: Vec<usize> = self.breakpoints.iter().copied().collect();
            self.send(self.debugger().breakpoints(&self.program, &breakpoints));
        }
        cx.notify();
    }

    fn status(&self) -> String {
        match self.phase {
            Phase::Ready => "Press Start (F5) to run to a breakpoint, or Step (F10).".into(),
            Phase::Starting => "Starting…".into(),
            Phase::Running => "Running…".into(),
            Phase::Paused => match &self.state {
                Some(state) => format!("Paused at line {}.", state.line),
                None => "Paused.".into(),
            },
            Phase::Stopping => "Stopping…".into(),
            Phase::Finished => "Finished.".into(),
            Phase::Stopped => "Stopped.".into(),
        }
    }

    fn render_line(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let line = ix + 1;
        let current =
            self.phase == Phase::Paused && self.state.as_ref().is_some_and(|s| s.line == line);
        let breakpoint = self.breakpoints.contains(&line);
        let stops = self.program.stops.binary_search(&line).is_ok();
        let selected = self.cursor == Some(line);
        h_flex()
            .id(("line", ix))
            .h(px(LINE_HEIGHT))
            .w_full()
            .text_sm()
            .font_family(theme.mono_font_family.clone())
            .when(current, |row| row.bg(appearance::highlight(cx)))
            .when(selected && !current, |row| row.bg(theme.muted))
            .child(
                div()
                    .id(("gutter", ix))
                    .w(px(22.))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_breakpoint(line, cx)))
                    .when(breakpoint, |gutter| {
                        gutter.child(div().size(px(10.)).rounded_full().bg(theme.danger))
                    }),
            )
            .child(
                div()
                    .w(px(44.))
                    .pr_2()
                    .text_right()
                    .text_color(if stops {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    })
                    .child(line.to_string()),
            )
            .child(
                div()
                    .w(px(14.))
                    .text_color(theme.foreground)
                    .when(current, |marker| marker.child("›")),
            )
            .child(
                div()
                    .id(("code", ix))
                    .flex_1()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cursor = Some(line);
                        cx.notify();
                    }))
                    .child(self.lines[ix].clone()),
            )
            .into_any_element()
    }

    fn render_parameters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let locked = self.running();
        let rows = self
            .program
            .parameters
            .iter()
            .zip(&self.values)
            .map(|(parameter, value)| {
                let data_type = if parameter.output {
                    format!("{} OUTPUT", parameter.data_type)
                } else {
                    parameter.data_type.clone()
                };
                vec![
                    Cell::text(parameter.name.clone()),
                    Cell::text(data_type),
                    Cell::input(value, locked || parameter.table, cx),
                ]
            });
        EditGrid::new("debug-parameters", &self.parameters_grid)
            .column("Name", 130.)
            .column("Type", 120.)
            .column("Value", 170.)
            .rows(rows)
            .editable(!locked)
            .size_full()
    }

    fn render_variables(&self) -> impl IntoElement {
        let rows = self
            .state
            .iter()
            .flat_map(|state| &state.variables)
            .map(|(name, value)| {
                vec![
                    Cell::text(name.clone()),
                    Cell::text(value.clone().unwrap_or_else(|| "NULL".into())),
                ]
            });
        EditGrid::new("debug-variables", &self.variables_grid)
            .column("Name", 140.)
            .column("Value", 280.)
            .rows(rows)
            .editable(false)
            .size_full()
    }
}

/// The results as lines: each table's columns and rows, counts, messages.
fn output(results: &[StatementResult]) -> Vec<(String, bool)> {
    let mut lines = Vec::new();
    for result in results {
        match result {
            StatementResult::Rows(table) => {
                let names: Vec<&str> = table.columns.iter().map(|c| c.name.as_str()).collect();
                lines.push((names.join(" | "), false));
                for row in &table.rows {
                    let cells: Vec<&str> = row
                        .iter()
                        .map(|cell| cell.as_deref().unwrap_or("NULL"))
                        .collect();
                    lines.push((cells.join(" | "), false));
                }
                lines.push((String::new(), false));
            }
            // The debugger's own statements around the call count none.
            StatementResult::UpdateCount(count) if *count > 0 => {
                lines.push((format!("{count} row(s) affected"), false))
            }
            StatementResult::UpdateCount(_) => {}
            StatementResult::Message(text) => lines.push((text.clone(), false)),
        }
    }
    lines
}

impl EventEmitter<DocumentEvent> for DebuggerWindow {}

impl Focusable for DebuggerWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for DebuggerWindow {
    fn title(&self, _: &App) -> SharedString {
        self.title.clone().into()
    }
}

/// A run left paused would wait forever: closing the window stops it.
impl Drop for DebuggerWindow {
    fn drop(&mut self) {
        if self.running() {
            let breakpoints: Vec<usize> = self.breakpoints.iter().copied().collect();
            let sql =
                self.debugger()
                    .resume(&self.program, Resume::Stop, self.handled, &breakpoints);
            self.send(sql);
        }
    }
}

impl Render for DebuggerWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let parameters = self.render_parameters(cx).into_any_element();
        let theme = cx.theme();
        let paused = self.phase == Phase::Paused;
        let idle = !self.running();
        let tool = |id: &'static str, icon: AppIcon, tip: &'static str| {
            Button::new(id).ghost().icon(icon).tooltip(tip)
        };
        let bar = toolbar("debug-toolbar")
            .child(
                tool("debug-continue", AppIcon::Play, "Start or Continue (F5)")
                    .disabled(!(idle || paused))
                    .on_click(
                        cx.listener(|this, _, window, cx| {
                            this.resume(Resume::Continue, window, cx)
                        }),
                    ),
            )
            .child(
                tool("debug-step", AppIcon::PlayerSkipForward, "Step (F10)")
                    .disabled(!(idle || paused))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.resume(Resume::Step, window, cx)),
                    ),
            )
            .child(
                tool("debug-stop", AppIcon::PlayerStop, "Stop (Shift+F5)")
                    .disabled(idle)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.resume(Resume::Stop, window, cx)),
                    ),
            )
            .content(separator(cx))
            .child(
                tool("debug-breakpoint", AppIcon::Dot, "Toggle Breakpoint (F9)").on_click(
                    cx.listener(|this, _, _, cx| {
                        if let Some(line) = this.cursor {
                            this.toggle_breakpoint(line, cx);
                        }
                    }),
                ),
            )
            .content(separator(cx))
            .content(
                Checkbox::new("debug-rollback")
                    .label("Roll Back Changes")
                    .checked(self.rollback)
                    .disabled(!idle)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.rollback = *checked;
                        cx.notify();
                    })),
            )
            .content(
                div()
                    .ml_3()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(self.status()),
            );
        let source = uniform_list(
            "debug-source",
            self.lines.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range.map(|ix| this.render_line(ix, cx)).collect()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let output_lines = self.output.iter().enumerate().map(|(ix, (line, error))| {
            div()
                .id(("output", ix))
                .text_sm()
                .font_family(theme.mono_font_family.clone())
                .whitespace_nowrap()
                .when(*error, |line| line.text_color(theme.danger))
                .child(line.clone())
        });
        v_flex()
            .id("debugger")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .on_action(cx.listener(|this, _: &DebugContinue, window, cx| {
                this.resume(Resume::Continue, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &DebugStep, window, cx| {
                    this.resume(Resume::Step, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &DebugStop, window, cx| {
                    this.resume(Resume::Stop, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &DebugToggleBreakpoint, _, cx| {
                if let Some(line) = this.cursor {
                    this.toggle_breakpoint(line, cx);
                }
            }))
            .child(bar.border_b_1().border_color(theme.border))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .border_r_1()
                            .border_color(theme.border)
                            // Its keys work from the source; inputs keep theirs.
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)),
                            )
                            .child(source),
                    )
                    .child(
                        v_flex()
                            .w(px(440.))
                            .h_full()
                            .p_2()
                            .gap_2()
                            .child(grid::section("Parameters", cx))
                            .child(div().h(px(170.)).child(parameters))
                            .child(grid::section("Variables", cx))
                            .child(div().flex_1().min_h_0().child(self.render_variables())),
                    ),
            )
            .child(
                v_flex()
                    .h(px(170.))
                    .p_2()
                    .gap_1()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(grid::section("Output", cx))
                    .child(
                        v_flex()
                            .id("debug-output")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .children(output_lines),
                    ),
            )
    }
}
