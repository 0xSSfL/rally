use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use rusqlite::Connection;

/// One connection per process, all statements serialized (`core/src/database/sqlite.ts`).
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    pub path: PathBuf,
}

pub fn now_ms() -> i64 {
    rally_schema::id::now_ms() as i64
}

#[cfg(unix)]
fn restrict_to_owner(path: &Path) {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if !path.exists() {
        let _ = std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(path);
    }
    for suffix in ["", "-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{}", path.display(), suffix));
        if p.exists() {
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
        }
    }
}
#[cfg(not(unix))]
fn restrict_to_owner(_: &Path) {}

/// `path` with `suffix` appended to the file name (`-wal`, `-shm`).
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// Rename `from` to `to`, taking its `-wal`/`-shm` siblings along when they exist: a WAL left behind under the old
/// name would otherwise be paired with whatever lands there next.
fn rename_with_siblings(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)?;
    for suffix in ["-wal", "-shm"] {
        let source = sibling(from, suffix);
        if source.exists() {
            std::fs::rename(&source, sibling(to, suffix))?;
        }
    }
    Ok(())
}

/// User tables, as `migrate::tables` lists them.
fn tables(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND substr(name, 1, 1) <> '_'",
    )?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

/// What the database file at a path is, judged without writing to it.
enum Existing {
    /// No file, or an empty one.
    Absent,
    /// A SQLite database holding rally's `session`/`session_v2`.
    Rally,
    /// A SQLite database with other tables: the app rally replaced kept `sessions`/`messages`/`parts`.
    Foreign,
    /// A SQLite database with no tables at all.
    Empty,
    /// Not a SQLite database, or unreadable: leave it alone.
    Other,
}

fn existing(path: &Path) -> Existing {
    let Ok(meta) = std::fs::metadata(path) else { return Existing::Absent };
    if !meta.is_file() {
        return Existing::Other;
    }
    if meta.len() == 0 {
        return Existing::Absent;
    }
    let Ok(conn) = Connection::open(path) else { return Existing::Other };
    // A database another process is mid-write on must still be recognised: misjudging the legacy file would skip
    // adoption and leave a fresh empty database in its place.
    let _ = conn.busy_timeout(std::time::Duration::from_millis(5000));
    let Ok(tables) = tables(&conn) else { return Existing::Other };
    if tables.iter().any(|t| t == "session" || t == "session_v2") {
        Existing::Rally
    } else if tables.is_empty() {
        Existing::Empty
    } else {
        Existing::Foreign
    }
}

/// Adopt the database rally kept under `opencode.db` before the file was renamed `rally.db` (a dev channel's
/// `rally-<channel>.db` adopts `opencode-<channel>.db`), once, so its sessions survive the rename.
///
/// Idempotent, and it never deletes a file: a database in the way that is not rally's (the old app's
/// `sessions`/`messages`/`parts` schema, or an empty shell) is renamed next to it as `<name>.legacy-<timestamp>`
/// rather than left for `migrate::apply` to bail on.
fn adopt_legacy_database(path: &Path) -> anyhow::Result<()> {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return Ok(()) };
    // Arbitrary paths (`dest.db`, `:memory:`) have no legacy name to look for.
    let Some(rest) = name.strip_prefix("rally") else { return Ok(()) };
    let legacy = path.with_file_name(format!("opencode{rest}"));

    match existing(path) {
        // Already rally's, or a file we cannot judge: nothing to adopt.
        Existing::Rally | Existing::Other => return Ok(()),
        // A leftover rally does not own: move it aside so startup can bootstrap a clean database. An empty SQLite
        // file counts here too — overwriting it with the adoption rename would be the one way to lose a file.
        Existing::Foreign | Existing::Empty => {
            let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
            // `rename` replaces its destination, so a second move in the same second must not land on the first
            // backup: that would be the one way this function could lose a file.
            let mut aside = path.with_file_name(format!("{name}.legacy-{stamp}"));
            let mut n = 1;
            while aside.exists() {
                aside = path.with_file_name(format!("{name}.legacy-{stamp}-{n}"));
                n += 1;
            }
            rename_with_siblings(path, &aside)?;
            tracing::warn!(from = %path.display(), to = %aside.display(), "Moved a database rally does not own aside");
        }
        Existing::Absent => {}
    }

    if !matches!(existing(&legacy), Existing::Rally) {
        return Ok(());
    }
    rename_with_siblings(&legacy, path)?;
    tracing::info!(from = %legacy.display(), to = %path.display(), "Adopted legacy database");
    Ok(())
}

impl Database {
    pub fn open(path: &Path, data_dir: &Path) -> anyhow::Result<Self> {
        Self::open_in(path, Some(data_dir))
    }

    /// `data_dir` is where the legacy `auth.json` is imported from; `None` imports nothing.
    fn open_in(path: &Path, data_dir: Option<&Path>) -> anyhow::Result<Self> {
        if path != Path::new(":memory:") {
            adopt_legacy_database(path)?;
        }
        let conn = if path == Path::new(":memory:") {
            Connection::open_in_memory()?
        } else {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            restrict_to_owner(path);
            Connection::open(path)?
        };
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA cache_size = -64000;",
        )?;
        let _ = conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()));
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        let db = Database { conn: Arc::new(Mutex::new(conn)), path: path.to_path_buf() };
        // 2.3.1: only a database file the user opens imports their legacy `auth.json`; an in-memory one belongs to
        // embedders and tests, which must not pick up the user's credentials.
        let data_dir = data_dir.filter(|_| path != Path::new(":memory:"));
        crate::migrate::apply(&db, data_dir)?;
        if path != Path::new(":memory:") {
            restrict_to_owner(path);
        }
        Ok(db)
    }

    pub fn memory() -> anyhow::Result<Self> {
        Self::open_in(Path::new(":memory:"), None)
    }

    /// Run `f` with exclusive access to the connection.
    pub fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> anyhow::Result<T> {
        let conn = self.conn.lock();
        Ok(f(&conn)?)
    }

    /// `BEGIN DEFERRED` transaction.
    pub fn transaction<T>(&self, f: impl FnOnce(&Connection) -> anyhow::Result<T>) -> anyhow::Result<T> {
        self.tx("BEGIN DEFERRED", f)
    }

    /// `BEGIN IMMEDIATE` transaction (durable event commits).
    pub fn immediate<T>(&self, f: impl FnOnce(&Connection) -> anyhow::Result<T>) -> anyhow::Result<T> {
        self.tx("BEGIN IMMEDIATE", f)
    }

    fn tx<T>(&self, begin: &str, f: impl FnOnce(&Connection) -> anyhow::Result<T>) -> anyhow::Result<T> {
        let conn = self.conn.lock();
        conn.execute_batch(begin)?;
        match f(&conn) {
            Ok(v) => {
                if let Err(e) = conn.execute_batch("COMMIT") {
                    // SQLite keeps the transaction open after some commit failures.
                    let _ = conn.execute_batch("ROLLBACK");
                    return Err(e.into());
                }
                Ok(v)
            }
            Err(e) => {
                // After errors such as SQLITE_FULL, SQLite rolls the whole transaction back itself, so this rollback
                // has nothing to undo and fails: the body's error is reported, never the rollback's.
                let _ = conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }
}
