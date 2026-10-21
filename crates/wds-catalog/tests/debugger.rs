//! Debugs a SQL Server procedure on the test VM through two connections, as
//! the debugger window does: one runs the debug copy, the other reads where
//! it is and tells it to go on. Needs the VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test debugger -- --ignored --nocapture

use std::env;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use wds_catalog::debugger::{Program, Resume, Routine, State};
use wds_catalog::{Dialect, Row};
use wds_jdbc::{ConnectOptions, Connection, JvmOptions, StatementResult, drivers, jvm};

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

/// The MySQL and MariaDB sample: the same as SQL Server's, in their
/// language; the body is line 2 on.
const MYSQL_SAMPLE: &str =
    "create procedure waterdata.wds_debug_sample(in p_code char(5), out p_count int)
begin
  declare i int default 0;
  declare v_name varchar(60);
  declare exit handler for sqlstate '45001' set v_name = 'no such station';
  select name into v_name from stations where code = p_code;
  create temporary table if not exists wds_debug_rows (a int);
  insert into wds_debug_rows values (1), (2), (3);
  set p_count = row_count();
  drop temporary table wds_debug_rows;
  while i < 3 do
    set i = i + 1;
  end while;
  if v_name is null then
    select i as i, 'none' as name, p_count as count;
  else
    update stations set name = name where code = p_code;
    select i as i, v_name as name, p_count as count;
  end if;
end";

/// The PostgreSQL sample, the same again; its body starts after the `$$`.
const POSTGRES_SAMPLE: &str =
    "create or replace procedure hydro.wds_debug_sample(p_code char(5), out p_count int)
language plpgsql as $$
declare
  i int := 0;
  v_name varchar(60);
begin
  select name into v_name from hydro.stations where code = p_code;
  get diagnostics p_count = row_count;
  while i < 3 loop
    i := i + 1;
  end loop;
  begin
    if v_name is null then
      raise exception 'no such station';
    end if;
    update hydro.stations set name = name where code = p_code;
  exception when others then
    v_name := sqlerrm;
  end;
  raise notice 'i=%, name=%', i, v_name;
end $$";

/// The Oracle sample, the same again; a nested block is no stop.
const ORACLE_SAMPLE: &str =
    "create or replace procedure hydro.wds_debug_sample(p_code in varchar2, p_count out number) is
  i number := 0;
  v_name varchar2(60);
begin
  select max(name) into v_name from hydro.stations where code = p_code;
  p_count := sql%rowcount;
  while i < 3 loop
    i := i + 1;
  end loop;
  begin
    if v_name is null then
      raise_application_error(-20001, 'no such station');
    end if;
    update hydro.stations set name = name where code = p_code;
  exception when others then
    v_name := sqlerrm;
  end;
  dbms_output.put_line('i=' || i || ', name=' || v_name);
end;";

fn connect(dialect: Dialect) -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let host = env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into());
    let password = env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into());
    let (url, user) = match dialect {
        Dialect::MySql => (format!("jdbc:mysql://{host}:3306/waterdata"), "root"),
        Dialect::MariaDb => (format!("jdbc:mariadb://{host}:3307/waterdata"), "root"),
        Dialect::Postgres => (
            format!("jdbc:postgresql://{host}:5432/waterdata"),
            "postgres",
        ),
        Dialect::Oracle => (
            format!("jdbc:oracle:thin:@//{host}:1521/freepdb1"),
            "system",
        ),
        _ => (
            format!(
                "jdbc:sqlserver://{host}:1433;databaseName=waterdata;encrypt=true;trustServerCertificate=true"
            ),
            "sa",
        ),
    };
    wds_jdbc::connect(&ConnectOptions {
        url,
        user: Some(user.into()),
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

fn program(
    dialect: Dialect,
    conn: &Connection,
    schema: &str,
    name: &str,
    id: &str,
) -> Result<Program, String> {
    let routine = Routine {
        schema: schema.into(),
        name: name.into(),
        function: false,
        package: None,
    };
    program_of(dialect, conn, &routine, id)
}

fn program_of(
    dialect: Dialect,
    conn: &Connection,
    routine: &Routine,
    id: &str,
) -> Result<Program, String> {
    let debugger = dialect.debugger().expect("it debugs");
    let read: Vec<Vec<Row>> = debugger
        .reads(routine)
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(conn, sql, &params)
        })
        .collect();
    debugger.program(routine, &read, id)
}

