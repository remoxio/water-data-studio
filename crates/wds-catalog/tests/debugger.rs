//! Debugs a SQL Server procedure on the test VM through two connections, as
//! the debugger window does: one runs the debug copy, the other reads where
//! it is and tells it to go on. Needs the VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test debugger -- --ignored --nocapture

use std::env;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use wds_catalog::debugger::{Program, Resume, State};
use wds_catalog::{Dialect, Row};
use wds_jdbc::{ConnectOptions, Connection, JvmOptions, StatementResult, drivers, jvm};

const DIALECT: Dialect = Dialect::SqlServer;

static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

const SAMPLE: &str =
    "create procedure hydro.wds_debug_sample @code char(5), @count int = null output as
begin
  set nocount on;
  declare @i int = 0, @name varchar(60);
  select @name = name from hydro.stations where code = @code;
  set @count = @@rowcount;
  while @i < 3
    set @i = @i + 1;
  begin try
    if @name is null
      throw 50001, 'no such station', 1;
    update hydro.stations set name = name where code = @code;
  end try
  begin catch
    set @name = error_message();
  end catch
  select @i as i, @name as name, @count as count;
end";

fn connect() -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let host = env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into());
    let password = env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into());
    wds_jdbc::connect(&ConnectOptions {
        url: format!(
            "jdbc:sqlserver://{host}:1433;databaseName=waterdata;encrypt=true;trustServerCertificate=true"
        ),
        user: Some("sa".into()),
        password: Some(password),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .expect("connects")
}

fn rows(conn: &Connection, sql: &str, params: &[&str]) -> Vec<Row> {
    conn.query(sql, params)
        .unwrap_or_else(|err| panic!("{sql}\n{err}"))
        .rows
}

fn program(conn: &Connection, schema: &str, name: &str, id: &str) -> Result<Program, String> {
    let debugger = DIALECT.debugger().expect("SQL Server debugs");
    let read: Vec<Vec<Row>> = debugger
        .reads(schema, name)
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(conn, sql, &params)
        })
        .collect();
    debugger.program(schema, name, &read, id)
}

/// What the run gave: its results, and the error it ended with.
struct Run {
    results: Vec<StatementResult>,
    error: Option<String>,
}

/// Runs `program` with `values`, answering each pause with `decide`; the
/// states it paused in, and how the run ended.
fn debug(
    program: &Program,
    values: Vec<Option<String>>,
    breakpoints: Vec<usize>,
    mut decide: impl FnMut(&State) -> Resume,
) -> (Vec<State>, Run) {
    let debugger = DIALECT.debugger().unwrap();
    let (done, finished) = mpsc::channel();
    let runner = {
        let program = program.clone();
        thread::spawn(move || {
            let conn = connect();
            for sql in &program.setup {
                conn.execute(sql, None)
                    .unwrap_or_else(|err| panic!("{sql}\n{err}"));
            }
            let mut run = Run {
                results: Vec::new(),
                error: None,
            };
            for sql in DIALECT.debugger().unwrap().call(&program, &values, false) {
                match conn.execute(&sql, None) {
                    Ok(results) => run.results.extend(results),
                    Err(err) => run.error = Some(err.to_string()),
                }
            }
            for sql in &program.cleanup {
                conn.execute(sql, None).unwrap();
            }
            done.send(()).unwrap();
            run
        })
    };
    let control = connect();
    let mut paused = Vec::new();
    let mut handled = 0;
    let started = Instant::now();
    while finished.try_recv().is_err() {
        assert!(started.elapsed() < Duration::from_secs(60), "the run hangs");
        thread::sleep(Duration::from_millis(30));
        // Not there before the setup.
        let Ok(table) = control.query(&debugger.state(program), &[]) else {
            continue;
        };
        let Some(state) = debugger.parse_state(&table.rows) else {
            continue;
        };
        if state.paused && state.arrived > handled {
            handled = state.arrived;
            let how = decide(&state);
            paused.push(state);
            let sql = debugger.resume(program, how, handled, &breakpoints);
            control.execute(&sql, None).unwrap();
        }
    }
    (paused, runner.join().unwrap())
}

