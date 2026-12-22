//! JDBC over JNI: loading drivers, opening connections, running SQL.
//!
//! Every driver gets its own `URLClassLoader`, so drivers are loaded on
//! demand from their jars and different drivers (or driver versions) never
//! see each other's classes. `DriverManager` is bypassed on purpose: it only
//! sees drivers on the JVM's own class path.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use jni::objects::{Global, JByteArray, JObject, JObjectArray, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};

use crate::drivers;
use crate::error::{Error, Result};
use crate::java::{call_string, call_string_at, take_exception, to_rust_string, with_env};
use crate::spatial::{self, Spatial};

#[derive(Debug, Clone, Default)]
pub struct ConnectOptions {
    /// JDBC URL, e.g. `jdbc:postgresql://localhost:5432/postgres`.
    pub url: String,
    pub user: Option<String>,
    pub password: Option<String>,
    /// Extra driver properties, e.g. `("ssl", "true")`.
    pub properties: Vec<(String, String)>,
    /// Overrides the driver class picked from the URL.
    pub driver_class: Option<String>,
    /// Overrides the jars picked from the URL. Relative paths are resolved
    /// against `drivers_dir`.
    pub jars: Vec<PathBuf>,
    pub drivers_dir: PathBuf,
}

#[derive(Debug, Clone)]
pub struct ServerInfo {
    pub product_name: String,
    pub product_version: String,
    pub major_version: i32,
    pub minor_version: i32,
    pub driver_name: String,
    pub driver_version: String,
}

#[derive(Debug, Clone, Default)]
pub struct Column {
    pub name: String,
    pub type_name: String,
    /// Its `java.sql.Types` code.
    pub sql_type: i32,
    /// The server numbers it: identity, serial, auto_increment.
    pub auto_increment: bool,
    pub source: Source,
    /// Its values are summaries, as [`Values::Summary`] reads them.
    pub summarized: bool,
}

/// A cell of a statement's results, to read again: its `result`-th result
/// set's row `row`, column `column`, all counted from 0.
#[derive(Debug, Clone)]
pub struct ValueAt {
    pub sql: String,
    pub result: usize,
    pub row: usize,
    pub column: usize,
}

#[derive(Debug, Clone)]
pub enum ValueData {
    Bytes(Vec<u8>),
    Text(String),
}

/// A value read again, up to a limit: what was read, and its whole size
/// in bytes or characters.
#[derive(Debug, Clone)]
pub struct Value {
    pub data: ValueData,
    pub size: i64,
}

impl Value {
    /// The whole value was read.
    pub fn whole(&self) -> bool {
        let read = match &self.data {
            ValueData::Bytes(bytes) => bytes.len(),
            ValueData::Text(text) => text.encode_utf16().count(),
        };
        read as i64 >= self.size
    }
}

/// How a statement's results give binary, LOB and XML values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Values {
    /// Whole: binary as `0x` and its bytes in hex.
    #[default]
    Whole,
    /// Without reading them whole: `kind:size:start`, the kind `binary`,
    /// `text` or `xml`, the size in bytes or characters (-1 unknown) and the
    /// first bytes in hex.
    Summary,
}

/// The table column a result column's values come from, as far as the
/// driver tells; empty parts it does not tell, or for an expression.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Source {
    pub catalog: String,
    pub schema: String,
    pub table: String,
    pub column: String,
}

/// Rows of one result set, every value rendered by `ResultSet.getString`.
#[derive(Debug, Clone)]
pub struct ResultTable {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Option<String>>>,
    /// More rows were available than the requested maximum.
    pub truncated: bool,
}

/// One result of a SQL batch; a script can produce several.
#[derive(Debug, Clone)]
pub enum StatementResult {
    Rows(ResultTable),
    UpdateCount(i64),
    /// What the server told along the way: a notice, a PRINT, a warning.
    Message(String),
    /// A statement of the batch that failed while the others ran on, as
    /// SQL Server runs them; a batch that fails on its own is an `Err`.
    Error(StatementError),
}

impl StatementResult {
    pub fn error(&self) -> Option<&StatementError> {
        match self {
            Self::Error(err) => Some(err),
            _ => None,
        }
    }
}

/// Why one statement of a batch failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementError {
    pub message: String,
    pub sql_state: Option<String>,
}

impl std::fmt::Display for StatementError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<&Error> for StatementError {
    fn from(err: &Error) -> Self {
        let sql_state = match err {
            Error::Java { sql_state, .. } => sql_state.clone(),
            _ => None,
        };
        Self {
            message: err.to_string(),
            sql_state,
        }
    }
}

impl From<StatementError> for Error {
    fn from(err: StatementError) -> Self {
        Error::Java {
            message: err.message,
            sql_state: err.sql_state,
        }
    }
}

/// `results`, unless one of their statements failed: then the first
/// failure. For work that must succeed whole.
pub fn checked(results: Vec<StatementResult>) -> Result<Vec<StatementResult>> {
    match results.iter().find_map(StatementResult::error) {
        Some(err) => Err(err.clone().into()),
        None => Ok(results),
    }
}

#[derive(Debug, Clone)]
pub struct DriverInfo {
    pub class: String,
    /// `major.minor` as reported by the driver.
    pub version: String,
    /// Whether the driver claims the URL it was probed with.
    pub accepts_url: bool,
}

/// A property a driver takes, as the driver describes it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DriverProperty {
    pub name: String,
    /// Its default, or what the URL gives it.
    pub value: String,
    pub required: bool,
    pub description: String,
    /// The values it takes; empty when it takes any.
    pub choices: Vec<String>,
}

type DriverKey = (String, Vec<PathBuf>);

/// How often a watched statement's warnings are read.
const WATCH: Duration = Duration::from_millis(50);
/// The errors of one batch read before the rest of it is given up.
const MAX_ERRORS: usize = 256;
/// SQL Server's `TYPE_SS_SERVER_CURSOR_FORWARD_ONLY` and JDBC's
/// `CONCUR_READ_ONLY`.
const SERVER_CURSOR: i32 = 2004;
const READ_ONLY: i32 = 1007;
/// The drivers, by their classes' packages, whose batches run on after a
/// statement fails, the server's way: SQL Server's and Sybase's.
const READS_ON: [&str; 3] = [
    "com.microsoft.sqlserver.",
    "com.sybase.",
    "net.sourceforge.jtds.",
];

/// Loaded `java.sql.Driver` instances, keyed by driver class and jars.
static DRIVERS: Mutex<BTreeMap<DriverKey, Arc<Global<JObject<'static>>>>> =
    Mutex::new(BTreeMap::new());

/// Opens a connection. The JVM must already be running (see [`crate::jvm::start`]).
pub fn connect(opts: &ConnectOptions) -> Result<Connection> {
    let (class, jars) = resolve_driver(opts)?;
    with_env(|env| {
        let driver = load_driver(env, &class, &jars)?;
        let loader = enter_loader(env, driver.as_ref())?;

        let props = env.new_object(jni_str!("java/util/Properties"), jni_sig!("()V"), &[])?;
        let credentials = [("user", &opts.user), ("password", &opts.password)]
            .into_iter()
            .filter_map(|(key, value)| value.as_deref().map(|v| (key, v)));
        let extra = opts
            .properties
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()));
        for (key, value) in credentials.chain(extra) {
            let key = env.new_string(key)?;
            let value = env.new_string(value)?;
            env.call_method(
                &props,
                jni_str!("setProperty"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/Object;"),
                &[JValue::Object(&key), JValue::Object(&value)],
            )?;
        }

        let url = env.new_string(&opts.url)?;
        let conn = env
            .call_method(
                driver.as_ref(),
                jni_str!("connect"),
                jni_sig!("(Ljava/lang/String;Ljava/util/Properties;)Ljava/sql/Connection;"),
                &[JValue::Object(&url), JValue::Object(&props)],
            )?
            .l()?;
        // Per the JDBC contract, `connect` returns null for URLs it does not handle.
        if conn.is_null() {
            return Err(Error::UrlNotAccepted(class.clone(), opts.url.clone()));
        }
        Ok(Connection {
            inner: env.new_global_ref(conn)?,
            loader: env.new_global_ref(loader)?,
            multiple_results: Cell::new(None),
            cursors: RefCell::default(),
            auto_commit: Cell::new(true),
            uncertain: Cell::new(false),
            canceller: RefCell::default(),
            reader: Cell::new(None),
        })
    })
}

