//! SQLite-backed history and favorites.
//!
//! One `entries` table holds both: a favorite is an entry with `is_favorite = 1`
//! and a `position` among favorites. Secret entries keep their content in the
//! OS keychain (`keychain_ref`); their `content` column is blank and their
//! `content_hash` is a per-row placeholder, so nothing derived from the secret
//! is written to the file.

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension, Row};
use sha2::{Digest, Sha256};
use time::{format_description::FormatItem, macros::format_description, OffsetDateTime};

use crate::ipc::{Entry, ListQuery, MoveDirection};

/// Default number of entries shown in (and kept by) History.
pub const HISTORY_CAP: usize = 500;

const SCHEMA_VERSION: i64 = 2;

/// RFC 3339 in UTC with fixed-width nanoseconds, so text order equals time order.
const TIMESTAMP: &[FormatItem<'static>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:9]Z");

const COLUMNS: &str =
    "id, content, created_at, last_used_at, is_favorite, label, position, is_secret, source_app";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("history database error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("entry {0} no longer exists")]
    NotFound(i64),
    #[error("history database was created by a newer Khapun (schema {0})")]
    UnsupportedSchema(i64),
    #[error("could not read a timestamp from the history database")]
    Timestamp,
    #[error("another favorite already has this text; remove it first")]
    DuplicateFavorite,
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Lowercase hex SHA-256 of `content`, used to detect re-copied text.
pub fn content_hash(content: &str) -> String {
    Sha256::digest(content.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub struct Store {
    conn: Connection,
    /// Last timestamp handed out; new ones are strictly later so that
    /// "newest first" is well defined even within one clock tick.
    last_stamp: Option<OffsetDateTime>,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    /// Initialize a store from an existing SQLite connection.
    pub fn from_connection(conn: Connection) -> Result<Self> {
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS entries (
                 id INTEGER PRIMARY KEY,
                 content TEXT NOT NULL,
                 content_hash TEXT NOT NULL UNIQUE,
                 created_at TEXT NOT NULL,
                 last_used_at TEXT NOT NULL,
                 is_favorite INTEGER NOT NULL DEFAULT 0,
                 label TEXT NULL,
                 position INTEGER NULL,
                 is_secret INTEGER NOT NULL DEFAULT 0,
                 keychain_ref TEXT NULL,
                 source_app TEXT NULL
             );
             CREATE INDEX IF NOT EXISTS entries_last_used ON entries (last_used_at);",
        )?;
        let version: Option<i64> =
            conn.query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))?;
        match version {
            None => {
                conn.execute(
                    "INSERT INTO schema_version (version) VALUES (?1)",
                    [SCHEMA_VERSION],
                )?;
            }
            Some(v) if v > SCHEMA_VERSION => return Err(StoreError::UnsupportedSchema(v)),
            Some(1) => {
                conn.execute_batch(
                    "ALTER TABLE entries ADD COLUMN source_app TEXT NULL;
                     UPDATE schema_version SET version = 2;",
                )?;
            }
            Some(_) => {}
        }

        let latest: Option<String> =
            conn.query_row("SELECT MAX(last_used_at) FROM entries", [], |r| r.get(0))?;
        let last_stamp = latest.map(|s| parse_stamp(&s)).transpose()?;
        Ok(Self { conn, last_stamp })
    }

    /// Insert `content`, or bump the existing identical entry to the top.
    pub fn record(&mut self, content: &str) -> Result<Entry> {
        self.record_with_source_app(content, None)
    }

    /// Insert `content`, or bump the existing identical entry to the top,
    /// recording the application that owned the foreground window at capture.
    pub fn record_with_source_app(
        &mut self,
        content: &str,
        source_app: Option<&str>,
    ) -> Result<Entry> {
        let hash = content_hash(content);
        let now = self.next_stamp()?;
        let existing: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM entries WHERE content_hash = ?1",
                [&hash],
                |r| r.get(0),
            )
            .optional()?;
        let id = match existing {
            Some(id) => {
                self.conn.execute(
                    "UPDATE entries SET last_used_at = ?1, source_app = ?2 WHERE id = ?3",
                    params![now, source_app, id],
                )?;
                id
            }
            None => {
                self.conn.execute(
                    "INSERT INTO entries (content, content_hash, created_at, last_used_at, source_app)
                     VALUES (?1, ?2, ?3, ?3, ?4)",
                    params![content, hash, now, source_app],
                )?;
                self.conn.last_insert_rowid()
            }
        };
        self.get(id)
    }

    pub fn get(&self, id: i64) -> Result<Entry> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM entries WHERE id = ?1"),
                [id],
                row_to_entry,
            )
            .optional()?
            .ok_or(StoreError::NotFound(id))
    }

    /// History (newest first, capped) or Favorites (manual order), filtered by
    /// a case-insensitive substring of content or label. Secret content is
    /// never matched.
    pub fn list(&self, query: &ListQuery) -> Result<Vec<Entry>> {
        let sql = if query.favorites_only {
            format!(
                "SELECT {COLUMNS} FROM entries WHERE is_favorite = 1 ORDER BY position ASC, id ASC"
            )
        } else {
            format!("SELECT {COLUMNS} FROM entries ORDER BY last_used_at DESC, id DESC")
        };
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], row_to_entry)?;
        let needle = query.filter.trim().to_lowercase();
        let limit = if query.favorites_only {
            usize::MAX
        } else {
            HISTORY_CAP
        };
        let mut out = Vec::new();
        for entry in rows {
            let entry = entry?;
            if needle.is_empty() || matches(&entry, &needle) {
                out.push(entry);
                if out.len() == limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Star (append to the end of Favorites) or unstar an entry.
    pub fn toggle_favorite(&mut self, id: i64) -> Result<Entry> {
        let entry = self.get(id)?;
        if entry.is_favorite {
            self.conn.execute(
                "UPDATE entries SET is_favorite = 0, position = NULL WHERE id = ?1",
                [id],
            )?;
        } else {
            self.conn.execute(
                "UPDATE entries SET is_favorite = 1,
                     position = (SELECT COALESCE(MAX(position), 0) + 1 FROM entries WHERE is_favorite = 1)
                 WHERE id = ?1",
                [id],
            )?;
        }
        self.get(id)
    }

    /// Set the label; blank clears it.
    pub fn set_label(&mut self, id: i64, label: Option<&str>) -> Result<Entry> {
        let label = label.map(str::trim).filter(|l| !l.is_empty());
        self.update_one(
            "UPDATE entries SET label = ?1 WHERE id = ?2",
            params![label, id],
            id,
        )?;
        self.get(id)
    }

    /// Swap a favorite with its neighbour; no-op at either end.
    pub fn move_entry(&mut self, id: i64, direction: MoveDirection) -> Result<()> {
        let position: Option<i64> = self
            .conn
            .query_row(
                "SELECT position FROM entries WHERE id = ?1 AND is_favorite = 1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(StoreError::NotFound(id))?;
        let Some(position) = position else {
            return Ok(());
        };
        let neighbour_sql = match direction {
            MoveDirection::Up => {
                "SELECT id, position FROM entries WHERE is_favorite = 1 AND position < ?1
                 ORDER BY position DESC LIMIT 1"
            }
            MoveDirection::Down => {
                "SELECT id, position FROM entries WHERE is_favorite = 1 AND position > ?1
                 ORDER BY position ASC LIMIT 1"
            }
        };
        let neighbour: Option<(i64, i64)> = self
            .conn
            .query_row(neighbour_sql, [position], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        if let Some((other_id, other_position)) = neighbour {
            let tx = self.conn.transaction()?;
            tx.execute(
                "UPDATE entries SET position = ?1 WHERE id = ?2",
                params![other_position, id],
            )?;
            tx.execute(
                "UPDATE entries SET position = ?1 WHERE id = ?2",
                params![position, other_id],
            )?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn delete(&mut self, id: i64) -> Result<()> {
        self.update_one("DELETE FROM entries WHERE id = ?1", params![id], id)
    }

    /// `Some(ref)`: mark secret, remember the keychain reference, blank the
    /// content. `None`: clear the secret flag and reference; the caller then
    /// restores the content with [`Store::set_content`].
    pub fn set_secret_ref(&mut self, id: i64, keychain_ref: Option<String>) -> Result<Entry> {
        match keychain_ref {
            Some(r) => self.update_one(
                "UPDATE entries SET is_secret = 1, keychain_ref = ?1, content = '',
                     content_hash = 'secret:' || id
                 WHERE id = ?2",
                params![r, id],
                id,
            )?,
            None => self.update_one(
                "UPDATE entries SET is_secret = 0, keychain_ref = NULL WHERE id = ?1",
                params![id],
                id,
            )?,
        }
        self.get(id)
    }

    /// Keychain reference of a secret entry, `None` for plain entries.
    pub fn keychain_ref(&self, id: i64) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT keychain_ref FROM entries WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(StoreError::NotFound(id))
    }

    /// Replace the content of a non-secret entry (used when a secret is made
    /// plain again).
    pub fn set_content(&mut self, id: i64, content: &str) -> Result<Entry> {
        self.update_one(
            "UPDATE entries SET content = ?1, content_hash = ?2 WHERE id = ?3 AND is_secret = 0",
            params![content, content_hash(content), id],
            id,
        )?;
        self.get(id)
    }

    /// Turn a secret entry back into a plain one holding `content`, in one
    /// transaction. A plain duplicate of that text is merged away (deleted);
    /// a favorite duplicate is an error and leaves the secret untouched.
    pub fn restore_plain(&mut self, id: i64, content: &str) -> Result<Entry> {
        let hash = content_hash(content);
        let tx = self.conn.transaction()?;
        let duplicate: Option<(i64, bool)> = tx
            .query_row(
                "SELECT id, is_favorite FROM entries WHERE content_hash = ?1 AND id != ?2",
                params![hash, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match duplicate {
            Some((_, true)) => return Err(StoreError::DuplicateFavorite),
            Some((other, false)) => {
                tx.execute("DELETE FROM entries WHERE id = ?1", [other])?;
            }
            None => {}
        }
        let updated = tx.execute(
            "UPDATE entries SET content = ?1, content_hash = ?2, is_secret = 0, keychain_ref = NULL
             WHERE id = ?3 AND is_secret = 1",
            params![content, hash, id],
        )?;
        if updated == 0 {
            return Err(StoreError::NotFound(id));
        }
        tx.commit()?;
        self.get(id)
    }

    /// Mark an entry as just used (pasted), moving it to the top of History.
    pub fn touch(&mut self, id: i64) -> Result<()> {
        let now = self.next_stamp()?;
        self.update_one(
            "UPDATE entries SET last_used_at = ?1 WHERE id = ?2",
            params![now, id],
            id,
        )
    }

    /// Delete non-favorite entries older than the newest `cap` entries.
    /// Returns the number of deleted rows.
    pub fn evict(&mut self, cap: usize) -> Result<usize> {
        let cap = i64::try_from(cap).unwrap_or(i64::MAX);
        Ok(self.conn.execute(
            "DELETE FROM entries WHERE is_favorite = 0 AND id NOT IN (
                 SELECT id FROM entries ORDER BY last_used_at DESC, id DESC LIMIT ?1
             )",
            [cap],
        )?)
    }

    fn update_one(&self, sql: &str, params: impl rusqlite::Params, id: i64) -> Result<()> {
        match self.conn.execute(sql, params)? {
            0 => Err(StoreError::NotFound(id)),
            _ => Ok(()),
        }
    }

    fn next_stamp(&mut self) -> Result<String> {
        let mut now = OffsetDateTime::now_utc();
        if let Some(last) = self.last_stamp {
            if now <= last {
                now = last + time::Duration::nanoseconds(1);
            }
        }
        self.last_stamp = Some(now);
        now.format(TIMESTAMP).map_err(|_| StoreError::Timestamp)
    }
}

fn parse_stamp(s: &str) -> Result<OffsetDateTime> {
    time::PrimitiveDateTime::parse(s, TIMESTAMP)
        .map(|t| t.assume_utc())
        .map_err(|_| StoreError::Timestamp)
}

fn matches(entry: &Entry, needle: &str) -> bool {
    let in_label = entry
        .label
        .as_deref()
        .is_some_and(|l| l.to_lowercase().contains(needle));
    let in_content = !entry.is_secret && entry.content.to_lowercase().contains(needle);
    in_label || in_content
}

fn row_to_entry(row: &Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: row.get(0)?,
        content: row.get(1)?,
        created_at: row.get(2)?,
        last_used_at: row.get(3)?,
        is_favorite: row.get(4)?,
        label: row.get(5)?,
        position: row.get(6)?,
        is_secret: row.get(7)?,
        source_app: row.get(8)?,
    })
}
