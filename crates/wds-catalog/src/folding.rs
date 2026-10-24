//! Where the editor folds SQL, read from the text rather than a grammar,
//! which takes much of a dialect's SQL for errors: each statement, ended by
//! `;`, a blank line or the batch separator, also those in BEGIN … END;
//! parentheses, BEGIN … END and CASE … END over several lines; comment
//! blocks; and the lines between `-- region` and `-- endregion`.

use std::ops::Range;

use crate::sql_edit::{Scanned, Syntax, scan};

/// A fold as the editor takes it: its first line stays in view, and so
/// does its `end` line; the lines between are hidden.
pub type Fold = Range<usize>;

/// What is open where a fold may close.
#[derive(Clone, Copy, PartialEq)]
enum Open {
    Paren(usize),
    Begin(usize),
    Case(usize),
}

/// The statement being read at one level, by its first and last lines.
#[derive(Clone, Copy)]
struct Piece {
    first: usize,
    last: usize,
}

struct Reader {
    folds: Vec<Fold>,
    opened: Vec<Open>,
    /// One per BEGIN open and the batch's own.
    pieces: Vec<Option<Piece>>,
    /// The words before the one read, upper case.
    previous: Option<String>,
}

impl Reader {
    fn piece(&mut self, line: usize) {
        let piece = self.pieces.last_mut().expect("the batch's own");
        match piece {
            Some(piece) => piece.last = piece.last.max(line),
            None => {
                *piece = Some(Piece {
                    first: line,
                    last: line,
                })
            }
        }
    }

    /// Ends the statement at the innermost level.
    fn end_piece(&mut self) {
        if let Some(Some(piece)) = self.pieces.last_mut().map(Option::take)
            && piece.last > piece.first
        {
            self.folds.push(piece.first..piece.last + 1);
        }
    }

    /// Ends every statement and block, as a batch ends.
    fn end_all(&mut self) {
        while self.pieces.len() > 1 {
            self.end_piece();
            self.pieces.pop();
        }
        self.end_piece();
        self.opened.clear();
    }

    /// Statements end here: nothing but BEGIN blocks is open.
    fn at_statement_level(&self) -> bool {
        !self
            .opened
            .iter()
            .any(|open| matches!(open, Open::Paren(_) | Open::Case(_)))
    }

    fn close(&mut self, open: usize, close: usize) {
        if close >= open + 2 {
            self.folds.push(open..close);
        }
    }

    fn word(&mut self, word: &str, line: usize, next: Option<&str>) {
        let previous = self.previous.replace(word.to_owned());
        match word {
            // BEGIN TRANSACTION and the like start no block.
            "BEGIN"
                if !next.is_some_and(|next| {
                    matches!(
                        next,
                        "TRAN" | "TRANSACTION" | "DISTRIBUTED" | "WORK" | "DIALOG" | "CONVERSATION"
                    )
                }) =>
            {
                self.piece(line);
                self.opened.push(Open::Begin(line));
                self.pieces.push(None);
            }
            "CASE" if previous.as_deref() != Some("END") => {
                self.piece(line);
                self.opened.push(Open::Case(line));
            }
            // END IF, END LOOP and the like close nothing read.
            "END"
                if !next.is_some_and(|next| {
                    matches!(next, "IF" | "LOOP" | "WHILE" | "FOR" | "REPEAT")
                }) =>
            {
                let wanted = |open: &Open| match next {
                    Some("CASE") => matches!(open, Open::Case(_)),
                    _ => !matches!(open, Open::Paren(_)),
                };
                if let Some(at) = self.opened.iter().rposition(wanted) {
                    let open = self.opened[at];
                    self.opened.truncate(at);
                    match open {
                        Open::Begin(begin) => {
                            self.end_piece();
                            self.pieces.pop();
                            self.close(begin, line);
                        }
                        Open::Case(case) => self.close(case, line),
                        Open::Paren(_) => {}
                    }
                }
                self.piece(line);
            }
            _ => self.piece(line),
        }
    }
}