/// The properties the driver of `opts.url` takes, as it lists them for
/// that URL.
pub fn driver_properties(opts: &ConnectOptions) -> Result<Vec<DriverProperty>> {
    let (class, jars) = resolve_driver(opts)?;
    with_env(|env| {
        let driver = load_driver(env, &class, &jars)?;
        enter_loader(env, driver.as_ref())?;
        let props = env.new_object(jni_str!("java/util/Properties"), jni_sig!("()V"), &[])?;
        let url = env.new_string(&opts.url)?;
        let infos = env
            .call_method(
                driver.as_ref(),
                jni_str!("getPropertyInfo"),
                jni_sig!(
                    "(Ljava/lang/String;Ljava/util/Properties;)[Ljava/sql/DriverPropertyInfo;"
                ),
                &[JValue::Object(&url), JValue::Object(&props)],
            )?
            .l()?;
        if infos.is_null() {
            return Ok(Vec::new());
        }
        let infos = JObjectArray::<JObject>::cast_local(env, infos)?;
        let mut properties = Vec::new();
        for ix in 0..infos.len(env)? {
            let info = infos.get_element(env, ix)?;
            let required = env
                .get_field(&info, jni_str!("required"), jni_sig!("Z"))?
                .z()?;
            let choices = env
                .get_field(&info, jni_str!("choices"), jni_sig!("[Ljava/lang/String;"))?
                .l()?;
            let choices = if choices.is_null() {
                Vec::new()
            } else {
                let choices = JObjectArray::<JObject>::cast_local(env, choices)?;
                let mut list = Vec::new();
                for ix in 0..choices.len(env)? {
                    let choice = choices.get_element(env, ix)?;
                    list.extend(to_rust_string(env, choice)?);
                }
                list
            };
            let property = DriverProperty {
                name: string_field(env, &info, jni_str!("name"))?,
                value: string_field(env, &info, jni_str!("value"))?,
                required,
                description: string_field(env, &info, jni_str!("description"))?,
                choices,
            };
            // MySQL's driver tells some twice: the described one is kept.
            match properties
                .iter_mut()
                .find(|p: &&mut DriverProperty| p.name == property.name)
            {
                Some(told) if told.description.is_empty() => *told = property,
                Some(_) => {}
                None => properties.push(property),
            }
        }
        Ok(properties)
    })
}

fn string_field(env: &mut Env, obj: &JObject, name: &jni::strings::JNIStr) -> Result<String> {
    let value = env
        .get_field(obj, name, jni_sig!("Ljava/lang/String;"))?
        .l()?;
    Ok(to_rust_string(env, value)?.unwrap_or_default())
}

/// Makes the driver's class loader the thread's, and returns it.
fn enter_loader<'local>(env: &mut Env<'local>, driver: &JObject) -> Result<JObject<'local>> {
    let class_object = env
        .call_method(
            driver,
            jni_str!("getClass"),
            jni_sig!("()Ljava/lang/Class;"),
            &[],
        )?
        .l()?;
    let loader = env
        .call_method(
            &class_object,
            jni_str!("getClassLoader"),
            jni_sig!("()Ljava/lang/ClassLoader;"),
            &[],
        )?
        .l()?;
    use_loader(env, &loader)?;
    Ok(loader)
}

/// Loads the driver for `opts.url` without connecting.
pub fn probe_driver(opts: &ConnectOptions) -> Result<DriverInfo> {
    let (class, jars) = resolve_driver(opts)?;
    with_env(|env| {
        let driver = load_driver(env, &class, &jars)?;
        let driver = driver.as_ref();
        let major = env
            .call_method(driver, jni_str!("getMajorVersion"), jni_sig!("()I"), &[])?
            .i()?;
        let minor = env
            .call_method(driver, jni_str!("getMinorVersion"), jni_sig!("()I"), &[])?
            .i()?;
        let url = env.new_string(&opts.url)?;
        let accepts_url = env
            .call_method(
                driver,
                jni_str!("acceptsURL"),
                jni_sig!("(Ljava/lang/String;)Z"),
                &[JValue::Object(&url)],
            )?
            .z()?;
        Ok(DriverInfo {
            class: class.clone(),
            version: format!("{major}.{minor}"),
            accepts_url,
        })
    })
}

fn resolve_driver(opts: &ConnectOptions) -> Result<(String, Vec<PathBuf>)> {
    let spec = drivers::for_url(&opts.url);
    let unknown = || Error::UnknownDriver(opts.url.clone());

    let class = match &opts.driver_class {
        Some(class) => class.clone(),
        None => spec.ok_or_else(unknown)?.class.to_owned(),
    };
    let jars: Vec<PathBuf> = if opts.jars.is_empty() {
        spec.ok_or_else(unknown)?
            .jars
            .iter()
            .map(PathBuf::from)
            .collect()
    } else {
        opts.jars.clone()
    };
    for jar in &jars {
        // A bare name is in the drivers folder, which downloads it if needed.
        if jar.components().count() == 1
            && let Some(name) = jar.to_str()
        {
            crate::download::ensure(&opts.drivers_dir, name)?;
        }
    }
    // `join` keeps absolute paths as they are.
    let jars: Vec<PathBuf> = jars
        .into_iter()
        .map(|jar| opts.drivers_dir.join(jar))
        .collect();
    if let Some(missing) = jars.iter().find(|jar| !jar.is_file()) {
        return Err(Error::DriverJarMissing(missing.clone()));
    }
    Ok((class, jars))
}

/// Returns the driver instance, creating its class loader on first use.
fn load_driver(
    env: &mut Env,
    class: &str,
    jars: &[PathBuf],
) -> Result<Arc<Global<JObject<'static>>>> {
    let mut cache = DRIVERS.lock().unwrap_or_else(PoisonError::into_inner);
    let key = (class.to_owned(), jars.to_vec());
    if let Some(driver) = cache.get(&key) {
        return Ok(driver.clone());
    }

    let urls =
        env.new_object_array(jars.len() as i32, jni_str!("java/net/URL"), JObject::null())?;
    for (i, jar) in jars.iter().enumerate() {
        let path = env.new_string(jar.to_string_lossy())?;
        let file = env.new_object(
            jni_str!("java/io/File"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(&path)],
        )?;
        let uri = env
            .call_method(&file, jni_str!("toURI"), jni_sig!("()Ljava/net/URI;"), &[])?
            .l()?;
        let url = env
            .call_method(&uri, jni_str!("toURL"), jni_sig!("()Ljava/net/URL;"), &[])?
            .l()?;
        urls.set_element(env, i, &url)?;
    }
    let parent = env
        .call_static_method(
            jni_str!("java/lang/ClassLoader"),
            jni_str!("getSystemClassLoader"),
            jni_sig!("()Ljava/lang/ClassLoader;"),
            &[],
        )?
        .l()?;
    let loader = env.new_object(
        jni_str!("java/net/URLClassLoader"),
        jni_sig!("([Ljava/net/URL;Ljava/lang/ClassLoader;)V"),
        &[JValue::Object(&urls), JValue::Object(&parent)],
    )?;

    let name = env.new_string(class)?;
    let driver_class = env
        .call_static_method(
            jni_str!("java/lang/Class"),
            jni_str!("forName"),
            jni_sig!("(Ljava/lang/String;ZLjava/lang/ClassLoader;)Ljava/lang/Class;"),
            &[
                JValue::Object(&name),
                JValue::from(true),
                JValue::Object(&loader),
            ],
        )?
        .l()?;
    let no_types = env.new_object_array(0, jni_str!("java/lang/Class"), JObject::null())?;
    let ctor = env
        .call_method(
            &driver_class,
            jni_str!("getDeclaredConstructor"),
            jni_sig!("([Ljava/lang/Class;)Ljava/lang/reflect/Constructor;"),
            &[JValue::Object(&no_types)],
        )?
        .l()?;
    let no_args = env.new_object_array(0, jni_str!("java/lang/Object"), JObject::null())?;
    let driver = env
        .call_method(
            &ctor,
            jni_str!("newInstance"),
            jni_sig!("([Ljava/lang/Object;)Ljava/lang/Object;"),
            &[JValue::Object(&no_args)],
        )?
        .l()?;

    let driver = Arc::new(env.new_global_ref(driver)?);
    cache.insert(key, driver.clone());
    Ok(driver)
}

/// Makes `loader` the current thread's context class loader. Threads
/// attached from Rust have none, and some drivers find their resources
/// through it (the Cassandra driver its configuration).
fn use_loader(env: &mut Env, loader: &JObject) -> Result<()> {
    let thread = env
        .call_static_method(
            jni_str!("java/lang/Thread"),
            jni_str!("currentThread"),
            jni_sig!("()Ljava/lang/Thread;"),
            &[],
        )?
        .l()?;
    env.call_method(
        &thread,
        jni_str!("setContextClassLoader"),
        jni_sig!("(Ljava/lang/ClassLoader;)V"),
        &[JValue::Object(loader)],
    )?;
    Ok(())
}

/// An open `java.sql.Connection`, closed on drop.
///
/// It can move between threads but is deliberately not `Sync`: JDBC
/// connections are not safe to use from several threads at once.
pub struct Connection {
    inner: Global<JObject<'static>>,
    /// The driver's class loader.
    loader: Global<JObject<'static>>,
    /// The driver's `supportsMultipleResultSets`, once asked.
    multiple_results: Cell<Option<bool>>,
    cursors: RefCell<HashMap<u64, Open>>,
    /// As last set; a new connection's is on.
    auto_commit: Cell<bool>,
    /// A commit or rollback failed: what its transaction did is not known.
    uncertain: Cell<bool>,
    canceller: RefCell<Option<Canceller>>,
    reader: Cell<Option<Reader>>,
}

/// Answers some of [`Connection::query`]'s statements itself, `None` for the
/// others: a server's catalog read another way.
pub type Reader = fn(&Connection, &str, &[&str]) -> Option<Result<ResultTable>>;

