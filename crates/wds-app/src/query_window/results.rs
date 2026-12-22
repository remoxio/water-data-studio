//! A Query Analyzer's results: their grids, the rows still to read, their
//! counts, charts and edits.

use super::*;

pub(super) struct ResultView {
    /// What follows the record count: ` [Time: 12ms]`.
    pub(super) timing: String,
    pub(super) grid: Entity<TableState<ResultGrid>>,
    /// Shows the rows with a value that has its text.
    pub(super) filter: Entity<InputState>,
    /// The Form view's record among the rows shown, its names and values,
    /// and the box its number is typed in.
    pub(super) record: usize,
    pub(super) form: Entity<TableState<ResultGrid>>,
    pub(super) record_number: Entity<InputState>,
    /// In place of the grid, once turned on.
    pub(super) chart: Option<ChartView>,
    /// Where its large values are read again from.
    pub(super) origin: Origin,
    /// The table its rows are changed in, once found: its schema and name,
    /// and the key's columns among the result's.
    pub(super) table: Option<(String, String, Vec<usize>)>,
    pub(super) saving: bool,
    /// Its rows not read yet; none once all are, or no more can be.
    pub(super) paging: Option<Paging>,
    /// Where each page read after the first starts: its first row in the
    /// grid, and among the query's rows.
    pub(super) pages: Vec<(usize, usize)>,
    /// The rows the query gives, once counted.
    pub(super) count: Option<u64>,
    pub(super) _subscriptions: [Subscription; 3],
}

/// A query's rows left to read after its first page.
pub(super) struct Unread {
    pub(super) cursor: Cursor,
    /// Its columns as the driver told them, to mask the rows read after.
    pub(super) columns: Vec<wds_jdbc::Column>,
}

/// A result's rows still to read, a page at a time as its grid scrolls,
/// on the connection that ran it.
pub(super) struct Paging {
    pub(super) session: Session,
    pub(super) unread: Unread,
    /// The query's rows read.
    pub(super) read: usize,
    pub(super) reading: bool,
    /// What runs once so many of the query's rows are read, or all are.
    pub(super) waiting: Vec<(usize, Then)>,
}

/// A result set's chart: what it shows, and its points as last read.
pub(super) struct ChartView {
    pub(super) chart: result_chart::Chart,
    pub(super) points: Vec<result_chart::Point>,
    pub(super) labels: usize,
}

impl ResultView {
    pub(super) fn summary(&self, cx: &App) -> String {
        let grid = self.grid.read(cx).delegate();
        let (shown, total) = grid.counts();
        let partly = match grid.sorted_partly() {
            true => " · only the rows read are sorted",
            false => "",
        };
        let count = self.count.filter(|count| *count > total as u64);
        let records = match (shown == total, count) {
            (true, Some(count)) => format!("{total} of {count} record(s)"),
            (true, None) => format!("{total} record(s)"),
            (false, _) => format!("{shown} of {total} record(s)"),
        };
        let more = match &self.paging {
            Some(paging) if paging.reading => ", reading more…",
            Some(_) if count.is_none() || shown != total => ", more as you scroll",
            _ => "",
        };
        format!("{records}{more}{}{partly}", self.timing)
    }

    /// Row `row` of the grid among the query's rows.
    pub(super) fn query_row(&self, row: usize) -> usize {
        self.pages
            .iter()
            .rev()
            .find(|(first, _)| *first <= row)
            .map_or(row, |(first, query)| query + row - first)
    }

    /// The rows the filter lets through.
    pub(super) fn records(&self, cx: &App) -> usize {
        self.grid.read(cx).delegate().counts().0
    }

    /// Reads the chart's points again, when it is on.
    pub(super) fn read_chart(&mut self, cx: &App) {
        let grid = self.grid.read(cx).delegate();
        if let Some(view) = &mut self.chart {
            (view.points, view.labels) = result_chart::points(&view.chart, grid);
        }
    }

