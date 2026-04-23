use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use std::path::Path;

pub struct LocalDb {
    conn: Connection,
}

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub path: String,
    pub rev_counter: i64,
    pub hash: String,
    pub size: i64,
    pub mtime: i64,
    pub local_mtime: i64,
    pub pending_upload: bool,
    pub deleted: bool,
    pub updated_at: i64,
}

impl LocalDb {
    pub fn open(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create db dir {}", parent.display()))?;
        }

        let conn = Connection::open_with_flags(
            db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_CREATE,
        )
        .with_context(|| format!("failed to open database at {}", db_path.display()))?;

        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA busy_timeout=5000;
             PRAGMA foreign_keys=ON;",
        )?;

        let db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS local_index (
                    path           TEXT PRIMARY KEY,
                    rev_counter    INTEGER NOT NULL DEFAULT 0,
                    hash           TEXT NOT NULL DEFAULT '',
                    size           INTEGER NOT NULL DEFAULT 0,
                    mtime          INTEGER NOT NULL DEFAULT 0,
                    local_mtime    INTEGER NOT NULL DEFAULT 0,
                    pending_upload INTEGER NOT NULL DEFAULT 0,
                    deleted        INTEGER NOT NULL DEFAULT 0,
                    updated_at     INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS config (
                    key        TEXT PRIMARY KEY,
                    value      TEXT NOT NULL DEFAULT '',
                    updated_at INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS event_cursor (
                    vault_id     TEXT PRIMARY KEY,
                    last_seen_seq INTEGER NOT NULL DEFAULT 0,
                    updated_at   INTEGER NOT NULL DEFAULT 0
                );",
            )
            .context("failed to create schema")?;
        Ok(())
    }

    pub fn integrity_check(&self) -> Result<()> {
        let result: String = self
            .conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if result != "ok" {
            anyhow::bail!("database integrity check failed: {}", result);
        }
        Ok(())
    }

    pub fn upsert_file(&self, entry: &FileEntry) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;

        self.conn.execute(
            "INSERT INTO local_index (path, rev_counter, hash, size, mtime, local_mtime, pending_upload, deleted, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(path) DO UPDATE SET
                rev_counter = excluded.rev_counter,
                hash = excluded.hash,
                size = excluded.size,
                mtime = excluded.mtime,
                local_mtime = excluded.local_mtime,
                pending_upload = excluded.pending_upload,
                deleted = excluded.deleted,
                updated_at = excluded.updated_at",
            params![
                entry.path,
                entry.rev_counter,
                entry.hash,
                entry.size,
                entry.mtime,
                entry.local_mtime,
                entry.pending_upload as i32,
                entry.deleted as i32,
                now,
            ],
        )
        .with_context(|| format!("failed to upsert file {}", entry.path))?;
        Ok(())
    }

    pub fn get_file(&self, path: &str) -> Result<Option<FileEntry>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path, rev_counter, hash, size, mtime, local_mtime, pending_upload, deleted, updated_at FROM local_index WHERE path = ?1")?;

        let result = stmt.query_row(params![path], |row| {
            Ok(FileEntry {
                path: row.get(0)?,
                rev_counter: row.get(1)?,
                hash: row.get(2)?,
                size: row.get(3)?,
                mtime: row.get(4)?,
                local_mtime: row.get(5)?,
                pending_upload: row.get::<_, i32>(6)? != 0,
                deleted: row.get::<_, i32>(7)? != 0,
                updated_at: row.get(8)?,
            })
        });

        match result {
            Ok(entry) => Ok(Some(entry)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e).with_context(|| format!("failed to query file {}", path)),
        }
    }

    pub fn get_all_files(&self) -> Result<Vec<FileEntry>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path, rev_counter, hash, size, mtime, local_mtime, pending_upload, deleted, updated_at FROM local_index WHERE deleted = 0")?;

        let entries = stmt
            .query_map([], |row| {
                Ok(FileEntry {
                    path: row.get(0)?,
                    rev_counter: row.get(1)?,
                    hash: row.get(2)?,
                    size: row.get(3)?,
                    mtime: row.get(4)?,
                    local_mtime: row.get(5)?,
                    pending_upload: row.get::<_, i32>(6)? != 0,
                    deleted: row.get::<_, i32>(7)? != 0,
                    updated_at: row.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()
            .context("failed to query all files")?;

        Ok(entries)
    }

    pub fn mark_deleted(&self, path: &str) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;
        self.conn.execute(
            "UPDATE local_index SET deleted = 1, updated_at = ?1 WHERE path = ?2",
            params![now, path],
        )?;
        Ok(())
    }

    pub fn remove_file(&self, path: &str) -> Result<()> {
        self.conn.execute("DELETE FROM local_index WHERE path = ?1", params![path])?;
        Ok(())
    }

    pub fn set_pending_upload(&self, path: &str, pending: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE local_index SET pending_upload = ?1 WHERE path = ?2",
            params![pending as i32, path],
        )?;
        Ok(())
    }

    pub fn set_config(&self, key: &str, value: &str) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;

        self.conn.execute(
            "INSERT INTO config (key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![key, value, now],
        )
        .with_context(|| format!("failed to set config {}", key))?;
        Ok(())
    }

    pub fn get_config(&self, key: &str) -> Result<Option<String>> {
        let mut stmt = self.conn.prepare("SELECT value FROM config WHERE key = ?1")?;
        let result = stmt.query_row(params![key], |row| row.get::<_, String>(0));
        match result {
            Ok(value) => Ok(Some(value)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e).with_context(|| format!("failed to get config {}", key)),
        }
    }

    pub fn get_last_seen_seq(&self, vault_id: &str) -> Result<i64> {
        let mut stmt = self
            .conn
            .prepare("SELECT last_seen_seq FROM event_cursor WHERE vault_id = ?1")?;
        let result = stmt.query_row(params![vault_id], |row| row.get::<_, i64>(0));
        match result {
            Ok(seq) => Ok(seq),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(0),
            Err(e) => Err(e).with_context(|| "failed to get last_seen_seq"),
        }
    }

    pub fn set_last_seen_seq(&self, vault_id: &str, seq: i64) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;
        self.conn.execute(
            "INSERT INTO event_cursor (vault_id, last_seen_seq, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(vault_id) DO UPDATE SET last_seen_seq = excluded.last_seen_seq, updated_at = excluded.updated_at",
            params![vault_id, seq, now],
        )?;
        Ok(())
    }

    pub fn checkpoint(&self) -> Result<()> {
        self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
        Ok(())
    }
}
