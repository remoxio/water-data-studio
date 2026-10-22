//! Server-sent events: `event:` and `data:` lines, a blank line ending each.

use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::Error;

/// Calls `on` with each event's name and data, till the stream ends or `on`
/// says it is done.
pub fn read(
    mut reader: impl BufRead,
    cancel: &AtomicBool,
    mut on: impl FnMut(&str, &str) -> Result<bool, Error>,
) -> Result<(), Error> {
    let (mut event, mut data) = (String::new(), String::new());
    let mut line = String::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|err| Error::Network(err.to_string()))?;
        let text = line.trim_end_matches(['\r', '\n']);
        if read == 0 || text.is_empty() {
            if !data.is_empty() && !on(&event, &data)? {
                return Ok(());
            }
            if read == 0 {
                return Ok(());
            }
            event.clear();
            data.clear();
        } else if let Some(name) = text.strip_prefix("event:") {
            event = name.trim_start().to_owned();
        } else if let Some(more) = text.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(more.strip_prefix(' ').unwrap_or(more));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_end_at_blank_lines() {
        let stream = "event: a\ndata: {\"x\":1}\n\n: a comment\nevent: b\r\ndata: one\r\ndata: two\r\n\r\ndata: last";
        let mut seen = Vec::new();
        read(stream.as_bytes(), &AtomicBool::new(false), |event, data| {
            seen.push((event.to_owned(), data.to_owned()));
            Ok(true)
        })
        .unwrap();
        assert_eq!(
            seen,
            [
                ("a".into(), "{\"x\":1}".into()),
                ("b".into(), "one\ntwo".into()),
                (String::new(), "last".into())
            ]
        );
    }
}