    /// Shows `record` in the Form view; the last when past it.
    pub(super) fn show_record(&mut self, record: usize, window: &mut Window, cx: &mut App) {
        let count = self.records(cx);
        self.record = record.min(count.saturating_sub(1));
        let shown = (count > 0).then_some(self.record);
        let mut table = ResultGrid::record(self.grid.read(cx).delegate(), shown);
        self.form.update(cx, |form, cx| {
            if let Some(open) = form.delegate_mut().take_open() {
                table.set_open(open);
            }
            *form.delegate_mut() = table;
            form.refresh(cx);
        });
        let number = shown.map_or(String::new(), |record| (record + 1).to_string());
        self.record_number
            .update(cx, |input, cx| input.set_value(number, window, cx));
    }
}

impl QueryWindow {
    /// Counts the rows of the results read in part, by running each query
    /// again as a count, after their first pages.
    pub(super) fn count_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialect) = self.dialect else {
            return;
        };
        let runs = self.runs;
        for (ix, result) in self.results.iter().enumerate() {
            let Some(paging) = &result.paging else {
                continue;
            };
            let columns = paging.unread.columns.len();
            let Some(sql) = dialect.query_count(&result.origin.sql, columns) else {
                continue;
            };
            let stop = self.count_stop.clone();
            let done = paging.session.run(move |conn| match conn {
                Some(conn) => count_rows(conn, &sql, &stop),
                None => Err(String::new()),
            });
            cx.spawn_in(window, async move |this, cx| {
                // Not counted, it reads on without the count.
                let Ok(Ok(count)) = done.await else {
                    return;
                };
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.runs == runs
                        && let Some(result) = this.results.get_mut(ix)
                    {
                        result.count = Some(count);
                        this.refresh_text(window, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// The run's messages, each result told by how many of its rows are
    /// read, and with them as text when `rows`, for the Text page.
    pub(super) fn text_lines(&self, rows: bool, cx: &App) -> Vec<(String, bool)> {
        let mut lines = Vec::new();
        for part in &self.text {
            let ix = match part {
                TextPart::Line(line, error) => {
                    lines.push((line.clone(), *error));
                    continue;
                }
                TextPart::Result(ix) => *ix,
            };
            let Some(result) = self.results.get(ix) else {
                continue;
            };
            let table = result.grid.read(cx).delegate().table();
            let read = table.rows.len();
            let records = match result.count.filter(|count| *count > read as u64) {
                Some(count) => format!("{read} of {count} record(s)"),
                None => format!("{read} record(s)"),
            };
            let more = match result.paging {
                Some(_) => ", more as the grid scrolls",
                None => "",
            };
            if rows {
                let lines_of = output_text::table_lines(table);
                lines.extend(lines_of.into_iter().map(|line| (line, false)));
                lines.push((String::new(), false));
            }
            lines.push((format!("{records} selected{more}{}", result.timing), false));
        }
        lines
    }

    /// Fills the Messages tab again, and the Text page when it shows, else
    /// once it does.
    pub(super) fn refresh_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let messages = self.text_lines(false, cx);
        self.messages_text.set(&messages, window, cx);
        self.text_stale = self.output != Output::Text;
        if !self.text_stale {
            let lines = self.text_lines(true, cx);
            self.results_text.set(&lines, window, cx);
        }
    }

    /// Shows record `record` of result `ix` in the Form view, once the rows
    /// up to it are read.
    pub(super) fn go_to_record(
        &mut self,
        ix: usize,
        record: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        let records = result.records(cx);
        if record < records || result.paging.is_none() {
            result.show_record(record, window, cx);
            return cx.notify();
        }
        // Each row read is one record at most.
        let more = record.saturating_add(1) - records;
        let then: Then = Box::new(move |this, window, cx| {
            if let Some(result) = this.results.get_mut(ix) {
                result.show_record(record, window, cx);
            }
        });
        self.fetch(ix, more, Some(then), window, cx);
    }

    /// Reads `more` more of result `ix`'s rows, a page at least, all with
    /// `usize::MAX`; `then` runs once they are read, or none are left.
    pub(super) fn fetch(
        &mut self,
        ix: usize,
        more: usize,
        then: Option<Then>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        let Some(paging) = &mut result.paging else {
            if let Some(then) = then {
                then(self, window, cx);
            }
            return;
        };
        let upto = paging.read.saturating_add(more);
        if let Some(then) = then {
            paging.waiting.push((upto, then));
        }
        if !paging.reading {
            self.read_rows(ix, upto, window, cx);
        }
    }

    /// Reads result `ix`'s rows till `upto` of them are read, a page at least.
    pub(super) fn read_rows(
        &mut self,
        ix: usize,
        upto: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(reg) = self.current_registration(cx) else {
            return;
        };
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        let Some(paging) = &mut result.paging else {
            return;
        };
        paging.reading = true;
        let rows = upto.saturating_sub(paging.read).max(PAGE);
        let (cursor, columns) = (paging.unread.cursor, paging.unread.columns.clone());
        let sql = result.origin.sql.clone();
        let done = paging.session.run(move |conn| {
            let Some(conn) = conn else {
                return Err("The connection the query ran on is closed.".to_owned());
            };
            let (rows, more) = conn
                .fetch(cursor, rows)
                .map_err(|err| error_text(&err.to_string()))?;
            let (_, rows) = crate::export_data::masked(&reg, &sql, &columns, rows);
            Ok((rows, more))
        });
        let runs = self.runs;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let fetched = done
                .await
                .unwrap_or_else(|_| Err(crate::connections::THREAD_STOPPED.into()));
            let _ = this.update_in(cx, |this, window, cx| {
                if this.runs == runs {
                    this.fetched(ix, fetched, window, cx);
                }
            });
        })
        .detach();
    }

    /// Adds the rows read to result `ix`'s grid.
    pub(super) fn fetched(
        &mut self,
        ix: usize,
        fetched: Result<(Vec<Row>, bool), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        let Some(mut paging) = result.paging.take() else {
            return;
        };
        paging.reading = false;
        let (rows, more) = match fetched {
            Ok(fetched) => fetched,
            Err(message) => {
                result
                    .grid
                    .update(cx, |grid, _| grid.delegate_mut().stop_loading());
                self.tell(format!("Reading more rows failed: {message}"), cx);
                self.refresh_text(window, cx);
                for (_, then) in paging.waiting {
                    then(self, window, cx);
                }
                return cx.notify();
            }
        };
        let first = result.grid.read(cx).delegate().table().rows.len();
        result.pages.push((first, paging.read));
        paging.read += rows.len();
        let columns = result.grid.read(cx).delegate().table().columns.clone();
        let ended = !more;
        result.grid.update(cx, |grid, cx| {
            let delegate = grid.delegate_mut();
            delegate.append(ResultTable {
                columns,
                rows,
                truncated: more,
            });
            if ended {
                delegate.stop_loading();
            }
            cx.notify();
        });
        result.read_chart(cx);
        // The record shown may have been sorted after rows read now.
        result.show_record(result.record, window, cx);
        let read = paging.read;
        let (done, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut paging.waiting)
            .into_iter()
            .partition(|(upto, _)| ended || *upto <= read);
        if !ended {
            let upto = waiting.iter().map(|(upto, _)| *upto).max();
            paging.waiting = waiting;
            result.paging = Some(paging);
            if let Some(upto) = upto {
                self.read_rows(ix, upto, window, cx);
            }
        }
        self.refresh_text(window, cx);
        for (_, then) in done {
            then(self, window, cx);
        }
        cx.notify();
    }

    /// The registration the window runs as, without asking for a login.
    pub(super) fn current_registration(&self, cx: &mut App) -> Option<Registration> {
        let (server, database) = (&self.server, &self.database);
        self.servers
            .update(cx, |servers, _| match &self.password {
                Some(password) => servers.registration_as(server, database, &self.login, password),
                None => servers.registration_for(server, database),
            })
            .ok()
            .flatten()
    }

    /// Finds the tables the results' rows can be changed in, on the edit
    /// connection; the others are told read only, with why.
    pub(super) fn find_tables(
        &mut self,
        lookups: Vec<(usize, Origin, Vec<wds_jdbc::Column>, Vec<usize>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(dialect), Some(reg)) = (self.dialect, self.current_registration(cx)) else {
            return;
        };
        if lookups.is_empty() {
            return;
        }
        let session = self.edit_session.get_or_insert_with(Session::new);
        let found = session.run(move |conn| {
            let conn = match session::connect(conn, &reg) {
                Ok(conn) => conn,
                Err(err) => {
                    let why = error_text(&err.to_string());
                    return lookups
                        .into_iter()
                        .map(|(ix, ..)| (ix, Err(why.clone())))
                        .collect();
                }
            };
            lookups
                .into_iter()
                .map(|(ix, origin, columns, masked)| {
                    let found = writable(conn, dialect, &origin, &columns, &masked);
                    (ix, found)
                })
                .collect::<Vec<_>>()
        });
        let runs = self.runs;
        cx.spawn_in(window, async move |this, cx| {
            let Ok(found) = found.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.runs != runs {
                    return;
                }
                for (ix, found) in found {
                    let Some(result) = this.results.get_mut(ix) else {
                        continue;
                    };
                    match found {
                        Ok(Writable {
                            schema,
                            table,
                            key,
                            writable,
                            names,
                        }) => {
                            result.table = Some((schema, table, key));
                            result.grid.update(cx, |grid, _| {
                                grid.delegate_mut().set_writable(writable, names)
                            });
                        }
                        Err(why) => result
                            .grid
                            .update(cx, |grid, _| grid.delegate_mut().set_read_only(why)),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The statements of result `ix`'s changes.
    pub(super) fn result_statements(&self, ix: usize, cx: &App) -> Option<Vec<(String, bool)>> {
        let result = self.results.get(ix)?;
        let (schema, table, key) = result.table.as_ref()?;
        let dialect = self.dialect?;
        let quote = cx.global::<Options>().quote(dialect);
        let grid = result.grid.read(cx).delegate();
        Some(table_data::statements(
            grid,
            dialect,
            (schema, table),
            key,
            quote,
        ))
    }

    pub(super) fn preview_result(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get(ix) else {
            return;
        };
        result
            .grid
            .update(cx, |grid, cx| grid.delegate_mut().finish_edit(true, cx));
        if let (Some(statements), Some(dialect)) = (self.result_statements(ix, cx), self.dialect) {
            table_data::preview(&statements, dialect, window, cx);
        }
    }

    /// Submits result `ix`'s changes, asking first when rows are to be
    /// deleted.
    pub(super) fn submit_result(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(result) = self.results.get(ix) else {
            return;
        };
        result
            .grid
            .update(cx, |grid, cx| grid.delegate_mut().finish_edit(true, cx));
        let pending = result.grid.read(cx).delegate().pending();
        if !pending.any() || result.saving {
            return;
        }
        let this = cx.entity().downgrade();
        table_data::confirm(pending, window, cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.save_result(ix, window, cx));
        });
    }

    /// Runs result `ix`'s changes in one transaction; they are kept in the
    /// grid as submitted, or as they were when one failed.
    pub(super) fn save_result(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(statements), Some(reg)) = (
            self.result_statements(ix, cx),
            self.current_registration(cx),
        ) else {
            return;
        };
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        if statements.is_empty() {
            result
                .grid
                .update(cx, |grid, _| grid.delegate_mut().revert(None));
            return cx.notify();
        }
        result.saving = true;
        // With auto commit off they join the open transaction.
        let done = match self.state.auto_commit() {
            true => self
                .edit_session
                .get_or_insert_with(Session::new)
                .run(move |conn| table_data::run_changes(conn, &reg, &statements)),
            false => {
                let link = self.link();
                self.session
                    .get_or_insert_with(Session::new)
                    .run(move |conn| {
                        open(conn, &reg, &link)?;
                        table_data::run_changes(conn, &reg, &statements)
                    })
            }
        };
        let runs = self.runs;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let saved = done
                .await
                .unwrap_or_else(|_| Err(crate::connections::THREAD_STOPPED.into()));
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(result) = this.results.get_mut(ix).filter(|_| this.runs == runs) else {
                    return;
                };
                result.saving = false;
                match saved {
                    Ok(()) => {
                        result.grid.update(cx, |grid, cx| {
                            grid.clear_selection(cx);
                            grid.delegate_mut().accept();
                        });
                        this.state.joined();
                        this.refilter(ix, |_| {}, window, cx);
                    }
                    Err(err) => Message::error("Submit Changes", err).show(window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads the large value of result `ix`'s row `row` and column `col`
    /// again, on the window's connection, and opens it.
    pub(super) fn read_value(
        &mut self,
        ix: usize,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get(ix) else {
            return;
        };
        let grid = result.grid.read(cx).delegate();
        let Some(summary) = grid.large(row, col).cloned() else {
            return;
        };
        let table = grid.table();
        let column = &table.columns[col];
        let (title, type_name) = (column.name.clone(), column.type_name.clone());
        let values = (0..table.columns.len())
            .map(|c| match grid.large(row, c) {
                Some(_) => None,
                None => table.rows[row][c].clone(),
            })
            .collect();
        let request = Request {
            origin: result.origin.clone(),
            row: result.query_row(row),
            column: col,
            summary,
            columns: table.columns.clone(),
            values,
            dialect: self.dialect,
        };
        let Some(session) = self.session.clone() else {
            let text = "The connection the query ran on is closed. Run the query again.";
            Message::information("View Value", text).show(window, cx);
            return;
        };
        let closed =
            || "The connection the query ran on is closed. Run the query again.".to_owned();
        let read = session.run(move |conn| match conn {
            Some(conn) => large_values::read(conn, &request),
            None => Err(closed()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = read
                .await
                .unwrap_or_else(|_| Err(crate::connections::THREAD_STOPPED.into()));
            let _ = this.update_in(cx, |_, window, cx| match read {
                Ok((Some(value), at)) => {
                    let save: SaveWhole = Rc::new(move |path| {
                        let at = at.clone();
                        session.run(move |conn| match conn {
                            Some(conn) => conn
                                .save_value(&at, &path)
                                .map_err(|err| error_text(&err.to_string())),
                            None => Err(closed()),
                        })
                    });
                    value_viewer::open_read(title, &type_name, value, save, window, cx);
                }
                Ok((None, _)) => {
                    let text = "The value is NULL now. Run the query again.";
                    Message::information("View Value", text).show(window, cx);
                }
                Err(text) => Message::error("View Value", error_text(&text)).show(window, cx),
            });
        })
        .detach();
    }

    /// Reads the large value in row `row` of result `ix`'s Form view.
    pub(super) fn read_record_value(
        &mut self,
        ix: usize,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get(ix) else {
            return;
        };
        if let Some(record) = result.grid.read(cx).delegate().table_row(result.record) {
            self.read_value(ix, record, row, window, cx);
        }
    }

    /// Changes which rows result `ix` shows or their order, and shows its
    /// first record.
    pub(super) fn refilter(
        &mut self,
        ix: usize,
        change: impl FnOnce(&mut ResultGrid),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        result.grid.update(cx, |grid, cx| {
            grid.clear_selection(cx);
            change(grid.delegate_mut());
            cx.notify();
        });
        result.read_chart(cx);
        result.show_record(0, window, cx);
        cx.notify();
    }

    /// Shows result `ix` as a chart, or as its grid again.
    pub(super) fn toggle_chart(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        result.chart = match result.chart.take() {
            Some(_) => None,
            None => Some(ChartView {
                chart: result_chart::Chart::default(),
                points: Vec::new(),
                labels: 0,
            }),
        };
        result.read_chart(cx);
        cx.notify();
    }

    pub(super) fn change_chart(
        &mut self,
        ix: usize,
        change: &dyn Fn(&mut result_chart::Chart),
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        if let Some(view) = &mut result.chart {
            change(&mut view.chart);
        }
        result.read_chart(cx);
        cx.notify();
    }

    /// Saves result `ix`'s chart as PNG or SVG.
    pub(super) fn export_chart(
        &mut self,
        ix: usize,
        png: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get(ix) else {
            return;
        };
        let Some(view) = &result.chart else {
            return;
        };
        let grid = result.grid.read(cx).delegate();
        let (label, value) = result_chart::columns(&view.chart, grid);
        let name = |col: usize| grid.columns()[col].name.clone();
        let total = result_chart::TOTALS
            .iter()
            .find(|(total, _)| *total == view.chart.total)
            .map_or("Sum", |(_, name)| *name);
        let title = match value {
            Some(col) => format!("{total} of {} by {}", name(col), name(label)),
            None => format!("Rows by {}", name(label)),
        };
        let colors = result_chart::colors(cx);
        let svg = result_chart::svg(view.chart.kind, &view.points, &title, &colors);
        let file = format!("{}.{}", name(label), if png { "png" } else { "svg" });
        let folder = self
            .chart_folder
            .clone()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| ".".into());
        let picked = cx.prompt_for_new_path(&folder, Some(&file));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let written = cx
                .background_spawn({
                    let path = path.clone();
                    async move {
                        let bytes = match png {
                            true => crate::er_view::png_of(&svg)?,
                            false => svg.into_bytes(),
                        };
                        std::fs::write(&path, bytes).map_err(|err| err.to_string())
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.chart_folder = path.parent().map(|folder| folder.to_path_buf());
                match written {
                    Ok(()) => {
                        let text = format!("Saved to {}", path.display());
                        window.push_notification(Notification::info(text), cx);
                    }
                    Err(err) => {
                        let text = format!("{} could not be saved: {err}", path.display());
                        Message::error("Export", text).show(window, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Save Results on result `ix`.
    /// Save Results on the results of the run, or on result `ix` alone.
    pub fn save_results(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.results.is_empty() {
            window.push_notification(Notification::info("There are no results to save."), cx);
            return;
        }
        // Every row, as when all were read at once.
        let unread = (0..self.results.len())
            .filter(|at| ix.is_none_or(|ix| ix == *at))
            .find(|at| self.results[*at].paging.is_some());
        if let Some(unread) = unread {
            let then: Then = Box::new(move |this, window, cx| this.save_results(ix, window, cx));
            return self.fetch(unread, usize::MAX, Some(then), window, cx);
        }
        let records = |result: &ResultView| result.grid.read(cx).delegate().counts().0;
        let several = self.results.len() > 1;
        let saved = match ix.and_then(|ix| self.results.get(ix).map(|result| (ix, result))) {
            Some((ix, result)) => save_results::Saved {
                grids: vec![result.grid.clone()],
                label: match several {
                    true => format!("Result {}: {} record(s)", ix + 1, records(result)),
                    false => format!("{} record(s)", records(result)),
                },
                page: None,
                number: several.then_some(ix + 1),
            },
            None => save_results::Saved {
                grids: self
                    .results
                    .iter()
                    .map(|result| result.grid.clone())
                    .collect(),
                label: match several {
                    true => format!("All {} results", self.results.len()),
                    false => format!("{} record(s)", records(&self.results[0])),
                },
                page: Some(
                    self.text_lines(true, cx)
                        .into_iter()
                        .map(|(line, _)| line + "\n")
                        .collect(),
                ),
                number: None,
            },
        };
        save_results::open(saved, window, cx);
    }
}