/// Cancels the statement a connection runs, from another thread.
#[derive(Clone, Default)]
pub struct Canceller(Arc<Mutex<Option<Global<JObject<'static>>>>>, Arc<AtomicBool>);

impl Canceller {
    /// Asks the server to stop the statement running now, if one is; it
    /// then fails with the server's message. Waits while the driver asks.
    pub fn cancel(&self) {
        self.1.store(true, Ordering::Release);
        let running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(stmt) = running.as_ref() {
            let _ = with_env(|env| {
                if env
                    .call_method(stmt, jni_str!("cancel"), jni_sig!("()V"), &[])
                    .is_err()
                {
                    env.exception_clear();
                }
                Ok(())
            });
        }
    }

    fn set(&self, stmt: Option<Global<JObject<'static>>>) {
        if stmt.is_some() {
            self.1.store(false, Ordering::Release);
        }
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = stmt;
    }
}

/// A point in a transaction to roll back to, leaving what ran before it.
pub struct Savepoint(Global<JObject<'static>>);

/// Unique across connections, so none reads another's.
static CURSOR_IDS: AtomicU64 = AtomicU64::new(0);

/// A query's rows still to read, by [`Connection::fetch`]: its result set
/// stays open till read to its end or closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cursor(u64);

/// An open result set, on the row after those read.
struct Open {
    stmt: Global<JObject<'static>>,
    rs: Global<JObject<'static>>,
    kinds: Vec<Option<Reading>>,
}

impl Connection {
    /// Statements run from now on can be stopped by `canceller`.
    pub fn cancelled_by(&self, canceller: Canceller) {
        *self.canceller.borrow_mut() = Some(canceller);
    }

    /// `f` runs `stmt`, which the canceller can stop meanwhile.
    fn cancellable<T>(
        &self,
        env: &mut Env,
        stmt: &JObject,
        f: impl FnOnce(&mut Env) -> Result<T>,
    ) -> Result<T> {
        let canceller = self.canceller.borrow().clone();
        let Some(canceller) = canceller else {
            return f(env);
        };
        canceller.set(Some(env.new_global_ref(stmt)?));
        let done = f(env);
        canceller.set(None);
        done
    }

    pub fn server_info(&self) -> Result<ServerInfo> {
        with_env(|env| {
            let md = env
                .call_method(
                    &self.inner,
                    jni_str!("getMetaData"),
                    jni_sig!("()Ljava/sql/DatabaseMetaData;"),
                    &[],
                )?
                .l()?;
            Ok(ServerInfo {
                product_name: call_string(env, &md, jni_str!("getDatabaseProductName"))?
                    .unwrap_or_default(),
                product_version: call_string(env, &md, jni_str!("getDatabaseProductVersion"))?
                    .unwrap_or_default(),
                major_version: env
                    .call_method(
                        &md,
                        jni_str!("getDatabaseMajorVersion"),
                        jni_sig!("()I"),
                        &[],
                    )?
                    .i()?,
                minor_version: env
                    .call_method(
                        &md,
                        jni_str!("getDatabaseMinorVersion"),
                        jni_sig!("()I"),
                        &[],
                    )?
                    .i()?,
                driver_name: call_string(env, &md, jni_str!("getDriverName"))?.unwrap_or_default(),
                driver_version: call_string(env, &md, jni_str!("getDriverVersion"))?
                    .unwrap_or_default(),
            })
        })
    }

    fn multiple_results(&self) -> Result<bool> {
        if let Some(multiple) = self.multiple_results.get() {
            return Ok(multiple);
        }
        let multiple = with_env(|env| {
            let md = env
                .call_method(
                    &self.inner,
                    jni_str!("getMetaData"),
                    jni_sig!("()Ljava/sql/DatabaseMetaData;"),
                    &[],
                )?
                .l()?;
            Ok(env
                .call_method(
                    &md,
                    jni_str!("supportsMultipleResultSets"),
                    jni_sig!("()Z"),
                    &[],
                )?
                .z()?)
        })?;
        self.multiple_results.set(Some(multiple));
        Ok(multiple)
    }

    /// Executes SQL and collects every result it produces. Each result set
    /// keeps at most `max_rows` rows (`None` for all of them).
    pub fn execute(&self, sql: &str, max_rows: Option<usize>) -> Result<Vec<StatementResult>> {
        self.execute_as(sql, max_rows, Values::Whole)
    }

    /// [`Self::execute`], failing when any statement of the batch failed,
    /// though the others ran.
    pub fn execute_checked(
        &self,
        sql: &str,
        max_rows: Option<usize>,
    ) -> Result<Vec<StatementResult>> {
        checked(self.execute(sql, max_rows)?)
    }

    /// Up to `limit` bytes or characters of the value at `at`, read again
    /// by running its statement; `None` for NULL.
    pub fn read_value(&self, at: &ValueAt, limit: usize) -> Result<Option<Value>> {
        self.with_value(at, |env, rs, column, binary| {
            let stream = value_stream(env, rs, column, binary)?;
            let Some(stream) = stream else {
                return Ok(None);
            };
            Ok(Some(match (stream, binary) {
                (Some(stream), true) => {
                    let (bytes, size) = read_stream(env, &stream, limit)?;
                    Value {
                        data: ValueData::Bytes(bytes),
                        size,
                    }
                }
                (Some(reader), false) => {
                    let (text, size) = read_reader(env, &reader, limit)?;
                    Value {
                        data: ValueData::Text(text),
                        size,
                    }
                }
                // A driver without streams: the value whole.
                (None, _) => match read_raw(env, rs, column)? {
                    Some(Raw::Bytes(bytes)) => Value {
                        size: bytes.len() as i64,
                        data: ValueData::Bytes(bytes),
                    },
                    Some(Raw::Text(text)) => Value {
                        size: text.encode_utf16().count() as i64,
                        data: ValueData::Text(text),
                    },
                    None => return Ok(None),
                },
            }))
        })
    }

    /// Writes the value at `at`, read again, to `path` as it streams;
    /// its length in bytes.
    pub fn save_value(&self, at: &ValueAt, path: &Path) -> Result<u64> {
        let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
        let written = self.with_value(at, |env, rs, column, binary| {
            match value_stream(env, rs, column, binary)? {
                None => Ok(0),
                Some(Some(stream)) if binary => write_stream(env, &stream, &mut file),
                Some(Some(reader)) => write_reader(env, &reader, &mut file),
                Some(None) => {
                    let bytes = match read_raw(env, rs, column)? {
                        Some(Raw::Bytes(bytes)) => bytes,
                        Some(Raw::Text(text)) => text.into_bytes(),
                        None => Vec::new(),
                    };
                    file.write_all(&bytes)?;
                    Ok(bytes.len() as u64)
                }
            }
        })?;
        file.flush()?;
        Ok(written)
    }

    /// Runs `at`'s statement and hands `f` its result set on `at`'s row,
    /// the column's number and whether it is binary.
    fn with_value<T>(
        &self,
        at: &ValueAt,
        f: impl FnOnce(&mut Env, &JObject, i32, bool) -> Result<T>,
    ) -> Result<T> {
        with_env(|env| {
            use_loader(env, &self.loader)?;
            let stmt = env
                .call_method(
                    &self.inner,
                    jni_str!("createStatement"),
                    jni_sig!("()Ljava/sql/Statement;"),
                    &[],
                )?
                .l()?;
            let read = value_at(env, &stmt, at, f).map_err(|err| take_exception(env, err));
            if env
                .call_method(&stmt, jni_str!("close"), jni_sig!("()V"), &[])
                .is_err()
            {
                env.exception_clear();
            }
            read
        })
    }

    /// [`Self::execute`], reading binary, LOB and XML values as `values` says.
    pub fn execute_as(
        &self,
        sql: &str,
        max_rows: Option<usize>,
        values: Values,
    ) -> Result<Vec<StatementResult>> {
        let multiple = self.multiple_results()?;
        with_env(|env| {
            use_loader(env, &self.loader)?;
            let stmt = env
                .call_method(
                    &self.inner,
                    jni_str!("createStatement"),
                    jni_sig!("()Ljava/sql/Statement;"),
                    &[],
                )?
                .l()?;
            let results = self
                .cancellable(env, &stmt, |env| {
                    run_statement(env, &stmt, sql, max_rows, multiple, values, None)
                })
                .map(|(results, _)| results)
                .map_err(|err| take_exception(env, err));
            // Release the statement even when execution failed.
            if env
                .call_method(&stmt, jni_str!("close"), jni_sig!("()V"), &[])
                .is_err()
            {
                env.exception_clear();
            }
            results
        })
    }

    /// [`Self::execute_as`] for one query that only reads, reading `page`
    /// rows of its first result set: with more, the result set stays open
    /// for [`Self::fetch`]. SQL Server's is a server cursor, so other
    /// statements can run meanwhile without its driver reading the rest
    /// first; a query that cannot be one, as FOR JSON, runs again whole.
    pub fn execute_paged(
        &self,
        sql: &str,
        page: usize,
        max_rows: Option<usize>,
        values: Values,
    ) -> Result<(Vec<StatementResult>, Option<Cursor>)> {
        let multiple = self.multiple_results()?;
        let paged = with_env(|env| {
            use_loader(env, &self.loader)?;
            let class = env.get_object_class(&self.inner)?;
            let driver = call_string(env, &class, jni_str!("getName"))?.unwrap_or_default();
            let server_cursor = driver.starts_with("com.microsoft.sqlserver.");
            let stmt = match server_cursor {
                true => env.call_method(
                    &self.inner,
                    jni_str!("createStatement"),
                    jni_sig!("(II)Ljava/sql/Statement;"),
                    &[JValue::Int(SERVER_CURSOR), JValue::Int(READ_ONLY)],
                ),
                false => env.call_method(
                    &self.inner,
                    jni_str!("createStatement"),
                    jni_sig!("()Ljava/sql/Statement;"),
                    &[],
                ),
            }?
            .l()?;
            let ran = self
                .cancellable(env, &stmt, |env| {
                    run_statement(env, &stmt, sql, max_rows, multiple, values, Some(page))
                })
                .map_err(|err| take_exception(env, err));
            let stopped = self
                .canceller
                .borrow()
                .as_ref()
                .is_some_and(|c| c.1.load(Ordering::Acquire));
            let (results, open) = match ran {
                Ok(ran) => ran,
                // Tried again without a server cursor, unless stopped.
                Err(_) if server_cursor && !stopped => {
                    close_quietly(env, &stmt);
                    return Ok(None);
                }
                Err(err) => {
                    close_quietly(env, &stmt);
                    return Err(err);
                }
            };
            let Some((rs, kinds)) = open else {
                close_quietly(env, &stmt);
                return Ok(Some((results, None)));
            };
            let id = CURSOR_IDS.fetch_add(1, Ordering::Relaxed);
            let stmt = env.new_global_ref(&stmt)?;
            self.cursors
                .borrow_mut()
                .insert(id, Open { stmt, rs, kinds });
            Ok(Some((results, Some(Cursor(id)))))
        })?;
        match paged {
            Some(paged) => Ok(paged),
            None => Ok((self.execute_as(sql, max_rows, values)?, None)),
        }
    }

    /// The next `rows` rows of `cursor`, and whether more follow. At its
    /// end, or failing, it is closed.
    pub fn fetch(&self, cursor: Cursor, rows: usize) -> Result<(Vec<Vec<Option<String>>>, bool)> {
        let Some(open) = self.cursors.borrow_mut().remove(&cursor.0) else {
            return Err(Error::Gone("The rows are closed.".into()));
        };
        with_env(|env| {
            use_loader(env, &self.loader)?;
            let read = self
                .cancellable(env, &open.stmt, |env| {
                    read_rows(env, &open.rs, &open.kinds, Some(rows), true)
                })
                .map_err(|err| take_exception(env, err));
            match read {
                Ok((rows, true)) => {
                    self.cursors.borrow_mut().insert(cursor.0, open);
                    Ok((rows, true))
                }
                read => {
                    close_quietly(env, &open.stmt);
                    read
                }
            }
        })
    }

    /// Closes `cursor`, its rows not read.
    pub fn close_cursor(&self, cursor: Cursor) {
        if let Some(open) = self.cursors.borrow_mut().remove(&cursor.0) {
            let _ = with_env(|env| {
                close_quietly(env, &open.stmt);
                Ok(())
            });
        }
    }

    /// Closes every cursor left open.
    pub fn close_cursors(&self) {
        let ids: Vec<u64> = self.cursors.borrow().keys().copied().collect();
        for id in ids {
            self.close_cursor(Cursor(id));
        }
    }

    /// [`Self::execute`], handing each message to `heard` as soon as the
    /// server sends it, while the statement still runs. The results have
    /// them too.
    pub fn execute_watched(
        &self,
        sql: &str,
        max_rows: Option<usize>,
        heard: impl FnMut(String) + Send,
    ) -> Result<Vec<StatementResult>> {
        self.execute_stoppable(sql, max_rows, heard, &AtomicBool::new(false))
    }

    /// [`Self::execute_watched`], cancelled once `stop` is set.
    pub fn execute_stoppable(
        &self,
        sql: &str,
        max_rows: Option<usize>,
        heard: impl FnMut(String) + Send,
        stop: &AtomicBool,
    ) -> Result<Vec<StatementResult>> {
        let multiple = self.multiple_results()?;
        with_env(|env| {
            use_loader(env, &self.loader)?;
            let stmt = env
                .call_method(
                    &self.inner,
                    jni_str!("createStatement"),
                    jni_sig!("()Ljava/sql/Statement;"),
                    &[],
                )?
                .l()?;
            let watched = env.new_global_ref(&stmt)?;
            let done = AtomicBool::new(false);
            let results = thread::scope(|scope| {
                let (watched, done) = (&watched, &done);
                scope.spawn(move || watch(watched, done, stop, heard));
                let results =
                    run_statement(env, &stmt, sql, max_rows, multiple, Values::Whole, None)
                        .map(|(results, _)| results)
                        .map_err(|err| take_exception(env, err));
                done.store(true, Ordering::Release);
                results
            });
            if env
                .call_method(&stmt, jni_str!("close"), jni_sig!("()V"), &[])
                .is_err()
            {
                env.exception_clear();
            }
            results
        })
    }

    /// Runs a statement as an update: for driver commands that give no
    /// result, as SQLite's RESTORE.
    pub fn execute_update(&self, sql: &str) -> Result<i64> {
        with_env(|env| {
            use_loader(env, &self.loader)?;
            let stmt = env
                .call_method(
                    &self.inner,
                    jni_str!("createStatement"),
                    jni_sig!("()Ljava/sql/Statement;"),
                    &[],
                )?
                .l()?;
            let sql = env.new_string(sql)?;
            let count = self
                .cancellable(env, &stmt, |env| {
                    env.call_method(
                        &stmt,
                        jni_str!("executeUpdate"),
                        jni_sig!("(Ljava/lang/String;)I"),
                        &[JValue::Object(&sql)],
                    )
                    .and_then(|count| count.i())
                    .map_err(Error::from)
                })
                .map_err(|err| take_exception(env, err));
            if env
                .call_method(&stmt, jni_str!("close"), jni_sig!("()V"), &[])
                .is_err()
            {
                env.exception_clear();
            }
            Ok(i64::from(count?))
        })
    }

    /// Starts a transaction: what runs next is kept by [`Self::commit`] or
    /// undone by [`Self::rollback`].
    pub fn begin(&self) -> Result<()> {
        self.set_auto_commit(false)
    }

    pub fn commit(&self) -> Result<()> {
        self.end_transaction(true)
    }

    pub fn rollback(&self) -> Result<()> {
        self.end_transaction(false)
    }

    /// Ends the transaction; statements commit on their own again. Auto
    /// commit stays off when the end fails, as turning it on would commit
    /// what waits.
    fn end_transaction(&self, commit: bool) -> Result<()> {
        self.end(commit)?;
        self.set_auto_commit(true)
            .inspect_err(|_| self.uncertain.set(true))
    }

    /// Commits or rolls back what ran since the last end; auto commit
    /// stays as it is. When that fails, the connection is
    /// [uncertain](Self::is_uncertain).
    pub fn end(&self, commit: bool) -> Result<()> {
        with_env(|env| {
            let how = if commit {
                jni_str!("commit")
            } else {
                jni_str!("rollback")
            };
            env.call_method(&self.inner, how, jni_sig!("()V"), &[])
                .map(drop)
                .map_err(|err| take_exception(env, err.into()))
        })
        .inspect_err(|_| self.uncertain.set(true))
    }

    /// A commit or rollback failed, so what the transaction kept is not
    /// known: the connection is for closing, not for more work.
    pub fn is_uncertain(&self) -> bool {
        self.uncertain.get()
    }

    /// Work kept whole or not at all, in a transaction of its own when
    /// statements commit as they end, else back to a savepoint in the
    /// one open, which stays open.
    pub fn transaction(&self) -> Result<Transaction<'_>> {
        let point = match self.auto_commit.get() {
            true => {
                self.begin()?;
                None
            }
            false => Some(self.savepoint()?),
        };
        Ok(Transaction {
            conn: self,
            point,
            open: true,
        })
    }

    /// Whether each statement commits as it ends; off, they wait for
    /// [`Self::end`]. Turning it on commits what waits.
    pub fn set_auto_commit(&self, on: bool) -> Result<()> {
        if self.auto_commit.get() == on {
            return Ok(());
        }
        with_env(|env| {
            env.call_method(
                &self.inner,
                jni_str!("setAutoCommit"),
                jni_sig!("(Z)V"),
                &[JValue::Bool(on)],
            )
            .map(drop)
            .map_err(|err| take_exception(env, err.into()))
        })?;
        self.auto_commit.set(on);
        Ok(())
    }

    pub fn auto_commit(&self) -> bool {
        self.auto_commit.get()
    }

    /// Marks the open transaction here, for [`Self::rollback_to`].
    pub fn savepoint(&self) -> Result<Savepoint> {
        with_env(|env| {
            let point = env
                .call_method(
                    &self.inner,
                    jni_str!("setSavepoint"),
                    jni_sig!("()Ljava/sql/Savepoint;"),
                    &[],
                )
                .and_then(|point| point.l())
                .map_err(|err| take_exception(env, err.into()))?;
            Ok(Savepoint(env.new_global_ref(point)?))
        })
    }

    /// Undoes what ran since `point`; the transaction stays open. When
    /// that fails, the connection is [uncertain](Self::is_uncertain).
    pub fn rollback_to(&self, point: &Savepoint) -> Result<()> {
        with_env(|env| {
            env.call_method(
                &self.inner,
                jni_str!("rollback"),
                jni_sig!("(Ljava/sql/Savepoint;)V"),
                &[JValue::Object(&point.0)],
            )
            .map(drop)
            .map_err(|err| take_exception(env, err.into()))
        })
        .inspect_err(|_| self.uncertain.set(true))
    }

    /// Runs a query and hands its rows to `rows` as they are fetched,
    /// `chunk` at a time, with the columns; `rows` returns false to stop.
    /// Some drivers fetch that way only in a transaction (PostgreSQL), or
    /// not at all (MySQL reads every row first).
    pub fn query_chunks(
        &self,
        sql: &str,
        chunk: usize,
        mut rows: impl FnMut(&[Column], Vec<Vec<Option<String>>>) -> bool,
    ) -> Result<()> {
        let chunk = chunk.max(1);
        with_env(|env| {
            use_loader(env, &self.loader)?;
            let stmt = env
                .call_method(
                    &self.inner,
                    jni_str!("createStatement"),
                    jni_sig!("()Ljava/sql/Statement;"),
                    &[],
                )?
                .l()?;
            let done = run_chunks(env, &stmt, sql, chunk, &mut rows)
                .map_err(|err| take_exception(env, err));
            if env
                .call_method(&stmt, jni_str!("close"), jni_sig!("()V"), &[])
                .is_err()
            {
                env.exception_clear();
            }
            done
        })
    }

    pub fn read_with(&self, reader: Reader) {
        self.reader.set(Some(reader));
    }

    /// Runs one query whose `?` placeholders are bound, in order, to
    /// `params` as strings, and returns all its rows. Use this whenever
    /// values come from outside the SQL text.
    pub fn query(&self, sql: &str, params: &[&str]) -> Result<ResultTable> {
        if let Some(read) = self
            .reader
            .get()
            .and_then(|reader| reader(self, sql, params))
        {
            return read;
        }
        with_env(|env| {
            use_loader(env, &self.loader)?;
            let sql = env.new_string(sql)?;
            let stmt = env
                .call_method(
                    &self.inner,
                    jni_str!("prepareStatement"),
                    jni_sig!("(Ljava/lang/String;)Ljava/sql/PreparedStatement;"),
                    &[JValue::Object(&sql)],
                )?
                .l()?;
            let rows = self
                .cancellable(env, &stmt, |env| run_prepared(env, &stmt, params))
                .map_err(|err| take_exception(env, err));
            // Release the statement even when the query failed.
            if env
                .call_method(&stmt, jni_str!("close"), jni_sig!("()V"), &[])
                .is_err()
            {
                env.exception_clear();
            }
            rows
        })
    }
}

fn run_prepared(env: &mut Env, stmt: &JObject, params: &[&str]) -> Result<ResultTable> {
    for (i, param) in params.iter().enumerate() {
        let value = env.new_string(param)?;
        env.call_method(
            stmt,
            jni_str!("setString"),
            jni_sig!("(ILjava/lang/String;)V"),
            &[JValue::Int(i as i32 + 1), JValue::Object(&value)],
        )?;
    }
    let rs = env
        .call_method(
            stmt,
            jni_str!("executeQuery"),
            jni_sig!("()Ljava/sql/ResultSet;"),
            &[],
        )?
        .l()?;
    read_result_set(env, &rs, None, None)
}

/// See [`Connection::transaction`]. Dropped neither committed nor rolled
/// back, it is rolled back.
pub struct Transaction<'c> {
    conn: &'c Connection,
    /// In a transaction that was open already.
    point: Option<Savepoint>,
    open: bool,
}