/// The folds of `text`, ordered by their first line, one fold per line.
pub fn folds(text: &str, syntax: Syntax, separator: &str) -> Vec<Fold> {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let line_of = |offset: usize| starts.partition_point(|start| *start <= offset) - 1;
    let line_text = |line: usize| {
        let end = starts.get(line + 1).map_or(text.len(), |next| next - 1);
        &text[starts[line]..end]
    };
    let is_break = |line: usize| {
        let line = line_text(line).trim();
        line.is_empty() || (!separator.is_empty() && line.eq_ignore_ascii_case(separator))
    };
    let mut tokens = Vec::new();
    scan(text, syntax, |token| tokens.push(token));
    let mut reader = Reader {
        folds: Vec::new(),
        opened: Vec::new(),
        pieces: vec![None],
        previous: None,
    };
    let mut regions = Vec::new();
    // Lines of nothing but a line comment, in a row.
    let mut comments: Option<Range<usize>> = None;
    let mut last_line = 0;
    for (ix, token) in tokens.iter().enumerate() {
        let start = match token {
            Scanned::Word(r) | Scanned::Comment(r) | Scanned::Other(r) => r.start,
            Scanned::Semicolon(at) | Scanned::Open(at) | Scanned::Close(at) => *at,
        };
        let line = line_of(start);
        // A separator ends all; a blank line the statement, where one may end.
        if is_break(line) {
            reader.end_all();
            last_line = line;
            continue;
        }
        if (last_line + 1..line).any(is_break) && reader.at_statement_level() {
            reader.end_piece();
        }
        if !matches!(token, Scanned::Comment(_)) {
            last_line = line;
        }
        match token {
            Scanned::Word(r) => {
                let next = tokens[ix + 1..].iter().find_map(|t| match t {
                    Scanned::Word(r) => Some(text[r.clone()].to_uppercase()),
                    Scanned::Comment(_) => None,
                    _ => Some(String::new()),
                });
                reader.word(&text[r.clone()].to_uppercase(), line, next.as_deref());
            }
            Scanned::Other(r) => {
                reader.piece(line);
                last_line = line_of(r.end.saturating_sub(1).max(r.start));
                reader.piece(last_line);
            }
            Scanned::Open(_) => {
                reader.piece(line);
                reader.opened.push(Open::Paren(line));
            }
            Scanned::Close(_) => {
                if let Some(at) = reader
                    .opened
                    .iter()
                    .rposition(|open| matches!(open, Open::Paren(_)))
                    && let Open::Paren(open) = reader.opened[at]
                {
                    reader.opened.truncate(at);
                    reader.close(open, line);
                }
                reader.piece(line);
            }
            Scanned::Semicolon(_) => {
                reader.piece(line);
                if reader.at_statement_level() {
                    reader.end_piece();
                }
            }
            Scanned::Comment(r) => {
                let comment = &text[r.clone()];
                let end = line_of(r.end.saturating_sub(1).max(r.start));
                let alone = text[starts[line]..r.start].trim().is_empty();
                if comment.starts_with("/*") {
                    // Hidden to its end, unless code follows on its last line.
                    let rest = &text[r.end..starts.get(end + 1).map_or(text.len(), |s| s - 1)];
                    let fold_end = if rest.trim().is_empty() { end + 1 } else { end };
                    if fold_end >= line + 2 {
                        reader.folds.push(line..fold_end);
                    }
                    continue;
                }
                let words = comment.trim_start_matches(['-', '#']).trim();
                let marker = words.trim_start_matches('#').to_lowercase();
                if marker.starts_with("endregion") {
                    if let Some(region) = regions.pop() {
                        reader.folds.push(region..line + 1);
                    }
                    continue;
                }
                if marker.starts_with("region") {
                    regions.push(line);
                    continue;
                }
                if alone {
                    comments = match comments.take() {
                        Some(run) if run.end == line => Some(run.start..line + 1),
                        Some(run) => {
                            if run.end > run.start + 1 {
                                reader.folds.push(run.start..run.end);
                            }
                            Some(line..line + 1)
                        }
                        None => Some(line..line + 1),
                    };
                }
            }
        }
    }
    reader.end_all();
    if let Some(run) = comments
        && run.end > run.start + 1
    {
        reader.folds.push(run);
    }
    let mut folds = reader.folds;
    // The longest of those starting on one line.
    folds.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    folds.dedup_by_key(|fold| fold.start);
    folds
}

#[cfg(test)]
mod tests {
    use super::{Fold, folds};
    use crate::Dialect;
    use crate::sql_edit::Syntax;

    fn of(text: &str) -> Vec<Fold> {
        folds(text, Syntax::of(Some(Dialect::SqlServer)), "GO")
    }

    #[test]
    fn statements_fold_whole() {
        let text = "\
UPDATE h1
   SET h1.nyito = h2.zaro
  FROM t h1, t h2
 WHERE h2.id = h1.id
   AND h2.year = @year

SELECT 1
SELECT *
FROM t;
SELECT 2;";
        assert_eq!(of(text), [0..5, 6..9]);
    }

    #[test]
    fn blocks_parentheses_and_statements_in_them() {
        let text = "\
CREATE PROCEDURE p AS
BEGIN
  BEGIN TRANSACTION
  UPDATE t
    SET a = 1
    WHERE b IN (
      1,
      2
    )
  SELECT CASE
    WHEN a = 1 THEN 'x'
    ELSE 'y'
  END
  FROM t
  COMMIT
END
GO
SELECT 1";
        assert_eq!(of(text), [0..16, 1..15, 2..15, 5..8, 9..12]);
    }

    #[test]
    fn comments_and_regions() {
        let text = "\
-- region Levels
/* The levels
   of each station */
-- what follows
-- reads them
SELECT a
FROM t
-- endregion";
        assert_eq!(of(text), [0..8, 1..3, 3..5, 5..7]);
    }

    #[test]
    fn plsql_ends_close_what_they_name() {
        let text = "\
BEGIN
  IF a THEN
    b;
  END IF;
  LOOP
    c;
  END LOOP;
END;";
        assert_eq!(of(text), [0..8, 1..3, 4..6]);
    }
}
