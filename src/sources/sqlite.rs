//! History kept in SQLite databases: atuin's `history.db` and nushell's `history.sqlite3`.
//!
//! Databases are opened read-only, so a shell writing to them at the same time is never
//! blocked or changed.

use std::io;
use std::path::Path;

use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OpenFlags, Row};

use super::{Entry, Shell};

/// The first 16 bytes of every SQLite database file.
pub(super) const MAGIC: &[u8; 16] = b"SQLite format 3\0";

fn open(path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
}

fn to_io(err: rusqlite::Error) -> io::Error {
    io::Error::other(err)
}

pub(super) fn load(path: &Path, shell: Shell) -> io::Result<Vec<Entry>> {
    let conn = open(path).map_err(to_io)?;
    match shell {
        Shell::Atuin => atuin(&conn),
        Shell::Nushell => nushell(&conn),
        other => {
            return Err(io::Error::other(format!(
                "{} history is not a SQLite database",
                other.name()
            )));
        }
    }
    .map_err(to_io)
}

/// Tells atuin's and nushell's databases apart by the columns of their `history` table.
pub(super) fn sniff(path: &Path) -> io::Result<Option<Shell>> {
    let conn = open(path).map_err(to_io)?;
    let columns = history_columns(&conn).map_err(to_io)?;
    let has = |name: &str| columns.iter().any(|c| c == name);
    Ok(if has("command_line") {
        Some(Shell::Nushell)
    } else if has("command") && has("timestamp") {
        Some(Shell::Atuin)
    } else {
        None
    })
}

fn history_columns(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('history')")?;
    stmt.query_map([], |row| row.get(0))?.collect()
}

/// atuin: `timestamp` and `duration` in nanoseconds; `exit` and `duration` are -1 when unknown.
/// Newer versions soft-delete rows by setting `deleted_at`.
fn atuin(conn: &Connection) -> rusqlite::Result<Vec<Entry>> {
    let soft_delete = history_columns(conn)?.iter().any(|c| c == "deleted_at");
    let sql = format!(
        "SELECT timestamp, duration, exit, command, cwd FROM history {} ORDER BY timestamp",
        if soft_delete {
            "WHERE deleted_at IS NULL"
        } else {
            ""
        }
    );
    let mut stmt = conn.prepare(&sql)?;
    stmt.query_map([], |row| {
        Ok(Entry {
            time: row
                .get::<_, Option<i64>>(0)?
                .and_then(|ns| Timestamp::from_nanosecond(ns.into()).ok()),
            duration: known(row.get(1)?).map(SignedDuration::from_nanos),
            exit_code: exit_code(row, 2)?,
            raw: row.get(3)?,
            cwd: cwd(row, 4)?,
            ..Entry::default()
        })
    })?
    .filter(|e| e.as_ref().map_or(true, |e| !e.raw.trim().is_empty()))
    .collect()
}

/// nushell: `start_timestamp` and `duration_ms` in milliseconds; most columns are nullable.
fn nushell(conn: &Connection) -> rusqlite::Result<Vec<Entry>> {
    let mut stmt = conn.prepare(
        "SELECT start_timestamp, duration_ms, exit_status, command_line, cwd FROM history ORDER BY id",
    )?;
    stmt.query_map([], |row| {
        Ok(Entry {
            time: row
                .get::<_, Option<i64>>(0)?
                .and_then(|ms| Timestamp::from_millisecond(ms).ok()),
            duration: known(row.get(1)?).map(SignedDuration::from_millis),
            exit_code: exit_code(row, 2)?,
            raw: row.get(3)?,
            cwd: cwd(row, 4)?,
            ..Entry::default()
        })
    })?
    .filter(|e| e.as_ref().map_or(true, |e| !e.raw.trim().is_empty()))
    .collect()
}

/// Negative values mean "not recorded".
fn known(value: Option<i64>) -> Option<i64> {
    value.filter(|&v| v >= 0)
}