impl Transaction<'_> {
    /// Keeps what ran: committed, or in the open transaction.
    pub fn commit(mut self) -> Result<()> {
        self.open = false;
        match self.point {
            Some(_) => Ok(()),
            None => self.conn.end_transaction(true),
        }
    }

    /// Undoes what ran. When that fails, the connection is
    /// [uncertain](Connection::is_uncertain), and what ran may be kept.
    pub fn rollback(mut self) -> Result<()> {
        self.open = false;
        self.undo()
    }

    fn undo(&self) -> Result<()> {
        match &self.point {
            Some(point) => self.conn.rollback_to(point),
            None => self.conn.end_transaction(false),
        }
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = self.undo();
        }
    }
}

impl Drop for Connection {
    /// What waits for a commit is rolled back: some drivers, as Oracle's,
    /// would commit it on close. When that cannot be, the connection is
    /// aborted, which commits nothing.
    fn drop(&mut self) {
        let Ok(vm) = JavaVM::singleton() else { return };
        let (auto_commit, uncertain) = (self.auto_commit.get(), self.uncertain.get());
        let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
            let rolled_back = auto_commit
                || env
                    .call_method(&self.inner, jni_str!("rollback"), jni_sig!("()V"), &[])
                    .is_ok();
            if !rolled_back {
                env.exception_clear();
            }
            if (uncertain || !rolled_back) && abort(env, &self.inner).is_ok() {
                return Ok(());
            }
            env.exception_clear();
            env.call_method(&self.inner, jni_str!("close"), jni_sig!("()V"), &[])?;
            Ok(())
        });
    }
}

