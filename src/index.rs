//! On-disk copy of every parsed session (`~/.ccr/index.db`), so a launch only
//! reads what changed since the last one. It is a disposable cache: anything
//! missing, stale or unreadable is parsed again from the tool's own store.

use anyhow::{Context, Result};
use rusqlite::{Connection, ErrorCode, params};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use crate::session::Session;

/// Bump when `Session` or the way it is filled changes.
const VERSION: i64 = 1;

/// What one store file held when it was last read.
pub struct Row {
    stamp: String,
    /// Bytes parsed so far, and the last few of them, so that a file that only
    /// grew can be continued. 0 when it must be read from the start.
    pub offset: u64,
    pub tail: Vec<u8>,
    sessions: Vec<u8>,
}

impl Row {
    pub fn sessions(&self) -> Option<Vec<Session>> {
        serde_json::from_slice(&self.sessions).ok()
    }
}

#[derive(Default)]
pub struct Index {
    conn: Mutex<Option<Connection>>,
    /// Rows nobody asked for yet. What is left after a scan is gone from disk.
    old: Mutex<HashMap<String, Row>>,
    changed: Mutex<Vec<(String, Row)>>,
}

/// Size and mtime of `path`; changes whenever the file does.
pub fn stamp(path: &Path) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    let t = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(format!("{}:{}", m.len(), t.as_nanos()))
}

/// [`stamp`] of a SQLite database, including writes still in its WAL.
pub fn stamp_db(path: &Path) -> Option<String> {
    let wal = PathBuf::from(format!("{}-wal", path.display()));
    let wal = stamp(&wal).filter(|s| !s.starts_with("0:"));
    Some(format!("{}+{}", stamp(path)?, wal.unwrap_or_default()))
}

fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    // Losing the cache in a power cut costs one slower launch.
    conn.execute_batch("PRAGMA page_size = 65536; PRAGMA synchronous = OFF;")?;
    if conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? != VERSION {
        conn.execute_batch(&format!(
            "BEGIN IMMEDIATE;
             DROP TABLE IF EXISTS source;
             CREATE TABLE source (key TEXT PRIMARY KEY, stamp TEXT NOT NULL,
                offset INTEGER NOT NULL, tail BLOB NOT NULL, sessions BLOB NOT NULL);
             PRAGMA user_version = {VERSION};
             COMMIT;"
        ))?;
    }
    Ok(conn)
}

fn load(conn: &Connection) -> rusqlite::Result<HashMap<String, Row>> {
    conn.prepare("SELECT key, stamp, offset, tail, sessions FROM source")?
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                Row {
                    stamp: r.get(1)?,
                    offset: r.get::<_, i64>(2)? as u64,
                    tail: r.get(3)?,
                    sessions: r.get(4)?,
                },
            ))
        })?
        .collect()
}

impl Index {
    /// Never fails: without a usable file every session is simply re-parsed.
    pub fn open() -> Self {
        let (path, default) = match std::env::var_os("CCR_INDEX_FILE") {
            Some(p) => (PathBuf::from(p), false),
            None => match dirs::home_dir() {
                Some(home) => (home.join(".ccr/index.db"), true),
                None => return Self::default(),
            },
        };
        match Self::open_at(&path) {
            Err(e) if default && is_corrupt(&e) => {
                std::fs::remove_file(&path).ok();
                Self::open_at(&path)
            }
            other => other,
        }
        .unwrap_or_default()
    }

    pub fn open_at(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // It holds conversation text: readable by the owner only.
        let mut file = std::fs::OpenOptions::new();
        file.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o600);
        file.open(path)
            .with_context(|| format!("open {}", path.display()))?;
        let conn = connect(path)?;
        let old = Mutex::new(load(&conn)?);
        Ok(Self {
            conn: Mutex::new(Some(conn)),
            old,
            changed: Mutex::default(),
        })
    }

    /// `Ok` with the stored sessions if `key` still has this `stamp`, else
    /// `Err` with the outdated row, if any.
    pub fn get(&self, key: &str, stamp: &str) -> Result<Vec<Session>, Option<Row>> {
        let Some(row) = self.old.lock().unwrap().remove(key) else {
            return Err(None);
        };
        if row.stamp != stamp {
            return Err(Some(row));
        }
        row.sessions().ok_or(None)
    }

    pub fn put(&self, key: &str, stamp: String, offset: u64, tail: Vec<u8>, found: &[Session]) {
        if let Ok(sessions) = serde_json::to_vec(found) {
            let row = Row {
                stamp,
                offset,
                tail,
                sessions,
            };
            self.changed.lock().unwrap().push((key.to_string(), row));
        }
    }

    /// Sessions of a store that is always read as a whole.
    pub fn cached(
        &self,
        key: &str,
        stamp: String,
        read: impl FnOnce() -> Result<Vec<Session>>,
    ) -> Result<Vec<Session>> {
        if let Ok(found) = self.get(key, &stamp) {
            return Ok(found);
        }
        let found = read()?;
        self.put(key, stamp, 0, Vec::new(), &found);
        Ok(found)
    }

    /// Write what changed and forget files that no longer exist.
    pub fn save(self) -> Result<()> {
        let (old, changed) = (
            self.old.into_inner().unwrap(),
            self.changed.into_inner().unwrap(),
        );
        let Some(mut conn) = self
            .conn
            .into_inner()
            .unwrap()
            .filter(|_| !old.is_empty() || !changed.is_empty())
        else {
            return Ok(());
        };
        let tx = conn.transaction()?;
        for key in old.keys() {
            tx.execute("DELETE FROM source WHERE key = ?1", [key])?;
        }
        for (key, r) in &changed {
            tx.execute(
                "INSERT OR REPLACE INTO source VALUES (?1, ?2, ?3, ?4, ?5)",
                params![key, r.stamp, r.offset as i64, r.tail, r.sessions],
            )?;
        }
        Ok(tx.commit()?)
    }
}

fn is_corrupt(e: &anyhow::Error) -> bool {
    matches!(
        e.downcast_ref::<rusqlite::Error>()
            .and_then(|e| e.sqlite_error_code()),
        Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
    )
}
