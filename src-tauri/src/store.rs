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

use crate::crypto::{Cipher, CryptoError};
use crate::ipc::{Entry, EntryKind, ListQuery, MoveDirection};

/// Default number of entries shown in (and kept by) History.
pub const HISTORY_CAP: usize = 500;

const SCHEMA_VERSION: i64 = 3;

/// RFC 3339 in UTC with fixed-width nanoseconds, so text order equals time order.
const TIMESTAMP: &[FormatItem<'static>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:9]Z");

const COLUMNS: &str =
    "id, content, created_at, last_used_at, is_favorite, label, position, is_secret, source_app, enc";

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
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    /// Encrypted rows exist but the key to read them is missing or wrong.
    /// The text is `ipc::HISTORY_LOCKED`, part of the IPC contract.
    #[error("history-locked")]
    Locked,
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Lowercase hex SHA-256 of `content`, used to detect re-copied text.
pub fn content_hash(content: &str) -> String {
    Sha256::digest(content.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What a bulk delete removed. Secret rows keep their value in the keychain
/// under `keychain_refs`; the caller deletes those items.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Evicted {
    pub rows: usize,
    pub keychain_refs: Vec<String>,
}

pub struct Store {
    conn: Connection,
    cipher: Option<Cipher>,
    /// Set by [`Store::lock`]: rows cannot be read or written until
    /// [`Store::unlock`] or [`Store::reset`].
    locked: bool,
    /// How many entries History shows (and the watcher keeps).
    cap: usize,
    /// Last timestamp handed out; new ones are strictly later so that
    /// "newest first" is well defined even within one clock tick.
    last_stamp: Option<OffsetDateTime>,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::init(Connection::open(path)?, None)
    }

    pub fn open_with_cipher(path: impl AsRef<Path>, cipher: Option<Cipher>) -> Result<Self> {
        Self::init(Connection::open(path)?, cipher)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?, None)
    }

    /// Initialize a store from an existing SQLite connection.
    pub fn from_connection(conn: Connection) -> Result<Self> {
        Self::init(conn, None)
    }

    fn init(conn: Connection, cipher: Option<Cipher>) -> Result<Self> {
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
                 source_app TEXT NULL,
                 enc INTEGER NOT NULL DEFAULT 0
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
        let version: i64 =
            conn.query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))?;
        if version == 2 {
            conn.execute_batch(
                "ALTER TABLE entries ADD COLUMN enc INTEGER NOT NULL DEFAULT 0;
                 UPDATE schema_version SET version = 3;",
            )?;
        }

        let latest: Option<String> =
            conn.query_row("SELECT MAX(last_used_at) FROM entries", [], |r| r.get(0))?;
        let last_stamp = latest.map(|s| parse_stamp(&s)).transpose()?;
        Ok(Self {
            conn,
            cipher,
            locked: false,
            cap: HISTORY_CAP,
            last_stamp,
        })
    }

    /// Change how many entries [`Store::list`] returns for History.
    pub fn set_cap(&mut self, cap: usize) {
        self.cap = cap;
    }

    /// Whether new and rewritten rows are encrypted.
    pub fn encrypted(&self) -> bool {
        self.cipher.is_some()
    }

    /// The key new and rewritten rows are encrypted with.
    pub fn cipher(&self) -> Option<&Cipher> {
        self.cipher.as_ref()
    }

    /// Whether the encrypted rows cannot be read (see [`StoreError::Locked`]).
    pub fn locked(&self) -> bool {
        self.locked
    }

    /// Stop reading and writing rows until [`Store::unlock`] or [`Store::reset`].
    pub fn lock(&mut self) {
        self.cipher = None;
        self.locked = true;
    }

    /// Use `cipher` if it opens every encrypted row and return `true`;
    /// otherwise lock the store and return `false`.
    pub fn unlock(&mut self, cipher: Cipher) -> Result<bool> {
        let opens = {
            let mut stmt = self
                .conn
                .prepare("SELECT content, label, is_secret FROM entries WHERE enc = 1")?;
            let mut rows = stmt.query([])?;
            let mut opens = true;
            while let Some(row) = rows.next()? {
                let content: String = row.get(0)?;
                let label: Option<String> = row.get(1)?;
                let is_secret: bool = row.get(2)?;
                if (!is_secret && cipher.decrypt(&content).is_err())
                    || label.is_some_and(|label| cipher.decrypt(&label).is_err())
                {
                    opens = false;
                    break;
                }
            }
            opens
        };
        if opens {
            self.cipher = Some(cipher);
            self.locked = false;
        } else {
            self.lock();
        }
        Ok(opens)
    }

    /// Delete every row, favorites included, and continue unlocked and
    /// unencrypted ("Start a fresh history").
    pub fn reset(&mut self) -> Result<Evicted> {
        let evicted = self.delete_where("1 = 1", &[])?;
        self.cipher = None;
        self.locked = false;
        Ok(evicted)
    }

    fn ensure_unlocked(&self) -> Result<()> {
        if self.locked {
            return Err(StoreError::Locked);
        }
        Ok(())
    }

    /// Whether any row is stored encrypted (it then needs the key to be read).
    pub fn has_encrypted_rows(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM entries WHERE enc = 1)",
            [],
            |r| r.get(0),
        )?)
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
        self.ensure_unlocked()?;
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
        let enc = i64::from(self.cipher.is_some());
        let id = match existing {
            Some(id) => {
                let entry = self.get(id)?;
                let stored_content = if entry.is_secret {
                    String::new()
                } else {
                    self.encrypt_field(&entry.content)
                };
                let stored_label = entry
                    .label
                    .as_deref()
                    .map(|label| self.encrypt_field(label));
                self.conn.execute(
                    "UPDATE entries SET content = ?1, label = ?2, enc = ?3,
                         last_used_at = ?4, source_app = ?5 WHERE id = ?6",
                    params![stored_content, stored_label, enc, now, source_app, id],
                )?;
                id
            }
            None => {
                let stored_content = self.encrypt_field(content);
                self.conn.execute(
                    "INSERT INTO entries (content, content_hash, created_at, last_used_at, source_app, enc)
                     VALUES (?1, ?2, ?3, ?3, ?4, ?5)",
                    params![stored_content, hash, now, source_app, enc],
                )?;
                self.conn.last_insert_rowid()
            }
        };
        self.get(id)
    }

    /// Insert a secret copy whose value is already in the keychain under
    /// `keychain_ref`. The row is blank from the start, so neither the text
    /// nor its hash ever reaches the file.
    pub fn record_secret(&mut self, source_app: Option<&str>, keychain_ref: &str) -> Result<Entry> {
        self.ensure_unlocked()?;
        let now = self.next_stamp()?;
        let enc = i64::from(self.cipher.is_some());
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO entries (content, content_hash, created_at, last_used_at, is_secret,
                 keychain_ref, source_app, enc)
             VALUES ('', 'pending:' || ?1, ?2, ?2, 1, ?1, ?3, ?4)",
            params![keychain_ref, now, source_app, enc],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "UPDATE entries SET content_hash = 'secret:' || id WHERE id = ?1",
            [id],
        )?;
        tx.commit()?;
        self.get(id)
    }

    pub fn get(&self, id: i64) -> Result<Entry> {
        let raw = self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM entries WHERE id = ?1"),
                [id],
                row_to_entry,
            )
            .optional()?
            .ok_or(StoreError::NotFound(id))?;
        self.decode_entry(raw)
    }

    /// History (newest first, capped) or Favorites (manual order), filtered by
    /// a case-insensitive substring of content or label. Secret content is
    /// never matched.
    pub fn list(&self, query: &ListQuery) -> Result<Vec<Entry>> {
        self.ensure_unlocked()?;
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
            self.cap
        };
        let mut out = Vec::new();
        for entry in rows {
            let entry = self.decode_entry(entry?)?;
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
        let entry = self.get(id)?;
        let label = label.map(str::trim).filter(|l| !l.is_empty());
        let stored_label = label.map(|value| self.encrypt_field(value));
        let stored_content = if entry.is_secret {
            String::new()
        } else {
            self.encrypt_field(&entry.content)
        };
        self.update_one(
            "UPDATE entries SET content = ?1, label = ?2, enc = ?3 WHERE id = ?4",
            params![
                stored_content,
                stored_label,
                i64::from(self.cipher.is_some()),
                id
            ],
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
        let entry = self.get(id)?;
        let stored_label = entry
            .label
            .as_deref()
            .map(|label| self.encrypt_field(label));
        let enc = i64::from(self.cipher.is_some());
        match keychain_ref {
            Some(r) => {
                self.update_one(
                    "UPDATE entries SET is_secret = 1, keychain_ref = ?1, content = '',
                         content_hash = 'secret:' || id, label = ?2, enc = ?3 WHERE id = ?4",
                    params![r, stored_label, enc, id],
                    id,
                )?;
            }
            None => {
                self.update_one(
                    "UPDATE entries SET is_secret = 0, keychain_ref = NULL, label = ?1, enc = ?2
                     WHERE id = ?3",
                    params![stored_label, enc, id],
                    id,
                )?;
            }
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
        let entry = self.get(id)?;
        let stored_content = self.encrypt_field(content);
        let stored_label = entry
            .label
            .as_deref()
            .map(|label| self.encrypt_field(label));
        self.update_one(
            "UPDATE entries SET content = ?1, label = ?2, content_hash = ?3, enc = ?4
             WHERE id = ?5 AND is_secret = 0",
            params![
                stored_content,
                stored_label,
                content_hash(content),
                i64::from(self.cipher.is_some()),
                id
            ],
            id,
        )?;
        self.get(id)
    }

    /// Turn a secret entry back into a plain one holding `content`, in one
    /// transaction. A plain duplicate of that text is merged away (deleted);
    /// a favorite duplicate is an error and leaves the secret untouched.
    pub fn restore_plain(&mut self, id: i64, content: &str) -> Result<Entry> {
        let hash = content_hash(content);
        let current = self.get(id)?;
        let stored_content = self.encrypt_field(content);
        let stored_label = current
            .label
            .as_deref()
            .map(|label| self.encrypt_field(label));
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
            "UPDATE entries SET content = ?1, label = ?2, content_hash = ?3, is_secret = 0,
                 keychain_ref = NULL, enc = ?4 WHERE id = ?5 AND is_secret = 1",
            params![
                stored_content,
                stored_label,
                hash,
                i64::from(self.cipher.is_some()),
                id
            ],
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
    pub fn evict(&mut self, cap: usize) -> Result<Evicted> {
        let cap = i64::try_from(cap).unwrap_or(i64::MAX);
        self.delete_where(
            "is_favorite = 0 AND id NOT IN (
                 SELECT id FROM entries ORDER BY last_used_at DESC, id DESC LIMIT ?1
             )",
            &[&cap],
        )
    }

    /// Delete non-favorite entries last copied or pasted before the
    /// retention cutoff.
    pub fn evict_older_than(&mut self, days: u32) -> Result<Evicted> {
        let cutoff = (OffsetDateTime::now_utc() - time::Duration::days(i64::from(days)))
            .format(TIMESTAMP)
            .map_err(|_| StoreError::Timestamp)?;
        self.delete_where("is_favorite = 0 AND last_used_at < ?1", &[&cutoff])
    }

    /// Delete the rows matching `condition` in one transaction, returning the
    /// keychain references of the secret ones.
    fn delete_where(
        &mut self,
        condition: &str,
        params: &[&dyn rusqlite::ToSql],
    ) -> Result<Evicted> {
        let tx = self.conn.transaction()?;
        let keychain_refs = tx
            .prepare(&format!(
                "SELECT keychain_ref FROM entries WHERE keychain_ref IS NOT NULL AND ({condition})"
            ))?
            .query_map(params, |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        let rows = tx.execute(&format!("DELETE FROM entries WHERE {condition}"), params)?;
        tx.commit()?;
        Ok(Evicted {
            rows,
            keychain_refs,
        })
    }

    /// Rewrite every row between plaintext and encrypted form atomically.
    pub fn set_encryption(&mut self, on: bool, cipher: Cipher) -> Result<()> {
        self.ensure_unlocked()?;
        let tx = self.conn.transaction()?;
        let mut stmt = tx.prepare("SELECT id, content, label, is_secret, enc FROM entries")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, bool>(4)?,
            ))
        })?;
        let mut values = Vec::new();
        for row in rows {
            values.push(row?);
        }
        drop(stmt);
        for (id, content, label, is_secret, encrypted) in values {
            if encrypted == on {
                continue;
            }
            let content = if is_secret {
                String::new()
            } else if encrypted {
                cipher.decrypt(&content)?
            } else {
                content
            };
            let label = match (label, encrypted) {
                (Some(value), true) => Some(cipher.decrypt(&value)?),
                (value, false) => value,
                (None, true) => None,
            };
            let content = if on && !is_secret {
                cipher.encrypt(&content)
            } else {
                content
            };
            let label = label.map(|value| if on { cipher.encrypt(&value) } else { value });
            tx.execute(
                "UPDATE entries SET content = ?1, label = ?2, enc = ?3 WHERE id = ?4",
                params![content, label, on, id],
            )?;
        }
        tx.commit()?;
        self.cipher = on.then_some(cipher);
        Ok(())
    }

    fn encrypt_field(&self, value: &str) -> String {
        self.cipher
            .as_ref()
            .map_or_else(|| value.to_owned(), |cipher| cipher.encrypt(value))
    }

    fn decode_entry(&self, raw: RawEntry) -> Result<Entry> {
        self.ensure_unlocked()?;
        let mut entry = raw.entry;
        if raw.enc {
            let cipher = self.cipher.as_ref().ok_or(CryptoError::InvalidCiphertext)?;
            if !entry.is_secret {
                entry.content = cipher.decrypt(&entry.content)?;
            }
            entry.label = entry
                .label
                .as_deref()
                .map(|label| cipher.decrypt(label))
                .transpose()?;
        }
        Ok(entry)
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

struct RawEntry {
    entry: Entry,
    enc: bool,
}

fn row_to_entry(row: &Row<'_>) -> rusqlite::Result<RawEntry> {
    Ok(RawEntry {
        entry: Entry {
            id: row.get(0)?,
            content: row.get(1)?,
            created_at: row.get(2)?,
            last_used_at: row.get(3)?,
            is_favorite: row.get(4)?,
            label: row.get(5)?,
            position: row.get(6)?,
            is_secret: row.get(7)?,
            source_app: row.get(8)?,
            // Media kinds are stored starting with A1 (store schema v4); until
            // then every row is plain text with no media file.
            kind: EntryKind::Text,
            media_url: None,
            width: None,
            height: None,
        },
        enc: row.get(9)?,
    })
}
