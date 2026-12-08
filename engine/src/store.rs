//! SQLite persistence for jobs and segments.

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use std::path::Path;
use std::sync::Mutex;

pub const QUEUED: &str = "queued";
pub const DOWNLOADING: &str = "downloading";
pub const PAUSED: &str = "paused";
pub const COMPLETED: &str = "completed";
pub const FAILED: &str = "failed";
pub const CANCELLED: &str = "cancelled";

#[derive(Debug, Clone, Serialize)]
pub struct Download {
    pub id: i64,
    pub url: String,
    pub dest_dir: String,
    pub filename: String,
    pub size: Option<u64>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub ranges: bool,
    pub status: String,
    pub error: Option<String>,
    pub final_path: Option<String>,
    pub downloaded: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Segment {
    pub id: i64,
    pub start: u64,
    /// Inclusive; `None` when the size is unknown (read until EOF).
    pub end: Option<u64>,
    pub done: u64,
    pub status: String,
    pub interface: Option<String>,
}

pub struct Store(Mutex<Connection>);

const MIGRATIONS: &[&str] = &[r#"
CREATE TABLE downloads(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  url TEXT NOT NULL,
  dest_dir TEXT NOT NULL,
  filename TEXT NOT NULL,
  size INTEGER,
  etag TEXT,
  last_modified TEXT,
  ranges INTEGER NOT NULL,
  status TEXT NOT NULL,
  error TEXT,
  final_path TEXT,
  created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
  updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
  completed_at TEXT
);
CREATE INDEX downloads_status ON downloads(status);
CREATE TABLE segments(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  download_id INTEGER NOT NULL REFERENCES downloads(id) ON DELETE CASCADE,
  start_byte INTEGER NOT NULL,
  end_byte INTEGER,
  done INTEGER NOT NULL DEFAULT 0,
  status TEXT NOT NULL DEFAULT 'pending',
  interface TEXT
);
CREATE INDEX segments_download ON segments(download_id);
"#, r#"
CREATE TABLE interfaces(
  id TEXT PRIMARY KEY,
  enabled INTEGER NOT NULL
);
"#, r#"
CREATE TABLE settings(
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
"#];

const DL_COLS: &str = "id, url, dest_dir, filename, size, etag, last_modified, ranges, status, error, final_path,
    (SELECT COALESCE(SUM(done), 0) FROM segments s WHERE s.download_id = downloads.id)";

fn dl(r: &Row) -> rusqlite::Result<Download> {
    Ok(Download {
        id: r.get(0)?,
        url: r.get(1)?,
        dest_dir: r.get(2)?,
        filename: r.get(3)?,
        size: r.get::<_, Option<i64>>(4)?.map(|v| v as u64),
        etag: r.get(5)?,
        last_modified: r.get(6)?,
        ranges: r.get(7)?,
        status: r.get(8)?,
        error: r.get(9)?,
        final_path: r.get(10)?,
        downloaded: r.get::<_, i64>(11)? as u64,
    })
}

// ponytail: one connection behind a mutex, called directly from async code. Every call is a
// small indexed write batched by the checkpoint timer; move to spawn_blocking if profiling shows stalls.
impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut c = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.pragma_update(None, "foreign_keys", true)?;
        let version = c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? as usize;
        if version > MIGRATIONS.len() {
            bail!("database was created by a newer HyperLoad");
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version) {
            let tx = c.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(Store(Mutex::new(c)))
    }

    fn c(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn insert(&self, d: &Download, segments: &[(u64, Option<u64>)]) -> Result<i64> {
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO downloads(url, dest_dir, filename, size, etag, last_modified, ranges, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![d.url, d.dest_dir, d.filename, d.size.map(|v| v as i64), d.etag, d.last_modified, d.ranges, d.status],
        )?;
        let id = tx.last_insert_rowid();
        insert_segments(&tx, id, segments)?;
        tx.commit()?;
        Ok(id)
    }

    pub fn get(&self, id: i64) -> Result<Download> {
        self.c()
            .query_row(&format!("SELECT {DL_COLS} FROM downloads WHERE id = ?1"), [id], dl)
            .optional()?
            .with_context(|| format!("no download with id {id}"))
    }

    pub fn list(&self) -> Result<Vec<Download>> {
        let c = self.c();
        let mut st = c.prepare(&format!("SELECT {DL_COLS} FROM downloads ORDER BY id DESC"))?;
        Ok(st.query_map([], dl)?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn segments(&self, id: i64) -> Result<Vec<Segment>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT id, start_byte, end_byte, done, status, interface FROM segments WHERE download_id = ?1 ORDER BY start_byte",
        )?;
        let rows = st.query_map([id], |r| {
            Ok(Segment {
                id: r.get(0)?,
                start: r.get::<_, i64>(1)? as u64,
                end: r.get::<_, Option<i64>>(2)?.map(|v| v as u64),
                done: r.get::<_, i64>(3)? as u64,
                status: r.get(4)?,
                interface: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_status(&self, id: i64, status: &str, error: Option<&str>) -> Result<()> {
        self.c().execute(
            "UPDATE downloads SET status = ?2, error = ?3, updated_at = CURRENT_TIMESTAMP WHERE id = ?1",
            params![id, status, error],
        )?;
        Ok(())
    }

    /// Replace the resource metadata and segment plan (first run, or the resource changed).
    pub fn replan(&self, id: i64, size: Option<u64>, etag: Option<&str>, lm: Option<&str>, ranges: bool, segments: &[(u64, Option<u64>)]) -> Result<()> {
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute(
            "UPDATE downloads SET size = ?2, etag = ?3, last_modified = ?4, ranges = ?5, updated_at = CURRENT_TIMESTAMP WHERE id = ?1",
            params![id, size.map(|v| v as i64), etag, lm, ranges],
        )?;
        tx.execute("DELETE FROM segments WHERE download_id = ?1", [id])?;
        insert_segments(&tx, id, segments)?;
        tx.commit()?;
        Ok(())
    }

    /// Persist segment progress: (segment id, bytes done, status, interface).
    pub fn checkpoint(&self, rows: &[(i64, u64, &str, Option<String>)]) -> Result<()> {
        let mut c = self.c();
        let tx = c.transaction()?;
        {
            let mut st = tx.prepare_cached("UPDATE segments SET done = ?2, status = ?3, interface = ?4 WHERE id = ?1")?;
            for (id, done, status, iface) in rows {
                st.execute(params![id, *done as i64, status, iface])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Cut segment `id` short at byte `at` and add a new segment for `at..=old end`.
    pub fn split_segment(&self, id: i64, at: u64) -> Result<i64> {
        let mut c = self.c();
        let tx = c.transaction()?;
        let (download, end): (i64, i64) = tx.query_row("SELECT download_id, end_byte FROM segments WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        tx.execute("UPDATE segments SET end_byte = ?2 WHERE id = ?1", params![id, at as i64 - 1])?;
        tx.execute("INSERT INTO segments(download_id, start_byte, end_byte, status) VALUES (?1, ?2, ?3, 'active')", params![download, at as i64, end])?;
        let new = tx.last_insert_rowid();
        tx.commit()?;
        Ok(new)
    }

    pub fn complete(&self, id: i64, final_path: &str) -> Result<()> {
        self.c().execute(
            "UPDATE downloads SET status = ?2, error = NULL, final_path = ?3,
             updated_at = CURRENT_TIMESTAMP, completed_at = CURRENT_TIMESTAMP WHERE id = ?1",
            params![id, COMPLETED, final_path],
        )?;
        Ok(())
    }

    pub fn delete(&self, id: i64) -> Result<()> {
        self.c().execute("DELETE FROM downloads WHERE id = ?1", [id])?;
        Ok(())
    }

    /// User on/off choices per adapter id; adapters never touched use the default.
    pub fn interface_prefs(&self) -> Result<std::collections::HashMap<String, bool>> {
        let c = self.c();
        let mut st = c.prepare("SELECT id, enabled FROM interfaces")?;
        Ok(st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_interface_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        self.c().execute(
            "INSERT INTO interfaces(id, enabled) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET enabled = ?2",
            params![id, enabled],
        )?;
        Ok(())
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.c().query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.c().execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2",
            params![key, value],
        )?;
        Ok(())
    }

    /// After a crash, nothing is actually running: park interrupted jobs as paused.
    pub fn park_interrupted(&self) -> Result<usize> {
        Ok(self.c().execute(
            "UPDATE downloads SET status = ?1 WHERE status IN (?2, ?3)",
            params![PAUSED, DOWNLOADING, QUEUED],
        )?)
    }
}

fn insert_segments(tx: &rusqlite::Transaction, id: i64, segments: &[(u64, Option<u64>)]) -> Result<()> {
    let mut st = tx.prepare_cached("INSERT INTO segments(download_id, start_byte, end_byte) VALUES (?1, ?2, ?3)")?;
    for (start, end) in segments {
        st.execute(params![id, *start as i64, end.map(|v| v as i64)])?;
    }
    Ok(())
}