/// `Connection.abort`, on the common pool; not every driver has it.
fn abort(env: &mut Env, conn: &JObject) -> jni::errors::Result<()> {
    let pool = env
        .call_static_method(
            jni_str!("java/util/concurrent/ForkJoinPool"),
            jni_str!("commonPool"),
            jni_sig!("()Ljava/util/concurrent/ForkJoinPool;"),
            &[],
        )?
        .l()?;
    env.call_method(
        conn,
        jni_str!("abort"),
        jni_sig!("(Ljava/util/concurrent/Executor;)V"),
        &[JValue::Object(&pool)],
    )?;
    Ok(())
}

/// An open result set and how its columns are read.
type Kept = (Global<JObject<'static>>, Vec<Option<Reading>>);

/// `multiple`: the driver says one statement can return several result
/// sets. Without that, no update count follows the last result set, and
/// asking for one makes Hive's driver wait forever. With a `page`, the
/// first result set is read that far, and kept open when it has more.
fn run_statement(
    env: &mut Env,
    stmt: &JObject,
    sql: &str,
    max_rows: Option<usize>,
    multiple: bool,
    values: Values,
    mut page: Option<usize>,
) -> Result<(Vec<StatementResult>, Option<Kept>)> {
    if let Some(max) = max_rows {
        // One extra row tells us whether the result was truncated.
        let limit = i32::try_from(max.saturating_add(1)).unwrap_or(i32::MAX);
        env.call_method(
            stmt,
            jni_str!("setMaxRows"),
            jni_sig!("(I)V"),
            &[JValue::Int(limit)],
        )?;
    }

    let sql = env.new_string(sql)?;
    let mut next = env
        .call_method(
            stmt,
            jni_str!("execute"),
            jni_sig!("(Ljava/lang/String;)Z"),
            &[JValue::Object(&sql)],
        )
        .and_then(|value| value.z())
        .map_err(Error::from);

    // Standard JDBC loop over all results: result sets and update counts.
    // A statement's error is one of them where the server runs the rest of
    // the batch, and its driver reads on past it.
    let class = env.get_object_class(stmt)?;
    let driver = call_string(env, &class, jni_str!("getName"))?.unwrap_or_default();
    let reads_on = multiple && READS_ON.iter().any(|prefix| driver.starts_with(prefix));
    let mut results = Vec::new();
    let mut kept = None;
    let (mut first_error, mut errors) = (None, 0);
    loop {
        let is_result_set = match next {
            Ok(is_result_set) => is_result_set,
            Err(err) => {
                let err = take_exception(env, err);
                if !reads_on {
                    return Err(err);
                }
                let failed = StatementError::from(&err);
                // A driver that cannot read on throws the same again.
                let again =
                    matches!(results.last(), Some(StatementResult::Error(last)) if *last == failed);
                if again || errors >= MAX_ERRORS {
                    break;
                }
                errors += 1;
                results.push(StatementResult::Error(failed));
                first_error.get_or_insert(err);
                next = more_results(env, stmt);
                continue;
            }
        };
        let read = if is_result_set {
            env.call_method(
                stmt,
                jni_str!("getResultSet"),
                jni_sig!("()Ljava/sql/ResultSet;"),
                &[],
            )
            .and_then(|rs| rs.l())
            .map_err(Error::from)
            .and_then(|rs| match page.take() {
                Some(page) => {
                    let (columns, kinds) = reading(env, &rs, Some(values))?;
                    let (rows, more) = read_rows(env, &rs, &kinds, Some(page), false)?;
                    match more {
                        true => kept = Some((env.new_global_ref(&rs)?, kinds)),
                        false => close_quietly(env, &rs),
                    }
                    Ok(ResultTable {
                        columns,
                        rows,
                        truncated: more,
                    })
                }
                None => read_result_set(env, &rs, max_rows, Some(values)),
            })
            .map(|table| Some(StatementResult::Rows(table)))
        } else {
            env.call_method(stmt, jni_str!("getUpdateCount"), jni_sig!("()I"), &[])
                .and_then(|count| count.i())
                .map_err(Error::from)
                .map(|count| (count != -1).then(|| StatementResult::UpdateCount(count.into())))
        };
        match read {
            // More results would close the one kept.
            Ok(Some(result)) if kept.is_some() => {
                results.push(result);
                break;
            }
            Ok(Some(result)) => results.push(result),
            Ok(None) => break,
            // A statement can fail while its rows are read.
            Err(err) => {
                next = Err(err);
                continue;
            }
        }
        let more = more_results(env, stmt);
        if matches!(more, Ok(false)) && is_result_set && !multiple {
            break;
        }
        next = more;
    }
    // Only its error: the batch failed as a whole.
    if let ([StatementResult::Error(_)], Some(err)) = (results.as_slice(), first_error) {
        return Err(err);
    }
    results.extend(
        warnings(env, stmt)?
            .into_iter()
            .map(StatementResult::Message),
    );
    Ok((results, kept))
}

/// Closes a statement or result set, whatever it throws.
fn close_quietly(env: &mut Env, closed: &JObject) {
    if env
        .call_method(closed, jni_str!("close"), jni_sig!("()V"), &[])
        .is_err()
    {
        env.exception_clear();
    }
}

fn more_results(env: &mut Env, stmt: &JObject) -> Result<bool> {
    env.call_method(stmt, jni_str!("getMoreResults"), jni_sig!("()Z"), &[])
        .and_then(|value| value.z())
        .map_err(Error::from)
}

/// Hands on the statement's new warnings from another thread until `done`.
/// Drivers whose `getWarnings` waits for the statement hand them on at the end.
fn watch(
    stmt: &Global<JObject<'static>>,
    done: &AtomicBool,
    stop: &AtomicBool,
    mut heard: impl FnMut(String),
) {
    let _ = with_env(|env| {
        let (mut seen, mut cancelled) = (0, false);
        loop {
            let last = done.load(Ordering::Acquire);
            if !last && !cancelled && stop.load(Ordering::Acquire) {
                cancelled = true;
                if env
                    .call_method(stmt, jni_str!("cancel"), jni_sig!("()V"), &[])
                    .is_err()
                {
                    env.exception_clear();
                }
            }
            // A frame per poll, or every warning's references live as long as the statement.
            let messages = env.with_local_frame(16, |env| warnings(env, stmt))?;
            for message in messages.iter().skip(seen) {
                heard(message.clone());
            }
            seen = seen.max(messages.len());
            if last {
                return Ok(());
            }
            thread::sleep(WATCH);
        }
    });
}

/// The messages of the statement's warnings, in order.
fn warnings(env: &mut Env, stmt: &JObject) -> Result<Vec<String>> {
    let mut messages = Vec::new();
    let mut warning = env
        .call_method(
            stmt,
            jni_str!("getWarnings"),
            jni_sig!("()Ljava/sql/SQLWarning;"),
            &[],
        )?
        .l()?;
    while !warning.is_null() {
        if let Some(message) = call_string(env, &warning, jni_str!("getMessage"))? {
            messages.push(message);
        }
        warning = env
            .call_method(
                &warning,
                jni_str!("getNextWarning"),
                jni_sig!("()Ljava/sql/SQLWarning;"),
                &[],
            )?
            .l()?;
    }
    Ok(messages)
}

fn read_string(env: &mut Env, rs: &JObject, i: i32) -> Result<Option<String>> {
    let value = env
        .call_method(
            rs,
            jni_str!("getString"),
            jni_sig!("(I)Ljava/lang/String;"),
            &[JValue::Int(i)],
        )?
        .l()?;
    Ok(to_rust_string(env, value)?)
}

/// A spatial value as WKT; as the driver gives it where it cannot be read.
fn read_spatial(env: &mut Env, rs: &JObject, i: i32, kind: Spatial) -> Result<Option<String>> {
    match kind {
        Spatial::SridWkb => {
            let value = env
                .call_method(
                    rs,
                    jni_str!("getBytes"),
                    jni_sig!("(I)[B"),
                    &[JValue::Int(i)],
                )?
                .l()?;
            if value.is_null() {
                return Ok(None);
            }
            let array = JByteArray::cast_local(env, value)?;
            let bytes = env.convert_byte_array(&array)?;
            let hex = || bytes.iter().map(|b| format!("{b:02X}")).collect::<String>();
            Ok(Some(
                bytes
                    .get(4..)
                    .and_then(spatial::wkt)
                    .unwrap_or_else(|| format!("0x{}", hex())),
            ))
        }
        Spatial::HexEwkb => {
            let text = read_string(env, rs, i)?;
            Ok(text.map(|text| spatial::hex_wkt(&text).unwrap_or(text)))
        }
        Spatial::SqlServer { geography } => {
            let value = if geography {
                env.call_method(
                    rs,
                    jni_str!("getGeography"),
                    jni_sig!("(I)Lcom/microsoft/sqlserver/jdbc/Geography;"),
                    &[JValue::Int(i)],
                )
            } else {
                env.call_method(
                    rs,
                    jni_str!("getGeometry"),
                    jni_sig!("(I)Lcom/microsoft/sqlserver/jdbc/Geometry;"),
                    &[JValue::Int(i)],
                )
            }
            .and_then(|value| value.l());
            match value {
                Ok(value) if value.is_null() => Ok(None),
                Ok(value) => call_string(env, &value, jni_str!("STAsText")),
                Err(_) => {
                    env.exception_clear();
                    read_string(env, rs, i)
                }
            }
        }
    }
}

/// Where column `i` of a result set of the driver class `driver` comes from.
fn read_source(env: &mut Env, md: &JObject, i: i32, driver: &str) -> Source {
    let mut text = |method: &jni::strings::JNIStr| match call_string_at(env, md, method, i) {
        Ok(value) => value.unwrap_or_default(),
        Err(_) => {
            env.exception_clear();
            String::new()
        }
    };
    // PostgreSQL's driver tells the base names by methods of its own.
    if driver.starts_with("org.postgresql.") {
        return Source {
            catalog: String::new(),
            schema: text(jni_str!("getBaseSchemaName")),
            table: text(jni_str!("getBaseTableName")),
            column: text(jni_str!("getBaseColumnName")),
        };
    }
    Source {
        catalog: text(jni_str!("getCatalogName")),
        schema: text(jni_str!("getSchemaName")),
        table: text(jni_str!("getTableName")),
        column: text(jni_str!("getColumnName")),
    }
}

/// The result set's rows. With `values`, binary values are the same from
/// every driver, and with [`Values::Summary`] large ones are summed up;
/// without, they are the driver's strings.
fn read_result_set(
    env: &mut Env,
    rs: &JObject,
    max_rows: Option<usize>,
    values: Option<Values>,
) -> Result<ResultTable> {
    let (columns, kinds) = reading(env, rs, values)?;
    let (rows, truncated) = read_rows(env, rs, &kinds, max_rows, false)?;
    env.call_method(rs, jni_str!("close"), jni_sig!("()V"), &[])?;
    Ok(ResultTable {
        columns,
        rows,
        truncated,
    })
}

/// The result set's columns, and how each is read: `values` says how for
/// large ones.
fn reading(
    env: &mut Env,
    rs: &JObject,
    values: Option<Values>,
) -> Result<(Vec<Column>, Vec<Option<Reading>>)> {
    let (mut columns, mut kinds) = read_columns(env, rs)?;
    for (kind, column) in kinds.iter_mut().zip(columns.iter_mut()) {
        if kind.is_some() {
            continue;
        }
        let large = large_kind(column);
        *kind = match (values, large) {
            (Some(Values::Summary), Some(large)) => {
                column.summarized = true;
                Some(Reading::Summary(large))
            }
            (Some(_), Some(Large::Binary | Large::Blob)) => Some(Reading::Bytes),
            _ => None,
        };
    }
    Ok((columns, kinds))
}

/// Up to `max` rows from where `rs` is, `ahead` when on a row not read
/// yet, and whether more follow: `rs` is then on the next.
fn read_rows(
    env: &mut Env,
    rs: &JObject,
    kinds: &[Option<Reading>],
    max: Option<usize>,
    mut ahead: bool,
) -> Result<(Vec<Vec<Option<String>>>, bool)> {
    let mut rows = Vec::new();
    loop {
        if !ahead
            && !env
                .call_method(rs, jni_str!("next"), jni_sig!("()Z"), &[])?
                .z()?
        {
            return Ok((rows, false));
        }
        ahead = false;
        if max.is_some_and(|max| rows.len() >= max) {
            return Ok((rows, true));
        }
        rows.push(read_row(env, rs, kinds)?);
    }
}

/// How a column's values are read when not as the driver's string.
#[derive(Clone, Copy)]
enum Reading {
    Spatial(Spatial),
    Bytes,
    Summary(Large),
}

/// Values that may be large, by how their size is found.
#[derive(Clone, Copy)]
enum Large {
    /// BINARY, VARBINARY, LONGVARBINARY: in the row.
    Binary,
    /// A locator, whose length is told without reading it.
    Blob,
    Clob,
    Xml,
}

fn large_kind(column: &Column) -> Option<Large> {
    match column.sql_type {
        -4..=-2 => Some(Large::Binary),
        2004 => Some(Large::Blob),
        2005 | 2011 => Some(Large::Clob),
        2009 => Some(Large::Xml),
        _ if column.type_name.to_lowercase().contains("xml") => Some(Large::Xml),
        _ => None,
    }
}

/// The result set's columns, and how each spatial one is read.
fn read_columns(env: &mut Env, rs: &JObject) -> Result<(Vec<Column>, Vec<Option<Reading>>)> {
    let md = env
        .call_method(
            rs,
            jni_str!("getMetaData"),
            jni_sig!("()Ljava/sql/ResultSetMetaData;"),
            &[],
        )?
        .l()?;
    let column_count = env
        .call_method(&md, jni_str!("getColumnCount"), jni_sig!("()I"), &[])?
        .i()?;

    let class = env.get_object_class(rs)?;
    let driver = call_string(env, &class, jni_str!("getName"))?.unwrap_or_default();
    let mut columns = Vec::with_capacity(column_count.max(0) as usize);
    for i in 1..=column_count {
        columns.push(Column {
            name: call_string_at(env, &md, jni_str!("getColumnLabel"), i)?.unwrap_or_default(),
            type_name: call_string_at(env, &md, jni_str!("getColumnTypeName"), i)?
                .unwrap_or_default(),
            sql_type: env
                .call_method(
                    &md,
                    jni_str!("getColumnType"),
                    jni_sig!("(I)I"),
                    &[JValue::Int(i)],
                )?
                .i()?,
            auto_increment: env
                .call_method(
                    &md,
                    jni_str!("isAutoIncrement"),
                    jni_sig!("(I)Z"),
                    &[JValue::Int(i)],
                )?
                .z()?,
            source: read_source(env, &md, i, &driver),
            summarized: false,
        });
    }

    let kinds: Vec<Option<Reading>> = columns
        .iter()
        .map(|column| spatial::spatial(&driver, &column.type_name).map(Reading::Spatial))
        .collect();
    Ok((columns, kinds))
}

/// The current row's values.
fn read_row(env: &mut Env, rs: &JObject, kinds: &[Option<Reading>]) -> Result<Vec<Option<String>>> {
    // A frame per row keeps the per-cell local references from piling up.
    env.with_local_frame(kinds.len() + 8, |env| -> Result<Vec<Option<String>>> {
        (1..=kinds.len() as i32)
            .map(|i| match kinds[(i - 1) as usize] {
                Some(Reading::Spatial(kind)) => read_spatial(env, rs, i, kind),
                Some(Reading::Bytes) => read_bytes(env, rs, i),
                Some(Reading::Summary(large)) => read_summary(env, rs, i, large),
                None => read_string(env, rs, i),
            })
            .collect()
    })
}

fn value_at<T>(
    env: &mut Env,
    stmt: &JObject,
    at: &ValueAt,
    f: impl FnOnce(&mut Env, &JObject, i32, bool) -> Result<T>,
) -> Result<T> {
    let gone = |what: &str| {
        Error::Gone(format!(
            "The {what} is no longer there: run the query again."
        ))
    };
    let limit = i32::try_from(at.row.saturating_add(1)).unwrap_or(i32::MAX);
    env.call_method(
        stmt,
        jni_str!("setMaxRows"),
        jni_sig!("(I)V"),
        &[JValue::Int(limit)],
    )?;
    let sql = env.new_string(&at.sql)?;
    let mut is_result_set = env
        .call_method(
            stmt,
            jni_str!("execute"),
            jni_sig!("(Ljava/lang/String;)Z"),
            &[JValue::Object(&sql)],
        )?
        .z()?;
    let mut seen = 0;
    loop {
        if is_result_set {
            if seen == at.result {
                break;
            }
            seen += 1;
        } else {
            let count = env
                .call_method(stmt, jni_str!("getUpdateCount"), jni_sig!("()I"), &[])?
                .i()?;
            if count == -1 {
                return Err(gone("result"));
            }
        }
        is_result_set = more_results(env, stmt)?;
    }
    let rs = env
        .call_method(
            stmt,
            jni_str!("getResultSet"),
            jni_sig!("()Ljava/sql/ResultSet;"),
            &[],
        )?
        .l()?;
    for _ in 0..=at.row {
        if !env
            .call_method(&rs, jni_str!("next"), jni_sig!("()Z"), &[])?
            .z()?
        {
            return Err(gone("row"));
        }
    }
    let column = i32::try_from(at.column + 1).unwrap_or(i32::MAX);
    let md = env
        .call_method(
            &rs,
            jni_str!("getMetaData"),
            jni_sig!("()Ljava/sql/ResultSetMetaData;"),
            &[],
        )?
        .l()?;
    let count = env
        .call_method(&md, jni_str!("getColumnCount"), jni_sig!("()I"), &[])?
        .i()?;
    if column > count {
        return Err(gone("column"));
    }
    let sql_type = env
        .call_method(
            &md,
            jni_str!("getColumnType"),
            jni_sig!("(I)I"),
            &[JValue::Int(column)],
        )?
        .i()?;
    f(env, &rs, column, matches!(sql_type, -2 | -3 | -4 | 2004))
}

/// The value's stream: an `InputStream` of bytes, or a `Reader` of text.
/// `None` for NULL; `Some(None)` where the driver has no streams.
fn value_stream<'local>(
    env: &mut Env<'local>,
    rs: &JObject,
    column: i32,
    binary: bool,
) -> Result<Option<Option<JObject<'local>>>> {
    let (method, signature) = match binary {
        true => (
            jni_str!("getBinaryStream"),
            jni_sig!("(I)Ljava/io/InputStream;"),
        ),
        false => (
            jni_str!("getCharacterStream"),
            jni_sig!("(I)Ljava/io/Reader;"),
        ),
    };
    match env
        .call_method(rs, method, signature, &[JValue::Int(column)])
        .and_then(|value| value.l())
    {
        Ok(stream) if stream.is_null() => Ok(None),
        Ok(stream) => Ok(Some(Some(stream))),
        Err(_) => {
            env.exception_clear();
            Ok(Some(None))
        }
    }
}

