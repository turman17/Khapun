//! SQLite-backed history and favorites.
//!
//! One `entries` table holds both: a favorite is an entry with `is_favorite = 1`
//! and a `position` among favorites. Secret entries keep their content in the
//! OS keychain (`keychain_ref`); their `content` column is blank and their
//! `content_hash` is a per-row placeholder, so nothing derived from the secret
//! is written to the file.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rusqlite::{params, Connection, OptionalExtension, Row};
use sha2::{Digest, Sha256};
use time::{format_description::FormatItem, macros::format_description, OffsetDateTime, UtcOffset};

use crate::crypto::{Cipher, CryptoError};
use crate::ipc::{Entry, EntryKind, ListQuery, MoveDirection};

/// Default number of entries shown in (and kept by) History.
pub const HISTORY_CAP: usize = 500;

const SCHEMA_VERSION: i64 = 5;

/// RFC 3339 in UTC with fixed-width nanoseconds, so text order equals time order.
const TIMESTAMP: &[FormatItem<'static>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:9]Z");

const COLUMNS: &str = "id, content, created_at, last_used_at, is_favorite, label, position, is_secret, source_app, enc, kind, media_path, width, height";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("history database error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("entry {0} no longer exists")]
    NotFound(i64),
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
    /// The file was created by a newer Khapun (a higher schema version);
    /// its structure is unknown, so rows cannot be read or written until
    /// [`Store::reset`] recreates the file. The text is `ipc::HISTORY_NEWER`,
    /// part of the IPC contract.
    #[error("history-newer")]
    Newer,
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// The local UTC offset, read once at launch: `time` refuses to read it once
/// other threads run (see [`init_local_offset`]).
static LOCAL_OFFSET: OnceLock<UtcOffset> = OnceLock::new();

/// Remember the local UTC offset for automatic labels. Call before any other
/// thread starts; without it labels use UTC.
pub fn init_local_offset() {
    if let Ok(offset) = UtcOffset::current_local_offset() {
        let _ = LOCAL_OFFSET.set(offset);
    }
}

/// Whether an image copied while `source_app` was in front comes from the
/// system screenshot tool. On macOS the hotkey screenshot leaves no app of
/// its own in front, so no app at all counts as the screenshot tool there.
pub fn is_screenshot_source(source_app: Option<&str>) -> bool {
    let Some(app) = source_app else {
        return cfg!(target_os = "macos");
    };
    let app: String = app
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    [
        "screencapture",
        "screenshot",
        "snippingtool",
        "screenclip",
        "spectacle",
        "flameshot",
    ]
    .iter()
    .any(|tool| app.contains(tool))
}

/// The label an image gets when nobody set one.
fn auto_image_label(source_app: Option<&str>, width: u32, height: u32) -> Result<String> {
    if !is_screenshot_source(source_app) {
        return Ok(format!("Image {width}×{height}"));
    }
    let offset = LOCAL_OFFSET.get().copied().unwrap_or(UtcOffset::UTC);
    let stamp = OffsetDateTime::now_utc()
        .to_offset(offset)
        .format(&format_description!("[year]-[month]-[day] [hour]:[minute]"))
        .map_err(|_| StoreError::Timestamp)?;
    Ok(format!("Screenshot {stamp}"))
}

/// Whether `label` is one [`auto_image_label`] makes, so a re-copy may
/// replace it; anything else was set by the user and stays.
fn is_auto_image_label(label: &str) -> bool {
    if let Some(size) = label.strip_prefix("Image ") {
        return size
            .split_once('×')
            .is_some_and(|(w, h)| w.parse::<u32>().is_ok() && h.parse::<u32>().is_ok());
    }
    label.strip_prefix("Screenshot ").is_some_and(|stamp| {
        stamp.len() == 16
            && stamp
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '-' | ' ' | ':'))
    })
}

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

/// An entry [`Store::thumbnail_backfill_candidates`] found that could use a
/// thumbnail but never got one, with the single file the OS thumbnailer
/// should be pointed at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackfillCandidate {
    pub id: i64,
    pub kind: EntryKind,
    pub path: PathBuf,
}