/// What the run gave: its results, and the error it ended with.
struct Run {
    results: Vec<StatementResult>,
    error: Option<String>,
}

/// Runs `program` with `values`, answering each pause with `decide`; the
/// states it paused in, and how the run ended.
fn debug(
    dialect: Dialect,
    program: &Program,
    values: Vec<Option<String>>,
    breakpoints: Vec<usize>,
    mut decide: impl FnMut(&State) -> Resume,
) -> (Vec<State>, Run) {
    let debugger = dialect.debugger().unwrap();
    let (done, finished) = mpsc::channel();
    let runner = {
        let program = program.clone();
        thread::spawn(move || {
            let conn = connect(dialect);
            for sql in &program.setup {
                conn.execute(sql, None)
                    .unwrap_or_else(|err| panic!("{sql}\n{err}"));
            }
            let mut run = Run {
                results: Vec::new(),
                error: None,
            };
            let printing = dialect.server_output();
            if let Some(printing) = printing {
                conn.execute(printing.enable, None).unwrap();
            }
            for sql in dialect.debugger().unwrap().call(&program, &values, false) {
                match conn.execute(&sql, None) {
                    Ok(results) => run.results.extend(results),
                    Err(err) => run.error = Some(err.to_string()),
                }
            }
            if let Some(printing) = printing {
                let printed = rows(&conn, printing.read, &[]);
                let printed = printed[0][0].clone().unwrap_or_default();
                run.results.extend(
                    printed
                        .lines()
                        .map(|line| StatementResult::Message(line.into())),
                );
            }
            for sql in &program.cleanup {
                conn.execute(sql, None).unwrap();
            }
            done.send(()).unwrap();
            run
        })
    };
    let control = connect(dialect);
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

/// [`debug`] for a server's own debugger: the run says where to attach, and
/// each resume waits for the next pause.
fn debug_attached(
    program: &Program,
    values: Vec<Option<String>>,
    breakpoints: Vec<usize>,
    mut decide: impl FnMut(&State) -> Resume,
) -> (Vec<State>, Run) {
    let dialect = Dialect::Postgres;
    let debugger = dialect.debugger().unwrap();
    let (announce, announced) = mpsc::channel();
    let runner = {
        let program = program.clone();
        thread::spawn(move || {
            let debugger = dialect.debugger().unwrap();
            let conn = connect(dialect);
            for sql in &program.setup {
                conn.execute(sql, None)
                    .unwrap_or_else(|err| panic!("{sql}\n{err}"));
            }
            let mut run = Run {
                results: Vec::new(),
                error: None,
            };
            for sql in debugger.call(&program, &values, false) {
                let heard = |message: String| {
                    if let Some(key) = debugger.announced(&message) {
                        let _ = announce.send(key);
                    }
                };
                match conn.execute_watched(&sql, None, heard) {
                    Ok(results) => run.results.extend(results),
                    Err(err) => run.error = Some(err.to_string()),
                }
            }
            run
        })
    };
    let Ok(key) = announced.recv_timeout(Duration::from_secs(60)) else {
        let run = runner.join().unwrap();
        panic!(
            "the run said nowhere to attach: {:?} {:?}",
            run.error, run.results
        );
    };
    let control = connect(dialect);
    for sql in debugger.attach(program, &key) {
        control.execute(&sql, None).unwrap();
    }
    for &line in &breakpoints {
        control
            .execute(&debugger.breakpoint(program, line, true), None)
            .unwrap();
    }
    let mut paused = Vec::new();
    while let Ok(table) = control.query(&debugger.state(program), &[]) {
        let state = debugger.parse_state(&table.rows).expect("a state");
        let how = decide(&state);
        paused.push(state);
        let resumed = control.execute(&debugger.resume(program, how, 0, &[]), None);
        if how == Resume::Stop || resumed.is_err() {
            break;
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
    let conn = connect(Dialect::SqlServer);
    let _ = conn.execute("drop procedure if exists hydro.wds_debug_sample", None);
    conn.execute(SAMPLE, None).unwrap();
    let program = program(Dialect::SqlServer, &conn, "hydro", "wds_debug_sample", "t1").unwrap();
    assert_eq!(program.parameters.len(), 2);
    assert!(program.parameters[1].output);
    let values = vec![Some("'ZZ999'".to_owned()), Some("NULL".to_owned())];

    // Step through every statement.
    let (states, run) = debug(Dialect::SqlServer, &program, values.clone(), vec![], |_| {
        Resume::Step
    });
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
    let program =
        self::program(Dialect::SqlServer, &conn, "hydro", "wds_debug_sample", "t2").unwrap();
    let (states, run) = debug(
        Dialect::SqlServer,
        &program,
        values.clone(),
        vec![8, 15],
        |_| Resume::Continue,
    );
    assert_eq!(lines(&states), [3, 8, 8, 8, 15], "{:?}", run.error);

    // Stop halfway: the run ends with the debugger's error, the copy goes.
    let program =
        self::program(Dialect::SqlServer, &conn, "hydro", "wds_debug_sample", "t3").unwrap();
    let (states, run) = debug(Dialect::SqlServer, &program, values, vec![], |state| {
        if state.line == 5 {
            Resume::Stop
        } else {
            Resume::Step
        }
    });
    assert_eq!(lines(&states), [3, 4, 5]);
    let error = run.error.expect("stopped");
    assert!(
        error.contains(Dialect::SqlServer.debugger().unwrap().stopped()),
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
    let conn = connect(Dialect::SqlServer);
    let native = program(Dialect::SqlServer, &conn, "hydro", "set_live_reading", "n").unwrap_err();
    assert!(native.contains("Natively compiled"), "{native}");
    let missing =
        program(Dialect::SqlServer, &conn, "hydro", "no_such_procedure", "m").unwrap_err();
    assert!(missing.contains("not there"), "{missing}");
    // The sample's procedures make copies the server accepts.
    for name in [
        "acknowledge_alerts",
        "load_readings",
        "refresh_daily_summary",
    ] {
        let program = program(Dialect::SqlServer, &conn, "hydro", name, "c").unwrap();
        let copy = program.setup.last().unwrap();
        conn.execute(copy, None)
            .unwrap_or_else(|err| panic!("{name}: {err}\n{copy}"));
        conn.execute(&program.cleanup[0], None).unwrap();
    }
}

/// The same on MySQL and MariaDB: steps, breakpoints, stopping, the OUT
/// parameter, and nothing of the debugger left after.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn mysql_and_mariadb_step_continue_and_stop() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in [Dialect::MySql, Dialect::MariaDb] {
        let conn = connect(dialect);
        let _ = conn.execute("drop procedure if exists waterdata.wds_debug_sample", None);
        conn.execute(MYSQL_SAMPLE, None).unwrap();
        let values = vec![Some("'ZZ999'".to_owned()), None];
        let program = program(dialect, &conn, "waterdata", "wds_debug_sample", "m1").unwrap();
        assert!(program.source.starts_with(
            "CREATE PROCEDURE `wds_debug_sample`(IN `p_code` char(5), OUT `p_count` int"
        ));
        let (states, run) = debug(dialect, &program, values.clone(), vec![], |_| Resume::Step);
        assert_eq!(
            lines(&states),
            [6, 7, 8, 9, 10, 11, 12, 12, 12, 14, 15],
            "{dialect:?} {:?}",
            run.error
        );
        let last = states.last().unwrap();
        assert_eq!(variable(last, "i"), Some("3"));
        assert_eq!(variable(last, "v_name"), None);
        assert_eq!(
            variable(last, "p_count"),
            Some("3"),
            "ROW_COUNT() reads the insert's"
        );
        assert!(run.error.is_none(), "{dialect:?} {:?}", run.error);
        let tables: Vec<_> = run
            .results
            .iter()
            .filter_map(|r| match r {
                StatementResult::Rows(table) => Some(table),
                _ => None,
            })
            .collect();
        assert_eq!(tables[0].rows[0][1].as_deref(), Some("none"), "{dialect:?}");
        assert_eq!(
            tables.last().unwrap().rows[0][0].as_deref(),
            Some("3"),
            "the OUT parameter"
        );

        let program = self::program(dialect, &conn, "waterdata", "wds_debug_sample", "m2").unwrap();
        let (states, _) = debug(dialect, &program, values.clone(), vec![12, 15], |_| {
            Resume::Continue
        });
        assert_eq!(lines(&states), [6, 12, 12, 12, 15], "{dialect:?}");

        let program = self::program(dialect, &conn, "waterdata", "wds_debug_sample", "m3").unwrap();
        let (states, run) = debug(dialect, &program, values, vec![], |state| {
            if state.line == 11 {
                Resume::Stop
            } else {
                Resume::Step
            }
        });
        assert_eq!(lines(&states), [6, 7, 8, 9, 10, 11]);
        assert!(
            run.error
                .expect("stopped")
                .contains("Stopped in the debugger.")
        );
        let left = rows(
            &conn,
            "select count(*) from information_schema.routines where routine_schema = 'waterdata' and routine_name like 'wds\\_%' and routine_name <> 'wds_debug_sample'",
            &[],
        );
        assert_eq!(left[0][0].as_deref(), Some("0"), "{dialect:?}");
        let tables = rows(
            &conn,
            "select count(*) from information_schema.tables where table_schema = 'waterdata' and table_name like 'wds\\_%'",
            &[],
        );
        assert_eq!(tables[0][0].as_deref(), Some("0"), "{dialect:?}");
        conn.execute("drop procedure waterdata.wds_debug_sample", None)
            .unwrap();
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn postgres_steps_continues_and_stops() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dialect = Dialect::Postgres;
    let conn = connect(dialect);
    // Not in the sample's schema, which other tests script.
    conn.execute(
        "create extension if not exists pldbgapi schema public",
        None,
    )
    .unwrap();
    conn.execute(POSTGRES_SAMPLE, None).unwrap();
    let name = "wds_debug_sample(IN p_code character, OUT p_count integer)";
    let debugger = dialect.debugger().unwrap();
    let routine = Routine {
        schema: "hydro".into(),
        name: name.into(),
        function: false,
        package: None,
    };
    let read: Vec<Vec<Row>> = debugger
        .reads(&routine)
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(&conn, sql, &params)
        })
        .collect();
    let unmet: Vec<_> = debugger
        .requirements(&read)
        .into_iter()
        .filter(|r| !r.met)
        .collect();
    assert!(unmet.is_empty(), "{unmet:?}");
    let program = self::program(dialect, &conn, "hydro", name, "p1").unwrap();
    assert!(program.source.starts_with(
        "CREATE OR REPLACE PROCEDURE hydro.wds_debug_sample(IN p_code character, OUT p_count integer) LANGUAGE plpgsql AS $$\ndeclare"
    ));
    assert_eq!(program.stops, [6, 7, 8, 9, 12, 13, 15, 17, 19]);
    let values = vec![Some("'ZZ999'".to_owned()), None];

    let (states, run) = debug_attached(&program, values.clone(), vec![], |_| Resume::Step);
    assert_eq!(
        lines(&states),
        [6, 7, 8, 9, 9, 9, 12, 13, 17, 19],
        "{:?}",
        run.error
    );
    for line in lines(&states) {
        assert!(program.stops.contains(&line), "line {line} is no stop");
    }
    let last = states.last().unwrap();
    assert_eq!(variable(last, "i"), Some("3"));
    assert_eq!(variable(last, "v_name"), Some("no such station"));
    assert_eq!(variable(last, "p_count"), Some("0"));
    assert!(run.error.is_none(), "{:?}", run.error);
    let messages: Vec<_> = run
        .results
        .iter()
        .filter_map(|r| match r {
            StatementResult::Message(m) => Some(m.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        messages.contains(&"i=3, name=no such station"),
        "{messages:?}"
    );

    let (states, _) = debug_attached(&program, values.clone(), vec![9, 19], |_| Resume::Continue);
    assert_eq!(lines(&states), [6, 9, 9, 9, 19]);

    let (states, run) = debug_attached(&program, values, vec![], |state| {
        if state.line == 12 {
            Resume::Stop
        } else {
            Resume::Step
        }
    });
    assert_eq!(lines(&states), [6, 7, 8, 9, 9, 9, 12]);
    assert!(run.error.expect("stopped").contains(debugger.stopped()));
    conn.execute("drop procedure hydro.wds_debug_sample(char, out int)", None)
        .unwrap();
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn postgres_debugs_a_trigger_by_firing_it() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dialect = Dialect::Postgres;
    let conn = connect(dialect);
    conn.execute(
        "create extension if not exists pldbgapi schema public",
        None,
    )
    .unwrap();
    let program = self::program(dialect, &conn, "hydro", "raise_alert()", "t1").unwrap();
    let fires = program.fires.clone().expect("a trigger's routine is fired");
    assert!(
        fires.starts_with("insert into hydro.measurements (station_id, measured_at, level"),
        "{fires}"
    );
    assert!(program.parameters.is_empty());
    let statement = "insert into hydro.measurements (station_id, measured_at, level) \
                     values ((select min(station_id) from hydro.stations), now(), 999)";
    let before = rows(&conn, "select count(*) from hydro.measurements", &[]);
    let (states, run) = debug_attached(&program, vec![Some(statement.into())], vec![], |_| {
        Resume::Stop
    });
    assert_eq!(lines(&states), [5], "{:?}", run.error);
    assert_eq!(variable(&states[0], "status"), Some("red"));
    assert!(
        states[0]
            .variables
            .iter()
            .all(|(name, _)| !name.starts_with("tg_")),
        "{:?}",
        states[0].variables
    );
    assert!(
        run.error
            .expect("stopped")
            .contains(dialect.debugger().unwrap().stopped())
    );
    let after = rows(&conn, "select count(*) from hydro.measurements", &[]);
    assert_eq!(before, after, "the stopped insert left nothing");
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn oracle_steps_continues_and_stops() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dialect = Dialect::Oracle;
    let conn = connect(dialect);
    conn.execute(ORACLE_SAMPLE, None).unwrap();
    let values = vec![Some("'ZZ999'".to_owned()), None];
    let program = program(dialect, &conn, "HYDRO", "WDS_DEBUG_SAMPLE", "o1").unwrap();
    assert!(
        program
            .source
            .starts_with("CREATE OR REPLACE procedure wds_debug_sample(p_code in varchar2"),
        "{}",
        program.source
    );
    let (states, run) = debug(dialect, &program, values.clone(), vec![], |_| Resume::Step);
    assert_eq!(
        lines(&states),
        [5, 6, 7, 8, 8, 8, 11, 12, 16, 18],
        "{:?}",
        run.error
    );
    let last = states.last().unwrap();
    assert_eq!(variable(last, "I"), Some("3"));
    assert_eq!(variable(last, "V_NAME"), Some("ORA-20001: no such station"));
    assert_eq!(
        variable(last, "P_COUNT"),
        Some("1"),
        "SQL%ROWCOUNT reads the select's"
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
    assert_eq!(
        tables[0].rows[0][0].as_deref(),
        Some("1"),
        "the OUT parameter"
    );
    assert!(
        run.results.iter().any(|r| matches!(r,
            StatementResult::Message(line) if line == "i=3, name=ORA-20001: no such station")),
        "DBMS_OUTPUT: {:?}",
        run.results
    );

    let program = self::program(dialect, &conn, "HYDRO", "WDS_DEBUG_SAMPLE", "o2").unwrap();
    let (states, _) = debug(dialect, &program, values.clone(), vec![8, 18], |_| {
        Resume::Continue
    });
    assert_eq!(lines(&states), [5, 8, 8, 8, 18]);

    let program = self::program(dialect, &conn, "HYDRO", "WDS_DEBUG_SAMPLE", "o3").unwrap();
    let (states, run) = debug(dialect, &program, values, vec![], |state| {
        if state.line == 12 {
            Resume::Stop
        } else {
            Resume::Step
        }
    });
    assert_eq!(
        lines(&states),
        [5, 6, 7, 8, 8, 8, 11, 12],
        "the handler does not catch it"
    );
    assert!(
        run.error
            .expect("stopped")
            .contains("Stopped in the debugger.")
    );

    conn.execute(
        "create or replace function hydro.wds_debug_twice(p_n number) return number is
begin
  return p_n * 2;
end;",
        None,
    )
    .unwrap();
    let program = self::program(dialect, &conn, "HYDRO", "WDS_DEBUG_TWICE", "o4").unwrap();
    let (states, run) = debug(dialect, &program, vec![Some("21".into())], vec![], |_| {
        Resume::Step
    });
    assert_eq!(lines(&states), [3], "{:?}", run.error);
    let result = run.results.iter().rev().find_map(|r| match r {
        StatementResult::Rows(table) => Some(table),
        _ => None,
    });
    assert_eq!(result.unwrap().rows[0][0].as_deref(), Some("42"));

    let left = rows(
        &conn,
        "select owner || '.' || object_name from all_objects where owner in ('HYDRO', 'SYSTEM') and (object_name like 'WDS\\_DEBUG\\_O%' escape '\\' or object_name like 'WDS\\__\\_O%' escape '\\')",
        &[],
    );
    assert!(left.is_empty(), "left behind: {left:?}");
    conn.execute("drop procedure hydro.wds_debug_sample", None)
        .unwrap();
    conn.execute("drop function hydro.wds_debug_twice", None)
        .unwrap();
}

/// Every routine of the sample schema makes a debug copy that compiles.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn oracle_instruments_every_routine() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dialect = Dialect::Oracle;
    let conn = connect(dialect);
    let routines = rows(
        &conn,
        "select object_name from all_objects where owner = 'HYDRO' and object_type in ('PROCEDURE', 'FUNCTION') and object_name not like 'WDS%' order by 1",
        &[],
    );
    assert!(routines.len() >= 8, "{routines:?}");
    let mut failed = Vec::new();
    for (ix, routine) in routines.iter().enumerate() {
        let name = routine[0].clone().unwrap();
        let program = match program(dialect, &conn, "HYDRO", &name, &format!("e{ix}")) {
            Ok(program) => program,
            Err(err) if name == "SPREAD" => {
                assert!(err.contains("no body of its own"), "{err}");
                continue;
            }
            Err(err) => {
                failed.push(format!("{name}: {err}"));
                continue;
            }
        };
        for sql in &program.setup {
            if let Err(err) = conn.execute(sql, None) {
                failed.push(format!("{name}: {err}"));
                break;
            }
        }
        for sql in &program.cleanup {
            let _ = conn.execute(sql, None);
        }
    }
    // And every member of its packages.
    let members = rows(
        &conn,
        "select object_name, procedure_name, nvl(overload, '') from all_procedures where owner = 'HYDRO' and object_type = 'PACKAGE' and procedure_name is not null and object_name not like 'WDS%' order by 1, 2",
        &[],
    );
    assert!(members.len() >= 5, "{members:?}");
    for (ix, member) in members.iter().enumerate() {
        let text = |ix: usize| member[ix].clone().unwrap_or_default();
        let routine = Routine {
            schema: "HYDRO".into(),
            name: text(1),
            function: false,
            package: Some((text(0), text(2))),
        };
        let label = format!("{}.{}", text(0), text(1));
        let program = match program_of(dialect, &conn, &routine, &format!("m{ix}")) {
            Ok(program) => program,
            Err(err) => {
                failed.push(format!("{label}: {err}"));
                continue;
            }
        };
        for sql in &program.setup {
            if let Err(err) = conn.execute(sql, None) {
                failed.push(format!("{label}: {err}"));
                break;
            }
        }
        for sql in &program.cleanup {
            let _ = conn.execute(sql, None);
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");

    // A pipelined function runs as a table.
    let program = program(dialect, &conn, "HYDRO", "STATION_STATS", "p1").unwrap();
    let values = vec![
        Some("'DU001'".to_owned()),
        Some("timestamp '2026-08-01 00:00:00'".to_owned()),
        Some("timestamp '2026-09-01 00:00:00'".to_owned()),
    ];
    let (states, run) = debug(dialect, &program, values, vec![11], |_| Resume::Continue);
    assert_eq!(lines(&states), [4, 11], "{:?}", run.error);
    assert_eq!(variable(&states[0], "P_CODE"), Some("DU001"));
    let table = run.results.iter().find_map(|r| match r {
        StatementResult::Rows(table) => Some(table),
        _ => None,
    });
    assert_eq!(table.expect("its rows").rows[0][0].as_deref(), Some("744"));
}

const ORACLE_PACKAGE: &str = "create or replace package hydro.wds_debug_pkg is
  g_calls number := 0;
  procedure bump(p_by in number, p_total out number);
  function twice(p_n number) return number;
end wds_debug_pkg;";

/// Line 1 is the body's header; its member `bump` calls `twice`.
const ORACLE_PACKAGE_BODY: &str = "create or replace package body hydro.wds_debug_pkg is
  g_last number;
  function twice(p_n number) return number is
  begin
    return p_n * 2;
  end twice;
  procedure bump(p_by in number, p_total out number) is
    v number;
  begin
    v := twice(p_by);
    g_calls := g_calls + 1;
    g_last := v;
    p_total := wds_debug_pkg.g_calls + v;
  end bump;
begin
  g_calls := 10;
end wds_debug_pkg;";

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn oracle_debugs_a_package_member() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dialect = Dialect::Oracle;
    let conn = connect(dialect);
    conn.execute(ORACLE_PACKAGE, None).unwrap();
    conn.execute(ORACLE_PACKAGE_BODY, None).unwrap();
    let member = |name: &str| Routine {
        schema: "HYDRO".into(),
        name: name.into(),
        function: name == "TWICE",
        package: Some(("WDS_DEBUG_PKG".into(), String::new())),
    };
    let program = program_of(dialect, &conn, &member("BUMP"), "k1").unwrap();
    assert!(
        program
            .source
            .starts_with("CREATE OR REPLACE package body wds_debug_pkg is\n"),
        "{}",
        program.source
    );
    let (states, run) = debug(
        dialect,
        &program,
        vec![Some("5".into()), None],
        vec![],
        |_| Resume::Step,
    );
    assert_eq!(
        lines(&states),
        [16, 10, 5, 11, 12, 13],
        "the package starts, then steps into twice: {:?}",
        run.error
    );
    let last = states.last().unwrap();
    assert_eq!(variable(last, "G_CALLS"), Some("11"));
    assert_eq!(variable(last, "G_LAST"), Some("10"));
    assert_eq!(variable(last, "V"), Some("10"));
    let table = run.results.iter().find_map(|r| match r {
        StatementResult::Rows(table) => Some(table),
        _ => None,
    });
    assert_eq!(
        table.expect("the OUT parameter").rows[0][0].as_deref(),
        Some("21"),
        "it names itself, and reads the copy's"
    );

    let program = program_of(dialect, &conn, &member("TWICE"), "k2").unwrap();
    let (states, run) = debug(dialect, &program, vec![Some("21".into())], vec![5], |_| {
        Resume::Continue
    });
    assert_eq!(lines(&states), [16, 5], "{:?}", run.error);
    let result = run.results.iter().find_map(|r| match r {
        StatementResult::Rows(table) => Some(table),
        _ => None,
    });
    assert_eq!(result.unwrap().rows[0][0].as_deref(), Some("42"));
    let left = rows(
        &conn,
        "select object_name from all_objects where owner = 'HYDRO' and object_name like 'WDS\\_DEBUG\\_K%' escape '\\'",
        &[],
    );
    assert!(left.is_empty(), "{left:?}");
    conn.execute("drop package hydro.wds_debug_pkg", None)
        .unwrap();
}

/// Every procedure of the sample databases makes a debug copy that the
/// server takes.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn copies_every_procedure() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut failed = Vec::new();
    for (dialect, list) in [
        (
            Dialect::SqlServer,
            "select schema_name(schema_id), name from sys.procedures where is_ms_shipped = 0 and name not like 'wds%' order by 1, 2",
        ),
        (
            Dialect::SqlServer,
            "select schema_name(schema_id), name from sys.objects where type in ('FN', 'IF', 'TF') and is_ms_shipped = 0 order by 1, 2",
        ),
        (
            Dialect::MySql,
            "select routine_schema, routine_name from information_schema.routines where routine_type = 'PROCEDURE' and routine_schema = 'waterdata' and routine_name not like 'wds%' order by 2",
        ),
        (
            Dialect::MariaDb,
            "select routine_schema, routine_name from information_schema.routines where routine_type = 'PROCEDURE' and routine_schema = 'waterdata' and routine_name not like 'wds%' order by 2",
        ),
    ] {
        let conn = connect(dialect);
        let procedures = rows(&conn, list, &[]);
        assert!(!procedures.is_empty(), "{dialect:?}");
        for (ix, procedure) in procedures.iter().enumerate() {
            let (schema, name) = (procedure[0].clone().unwrap(), procedure[1].clone().unwrap());
            let label = format!("{dialect:?} {schema}.{name}");
            let program = match program(dialect, &conn, &schema, &name, &format!("c{ix}")) {
                Ok(program) => program,
                Err(err) if err.contains("Natively compiled") => continue,
                Err(err) => {
                    failed.push(format!("{label}: {err}"));
                    continue;
                }
            };
            for sql in &program.setup {
                if let Err(err) = conn.execute(sql, None) {
                    failed.push(format!("{label}: {err}"));
                    break;
                }
            }
            for sql in &program.cleanup {
                let _ = conn.execute(sql, None);
            }
        }
        eprintln!("{dialect:?}: {} procedures", procedures.len());
    }
    assert!(failed.is_empty(), "{failed:#?}");

    // A function's copy gives its result back.
    let dialect = Dialect::SqlServer;
    let conn = connect(dialect);
    let program = program(dialect, &conn, "hydro", "cm_to_m", "f1").unwrap();
    let (states, run) = debug(dialect, &program, vec![Some("150".into())], vec![], |_| {
        Resume::Step
    });
    assert_eq!(states.len(), 1, "{:?}", run.error);
    let first_rows = |run: &Run| {
        run.results
            .iter()
            .find_map(|r| match r {
                StatementResult::Rows(table) => Some(table.rows.clone()),
                _ => None,
            })
            .unwrap_or_default()
    };
    assert_eq!(first_rows(&run)[0][0].as_deref(), Some("1.500"));
    for (name, values) in [
        ("flood_periods", vec![Some("'DU001'".to_owned())]),
        (
            "station_stats",
            vec![
                Some("'DU001'".to_owned()),
                Some("'2026-08-01'".to_owned()),
                Some("'2026-09-01'".to_owned()),
            ],
        ),
    ] {
        let program = self::program(dialect, &conn, "hydro", name, "f2").unwrap();
        let (states, run) = debug(dialect, &program, values, vec![], |_| Resume::Continue);
        assert!(
            !states.is_empty() && run.error.is_none(),
            "{name}: {:?}",
            run.error
        );
        assert!(
            run.results
                .iter()
                .any(|r| matches!(r, StatementResult::Rows(t) if !t.columns.is_empty())),
            "{name}: its rows"
        );
    }

    // MySQL's and MariaDB's functions too.
    for dialect in [Dialect::MySql, Dialect::MariaDb] {
        let conn = connect(dialect);
        let functions = rows(
            &conn,
            "select routine_name from information_schema.routines where routine_type = 'FUNCTION' and routine_schema = 'waterdata' order by 1",
            &[],
        );
        assert!(!functions.is_empty(), "{dialect:?}");
        for (ix, function) in functions.iter().enumerate() {
            let name = function[0].clone().unwrap();
            let routine = Routine {
                schema: "waterdata".into(),
                name: name.clone(),
                function: true,
                package: None,
            };
            let program = match program_of(dialect, &conn, &routine, &format!("g{ix}")) {
                Ok(program) => program,
                Err(err) if err.contains("aggregate") => continue,
                Err(err) => {
                    failed.push(format!("{dialect:?} {name}: {err}"));
                    continue;
                }
            };
            for sql in &program.setup {
                if let Err(err) = conn.execute(sql, None) {
                    failed.push(format!("{dialect:?} {name}: {err}"));
                    break;
                }
            }
            for sql in &program.cleanup {
                let _ = conn.execute(sql, None);
            }
        }
        let routine = Routine {
            schema: "waterdata".into(),
            name: "cm_to_m".into(),
            function: true,
            package: None,
        };
        let program = program_of(dialect, &conn, &routine, "g9").unwrap();
        let (states, run) = debug(dialect, &program, vec![Some("150".into())], vec![], |_| {
            Resume::Step
        });
        assert_eq!(states.len(), 1, "{dialect:?} {:?}", run.error);
        assert_eq!(
            first_rows(&run)[0][0].as_deref(),
            Some("1.500"),
            "{dialect:?}"
        );
    }
    assert!(failed.is_empty(), "{failed:#?}");

    // A body of one statement still gives its rows.
    let dialect = Dialect::MySql;
    let conn = connect(dialect);
    let program = self::program(dialect, &conn, "waterdata", "station_stats", "s1").unwrap();
    let values = vec![
        Some("'DU001'".to_owned()),
        Some("'2026-08-01'".to_owned()),
        Some("'2026-09-01'".to_owned()),
    ];
    let (states, run) = debug(dialect, &program, values, vec![], |_| Resume::Step);
    assert_eq!(states.len(), 1, "{:?}", run.error);
    let table = run.results.iter().find_map(|r| match r {
        StatementResult::Rows(table) => Some(table),
        _ => None,
    });
    assert!(!table.expect("its rows").rows.is_empty());
}
