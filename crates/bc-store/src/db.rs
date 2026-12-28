//! Opening the database file and bringing it to the current version.

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, TransactionBehavior};

/// Migration N takes the database from version N to N + 1. Released ones never
/// change: add another.
pub const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/1.sql"),
    include_str!("../migrations/2.sql"),
    include_str!("../migrations/3.sql"),
    include_str!("../migrations/4.sql"),
    include_str!("../migrations/5.sql"),
    include_str!("../migrations/6.sql"),
    include_str!("../migrations/7.sql"),
    include_str!("../migrations/8.sql"),
    include_str!("../migrations/9.sql"),
];

pub fn open(path: &Path, migrations: &[&str]) -> Result<Connection> {
    let open = || -> Result<Connection> {
        if let Some(dir) = path.parent() {
            create_private_dir(dir)?;
        }
        create_private_file(path)?;
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        migrate(&mut conn, path, migrations)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // Safe with WAL: a power cut can lose the last writes, never the file.
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.set_transaction_behavior(TransactionBehavior::Immediate);
        Ok(conn)
    };
    open().with_context(|| format!("cannot open the database {}", path.display()))
}

fn version(conn: &Connection) -> Result<usize> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    usize::try_from(version).context("its version number is damaged")
}

fn migrate(conn: &mut Connection, path: &Path, migrations: &[&str]) -> Result<()> {
    let from = version(conn)?;
    let latest = migrations.len();
    if from > latest {
        bail!(
            "it was written by a newer better-code (database version {from}, this one knows up to {latest}); update better-code"
        );
    }
    if from == latest {
        return Ok(());
    }
    let tables: i64 = conn.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
    if tables > 0 {
        backup(conn, path, from).context("cannot back it up before updating it")?;
    }
    for (n, sql) in migrations.iter().enumerate().skip(from) {
        let to = n + 1;
        let mut step = || -> Result<()> {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", to as i64)?;
            Ok(tx.commit()?)
        };
        step().with_context(|| format!("cannot update it to version {to}"))?;
    }
    Ok(())
}

/// Copies the database to `<path>.v<version>.bak`, including what is only in
/// the WAL.
fn backup(conn: &Connection, path: &Path, version: usize) -> Result<()> {
    let target = with_suffix(path, &format!(".v{version}.bak"));
    // An earlier backup stays until this one is complete.
    let partial = with_suffix(path, &format!(".v{version}.bak.tmp"));
    if partial.exists() {
        fs::remove_file(&partial)?;
    }
    // VACUUM INTO accepts an empty file, and would create a readable one.
    create_private_file(&partial)?;
    let name = partial.to_str().context("its path is not valid UTF-8")?;
    conn.execute("VACUUM INTO ?1", [name])?;
    fs::rename(&partial, &target)?;
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn create_private_dir(dir: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    Ok(builder.create(dir)?)
}

/// SQLite gives its WAL files the permissions of the database.
fn create_private_file(path: &Path) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str = "CREATE TABLE t (a INTEGER) STRICT; INSERT INTO t VALUES (1);";
    const TWO: &str = "ALTER TABLE t ADD COLUMN b TEXT; UPDATE t SET b = 'x';";

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn migrates_with_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bc.db");
        let bak = dir.path().join("bc.db.v1.bak");

        // Kept open, so the row is only in the WAL when the backup is made.
        let old = open(&path, &[ONE]).unwrap();
        old.execute("INSERT INTO t VALUES (2)", []).unwrap();
        assert!(!dir.path().join("bc.db.v0.bak").exists(), "a new database needs no backup");

        let new = open(&path, &[ONE, TWO]).unwrap();
        assert_eq!(version(&new).unwrap(), 2);
        assert_eq!(count(&new, "SELECT count(*) FROM t WHERE b = 'x'"), 2);

        let copy = Connection::open(&bak).unwrap();
        assert_eq!(version(&copy).unwrap(), 1);
        assert_eq!(count(&copy, "SELECT count(*) FROM t"), 2);
        assert!(!dir.path().join("bc.db.v1.bak.tmp").exists());
        #[cfg(unix)]
        assert_eq!(mode(&bak), 0o600);
    }

    #[test]
    fn failed_migration_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bc.db");
        drop(open(&path, &[ONE]).unwrap());
        let broken = "ALTER TABLE t ADD COLUMN b TEXT; SELECT nope;";
        let err = format!("{:#}", open(&path, &[ONE, broken]).unwrap_err());
        assert!(err.contains("cannot update it to version 2"), "{err}");

        // The retry replaces the backup of the failed attempt.
        let conn = open(&path, &[ONE, TWO]).unwrap();
        assert_eq!(version(&conn).unwrap(), 2);
    }

    #[test]
    fn refuses_newer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bc.db");
        drop(open(&path, &[ONE, TWO]).unwrap());
        let err = format!("{:#}", open(&path, &[ONE]).unwrap_err());
        assert!(err.contains("newer better-code") && err.contains("bc.db"), "{err}");
        assert_eq!(version(&open(&path, &[ONE, TWO]).unwrap()).unwrap(), 2);
    }

    #[test]
    fn refuses_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bc.db");
        fs::write(&path, "this is not a database, but it is long enough to look at".repeat(20)).unwrap();
        assert!(open(&path, MIGRATIONS).is_err());
    }

    #[test]
    fn connection_settings() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(&dir.path().join("bc.db"), MIGRATIONS).unwrap();
        let mode: String = conn.pragma_query_value(None, "journal_mode", |r| r.get(0)).unwrap();
        assert_eq!(mode, "wal");
        assert_eq!(count(&conn, "PRAGMA foreign_keys"), 1);
        assert_eq!(count(&conn, "PRAGMA busy_timeout"), 5000);
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        std::os::unix::fs::PermissionsExt::mode(&fs::metadata(path).unwrap().permissions()) & 0o777
    }

    #[cfg(unix)]
    #[test]
    fn private_files() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("a/home");
        let conn = open(&home.join("bc.db"), MIGRATIONS).unwrap();
        // The first write creates the WAL files.
        conn.execute("INSERT INTO settings VALUES ('k', '1')", []).unwrap();
        assert_eq!(mode(&home), 0o700);
        for file in ["bc.db", "bc.db-wal", "bc.db-shm"] {
            assert_eq!(mode(&home.join(file)), 0o600, "{file}");
        }
    }
}