fn lines(states: &[State]) -> Vec<usize> {
    states.iter().map(|s| s.line).collect()
}

fn variable<'a>(state: &'a State, name: &str) -> Option<&'a str> {
    state
        .variables
        .iter()
        .find(|(n, _)| n == name)
        .and_then(|(_, value)| value.as_deref())
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn steps_continues_and_stops() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let _ = conn.execute("drop procedure if exists hydro.wds_debug_sample", None);
    conn.execute(SAMPLE, None).unwrap();
    let program = program(&conn, "hydro", "wds_debug_sample", "t1").unwrap();
    assert_eq!(program.parameters.len(), 2);
    assert!(program.parameters[1].output);
    let values = vec![Some("'ZZ999'".to_owned()), Some("NULL".to_owned())];

    // Step through every statement.
    let (states, run) = debug(&program, values.clone(), vec![], |_| Resume::Step);
    assert_eq!(
        lines(&states),
        [3, 4, 5, 6, 7, 8, 8, 8, 10, 11, 15, 17],
        "{:?}",
        run.error
    );
    let last = states.last().unwrap();
    assert_eq!(variable(last, "@i"), Some("3"));
    assert_eq!(variable(last, "@name"), Some("no such station"));
    assert_eq!(
        variable(last, "@count"),
        Some("0"),
        "@@rowcount reads the select's"
    );
    assert!(run.error.is_none(), "{:?}", run.error);
    let tables: Vec<_> = run
        .results
        .iter()
        .filter_map(|r| match r {
            StatementResult::Rows(table) => Some(table),
            _ => None,
        })
        .collect();
    assert_eq!(tables[0].rows[0][0].as_deref(), Some("3"));
    // The return value, then the OUTPUT parameter.
    assert_eq!(tables.last().unwrap().rows[0][1].as_deref(), Some("0"));

    // Continue from breakpoint to breakpoint.
    let program = self::program(&conn, "hydro", "wds_debug_sample", "t2").unwrap();
    let (states, run) = debug(&program, values.clone(), vec![8, 15], |_| Resume::Continue);
    assert_eq!(lines(&states), [3, 8, 8, 8, 15], "{:?}", run.error);

    // Stop halfway: the run ends with the debugger's error, the copy goes.
    let program = self::program(&conn, "hydro", "wds_debug_sample", "t3").unwrap();
    let (states, run) = debug(&program, values, vec![], |state| {
        if state.line == 5 {
            Resume::Stop
        } else {
            Resume::Step
        }
    });
    assert_eq!(lines(&states), [3, 4, 5]);
    let error = run.error.expect("stopped");
    assert!(
        error.contains(DIALECT.debugger().unwrap().stopped()),
        "{error}"
    );
    let left = rows(
        &conn,
        "select count(*) from sys.objects where name like 'wds_debug_t%'",
        &[],
    );
    assert_eq!(left[0][0].as_deref(), Some("0"));
    conn.execute("drop procedure hydro.wds_debug_sample", None)
        .unwrap();
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn tells_what_cannot_be_debugged() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let native = program(&conn, "hydro", "set_live_reading", "n").unwrap_err();
    assert!(native.contains("Natively compiled"), "{native}");
    let missing = program(&conn, "hydro", "no_such_procedure", "m").unwrap_err();
    assert!(missing.contains("not there"), "{missing}");
    // The sample's procedures make copies the server accepts.
    for name in [
        "acknowledge_alerts",
        "load_readings",
        "refresh_daily_summary",
    ] {
        let program = program(&conn, "hydro", name, "c").unwrap();
        let copy = program.setup.last().unwrap();
        conn.execute(copy, None)
            .unwrap_or_else(|err| panic!("{name}: {err}\n{copy}"));
        conn.execute(&program.cleanup[0], None).unwrap();
    }
}
