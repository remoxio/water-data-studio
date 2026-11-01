//! Debug Procedure: the procedure's source with its breakpoints and where
//! the run is, the parameters it runs with, its variables, and what it gave.
//! One session runs it, the other steps it: polling a debug copy's state, or
//! attached to the server's own debugger.

use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::StreamExt;
use futures::channel::{mpsc, oneshot};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::debugger::{Follow, Program, Resume, Routine, State};
use wds_catalog::{Dialect, Folder, Node, Row};
use wds_jdbc::StatementResult;

use crate::appearance;
use crate::connections::Connections;
use crate::debug_setup;
use crate::grid::{self, Cell, EditGrid, GridState};
use crate::icons::AppIcon;
use crate::message::Message;
use crate::servers::{Registration, ServerId};
use crate::session::{self, Session};
use crate::sql_highlighter;
use crate::toolbar::{separator, toolbar};
use crate::tree_menu::Target;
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

/// A routine, or a package's, to debug from the tree.
#[derive(Clone)]
pub struct DebugTarget {
    server: ServerId,
    dialect: Dialect,
    db: String,
    function: bool,
    routine: Routine,
}

impl DebugTarget {
    pub fn of(target: Target) -> Option<Self> {
        let dialect = target.dialect()?;
        let debugger = dialect.debugger()?;
        let (db, function, routine) = match target.node {
            Node::Object {
                db,
                schema,
                folder: folder @ (Folder::Procedures | Folder::Functions),
                name,
                ..
            } if debugger.debugs(folder) => {
                let function = folder == Folder::Functions;
                let routine = Routine {
                    schema,
                    name,
                    function,
                    package: None,
                };
                (db, function, routine)
            }
            Node::Member {
                db,
                schema,
                package,
                name,
                overload,
                function,
            } if debugger.debugs_members() => {
                let routine = Routine {
                    schema,
                    name,
                    function,
                    package: Some((package, overload)),
                };
                (db, function, routine)
            }
            _ => return None,
        };
        Some(Self {
            server: target.server,
            dialect,
            db,
            function,
            routine,
        })
    }
}

