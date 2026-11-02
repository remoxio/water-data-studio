//! Water Data Studio's database work apart from any view: a session per
//! server, login and database, the logins given, the catalog's reads, and
//! checked runs. The desktop app and `wds` both run on it.

pub mod connections;
pub mod masking;
pub mod script;
pub mod session;

pub use connections::{Connections, Credentials, LoadError, LoginAs, THREAD_STOPPED};

/// First line, without the Java exception class.
pub fn readable(err: &str) -> &str {
    let line = err.lines().next().unwrap_or(err);
    match line.split_once(": ") {
        Some((class, message)) if class.contains('.') && !class.contains(' ') => message,
        _ => line,
    }
}

pub fn error_text(err: &str) -> String {
    match err.split_once('\n') {
        Some((_, rest)) => format!("{}\n{rest}", readable(err)),
        None => readable(err).to_owned(),
    }
}