/// Bytes or characters a Java array reads at a time.
const CHUNK: usize = 64 * 1024;

/// Up to `limit` bytes of `stream`, and the length of all of it: the rest
/// is skipped, not read.
fn read_stream(env: &mut Env, stream: &JObject, limit: usize) -> Result<(Vec<u8>, i64)> {
    let array = env.new_byte_array(CHUNK)?;
    let mut bytes = Vec::new();
    let mut buffer = vec![0i8; CHUNK];
    let mut ended = false;
    while bytes.len() < limit {
        let want = (limit - bytes.len()).min(CHUNK) as i32;
        let read = env
            .call_method(
                stream,
                jni_str!("read"),
                jni_sig!("([BII)I"),
                &[
                    JValue::Object(array.as_ref()),
                    JValue::Int(0),
                    JValue::Int(want),
                ],
            )?
            .i()?;
        if read < 0 {
            ended = true;
            break;
        }
        let read = read as usize;
        array.get_region(env, 0, &mut buffer[..read])?;
        bytes.extend(buffer[..read].iter().map(|b| *b as u8));
    }
    let rest = if ended { 0 } else { skip_rest(env, stream)? };
    close(env, stream);
    let size = bytes.len() as i64 + rest;
    Ok((bytes, size))
}

/// Up to `limit` characters of `reader`, and how many it has in all.
fn read_reader(env: &mut Env, reader: &JObject, limit: usize) -> Result<(String, i64)> {
    let array = env.new_char_array(CHUNK)?;
    let mut units: Vec<u16> = Vec::new();
    let mut buffer = vec![0u16; CHUNK];
    let mut ended = false;
    while units.len() < limit {
        let want = (limit - units.len()).min(CHUNK) as i32;
        let read = env
            .call_method(
                reader,
                jni_str!("read"),
                jni_sig!("([CII)I"),
                &[
                    JValue::Object(array.as_ref()),
                    JValue::Int(0),
                    JValue::Int(want),
                ],
            )?
            .i()?;
        if read < 0 {
            ended = true;
            break;
        }
        let read = read as usize;
        array.get_region(env, 0, &mut buffer[..read])?;
        units.extend_from_slice(&buffer[..read]);
    }
    let rest = if ended { 0 } else { skip_rest(env, reader)? };
    close(env, reader);
    let size = units.len() as i64 + rest;
    Ok((String::from_utf16_lossy(&units), size))
}