/// Reads the routine and makes its debug program, then opens the window,
/// or first Set Up Debugging when the server lacks something.
pub fn open(
    target: DebugTarget,
    servers: Entity<Connections>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = if target.function {
        "Debug Function"
    } else {
        "Debug Procedure"
    };
    let Some(debugger) = target.dialect.debugger() else {
        return;
    };
    let reg = servers.update(cx, |servers, _| {
        servers.registration_for(&target.server, &target.db)
    });
    let Some(reg) = reg else {
        let name = servers
            .read(cx)
            .name(&target.server)
            .unwrap_or_default()
            .to_owned();
        let text = format!("Not connected to {name}.");
        return Message::error(title, text).show(window, cx);
    };
    let reads = debugger.reads(&target.routine);
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&target.server, &target.db, reads)
    });
    let work_area = work_area.downgrade();
    window
        .spawn(cx, async move |cx| {
            let rows = done.await;
            let _ = cx.update(|window, cx| {
                let id = run_id();
                let program = rows.and_then(|rows| {
                    let program = debugger.program(&target.routine, &rows, &id)?;
                    Ok((program, debugger.requirements(&rows)))
                });
                match program {
                    Err(err) => Message::error(title, err).show(window, cx),
                    Ok((_, requirements)) if requirements.iter().any(|r| !r.met) => {
                        let (server, database) = (target.server.clone(), target.db.clone());
                        let again: debug_setup::Again = {
                            let servers = servers.clone();
                            let work_area = work_area.clone();
                            Rc::new(move |window, cx| {
                                if let Some(area) = work_area.upgrade() {
                                    open(target.clone(), servers.clone(), &area, window, cx);
                                }
                            })
                        };
                        debug_setup::show(
                            requirements,
                            server,
                            database,
                            servers.clone(),
                            again,
                            window,
                            cx,
                        );
                    }
                    Ok((program, _)) => {
                        let routine = &target.routine;
                        let title = match &routine.package {
                            Some((package, _)) => {
                                format!("Debug: {}.{package}.{}", routine.schema, routine.name)
                            }
                            None => format!("Debug: {}.{}", routine.schema, routine.name),
                        };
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
    /// Finished with an error.
    Failed,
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
    /// Each line's colors, as the editor's.
    colors: Vec<Vec<(Range<usize>, HighlightStyle)>>,
    /// The highlight theme they are of.
    colored_by: usize,
    values: Vec<Entity<InputState>>,
    /// The statement that fires a trigger's routine, in place of values.
    fires: Option<Entity<EditorState>>,
    rollback: bool,
    breakpoints: BTreeSet<usize>,
    /// The breakpoints an attached run has.
    applied: BTreeSet<usize>,
    /// The debugger attached to the run.
    reached: bool,
    /// What tells the run's connection, to stop it while it runs.
    who: Option<String>,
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
        let fires = program
            .fires
            .as_deref()
            .map(|statement| crate::view_form::sql_editor(statement, dialect, window, cx));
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
            colors: Vec::new(),
            colored_by: 0,
            values,
            fires,
            rollback: true,
            breakpoints: BTreeSet::new(),
            applied: BTreeSet::new(),
            reached: false,
            who: None,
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

    fn attached(&self) -> bool {
        self.debugger().follow() == Follow::Attached
    }

    /// Colors the lines for the theme, unless they are already.
    fn color(&mut self, cx: &App) {
        let theme = cx.theme().highlight_theme.clone();
        let key = Arc::as_ptr(&theme) as usize;
        if key == self.colored_by {
            return;
        }
        self.colored_by = key;
        let text = self.lines.join("\n");
        let runs = sql_highlighter::runs(&text, Some(self.dialect), &*theme);
        let mut colors = Vec::with_capacity(self.lines.len());
        let (mut start, mut first) = (0, 0);
        for line in &self.lines {
            let end = start + line.len();
            while runs.get(first).is_some_and(|(range, _)| range.end <= start) {
                first += 1;
            }
            colors.push(
                runs[first..]
                    .iter()
                    .take_while(|(range, _)| range.start < end)
                    .filter(|(range, _)| range.end > start)
                    .map(|(range, style)| {
                        (
                            range.start.max(start) - start..range.end.min(end) - start,
                            *style,
                        )
                    })
                    .collect(),
            );
            start = end + 1;
        }
        self.colors = colors;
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
        let attached = self.attached();
        let values: Vec<Option<String>> = match &self.fires {
            Some(statement) => vec![Some(statement.read(cx).value().to_string())],
            None => self
                .values
                .iter()
                .map(|value| {
                    Some(value.read(cx).value().trim().to_owned()).filter(|v| !v.is_empty())
                })
                .collect(),
        };
        let breakpoints: Vec<usize> = self.breakpoints.iter().copied().collect();
        let mut setup = self.program.setup.clone();
        if !attached {
            setup.push(debugger.resume(&self.program, how, 0, &breakpoints));
        }
        let calls = debugger.call(&self.program, &values, self.rollback);
        let cleanup = self.program.cleanup.clone();
        // An attached run's state is the controlling session's to read.
        let state = (!attached).then(|| debugger.state(&self.program));
        let identify = debugger.identify();
        let printing = self.dialect.server_output();
        let reg = self.reg.clone();
        let run = Session::new();
        // The state is there once the setup has run; it brings who runs.
        let (set_up, ready) = oneshot::channel::<Option<String>>();
        let (tell, heard) = mpsc::unbounded::<String>();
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
                if let Err(err) = conn.execute_checked(sql, None) {
                    for sql in &cleanup {
                        let _ = conn.execute(sql, None);
                    }
                    return failed(err.to_string());
                }
            }
            if let Some(printing) = printing {
                let _ = conn.execute(printing.enable, None);
            }
            let who = identify
                .and_then(|sql| conn.query(sql, &[]).ok())
                .and_then(|table| table.rows.first()?.first()?.clone());
            let _ = set_up.send(who);
            let mut outcome = Outcome {
                results: Vec::new(),
                error: None,
                last: None,
            };
            for sql in &calls {
                let done = if attached {
                    let tell = tell.clone();
                    conn.execute_watched(sql, None, move |message| {
                        let _ = tell.unbounded_send(message);
                    })
                } else {
                    conn.execute(sql, None)
                };
                match done {
                    Ok(results) => outcome.results.extend(results),
                    Err(err) => {
                        outcome.error.get_or_insert(err.to_string());
                    }
                }
            }
            drop(tell);
            let printed = printing
                .and_then(|printing| conn.query(printing.read, &[]).ok())
                .and_then(|table| table.rows.into_iter().next()?.into_iter().next()?)
                .unwrap_or_default();
            outcome.results.extend(
                printed
                    .lines()
                    .map(|line| StatementResult::Message(line.to_owned())),
            );
            if let Some(state) = &state {
                outcome.last = conn.query(state, &[]).ok().map(|table| table.rows);
            }
            for sql in &cleanup {
                let _ = conn.execute(sql, None);
            }
            outcome
        });
        self.run = Some(run);
        self.control = Some(Session::new());
        self.generation += 1;
        self.handled = 0;
        self.applied.clear();
        self.reached = false;
        self.who = None;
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
        if attached {
            self.hear(how, ready, heard, window, cx);
        } else {
            self.poll(ready, window, cx);
        }
        cx.notify();
    }

    /// Shows what an attached run tells as it runs, and attaches where it
    /// says to.
    fn hear(
        &mut self,
        how: Resume,
        ready: oneshot::Receiver<Option<String>>,
        mut heard: mpsc::UnboundedReceiver<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.generation;
        let debugger = self.debugger();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(who) = ready.await else {
                return;
            };
            let _ = this.update(cx, |this, _| {
                if this.generation == generation {
                    this.who = who;
                }
            });
            while let Some(message) = heard.next().await {
                let _ = this.update(cx, |this, cx| {
                    if this.generation != generation {
                        return;
                    }
                    match debugger.announced(&message) {
                        Some(key) => this.attach(&key, how, cx),
                        None => {
                            this.output.push((message, false));
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
    }

    /// Attaches the controlling session to the run, and pauses where it
    /// waits, or goes on to a breakpoint when started with Continue.
    fn attach(&mut self, key: &str, how: Resume, cx: &mut Context<Self>) {
        self.reached = true;
        let debugger = self.debugger();
        let attach = debugger.attach(&self.program, key);
        let sync = self.sync_breakpoints();
        let breakpoints = self.breakpoints.clone();
        let program = self.program.clone();
        let reg = self.reg.clone();
        let Some(control) = self.control.clone() else {
            return;
        };
        let job = control.run(move |conn| -> Option<Vec<Row>> {
            session::connect(conn, &reg).ok()?;
            let conn = conn.as_ref()?;
            for sql in attach.iter().chain(&sync) {
                conn.execute(sql, None).ok()?;
            }
            let state = debugger.state(&program);
            let rows = conn.query(&state, &[]).ok()?.rows;
            let line = debugger.parse_state(&rows)?.line;
            if how == Resume::Continue && !breakpoints.contains(&line) {
                let go = debugger.resume(&program, Resume::Continue, 0, &[]);
                conn.execute(&go, None).ok()?;
                return conn.query(&state, &[]).ok().map(|table| table.rows);
            }
            Some(rows)
        });
        self.after(job, cx);
    }

    /// Shows the pause the controlling session's `job` ends at; none when
    /// the run ended, which its outcome shows.
    fn after(&mut self, job: oneshot::Receiver<Option<Vec<Row>>>, cx: &mut Context<Self>) {
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let rows = job.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                if generation != this.generation || !this.running() || this.phase == Phase::Stopping
                {
                    return;
                }
                if let Some(state) = rows.and_then(|rows| this.debugger().parse_state(&rows)) {
                    this.pause(state, cx);
                }
            });
        })
        .detach();
    }

    fn pause(&mut self, state: State, cx: &mut Context<Self>) {
        self.phase = Phase::Paused;
        self.cursor = Some(state.line);
        if let Some(ix) = state.line.checked_sub(1) {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
        self.state = Some(state);
        cx.notify();
    }

    /// What gives an attached run the breakpoints set now.
    fn sync_breakpoints(&mut self) -> Vec<String> {
        let debugger = self.debugger();
        let mut sql: Vec<String> = self
            .breakpoints
            .difference(&self.applied)
            .map(|&line| debugger.breakpoint(&self.program, line, true))
            .collect();
        sql.extend(
            self.applied
                .difference(&self.breakpoints)
                .map(|&line| debugger.breakpoint(&self.program, line, false)),
        );
        self.applied = self.breakpoints.clone();
        sql
    }

    /// Stops an attached run that is not paused, from a connection of its own.
    fn cancel(&self) {
        let Some(who) = &self.who else {
            return;
        };
        let sql = self.debugger().cancel(who);
        let reg = self.reg.clone();
        drop(Session::new().run(move |conn| {
            if session::connect(conn, &reg).is_ok()
                && let Some(conn) = conn.as_ref()
            {
                let _ = conn.execute(&sql, None);
            }
        }));
    }

    /// Reads the state until the run ends, catching each pause.
    fn poll(
        &mut self,
        ready: oneshot::Receiver<Option<String>>,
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
            self.pause(state, cx);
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
        // An attached run's messages were shown as they came.
        let attached = self.attached();
        let lines = output(&outcome.results, !attached);
        if attached {
            self.output.extend(lines);
        } else {
            self.output = lines;
        }
        if let Some(error) = outcome.error {
            let stopped = error.contains(self.debugger().stopped());
            self.phase = if stopped {
                Phase::Stopped
            } else {
                Phase::Failed
            };
            let text = if stopped {
                "Stopped.".to_owned()
            } else {
                crate::connections::error_text(&error)
            };
            self.output.push((text, !stopped));
        } else {
            if attached && !self.reached {
                let why = self.debugger().unreached(&self.program, &self.reg.login);
                self.output.push((why, true));
            }
            self.output.push(("Finished.".into(), false));
        }
        cx.notify();
    }

    /// Steps or continues a paused run, or starts one; stops a running one.
    fn resume(&mut self, how: Resume, window: &mut Window, cx: &mut Context<Self>) {
        match self.phase {
            Phase::Ready | Phase::Finished | Phase::Failed | Phase::Stopped
                if how != Resume::Stop =>
            {
                self.start(how, window, cx)
            }
            Phase::Paused | Phase::Running | Phase::Starting if self.attached() => {
                let paused = self.phase == Phase::Paused;
                if how == Resume::Stop {
                    if paused {
                        self.send(self.debugger().resume(&self.program, how, 0, &[]));
                    } else {
                        self.cancel();
                    }
                    self.phase = Phase::Stopping;
                } else if paused {
                    self.advance(how, cx);
                }
                cx.notify();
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

    /// Steps or continues a paused attached run, to its next pause.
    fn advance(&mut self, how: Resume, cx: &mut Context<Self>) {
        let debugger = self.debugger();
        let sync = self.sync_breakpoints();
        let go = debugger.resume(&self.program, how, 0, &[]);
        let state = debugger.state(&self.program);
        let reg = self.reg.clone();
        let Some(control) = self.control.clone() else {
            return;
        };
        let job = control.run(move |conn| -> Option<Vec<Row>> {
            session::connect(conn, &reg).ok()?;
            let conn = conn.as_ref()?;
            for sql in &sync {
                conn.execute(sql, None).ok()?;
            }
            conn.execute(&go, None).ok()?;
            conn.query(&state, &[]).ok().map(|table| table.rows)
        });
        self.phase = Phase::Running;
        self.after(job, cx);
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
        if self.attached() {
            // An attached run takes them while paused; else at its next pause.
            if self.phase == Phase::Paused {
                for sql in self.sync_breakpoints() {
                    self.send(sql);
                }
            }
        } else if self.running() {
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
            Phase::Failed => "Ended with an error.".into(),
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
                    .child(
                        StyledText::new(self.lines[ix].clone())
                            .with_highlights(self.colors.get(ix).cloned().unwrap_or_default()),
                    ),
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

/// The results as lines: each table's columns and rows, counts, and the
/// messages unless they were shown already.
fn output(results: &[StatementResult], messages: bool) -> Vec<(String, bool)> {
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
            StatementResult::Message(text) if messages => lines.push((text.clone(), false)),
            StatementResult::Message(_) => {}
            StatementResult::Error(text) => {
                lines.push((crate::connections::error_text(&text.message), true))
            }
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
    fn server(&self) -> Option<&ServerId> {
        Some(&self.reg.id)
    }

    fn title(&self, _: &App) -> SharedString {
        self.title.clone().into()
    }
}

/// A run left paused would wait forever: closing the window stops it.
impl Drop for DebuggerWindow {
    fn drop(&mut self) {
        if self.running() && self.attached() {
            if self.phase == Phase::Paused {
                self.send(self.debugger().resume(&self.program, Resume::Stop, 0, &[]));
            } else {
                self.cancel();
            }
        } else if self.running() {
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
        self.color(cx);
        let parameters = self.render_parameters(cx).into_any_element();
        let locked = self.running();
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
                            .map(|panel| match &self.fires {
                                Some(statement) => {
                                    panel.child(grid::section("Fired By", cx)).child(
                                        v_flex().h(px(170.)).child(
                                            Editor::new(statement).readonly(locked).flex_1(),
                                        ),
                                    )
                                }
                                None => panel
                                    .child(grid::section("Parameters", cx))
                                    .child(div().h(px(170.)).child(parameters)),
                            })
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
