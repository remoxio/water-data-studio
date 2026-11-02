//! Questions asked on the terminal, on standard error so standard output
//! stays the command's own.

use std::io::{self, BufRead, IsTerminal, Write};

/// Someone is there to answer.
pub fn interactive() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal()
}

/// The answer to `label`; `current`, if any, when it is left empty, and
/// nothing when it is "-".
pub fn text(label: &str, current: &str) -> Result<String, String> {
    match current {
        "" => eprint!("{label}: "),
        current => eprint!("{label} [{current}]: "),
    }
    let _ = io::stderr().flush();
    let mut answer = String::new();
    match io::stdin().read_line(&mut answer) {
        Ok(0) | Err(_) => Err("Cancelled.".into()),
        Ok(_) => Ok(match answer.trim() {
            "" => current.to_owned(),
            "-" => String::new(),
            answer => answer.to_owned(),
        }),
    }
}

/// Asks until `check` takes the answer.
pub fn checked<T>(
    label: &str,
    current: &str,
    check: impl Fn(&str) -> Result<T, String>,
) -> Result<T, String> {
    loop {
        match check(&text(label, current)?) {
            Ok(value) => return Ok(value),
            Err(err) => eprintln!("{err}"),
        }
    }
}

pub fn yes(question: &str, default: bool) -> Result<bool, String> {
    let hint = if default { "Y/n" } else { "y/N" };
    checked(&format!("{question} [{hint}]"), "", |answer| {
        match answer.to_lowercase().as_str() {
            "" => Ok(default),
            "y" | "yes" => Ok(true),
            "n" | "no" => Ok(false),
            _ => Err("Answer y or n.".into()),
        }
    })
}

/// A password, not shown as it is typed.
pub fn hidden(label: &str) -> Result<String, String> {
    rpassword::prompt_password(format!("{label}: ")).map_err(|_| "Cancelled.".into())
}

/// The password from standard input, WDS_PASSWORD or the terminal.
pub fn password(from_stdin: bool, label: &str) -> Result<Option<String>, String> {
    if from_stdin {
        let mut line = String::new();
        io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| format!("Could not read the password: {e}"))?;
        return Ok(Some(line.trim_end_matches(['\r', '\n']).to_owned()));
    }
    if let Ok(password) = std::env::var("WDS_PASSWORD") {
        return Ok(Some(password));
    }
    if interactive() {
        return hidden(label).map(Some);
    }
    Ok(None)
}