fn exit_code(row: &Row, index: usize) -> rusqlite::Result<Option<i32>> {
    Ok(known(row.get(index)?).and_then(|v| i32::try_from(v).ok()))
}

fn cwd(row: &Row, index: usize) -> rusqlite::Result<Option<String>> {
    Ok(row
        .get::<_, Option<String>>(index)?
        .filter(|c| !c.is_empty() && c != "unknown"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Creates a database with `schema` and `rows`, returning its directory (kept alive) and path.
    fn database(schema: &str, rows: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(schema).unwrap();
        conn.execute_batch(rows).unwrap();
        (dir, path)
    }

    const ATUIN_SCHEMA: &str = "CREATE TABLE history (
        id TEXT PRIMARY KEY, timestamp INTEGER NOT NULL, duration INTEGER NOT NULL,
        exit INTEGER NOT NULL, command TEXT NOT NULL, cwd TEXT NOT NULL, session TEXT NOT NULL,
        hostname TEXT NOT NULL, deleted_at INTEGER);";

    #[test]
    fn reads_atuin() {
        let (_dir, path) = database(
            ATUIN_SCHEMA,
            "INSERT INTO history VALUES
                ('a', 1767225600000000000, 2500000000, 0, 'cargo build', '/src/app', 's', 'h', NULL),
                ('b', 1767225660000000000, -1, -1, 'git status', 'unknown', 's', 'h', NULL),
                ('c', 1767225700000000000, 1, 0, 'secret', '/', 's', 'h', 1767225800000000000);",
        );
        assert_eq!(super::super::sniff(&path).unwrap(), Some(Shell::Atuin));
        let entries = load(&path, Shell::Atuin).unwrap();
        assert_eq!(entries.len(), 2, "deleted rows are skipped");
        assert_eq!(entries[0].raw, "cargo build");
        assert_eq!(
            entries[0].time,
            Some(Timestamp::from_second(1767225600).unwrap())
        );
        assert_eq!(entries[0].duration, Some(SignedDuration::from_millis(2500)));
        assert_eq!(entries[0].exit_code, Some(0));
        assert_eq!(entries[0].cwd.as_deref(), Some("/src/app"));
        assert_eq!(entries[1].duration, None);
        assert_eq!(entries[1].exit_code, None);
        assert_eq!(entries[1].cwd, None);
    }

    #[test]
    fn reads_older_atuin_without_soft_delete() {
        let (_dir, path) = database(
            "CREATE TABLE history (id TEXT, timestamp INTEGER, duration INTEGER, exit INTEGER,
                command TEXT, cwd TEXT, session TEXT, hostname TEXT);",
            "INSERT INTO history VALUES ('a', 1767225600000000000, 1, 0, 'ls', '/', 's', 'h');",
        );
        assert_eq!(load(&path, Shell::Atuin).unwrap().len(), 1);
    }

    #[test]
    fn reads_nushell() {
        let (_dir, path) = database(
            "CREATE TABLE history (id INTEGER PRIMARY KEY, command_line TEXT NOT NULL,
                start_timestamp INTEGER, session_id INTEGER, hostname TEXT, cwd TEXT,
                duration_ms INTEGER, exit_status INTEGER, more_info TEXT);",
            "INSERT INTO history VALUES
                (1, 'ls | where size > 1kb', 1767225600000, 1, 'h', '/home/me', 12, 0, NULL),
                (2, 'cd src', NULL, 1, 'h', NULL, NULL, NULL, NULL);",
        );
        assert_eq!(super::super::sniff(&path).unwrap(), Some(Shell::Nushell));
        let entries = load(&path, Shell::Nushell).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0].time,
            Some(Timestamp::from_second(1767225600).unwrap())
        );
        assert_eq!(entries[0].duration, Some(SignedDuration::from_millis(12)));
        assert_eq!(entries[0].cwd.as_deref(), Some("/home/me"));
        assert_eq!(entries[1].time, None);
    }
}