pub struct Store {
    conn: Connection,
    cipher: Option<Cipher>,
    /// Set by [`Store::lock`]: rows cannot be read or written until
    /// [`Store::unlock`] or [`Store::reset`].
    locked: bool,
    /// Set by [`Store::init`] when the file's schema is newer than this
    /// Khapun understands: rows cannot be read or written until
    /// [`Store::reset`] recreates the file at the current schema.
    newer: bool,
    /// How many entries History shows (and the watcher keeps).
    cap: usize,
    /// Last timestamp handed out; new ones are strictly later so that
    /// "newest first" is well defined even within one clock tick.
    last_stamp: Option<OffsetDateTime>,
    media_dir: Option<PathBuf>,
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
        create_schema_version_table(&conn)?;
        let version: Option<i64> =
            conn.query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))?;
        if version.is_some_and(|v| v > SCHEMA_VERSION) {
            // The file's structure past this point is unknown (it may have
            // renamed or dropped columns this build relies on), so nothing
            // else is read from or written to `entries` -- not even the
            // `CREATE TABLE IF NOT EXISTS` that assumes today's columns --
            // until `reset` recreates it.
            return Ok(Self {
                conn,
                cipher: None,
                locked: false,
                newer: true,
                cap: HISTORY_CAP,
                last_stamp: None,
                media_dir: None,
            });
        }
        create_entries_table(&conn)?;
        match version {
            None => {
                conn.execute(
                    "INSERT INTO schema_version (version) VALUES (?1)",
                    [SCHEMA_VERSION],
                )?;
            }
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
        let version: i64 =
            conn.query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))?;
        if version == 3 {
            conn.execute_batch(
                "ALTER TABLE entries ADD COLUMN kind TEXT NOT NULL DEFAULT 'text';
                 ALTER TABLE entries ADD COLUMN media_path TEXT NULL;
                 ALTER TABLE entries ADD COLUMN width INTEGER NULL;
                 ALTER TABLE entries ADD COLUMN height INTEGER NULL;
                 UPDATE schema_version SET version = 4;",
            )?;
        }
        let version: i64 =
            conn.query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))?;
        if version == 4 {
            conn.execute_batch(
                "ALTER TABLE entries ADD COLUMN source_path TEXT NULL;
                 UPDATE schema_version SET version = 5;",
            )?;
        }

        let latest: Option<String> =
            conn.query_row("SELECT MAX(last_used_at) FROM entries", [], |r| r.get(0))?;
        let last_stamp = latest.map(|s| parse_stamp(&s)).transpose()?;
        Ok(Self {
            conn,
            cipher,
            locked: false,
            newer: false,
            cap: HISTORY_CAP,
            last_stamp,
            media_dir: None,
        })
    }

    pub fn set_media_dir(&mut self, path: impl Into<PathBuf>) {
        self.media_dir = Some(path.into());
    }
    pub fn media_dir(&self) -> Option<&Path> {
        self.media_dir.as_deref()
    }
    /// The file Reveal should show: the original file an `Image` entry was
    /// copied from, when known, else its stored PNG.
    pub fn image_path(&self, id: i64) -> Result<PathBuf> {
        let value: Option<String> = self
            .conn
            .query_row(
                "SELECT COALESCE(source_path, media_path) FROM entries WHERE id = ?1 AND kind = 'image'",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        value.map(PathBuf::from).ok_or(StoreError::NotFound(id))
    }

    /// The original file an `Image` entry was copied from, so pasting can
    /// write both it and the bitmap; `None` for a clipboard bitmap copy
    /// (e.g. a screenshot) or any other kind.
    pub fn source_path(&self, id: i64) -> Result<Option<PathBuf>> {
        let value: Option<String> = self
            .conn
            .query_row(
                "SELECT source_path FROM entries WHERE id = ?1 AND kind = 'image'",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        Ok(value.map(PathBuf::from))
    }

    /// Record image metadata while the PNG stays in the media directory.
    /// `source_path` is the original file for a Finder/Explorer image-file
    /// copy (`None` for a clipboard bitmap copy such as a screenshot); its
    /// file name becomes the label instead of the usual "Image WxH".
    pub fn record_image(
        &mut self,
        hash: &str,
        path: &Path,
        width: u32,
        height: u32,
        source_app: Option<&str>,
        source_path: Option<&Path>,
    ) -> Result<Entry> {
        self.ensure_unlocked()?;
        let now = self.next_stamp()?;
        let row_hash = format!("image:{hash}");
        let auto_label = match source_path.and_then(|p| p.file_name()) {
            Some(name) => name.to_string_lossy().into_owned(),
            None => auto_image_label(source_app, width, height)?,
        };
        let enc = i64::from(self.cipher.is_some());
        // Image rows have no text; '' is stored like any content (encrypted
        // when the history is) so every row with `enc = 1` decrypts.
        let content = self.encrypt_field("");
        let source_path_value = source_path.map(|p| p.to_string_lossy().into_owned());
        let existing: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM entries WHERE content_hash = ?1",
                [&row_hash],
                |r| r.get(0),
            )
            .optional()?;
        let id = if let Some(id) = existing {
            let (old_media_path, old_source_path): (Option<String>, Option<String>) =
                self.conn.query_row(
                    "SELECT media_path, source_path FROM entries WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
            // Auto for a plain clipboard image, or when the label is still
            // exactly the file name it was given last time (an image file's
            // label can be told apart from a custom one only that way).
            let previous_file_name = old_source_path
                .as_deref()
                .and_then(|p| Path::new(p).file_name())
                .map(|name| name.to_string_lossy().into_owned());
            let label = match self.get(id)?.label {
                Some(label)
                    if !is_auto_image_label(&label)
                        && Some(&label) != previous_file_name.as_ref() =>
                {
                    label
                }
                _ => auto_label,
            };
            self.conn.execute("UPDATE entries SET content = ?1, label = ?2, last_used_at = ?3, source_app = ?4, enc = ?5, kind = 'image', media_path = ?6, width = ?7, height = ?8, source_path = ?9 WHERE id = ?10", params![content, self.encrypt_field(&label), now, source_app, enc, path.to_string_lossy(), width, height, source_path_value, id])?;
            if let (Some(old), Some(dir)) = (old_media_path, self.media_dir.as_deref()) {
                let old = PathBuf::from(old);
                if old != path && old.starts_with(dir) {
                    let _ = std::fs::remove_file(old);
                }
            }
            id
        } else {
            self.conn.execute("INSERT INTO entries (content, content_hash, created_at, last_used_at, label, source_app, enc, kind, media_path, width, height, source_path) VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6, 'image', ?7, ?8, ?9, ?10)", params![content, row_hash, now, self.encrypt_field(&auto_label), source_app, enc, path.to_string_lossy(), width, height, source_path_value])?;
            self.conn.last_insert_rowid()
        };
        self.get(id)
    }

    pub fn clear_images(&mut self) -> Result<Evicted> {
        self.delete_where("kind = 'image'", &[])
    }

    /// Record a thumbnail generated off-thread for a `File` entry, or a
    /// stand-in thumbnail for an `Image` entry whose saved file had gone
    /// missing (see `thumbs.rs`): unlike [`Store::record_image`], the
    /// row's own kind is untouched; `media_path`/`width`/`height` just
    /// change. Deleting the row deletes the thumbnail the same way as an
    /// image's own file ([`Store::delete_where`] does not look at `kind`).
    /// `NotFound` if the row is gone or was recopied as a `Text` or `Link`
    /// entry meanwhile; the caller then simply does not emit
    /// `history-changed`.
    pub fn set_thumbnail(
        &mut self,
        id: i64,
        path: &Path,
        width: u32,
        height: u32,
    ) -> Result<Entry> {
        self.ensure_unlocked()?;
        self.update_one(
            "UPDATE entries SET media_path = ?1, width = ?2, height = ?3
             WHERE id = ?4 AND kind IN ('file', 'image')",
            params![path.to_string_lossy(), width, height, id],
            id,
        )?;
        self.get(id)
    }

    /// Entries a thumbnail could be generated for but never got one: a
    /// `File` entry from before this feature existed (`media_path` still
    /// empty), or an `Image` entry whose saved PNG has since vanished from
    /// disk (something outside Khapun, e.g. the user clearing the media
    /// folder by hand) while its original file is still there. Secrets are
    /// skipped; a `File` entry must still name exactly one existing file,
    /// and a stale `Image` entry's original must still be a single
    /// existing file. Used for the startup backfill and to re-check a
    /// queued backfill job right before it runs (`commands::thumbs`), so a
    /// job behind others in the low-priority queue skips cleanly if the
    /// entry was deleted, or stopped qualifying, while it waited.
    pub fn thumbnail_backfill_candidates(&self) -> Result<Vec<BackfillCandidate>> {
        self.ensure_unlocked()?;
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, content, enc, media_path, source_path FROM entries
             WHERE is_secret = 0 AND
                 ((kind = 'file' AND media_path IS NULL) OR
                  (kind = 'image' AND media_path IS NOT NULL))",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, kind, content, enc, media_path, source_path) = row?;
            match kind.as_str() {
                "file" => {
                    let content = if enc {
                        let cipher = self.cipher.as_ref().ok_or(CryptoError::InvalidCiphertext)?;
                        decrypt_content(cipher, "file", &content)?
                    } else {
                        content
                    };
                    if let Some(path) = crate::commands::thumbs::single_file_path(&content) {
                        out.push(BackfillCandidate {
                            id,
                            kind: EntryKind::File,
                            path,
                        });
                    }
                }
                "image" => {
                    // The SQL already requires `media_path IS NOT NULL`.
                    let Some(media_path) = media_path else {
                        continue;
                    };
                    if Path::new(&media_path).is_file() {
                        continue; // the saved PNG is fine; nothing to backfill
                    }
                    let Some(source_path) = source_path else {
                        continue;
                    };
                    let path = PathBuf::from(source_path);
                    if path.is_file() {
                        out.push(BackfillCandidate {
                            id,
                            kind: EntryKind::Image,
                            path,
                        });
                    }
                }
                _ => {}
            }
        }
        Ok(out)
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

    /// Whether the file was created by a newer Khapun (see [`StoreError::Newer`]).
    pub fn newer(&self) -> bool {
        self.newer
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
                .prepare("SELECT content, label, is_secret, kind FROM entries WHERE enc = 1")?;
            let mut rows = stmt.query([])?;
            let mut opens = true;
            while let Some(row) = rows.next()? {
                let content: String = row.get(0)?;
                let label: Option<String> = row.get(1)?;
                let is_secret: bool = row.get(2)?;
                let kind: String = row.get(3)?;
                if (!is_secret && decrypt_content(&cipher, &kind, &content).is_err())
                    || label.is_some_and(|label| cipher.decrypt(&label).is_err())
                {
                    opens = false;
                    break;
                }
            }
            opens
        };
        if opens {
            self.repair_image_rows(&cipher)?;
            self.cipher = Some(cipher);
            self.locked = false;
        } else {
            self.lock();
        }
        Ok(opens)
    }

    /// Image rows from before the fix were written with `enc = 1` and a
    /// plain '' content; store that '' encrypted like every other row.
    fn repair_image_rows(&self, cipher: &Cipher) -> Result<()> {
        let ids = self
            .conn
            .prepare(
                "SELECT id FROM entries
                 WHERE kind = 'image' AND enc = 1 AND is_secret = 0 AND content = ''",
            )?
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            self.conn.execute(
                "UPDATE entries SET content = ?1 WHERE id = ?2",
                params![cipher.encrypt(""), id],
            )?;
        }
        Ok(())
    }

    /// Delete every row, favorites included, and continue unlocked and
    /// unencrypted ("Start a fresh history"). From the `Newer` state the
    /// file's structure is unknown, so instead of a `DELETE` built for the
    /// current columns the table is dropped and recreated at the current
    /// schema (see [`reset_newer`](Self::reset_newer)).
    pub fn reset(&mut self) -> Result<Evicted> {
        if self.newer {
            return self.reset_newer();
        }
        let evicted = self.delete_where("1 = 1", &[])?;
        self.cipher = None;
        self.locked = false;
        Ok(evicted)
    }

    /// Recover from the `Newer` state: drop and recreate `entries` at the
    /// current schema and delete every file under the media directory (its
    /// rows, if any, can no longer be matched up with them). Nothing is
    /// recovered from the keychain: which rows were secret is unreadable.
    fn reset_newer(&mut self) -> Result<Evicted> {
        self.conn.execute_batch(
            "DROP TABLE IF EXISTS entries;
             DROP TABLE IF EXISTS schema_version;",
        )?;
        create_schema(&self.conn)?;
        self.conn.execute(
            "INSERT INTO schema_version (version) VALUES (?1)",
            [SCHEMA_VERSION],
        )?;
        if let Some(dir) = self.media_dir.clone() {
            remove_media_files(&dir);
        }
        self.cipher = None;
        self.locked = false;
        self.newer = false;
        self.last_stamp = None;
        Ok(Evicted::default())
    }

    fn ensure_unlocked(&self) -> Result<()> {
        if self.newer {
            return Err(StoreError::Newer);
        }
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
        self.record_typed_with_source_app(content, source_app, EntryKind::Text)
    }

    pub fn record_typed_with_source_app(
        &mut self,
        content: &str,
        source_app: Option<&str>,
        kind: EntryKind,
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
                         last_used_at = ?4, source_app = ?5, kind = ?6 WHERE id = ?7",
                    params![
                        stored_content,
                        stored_label,
                        enc,
                        now,
                        source_app,
                        kind_db(kind),
                        id
                    ],
                )?;
                id
            }
            None => {
                let stored_content = self.encrypt_field(content);
                self.conn.execute(
                    "INSERT INTO entries (content, content_hash, created_at, last_used_at, source_app, enc, kind)
                     VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6)",
                    params![stored_content, hash, now, source_app, enc, kind_db(kind)],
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
        self.ensure_unlocked()?;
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
        let evicted = self.delete_where("id = ?1", &[&id])?;
        if evicted.rows == 0 {
            Err(StoreError::NotFound(id))
        } else {
            Ok(())
        }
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
        let media_paths = tx
            .prepare(&format!(
                "SELECT media_path FROM entries WHERE media_path IS NOT NULL AND ({condition})"
            ))?
            .query_map(params, |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let rows = tx.execute(&format!("DELETE FROM entries WHERE {condition}"), params)?;
        tx.commit()?;
        if let Some(dir) = &self.media_dir {
            for path in media_paths {
                let path = PathBuf::from(path);
                if path.starts_with(dir) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        Ok(Evicted {
            rows,
            keychain_refs,
        })
    }

    /// Rewrite every row between plaintext and encrypted form atomically.
    pub fn set_encryption(&mut self, on: bool, cipher: Cipher) -> Result<()> {
        self.ensure_unlocked()?;
        let tx = self.conn.transaction()?;
        let mut stmt =
            tx.prepare("SELECT id, content, label, is_secret, enc, kind FROM entries")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, bool>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?;
        let mut values = Vec::new();
        for row in rows {
            values.push(row?);
        }
        drop(stmt);
        for (id, content, label, is_secret, encrypted, kind) in values {
            if encrypted == on {
                continue;
            }
            let content = if is_secret {
                String::new()
            } else if encrypted {
                decrypt_content(&cipher, &kind, &content)?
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
                entry.content = decrypt_content(cipher, kind_db(entry.kind), &entry.content)?;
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

/// Create `schema_version` if it is not already there. Split from
/// [`create_entries_table`] so `init` can read the schema version before
/// touching `entries`, whose current-schema `CREATE TABLE` (a no-op when
/// the table exists, but still parsed) must not run against a newer file.
fn create_schema_version_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL);")
}

/// Create `entries` and its index if they are not already there.
fn create_entries_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS entries (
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
             enc INTEGER NOT NULL DEFAULT 0,
             kind TEXT NOT NULL DEFAULT 'text', media_path TEXT NULL,
             width INTEGER NULL, height INTEGER NULL, source_path TEXT NULL
         );
         CREATE INDEX IF NOT EXISTS entries_last_used ON entries (last_used_at);",
    )
}

/// Rebuild both tables at the current schema, used by [`Store::reset_newer`]
/// after dropping whatever a newer Khapun had left.
fn create_schema(conn: &Connection) -> rusqlite::Result<()> {
    create_schema_version_table(conn)?;
    create_entries_table(conn)
}

/// Best-effort delete of every regular file directly under `dir` (not
/// recursive); used to clear stored images when the database itself is
/// recreated and their rows can no longer be read.
fn remove_media_files(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn kind_db(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Text => "text",
        EntryKind::Link => "link",
        EntryKind::File => "file",
        EntryKind::Image => "image",
    }
}

/// Decrypt a row's content. An image row's content is always '' and rows
/// written before the fix kept it plain under `enc = 1`; read those as ''.
fn decrypt_content(cipher: &Cipher, kind: &str, content: &str) -> Result<String> {
    if kind == "image" && content.is_empty() {
        return Ok(String::new());
    }
    Ok(cipher.decrypt(content)?)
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
            kind: match row.get::<_, String>(10)?.as_str() {
                "link" => EntryKind::Link,
                "file" => EntryKind::File,
                "image" => EntryKind::Image,
                _ => EntryKind::Text,
            },
            media_url: row.get::<_, Option<String>>(11)?.map(asset_url),
            width: row.get(12)?,
            height: row.get(13)?,
        },
        enc: row.get(9)?,
    })
}

fn asset_url(path: String) -> String {
    let encoded = path
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect::<String>();
    #[cfg(target_os = "windows")]
    {
        format!("http://asset.localhost/{encoded}")
    }
    #[cfg(not(target_os = "windows"))]
    {
        format!("asset://localhost{encoded}")
    }
}
