//! Locating a Java runtime and starting the single, process-wide JVM.
//!
//! JNI allows exactly one JVM per process, and it cannot be restarted once
//! created, so [`start`] is idempotent: the first call wins and later calls
//! return the running VM regardless of their options.

use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use jni::{InitArgsBuilder, JNIVersion, JavaVM};

use crate::error::{Error, Result};

#[derive(Debug, Clone, Default)]
pub struct JvmOptions {
    /// Java installation to use. When `None`, see [`find_java_home`].
    pub java_home: Option<PathBuf>,
    /// Extra JVM options, e.g. `-Xmx512m` or `-Dfoo=bar`.
    pub options: Vec<String>,
}

/// Starts the JVM, or returns the one already running. Safe to call from
/// several threads at once.
pub fn start(opts: &JvmOptions) -> Result<JavaVM> {
    // Without the lock, two threads could both find no JVM and both call
    // JNI_CreateJavaVM, which fails for the second one.
    static STARTING: Mutex<()> = Mutex::new(());
    let _guard = STARTING.lock().unwrap_or_else(PoisonError::into_inner);

    if let Ok(vm) = JavaVM::singleton() {
        return Ok(vm);
    }

    let java_home = find_java_home(opts.java_home.as_deref())?;
    let libjvm = libjvm_path(&java_home).ok_or_else(|| {
        Error::JavaNotFound(format!("no JVM library under {}", java_home.display()))
    })?;

    #[cfg(windows)]
    windows_dll_dir(&java_home)?;

    // -Xrs keeps the JVM from installing SIGINT/SIGTERM/SIGQUIT handlers, so
    // the host application, not the embedded JVM, decides how to shut down.
    // Dates are taken as UTC: drivers set the session time zone from the
    // JVM's (PostgreSQL's TimeZone), which would otherwise be the local one.
    let mut args = InitArgsBuilder::new()
        .version(JNIVersion::V1_8)
        .option("-Xrs")
        .option("-Duser.timezone=UTC");
    for opt in &opts.options {
        args = args.option(opt.as_str());
    }
    let args = args.build().map_err(|e| Error::JvmStart(e.to_string()))?;

    JavaVM::with_libjvm(args, || Ok(libjvm)).map_err(|e| Error::JvmStart(e.to_string()))
}

/// Resolves the Java installation in priority order:
/// 1. `explicit` (from configuration),
/// 2. the `WDS_JAVA_HOME` environment variable,
/// 3. a `jre` directory bundled next to the executable, or in the macOS
///    app bundle's `Contents/PlugIns`,
/// 4. `JAVA_HOME`, then the `java` found on `PATH`.
pub fn find_java_home(explicit: Option<&Path>) -> Result<PathBuf> {
    let bundled = env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .into_iter()
        .flat_map(|dir| [dir.join("jre"), dir.join("../PlugIns/jre")]);

    let candidates = explicit
        .map(Path::to_path_buf)
        .into_iter()
        .chain(env::var_os("WDS_JAVA_HOME").map(PathBuf::from))
        .chain(bundled);
    for home in candidates {
        if libjvm_path(&home).is_some() {
            return Ok(home);
        }
    }

    // Handles JAVA_HOME, `java` on PATH and macOS's /usr/libexec/java_home.
    java_locator::locate_java_home()
        .map(PathBuf::from)
        .map_err(|e| Error::JavaNotFound(e.to_string()))
}

/// Path of the JVM shared library inside a Java installation, if present.
/// Covers the Java 9+ layout and the Java 8 `jre/` sub-directory.
pub fn libjvm_path(java_home: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    const CANDIDATES: &[&str] = &[
        "bin/server/jvm.dll",
        "jre/bin/server/jvm.dll",
        "bin/client/jvm.dll",
    ];
    #[cfg(target_os = "macos")]
    const CANDIDATES: &[&str] = &["lib/server/libjvm.dylib", "jre/lib/server/libjvm.dylib"];
    #[cfg(not(any(windows, target_os = "macos")))]
    const CANDIDATES: &[&str] = &[
        "lib/server/libjvm.so",
        "jre/lib/amd64/server/libjvm.so",
        "jre/lib/server/libjvm.so",
    ];

    CANDIDATES
        .iter()
        .map(|rel| java_home.join(rel))
        .find(|path| path.is_file())
}

/// `jvm.dll` depends on DLLs in `<java_home>\bin` (e.g. the VC++ runtime),
/// which Windows does not search by default.
#[cfg(windows)]
fn windows_dll_dir(java_home: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetDllDirectoryW(path: *const u16) -> i32;
    }

    let bin: Vec<u16> = java_home
        .join("bin")
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    // SAFETY: `bin` is a NUL-terminated UTF-16 string that outlives the call.
    if unsafe { SetDllDirectoryW(bin.as_ptr()) } == 0 {
        return Err(Error::JvmStart(format!(
            "SetDllDirectoryW failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}