/// Skips to the end of a stream or reader, counting what it skipped.
fn skip_rest(env: &mut Env, stream: &JObject) -> Result<i64> {
    let mut skipped = 0i64;
    loop {
        let step = env
            .call_method(
                stream,
                jni_str!("skip"),
                jni_sig!("(J)J"),
                &[JValue::Long(i64::MAX / 2)],
            )?
            .j()?;
        if step > 0 {
            skipped += step;
            continue;
        }
        // Skipping nothing is not always the end.
        if env
            .call_method(stream, jni_str!("read"), jni_sig!("()I"), &[])?
            .i()?
            < 0
        {
            return Ok(skipped);
        }
        skipped += 1;
    }
}

fn close(env: &mut Env, stream: &JObject) {
    if env
        .call_method(stream, jni_str!("close"), jni_sig!("()V"), &[])
        .is_err()
    {
        env.exception_clear();
    }
}

fn write_stream(env: &mut Env, stream: &JObject, file: &mut impl Write) -> Result<u64> {
    let array = env.new_byte_array(CHUNK)?;
    let mut buffer = vec![0i8; CHUNK];
    let mut written = 0u64;
    loop {
        let read = env
            .call_method(
                stream,
                jni_str!("read"),
                jni_sig!("([BII)I"),
                &[
                    JValue::Object(array.as_ref()),
                    JValue::Int(0),
                    JValue::Int(CHUNK as i32),
                ],
            )?
            .i()?;
        if read < 0 {
            break;
        }
        let read = read as usize;
        array.get_region(env, 0, &mut buffer[..read])?;
        let bytes: Vec<u8> = buffer[..read].iter().map(|b| *b as u8).collect();
        file.write_all(&bytes)?;
        written += read as u64;
    }
    close(env, stream);
    Ok(written)
}

