# Code review and refactoring suggestions

Date: 2026-11-01  
Reviewed commit: `3613a4d`

The review was performed without changing any files, and the working tree was clean at the end of the review. This was a static review; builds, tests, and database operations were not run. This document was subsequently added at the user's request.

**Assessment:** the crate boundaries are a good foundation. JDBC access, database dialects, server registration, and desktop integration are already separated. The biggest refactoring opportunity is in the desktop layer, where execution rules, connection state, and UI behavior have become intertwined.

The following recommendations are ordered by priority. Source links and line numbers refer to the reviewed commit.

## 1. High priority: make SQL failure handling consistent

JDBC deliberately allows `Ok(results)` to contain `StatementResult::Error`, preserving successful results from a partially failed batch. There is already a [test documenting this behavior](../crates/wds-catalog/tests/mssql.rs#L3503).

However, [the server-panel execution helper](../crates/wds-app/src/servers_panel.rs#L1547) discards the entire result collection and treats it as success. Its transaction wrapper can consequently commit a partially failed batch. The [CLI](../crates/wds-cli/src/main.rs#L163) also prints these errors but returns a successful exit status.

**Suggestion:** introduce an explicit batch outcome with an error-checking method, plus a checked execution helper for operations requiring complete success. Keep the full result stream available to Query Analyzer. Preserve structured errors until the UI formats them.

## 2. High priority: centralize transaction completion and recovery

[JDBC transaction completion](../crates/wds-jdbc/src/jdbc.rs#L980) enables auto-commit even when commit or rollback fails. The code itself documents that enabling auto-commit commits pending work.

Meanwhile, [table editing](../crates/wds-app/src/table_data.rs#L1004) ignores rollback failures and reports “Nothing was saved.” [Import cleanup](../crates/wds-app/src/import_data.rs#L943) similarly ignores rollback and table-drop failures.

**Suggestion:** create one transaction abstraction covering owned transactions and savepoints. It should retain both the original error and any recovery error, avoid restoring auto-commit after failed rollback, and invalidate connections whose state is uncertain. UI messages should distinguish confirmed rollback from an unknown outcome.

## 3. Medium priority: consolidate persistence around atomic writes

[Connection registrations](../crates/wds-servers/src/registry.rs#L470) and [settings](../crates/wds-app/src/options.rs#L594) overwrite their destination files directly. An interrupted write can leave invalid JSON. One malformed connection file currently aborts registry loading; malformed settings silently fall back to defaults.

[History saving](../crates/wds-app/src/history.rs#L40) already uses temporary-file replacement.

**Suggestion:** extract a shared atomic persistence helper and use it consistently. Return valid registrations alongside individual load errors, so one damaged file does not prevent every connection from loading. Also update in-memory registry state only after filesystem operations succeed.

## 4. Medium priority: use stable server IDs throughout the application

Registrations already have stable IDs, but [query history](../crates/wds-app/src/history.rs#L13), query windows, and server-panel maps still use server names as identity. [History restoration](../crates/wds-app/src/workspace.rs#L3944) resolves registrations by name.

Renaming a registration therefore leaves existing query references pointing at its old name and prevents those saved tabs from restoring. Their history files remain, but the application skips them.

**Suggestion:** introduce a `ServerId` type and use it for sessions, documents, caches, and history. Resolve display names separately. Include migration for existing history records.

## 5. Extract query execution and asynchronous state from QueryWindow

[QueryWindow](../crates/wds-app/src/query_window.rs#L571) spans **4,640 lines**, combining connection lifecycle, transactions, execution, paging, editing, charts, history, and rendering.

There is a concrete reason to separate these responsibilities: [database-list callbacks](../crates/wds-app/src/query_window.rs#L892) apply results without checking whether the window has since switched servers. An older request can overwrite the newer server's dropdown. Paging already has a generation check that provides a useful precedent.

**Suggestion:** extract a query execution controller, result/paging state, and editor/history state. Give asynchronous operations a connection generation or request ID. Keep lifecycle transitions explicit and testable independently of GPUI.

## 6. Move database services out of visual components

[ServersPanel](../crates/wds-app/src/servers_panel.rs#L699) serves both as a tree view and as the database service used by other features. Even the shared [Services structure](../crates/wds-app/src/data_compare.rs#L106) exposes weak references to UI entities.

**Suggestion:** extract session management, credential resolution, catalog reads, and checked execution into a UI-independent service. The existing small `Session` worker is a useful foundation. This would make imports, comparisons, and scripting easier to test and eventually reuse from the CLI.

Also thin down the **4,508-line workspace** by moving object-specific workflows into their feature modules. The existing [datatype handlers](../crates/wds-app/src/workspace.rs#L1623) already demonstrate this delegation pattern.

## 7. Add a regression gate before the larger extractions

There is substantial existing test coverage, particularly around dialect behavior. However, the only checked-in [GitHub workflow](../.github/workflows/release.yml#L1) packages releases on tags or manual invocation; it does not run tests.

**Suggestion:** add pull-request checks for unit tests, SQLite integration tests, formatting, and linting. Add focused regression cases for mixed-success SQL batches, rollback failures, rename-and-restore, stale asynchronous responses, and interrupted persistence. Keep external database tests in a separate configured job.

## Suggested implementation order

**Regression coverage → execution/error handling → transaction recovery → persistence and IDs → UI/service extraction.**

The first four changes address observable reliability risks; the later extractions make future development easier to maintain.