fn write_reader(env: &mut Env, reader: &JObject, file: &mut impl Write) -> Result<u64> {
    let array = env.new_char_array(CHUNK)?;
    let mut buffer = vec![0u16; CHUNK];
    let mut written = 0u64;
    // A surrogate pair split between two reads waits for its other half.
    let mut pending: Option<u16> = None;
    loop {
        let read = env
            .call_method(
                reader,
                jni_str!("read"),
                jni_sig!("([CII)I"),
                &[
                    JValue::Object(array.as_ref()),
                    JValue::Int(0),
                    JValue::Int(CHUNK as i32),
                ],
            )?
            .i()?;
        if read < 0 {
            break;
        }
        let read = read as usize;
        array.get_region(env, 0, &mut buffer[..read])?;
        let mut units: Vec<u16> = pending.take().into_iter().collect();
        units.extend_from_slice(&buffer[..read]);
        if units
            .last()
            .is_some_and(|unit| (0xD800..0xDC00).contains(unit))
        {
            pending = units.pop();
        }
        let text = String::from_utf16_lossy(&units);
        file.write_all(text.as_bytes())?;
        written += text.len() as u64;
    }
    if let Some(unit) = pending {
        let text = String::from_utf16_lossy(&[unit]);
        file.write_all(text.as_bytes())?;
        written += text.len() as u64;
    }
    close(env, reader);
    Ok(written)
}

/// A binary value as the driver gives it: its bytes, or text where the
/// driver has them as neither.
enum Raw {
    Bytes(Vec<u8>),
    Text(String),
}

fn read_raw(env: &mut Env, rs: &JObject, i: i32) -> Result<Option<Raw>> {
    let value = env
        .call_method(
            rs,
            jni_str!("getBytes"),
            jni_sig!("(I)[B"),
            &[JValue::Int(i)],
        )
        .and_then(|value| value.l());
    let value = match value {
        Ok(value) => value,
        // Hive's driver has no getBytes; its getObject gives the bytes.
        Err(_) => {
            env.exception_clear();
            let object = env
                .call_method(
                    rs,
                    jni_str!("getObject"),
                    jni_sig!("(I)Ljava/lang/Object;"),
                    &[JValue::Int(i)],
                )?
                .l()?;
            if object.is_null() {
                return Ok(None);
            }
            let class = env.get_object_class(&object)?;
            if call_string(env, &class, jni_str!("getName"))?.as_deref() != Some("[B") {
                return Ok(read_string(env, rs, i)?.map(Raw::Text));
            }
            object
        }
    };
    if value.is_null() {
        return Ok(None);
    }
    let array = JByteArray::cast_local(env, value)?;
    Ok(Some(Raw::Bytes(env.convert_byte_array(&array)?)))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push(DIGITS[usize::from(byte >> 4)] as char);
        hex.push(DIGITS[usize::from(byte & 15)] as char);
    }
    hex
}

/// A binary value as `0x` and its bytes in hex.
fn read_bytes(env: &mut Env, rs: &JObject, i: i32) -> Result<Option<String>> {
    Ok(read_raw(env, rs, i)?.map(|raw| match raw {
        Raw::Bytes(bytes) => format!("0x{}", hex(&bytes)),
        Raw::Text(text) => text,
    }))
}

/// How many first bytes or characters a summary keeps: to tell a picture
/// by, and the whole of a short value.
const SUMMARY_START: usize = 32;

/// `start` is the first bytes, or the first characters in UTF-8.
fn summary(kind: &str, size: i64, start: &[u8]) -> String {
    format!("{kind}:{size}:{}", hex(start))
}

/// The summary of a text read whole.
fn text_summary(kind: &str, text: &str) -> String {
    let mut units = 0;
    let start: String = text
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= SUMMARY_START
        })
        .collect();
    summary(kind, text.encode_utf16().count() as i64, start.as_bytes())
}

/// A large value's kind, size and first bytes; a locator's without
/// reading it whole.
fn read_summary(env: &mut Env, rs: &JObject, i: i32, large: Large) -> Result<Option<String>> {
    let (getter, signature) = match large {
        Large::Blob => (jni_str!("getBlob"), jni_sig!("(I)Ljava/sql/Blob;")),
        Large::Clob => (jni_str!("getClob"), jni_sig!("(I)Ljava/sql/Clob;")),
        Large::Binary | Large::Xml => return read_whole_summary(env, rs, i, large),
    };
    let locator = env
        .call_method(rs, getter, signature, &[JValue::Int(i)])
        .and_then(|value| value.l());
    let locator = match locator {
        Ok(locator) => locator,
        // SQLite's driver has no locators.
        Err(_) => {
            env.exception_clear();
            return read_whole_summary(env, rs, i, large);
        }
    };
    if locator.is_null() {
        return Ok(None);
    }
    let length = env
        .call_method(&locator, jni_str!("length"), jni_sig!("()J"), &[])?
        .j()?;
    let take = i32::try_from(length.clamp(0, SUMMARY_START as i64)).unwrap_or(0);
    let start = match large {
        Large::Blob => {
            let bytes = env
                .call_method(
                    &locator,
                    jni_str!("getBytes"),
                    jni_sig!("(JI)[B"),
                    &[JValue::Long(1), JValue::Int(take)],
                )?
                .l()?;
            let array = JByteArray::cast_local(env, bytes)?;
            env.convert_byte_array(&array)?
        }
        _ => {
            let text = env
                .call_method(
                    &locator,
                    jni_str!("getSubString"),
                    jni_sig!("(JI)Ljava/lang/String;"),
                    &[JValue::Long(1), JValue::Int(take)],
                )?
                .l()?;
            to_rust_string(env, text)?.unwrap_or_default().into_bytes()
        }
    };
    if env
        .call_method(&locator, jni_str!("free"), jni_sig!("()V"), &[])
        .is_err()
    {
        env.exception_clear();
    }
    let kind = if matches!(large, Large::Blob) {
        "binary"
    } else {
        "text"
    };
    Ok(Some(summary(kind, length, &start)))
}

/// The summary of a value the driver streams: its first bytes, and its
/// length by skipping the rest rather than reading it.
fn read_whole_summary(env: &mut Env, rs: &JObject, i: i32, large: Large) -> Result<Option<String>> {
    let binary = matches!(large, Large::Binary | Large::Blob);
    let kind = match large {
        Large::Xml => "xml",
        _ => "text",
    };
    let text = |text: String| text_summary(kind, &text);
    Ok(match (value_stream(env, rs, i, binary)?, binary) {
        (None, _) => None,
        (Some(Some(stream)), true) => {
            let (start, size) = read_stream(env, &stream, SUMMARY_START)?;
            Some(summary("binary", size, &start))
        }
        (Some(Some(reader)), false) => {
            let (start, size) = read_reader(env, &reader, SUMMARY_START)?;
            Some(summary(kind, size, start.as_bytes()))
        }
        (Some(None), true) => read_raw(env, rs, i)?.map(|raw| match raw {
            Raw::Bytes(bytes) => {
                let start = &bytes[..bytes.len().min(SUMMARY_START)];
                summary("binary", bytes.len() as i64, start)
            }
            Raw::Text(value) => text(value),
        }),
        (Some(None), false) => read_string(env, rs, i)?.map(text),
    })
}

/// Rows as [`ResultTable`] holds them.
type Rows = Vec<Vec<Option<String>>>;

/// Runs the query, handing its rows on `chunk` at a time.
fn run_chunks(
    env: &mut Env,
    stmt: &JObject,
    sql: &str,
    chunk: usize,
    rows: &mut dyn FnMut(&[Column], Rows) -> bool,
) -> Result<()> {
    env.call_method(
        stmt,
        jni_str!("setFetchSize"),
        jni_sig!("(I)V"),
        &[JValue::Int(chunk.min(i32::MAX as usize) as i32)],
    )?;
    let sql = env.new_string(sql)?;
    let rs = env
        .call_method(
            stmt,
            jni_str!("executeQuery"),
            jni_sig!("(Ljava/lang/String;)Ljava/sql/ResultSet;"),
            &[JValue::Object(&sql)],
        )?
        .l()?;
    let (columns, kinds) = read_columns(env, &rs)?;
    let mut fetched = Vec::with_capacity(chunk);
    let mut more = true;
    while more
        && env
            .call_method(&rs, jni_str!("next"), jni_sig!("()Z"), &[])?
            .z()?
    {
        fetched.push(read_row(env, &rs, &kinds)?);
        if fetched.len() >= chunk {
            more = rows(&columns, std::mem::take(&mut fetched));
        }
    }
    if more {
        // The last rows, or none: the columns are told either way.
        rows(&columns, fetched);
    }
    env.call_method(&rs, jni_str!("close"), jni_sig!("()V"), &[])?;
    Ok(())
}
