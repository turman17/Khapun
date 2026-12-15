use khapun_lib::ipc::{EntryKind, ListQuery, MoveDirection};
use khapun_lib::store::{Evicted, Store, StoreError, HISTORY_CAP};

fn history(filter: &str) -> ListQuery {
    ListQuery {
        filter: filter.into(),
        favorites_only: false,
    }
}

fn favorites() -> ListQuery {
    ListQuery {
        filter: String::new(),
        favorites_only: true,
    }
}

fn contents(store: &Store, query: &ListQuery) -> Vec<String> {
    store
        .list(query)
        .unwrap()
        .into_iter()
        .map(|e| e.content)
        .collect()
}

#[test]
fn record_twice_bumps_without_duplicate() {
    let mut store = Store::open_in_memory().unwrap();
    let first = store.record_with_source_app("a", Some("TextEdit")).unwrap();
    store.record("b").unwrap();
    let again = store.record_with_source_app("a", Some("Safari")).unwrap();

    assert_eq!(again.id, first.id);
    assert_eq!(again.created_at, first.created_at);
    assert!(again.last_used_at > first.last_used_at);
    assert_eq!(again.source_app.as_deref(), Some("Safari"));
    assert_eq!(contents(&store, &history("")), ["a", "b"]);
}

#[test]
fn migrates_version_one_database_to_source_app_column() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE schema_version (version INTEGER NOT NULL);
         INSERT INTO schema_version (version) VALUES (1);
         CREATE TABLE entries (
             id INTEGER PRIMARY KEY,
             content TEXT NOT NULL,
             content_hash TEXT NOT NULL UNIQUE,
             created_at TEXT NOT NULL,
             last_used_at TEXT NOT NULL,
             is_favorite INTEGER NOT NULL DEFAULT 0,
             label TEXT NULL,
             position INTEGER NULL,
             is_secret INTEGER NOT NULL DEFAULT 0,
             keychain_ref TEXT NULL
         );",
    )
    .unwrap();

    let mut store = Store::from_connection(conn).unwrap();
    let entry = store
        .record_with_source_app("migrated", Some("TextEdit"))
        .unwrap();
    assert_eq!(entry.source_app.as_deref(), Some("TextEdit"));
}

#[test]
fn newer_schema_opens_without_touching_entries_and_reset_recovers() {
    // A schema_version past what this build knows, as if written by a newer
    // Khapun; `entries` is left minimal (unlike the real columns) to prove
    // the `Newer` state never queries it.
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE schema_version (version INTEGER NOT NULL);
         INSERT INTO schema_version (version) VALUES (999);
         CREATE TABLE entries (id INTEGER PRIMARY KEY);",
    )
    .unwrap();

    let mut store = Store::from_connection(conn).unwrap();
    assert!(store.newer());
    assert!(matches!(store.list(&history("")), Err(StoreError::Newer)));
    assert!(matches!(store.get(1), Err(StoreError::Newer)));
    assert!(matches!(store.record("new"), Err(StoreError::Newer)));
    assert_eq!(
        StoreError::Newer.to_string(),
        khapun_lib::ipc::HISTORY_NEWER
    );

    let evicted = store.reset().unwrap();
    assert_eq!(evicted, Evicted::default());
    assert!(!store.newer());
    assert!(contents(&store, &history("")).is_empty());
    store.record("fresh").unwrap();
    assert_eq!(contents(&store, &history("")), ["fresh"]);
}

#[test]
fn history_is_newest_first() {
    let mut store = Store::open_in_memory().unwrap();
    for text in ["one", "two", "three"] {
        store.record(text).unwrap();
    }
    assert_eq!(contents(&store, &history("")), ["three", "two", "one"]);
}

#[test]
fn timestamps_are_rfc3339_utc() {
    let mut store = Store::open_in_memory().unwrap();
    let entry = store.record("x").unwrap();
    let parsed = time::OffsetDateTime::parse(
        &entry.created_at,
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    assert_eq!(parsed.offset(), time::UtcOffset::UTC);
}

#[test]
fn touch_moves_entry_to_top() {
    let mut store = Store::open_in_memory().unwrap();
    let a = store.record("a").unwrap();
    store.record("b").unwrap();
    store.touch(a.id).unwrap();
    assert_eq!(contents(&store, &history("")), ["a", "b"]);
}

#[test]
fn evict_keeps_favorites_and_newest() {
    let mut store = Store::open_in_memory().unwrap();
    let old_fav = store.record("old favorite").unwrap();
    store.toggle_favorite(old_fav.id).unwrap();
    for text in ["old", "mid", "new1", "new2"] {
        store.record(text).unwrap();
    }

    assert_eq!(store.evict(2).unwrap().rows, 2);
    assert_eq!(
        contents(&store, &history("")),
        ["new2", "new1", "old favorite"]
    );
}

#[test]
fn history_list_is_capped() {
    let mut store = Store::open_in_memory().unwrap();
    for i in 0..HISTORY_CAP + 3 {
        store.record(&format!("item {i}")).unwrap();
    }
    let list = store.list(&history("")).unwrap();
    assert_eq!(list.len(), HISTORY_CAP);
    assert_eq!(list[0].content, format!("item {}", HISTORY_CAP + 2));
}

#[test]
fn filter_is_case_insensitive_on_content_and_label() {
    let mut store = Store::open_in_memory().unwrap();
    store.record("Hello World").unwrap();
    let labeled = store.record("zzz").unwrap();
    store.set_label(labeled.id, Some("Greeting")).unwrap();
    store.record("Привіт").unwrap();

    assert_eq!(contents(&store, &history("hello")), ["Hello World"]);
    assert_eq!(contents(&store, &history("GREET")), ["zzz"]);
    assert_eq!(contents(&store, &history("привІТ")), ["Привіт"]);
}

#[test]
fn filter_skips_secret_content_but_matches_label() {
    let mut store = Store::open_in_memory().unwrap();
    let secret = store.record("hunter2").unwrap();
    store.toggle_favorite(secret.id).unwrap();
    store.set_label(secret.id, Some("Bank")).unwrap();
    let after = store
        .set_secret_ref(secret.id, Some("khapun:1".into()))
        .unwrap();

    assert!(after.is_secret);
    assert_eq!(after.content, "");
    assert_eq!(
        store.keychain_ref(secret.id).unwrap().as_deref(),
        Some("khapun:1")
    );
    assert!(store.list(&history("hunter")).unwrap().is_empty());
    assert_eq!(store.list(&history("bank")).unwrap()[0].id, secret.id);
}

#[test]
fn secret_hash_is_not_stored_and_recopy_creates_new_entry() {
    let mut store = Store::open_in_memory().unwrap();
    let secret = store.record("hunter2").unwrap();
    store
        .set_secret_ref(secret.id, Some("khapun:1".into()))
        .unwrap();
    let recopied = store.record("hunter2").unwrap();
    assert_ne!(recopied.id, secret.id);
    assert_eq!(recopied.content, "hunter2");
}

#[test]
fn unsetting_secret_and_restoring_content() {
    let mut store = Store::open_in_memory().unwrap();
    let e = store.record("pw").unwrap();
    store.set_secret_ref(e.id, Some("ref".into())).unwrap();
    let plain = store.set_secret_ref(e.id, None).unwrap();
    assert!(!plain.is_secret);
    assert_eq!(store.keychain_ref(e.id).unwrap(), None);
    assert_eq!(store.set_content(e.id, "pw").unwrap().content, "pw");
    assert_eq!(store.record("pw").unwrap().id, e.id);
}

#[test]
fn favorites_get_sequential_positions_and_clear_on_unstar() {
    let mut store = Store::open_in_memory().unwrap();
    let a = store.record("a").unwrap();
    let b = store.record("b").unwrap();
    let c = store.record("c").unwrap();

    assert_eq!(store.toggle_favorite(b.id).unwrap().position, Some(1));
    assert_eq!(store.toggle_favorite(a.id).unwrap().position, Some(2));
    assert_eq!(store.toggle_favorite(c.id).unwrap().position, Some(3));
    assert_eq!(contents(&store, &favorites()), ["b", "a", "c"]);

    let unstarred = store.toggle_favorite(a.id).unwrap();
    assert!(!unstarred.is_favorite);
    assert_eq!(unstarred.position, None);
    assert_eq!(contents(&store, &favorites()), ["b", "c"]);
    // Still in History.
    assert_eq!(contents(&store, &history("")), ["c", "b", "a"]);
    // Re-starring appends to the end.
    assert_eq!(store.toggle_favorite(a.id).unwrap().position, Some(4));
}

#[test]
fn move_up_and_down_swaps_neighbours() {
    let mut store = Store::open_in_memory().unwrap();
    let ids: Vec<i64> = ["a", "b", "c"]
        .iter()
        .map(|t| {
            let id = store.record(t).unwrap().id;
            store.toggle_favorite(id).unwrap();
            id
        })
        .collect();

    store.move_entry(ids[2], MoveDirection::Up).unwrap();
    assert_eq!(contents(&store, &favorites()), ["a", "c", "b"]);
    store.move_entry(ids[0], MoveDirection::Down).unwrap();
    assert_eq!(contents(&store, &favorites()), ["c", "a", "b"]);

    // Ends are no-ops.
    store.move_entry(ids[2], MoveDirection::Up).unwrap();
    store.move_entry(ids[1], MoveDirection::Down).unwrap();
    assert_eq!(contents(&store, &favorites()), ["c", "a", "b"]);
}

#[test]
fn labels_trim_and_blank_clears() {
    let mut store = Store::open_in_memory().unwrap();
    let e = store.record("x").unwrap();
    assert_eq!(
        store
            .set_label(e.id, Some("  Work  "))
            .unwrap()
            .label
            .as_deref(),
        Some("Work")
    );
    assert_eq!(store.set_label(e.id, Some("  ")).unwrap().label, None);
}

#[test]
fn delete_and_missing_ids() {
    let mut store = Store::open_in_memory().unwrap();
    let e = store.record("x").unwrap();
    store.delete(e.id).unwrap();
    assert!(store.list(&history("")).unwrap().is_empty());
    assert!(matches!(store.delete(e.id), Err(StoreError::NotFound(_))));
    assert!(matches!(store.touch(e.id), Err(StoreError::NotFound(_))));
    assert!(matches!(
        store.toggle_favorite(e.id),
        Err(StoreError::NotFound(_))
    ));
}

#[test]
fn reopening_a_file_keeps_entries_and_order() {
    let dir = std::env::temp_dir().join(format!("khapun-store-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("khapun.db");
    let _ = std::fs::remove_file(&path);
    {
        let mut store = Store::open(&path).unwrap();
        store.record("first").unwrap();
        store.record("second").unwrap();
    }
    let mut store = Store::open(&path).unwrap();
    store.record("third").unwrap();
    assert_eq!(contents(&store, &history("")), ["third", "second", "first"]);
    drop(store);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn temp_db(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "khapun-{name}-{}-{}.db",
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ))
}

fn test_cipher() -> khapun_lib::crypto::Cipher {
    use khapun_lib::secrets::InMemorySecretStore;
    khapun_lib::crypto::Cipher::from_secret_store(&InMemorySecretStore::default()).unwrap()
}

#[test]
fn encryption_round_trips_content_and_label_and_searches_decrypted_values() {
    let path = temp_db("encrypted-round-trip");
    let cipher = test_cipher();
    let mut store = Store::open(&path).unwrap();
    let entry = store.record("private clipboard text").unwrap();
    store.set_label(entry.id, Some("Private label")).unwrap();
    store.set_encryption(true, cipher.clone()).unwrap();

    let disk = rusqlite::Connection::open(&path).unwrap();
    let (content, label, enc): (String, String, i64) = disk
        .query_row(
            "SELECT content, label, enc FROM entries WHERE id = ?1",
            [entry.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert!(!content.contains("private clipboard text"));
    assert!(!label.contains("Private label"));
    assert_eq!(enc, 1);
    drop(disk);
    drop(store);

    let store = Store::open_with_cipher(&path, Some(cipher)).unwrap();
    assert_eq!(
        contents(&store, &history("private")),
        ["private clipboard text"]
    );
    assert_eq!(
        contents(&store, &history("private label")),
        ["private clipboard text"]
    );
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn wrong_encryption_key_returns_a_clean_store_error() {
    let path = temp_db("wrong-key");
    let cipher = test_cipher();
    let mut store = Store::open(&path).unwrap();
    store.record("private").unwrap();
    store.set_encryption(true, cipher).unwrap();
    drop(store);

    let wrong_key = test_cipher();
    let store = Store::open_with_cipher(&path, Some(wrong_key)).unwrap();
    assert!(matches!(
        store.list(&history("")),
        Err(StoreError::Crypto(_))
    ));
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn mixed_encrypted_and_plain_rows_are_readable() {
    let path = temp_db("mixed-encryption");
    let cipher = test_cipher();
    let mut store = Store::open(&path).unwrap();
    let legacy = store.record("legacy plaintext").unwrap();
    let _encrypted = store.record("encrypted value").unwrap();
    store.set_encryption(true, cipher.clone()).unwrap();
    drop(store);

    let disk = rusqlite::Connection::open(&path).unwrap();
    disk.execute(
        "UPDATE entries SET content = 'legacy plaintext', enc = 0 WHERE id = ?1",
        [legacy.id],
    )
    .unwrap();
    drop(disk);

    let store = Store::open_with_cipher(&path, Some(cipher)).unwrap();
    assert_eq!(
        contents(&store, &history("")),
        ["encrypted value", "legacy plaintext"]
    );
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn encryption_can_be_enabled_and_disabled() {
    let path = temp_db("toggle-encryption");
    let cipher = test_cipher();
    let mut store = Store::open(&path).unwrap();
    let entry = store.record("toggle value").unwrap();
    store.set_label(entry.id, Some("toggle label")).unwrap();
    store.set_encryption(true, cipher.clone()).unwrap();
    assert_eq!(store.get(entry.id).unwrap().content, "toggle value");
    store.set_encryption(false, cipher).unwrap();
    assert_eq!(
        store.get(entry.id).unwrap().label.as_deref(),
        Some("toggle label")
    );

    let disk = rusqlite::Connection::open(&path).unwrap();
    let (content, label, enc): (String, String, i64) = disk
        .query_row(
            "SELECT content, label, enc FROM entries WHERE id = ?1",
            [entry.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (content.as_str(), label.as_str(), enc),
        ("toggle value", "toggle label", 0)
    );
    drop(disk);
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn secret_rows_keep_blank_content_when_history_is_encrypted() {
    let path = temp_db("secret-encrypted");
    let cipher = test_cipher();
    let mut store = Store::open(&path).unwrap();
    let secret = store.record("password").unwrap();
    store
        .set_secret_ref(secret.id, Some("khapun:1".into()))
        .unwrap();
    store.set_label(secret.id, Some("Account")).unwrap();
    store.set_encryption(true, cipher.clone()).unwrap();

    let disk = rusqlite::Connection::open(&path).unwrap();
    let (content, enc): (String, i64) = disk
        .query_row(
            "SELECT content, enc FROM entries WHERE id = ?1",
            [secret.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(content, "");
    assert_eq!(enc, 1);
    drop(disk);
    assert_eq!(
        store.get(secret.id).unwrap().label.as_deref(),
        Some("Account")
    );
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn migrates_version_two_database_to_encryption_column() {
    let path = temp_db("migration-v2");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE schema_version (version INTEGER NOT NULL);
         INSERT INTO schema_version VALUES (2);
         CREATE TABLE entries (
             id INTEGER PRIMARY KEY, content TEXT NOT NULL, content_hash TEXT NOT NULL UNIQUE,
             created_at TEXT NOT NULL, last_used_at TEXT NOT NULL,
             is_favorite INTEGER NOT NULL DEFAULT 0, label TEXT NULL, position INTEGER NULL,
             is_secret INTEGER NOT NULL DEFAULT 0, keychain_ref TEXT NULL, source_app TEXT NULL
         );
         INSERT INTO entries (content, content_hash, created_at, last_used_at)
         VALUES ('legacy v2 row', 'legacy-hash',
                 '2020-01-01T00:00:00.000000000Z', '2020-01-01T00:00:00.000000000Z');",
    )
    .unwrap();
    drop(conn);

    let store = Store::open(&path).unwrap();
    assert_eq!(store.get(1).unwrap().content, "legacy v2 row");
    drop(store);
    let conn = rusqlite::Connection::open(&path).unwrap();
    let (version, enc_default): (i64, String) = conn
        .query_row(
            "SELECT (SELECT MAX(version) FROM schema_version),
                    (SELECT dflt_value FROM pragma_table_info('entries') WHERE name = 'enc')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(version, 5);
    assert_eq!(enc_default, "0");
    drop(conn);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn image_rows_keep_metadata_and_delete_png_on_eviction_and_clear() {
    let dir = std::env::temp_dir().join(format!("khapun-store-media-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = Store::open_in_memory().unwrap();
    store.set_media_dir(&dir);
    store.set_cap(1);
    let first_path = dir.join("first.png");
    std::fs::write(&first_path, b"png").unwrap();
    let first = store
        .record_image("first-hash", &first_path, 12, 8, None, None)
        .unwrap();
    assert_eq!(first.kind, khapun_lib::ipc::EntryKind::Image);
    assert_eq!((first.width, first.height), (Some(12), Some(8)));
    assert!(first.media_url.is_some());

    let second_path = dir.join("second.png");
    std::fs::write(&second_path, b"png").unwrap();
    store
        .record_image("second-hash", &second_path, 4, 3, Some("Screenshot"), None)
        .unwrap();
    store.evict(1).unwrap();
    assert!(!first_path.exists());
    assert!(second_path.exists());
    assert!(store
        .get(2)
        .unwrap()
        .label
        .unwrap()
        .starts_with("Screenshot "));
    store.clear_images().unwrap();
    assert!(!second_path.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn retention_eviction_keeps_favorites_and_recently_used_entries() {
    let path = temp_db("retention");
    let mut store = Store::open(&path).unwrap();
    let favorite = store.record("favorite").unwrap();
    store.toggle_favorite(favorite.id).unwrap();
    store.record("old history").unwrap();
    let secret = store.record("old secret").unwrap();
    store
        .set_secret_ref(secret.id, Some("entry-old".into()))
        .unwrap();
    let recopied = store.record("first seen long ago").unwrap();
    drop(store);

    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE entries SET created_at = '2000-01-01T00:00:00.000000000Z',
             last_used_at = '2000-01-01T00:00:00.000000000Z' WHERE id != ?1",
        [recopied.id],
    )
    .unwrap();
    conn.execute(
        "UPDATE entries SET created_at = '2000-01-01T00:00:00.000000000Z' WHERE id = ?1",
        [recopied.id],
    )
    .unwrap();
    drop(conn);

    let mut store = Store::open(&path).unwrap();
    assert_eq!(
        store.evict_older_than(30).unwrap(),
        Evicted {
            rows: 2,
            keychain_refs: vec!["entry-old".into()],
        }
    );
    assert_eq!(
        contents(&store, &history("")),
        ["first seen long ago", "favorite"]
    );
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn evict_returns_keychain_refs_of_deleted_secrets_only() {
    let mut store = Store::open_in_memory().unwrap();
    let kept_secret = store.record("favorite secret").unwrap();
    store
        .set_secret_ref(kept_secret.id, Some("entry-fav".into()))
        .unwrap();
    store.toggle_favorite(kept_secret.id).unwrap();
    let gone = store.record("old secret").unwrap();
    store
        .set_secret_ref(gone.id, Some("entry-gone".into()))
        .unwrap();
    store.record("old plain").unwrap();
    store.record("newest").unwrap();

    let evicted = store.evict(1).unwrap();
    assert_eq!(evicted.rows, 2);
    assert_eq!(evicted.keychain_refs, ["entry-gone"]);
    assert_eq!(
        store.keychain_ref(kept_secret.id).unwrap().as_deref(),
        Some("entry-fav")
    );
}

#[test]
fn record_secret_writes_a_blank_row_with_a_placeholder_hash() {
    let path = temp_db("record-secret");
    let mut store = Store::open(&path).unwrap();
    let entry = store.record_secret(Some("Bitwarden"), "copy-1").unwrap();
    assert!(entry.is_secret);
    assert_eq!(entry.content, "");
    assert_eq!(entry.source_app.as_deref(), Some("Bitwarden"));
    assert_eq!(
        store.keychain_ref(entry.id).unwrap().as_deref(),
        Some("copy-1")
    );
    store.record_secret(None, "copy-2").unwrap();
    drop(store);

    let disk = rusqlite::Connection::open(&path).unwrap();
    let hash: String = disk
        .query_row(
            "SELECT content_hash FROM entries WHERE id = ?1",
            [entry.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(hash, format!("secret:{}", entry.id));
    drop(disk);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn missing_or_wrong_key_locks_and_reset_starts_fresh() {
    let path = temp_db("locked");
    let mut store = Store::open(&path).unwrap();
    let fav = store.record("favorite").unwrap();
    store.toggle_favorite(fav.id).unwrap();
    store
        .set_secret_ref(fav.id, Some("entry-fav".into()))
        .unwrap();
    store.record("private").unwrap();
    let cipher = test_cipher();
    store.set_encryption(true, cipher.clone()).unwrap();
    drop(store);

    let mut store = Store::open(&path).unwrap();
    assert!(!store.unlock(test_cipher()).unwrap());
    assert!(store.locked());
    assert!(matches!(store.list(&history("")), Err(StoreError::Locked)));
    assert!(matches!(store.list(&favorites()), Err(StoreError::Locked)));
    assert!(matches!(store.record("new"), Err(StoreError::Locked)));
    assert!(matches!(
        store.set_encryption(false, cipher.clone()),
        Err(StoreError::Locked)
    ));
    assert_eq!(
        StoreError::Locked.to_string(),
        khapun_lib::ipc::HISTORY_LOCKED
    );

    assert!(store.unlock(cipher).unwrap());
    assert!(!store.locked());
    assert_eq!(contents(&store, &history("")), ["private", ""]);

    store.lock();
    let evicted = store.reset().unwrap();
    assert_eq!(evicted.rows, 2);
    assert_eq!(evicted.keychain_refs, ["entry-fav"]);
    assert!(!store.locked());
    assert!(!store.encrypted());
    assert!(contents(&store, &history("")).is_empty());
    store.record("fresh").unwrap();
    assert_eq!(contents(&store, &history("")), ["fresh"]);
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn unlock_fails_when_rows_are_under_two_keys() {
    let mut store = Store::open_in_memory().unwrap();
    store.record("under the old key").unwrap();
    store.set_encryption(true, test_cipher()).unwrap();
    store.lock();
    // What the old code did when the key went missing: a new key for new rows.
    let new_key = test_cipher();
    assert!(!store.unlock(new_key).unwrap());
    assert!(store.locked());
}

#[test]
fn image_rows_round_trip_with_encryption_on() {
    let path = temp_db("image-encrypted");
    let cipher = test_cipher();
    let mut store = Store::open(&path).unwrap();
    store.record("text").unwrap();
    store.set_encryption(true, cipher.clone()).unwrap();
    let image = store
        .record_image(
            "hash",
            std::path::Path::new("/tmp/i.png"),
            3,
            2,
            Some("Preview"),
            None,
        )
        .unwrap();
    assert_eq!(image.label.as_deref(), Some("Image 3×2"));
    assert_eq!(contents(&store, &history("")), ["", "text"]);
    drop(store);

    // Next launch: the saved key opens every row, images included.
    let mut store = Store::open(&path).unwrap();
    assert!(store.unlock(cipher.clone()).unwrap());
    assert_eq!(store.list(&history("image 3")).unwrap()[0].id, image.id);
    // Turning encryption off and on again rewrites the image row too.
    store.set_encryption(false, cipher.clone()).unwrap();
    assert_eq!(
        store.get(image.id).unwrap().label.as_deref(),
        Some("Image 3×2")
    );
    store.set_encryption(true, cipher).unwrap();
    assert_eq!(store.list(&history("")).unwrap().len(), 2);
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn unlock_repairs_image_rows_written_with_plain_empty_content() {
    let path = temp_db("image-repair");
    let cipher = test_cipher();
    let mut store = Store::open(&path).unwrap();
    store.record("text").unwrap();
    store.set_encryption(true, cipher.clone()).unwrap();
    drop(store);
    // What the old code wrote: enc = 1, label encrypted, content ''.
    let disk = rusqlite::Connection::open(&path).unwrap();
    disk.execute(
        "INSERT INTO entries (content, content_hash, created_at, last_used_at, label, enc, kind, media_path, width, height)
         VALUES ('', 'image:old', '2026-01-01T00:00:00.000000000Z', '2026-01-01T00:00:00.000000000Z', ?1, 1, 'image', '/tmp/old.png', 4, 4)",
        [cipher.encrypt("Image 4×4")],
    )
    .unwrap();
    drop(disk);

    let mut store = Store::open(&path).unwrap();
    assert!(store.unlock(cipher.clone()).unwrap());
    assert_eq!(store.list(&history("")).unwrap().len(), 2);
    drop(store);
    let disk = rusqlite::Connection::open(&path).unwrap();
    let content: String = disk
        .query_row(
            "SELECT content FROM entries WHERE content_hash = 'image:old'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(cipher.decrypt(&content).unwrap(), "");
    drop(disk);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn recopied_image_keeps_a_user_label_but_refreshes_an_automatic_one() {
    let mut store = Store::open_in_memory().unwrap();
    let path = std::path::Path::new("/tmp/a.png");
    let entry = store
        .record_image("same", path, 2, 2, Some("Preview"), None)
        .unwrap();
    store.set_label(entry.id, Some("Logo final")).unwrap();
    let again = store
        .record_image("same", path, 2, 2, Some("Preview"), None)
        .unwrap();
    assert_eq!(again.label.as_deref(), Some("Logo final"));

    let other = store
        .record_image("other", path, 5, 6, Some("Preview"), None)
        .unwrap();
    let again = store
        .record_image("other", path, 5, 6, Some("Screenshot"), None)
        .unwrap();
    assert_eq!(again.id, other.id);
    assert!(again.label.unwrap().starts_with("Screenshot "));
}

#[test]
fn image_file_copy_records_source_path_and_file_name_label() {
    let mut store = Store::open_in_memory().unwrap();
    let media_path = std::path::Path::new("/tmp/media/1.png");
    let source = std::path::Path::new("/Users/x/Downloads/vacation.jpg");
    let entry = store
        .record_image("file-hash", media_path, 4, 3, None, Some(source))
        .unwrap();
    assert_eq!(entry.label.as_deref(), Some("vacation.jpg"));
    // Reveal prefers the original file over the stored PNG.
    assert_eq!(store.image_path(entry.id).unwrap(), source);
}

#[test]
fn recopying_the_same_image_file_bumps_the_entry_instead_of_duplicating() {
    let mut store = Store::open_in_memory().unwrap();
    let media_path = std::path::Path::new("/tmp/media/1.png");
    let source = std::path::Path::new("/Users/x/Downloads/vacation.jpg");
    let first = store
        .record_image("file-hash", media_path, 4, 3, None, Some(source))
        .unwrap();
    store.record("between").unwrap();
    let again = store
        .record_image("file-hash", media_path, 4, 3, None, Some(source))
        .unwrap();

    assert_eq!(again.id, first.id);
    assert_eq!(contents(&store, &history("")).len(), 2);
    assert_eq!(contents(&store, &history(""))[0], "");
}

#[test]
fn image_file_without_source_path_falls_back_to_the_stored_png() {
    let mut store = Store::open_in_memory().unwrap();
    let media_path = std::path::Path::new("/tmp/media/2.png");
    let entry = store
        .record_image("bitmap-hash", media_path, 1, 1, Some("Preview"), None)
        .unwrap();
    assert_eq!(store.image_path(entry.id).unwrap(), media_path);
}

#[test]
fn screenshot_tools_are_recognised_by_name() {
    use khapun_lib::store::is_screenshot_source;
    for app in [
        "screencaptureui",
        "Screenshot",
        "Screen Shot",
        "SnippingTool",
        "gnome-screenshot",
    ] {
        assert!(is_screenshot_source(Some(app)), "{app}");
    }
    assert!(!is_screenshot_source(Some("Safari")));
    assert_eq!(is_screenshot_source(None), cfg!(target_os = "macos"));
}

#[test]
fn set_thumbnail_fills_in_media_fields_on_a_file_row_and_is_cleaned_up_on_delete() {
    let dir = std::env::temp_dir().join(format!(
        "khapun-thumb-store-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = Store::open_in_memory().unwrap();
    store.set_media_dir(&dir);
    let id = store
        .record_typed_with_source_app("/tmp/video.mov", None, EntryKind::File)
        .unwrap()
        .id;
    let thumb_path = dir.join("thumb.png");
    std::fs::write(&thumb_path, b"fake png bytes").unwrap();

    let entry = store.set_thumbnail(id, &thumb_path, 64, 36).unwrap();
    assert_eq!(entry.width, Some(64));
    assert_eq!(entry.height, Some(36));
    assert!(entry.media_url.is_some());
    assert_eq!(entry.kind, EntryKind::File);

    store.delete(id).unwrap();
    assert!(!thumb_path.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn set_thumbnail_on_a_missing_row_is_not_found() {
    let mut store = Store::open_in_memory().unwrap();
    let err = store
        .set_thumbnail(999, std::path::Path::new("/tmp/x.png"), 1, 1)
        .unwrap_err();
    assert_eq!(err.to_string(), StoreError::NotFound(999).to_string());
}

#[test]
fn set_thumbnail_also_fills_in_media_fields_on_a_stale_image_row() {
    let dir = std::env::temp_dir().join(format!(
        "khapun-thumb-image-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = Store::open_in_memory().unwrap();
    store.set_media_dir(&dir);
    let gone_media = dir.join("gone.png"); // never written: simulates a deleted file
    let id = store
        .record_image("stale-hash", &gone_media, 1, 1, None, None)
        .unwrap()
        .id;
    let thumb_path = dir.join("thumb.png");
    std::fs::write(&thumb_path, b"fake png bytes").unwrap();

    let entry = store.set_thumbnail(id, &thumb_path, 64, 36).unwrap();
    assert_eq!(entry.kind, EntryKind::Image);
    assert_eq!((entry.width, entry.height), (Some(64), Some(36)));
    assert!(entry.media_url.is_some());

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn thumbnail_backfill_candidates_selects_the_right_mixed_rows() {
    let dir = std::env::temp_dir().join(format!(
        "khapun-backfill-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = Store::open_in_memory().unwrap();
    store.set_media_dir(&dir);

    // Eligible: a `File` entry with no thumbnail yet, naming one real file.
    let file_ok = dir.join("video.mov");
    std::fs::write(&file_ok, b"x").unwrap();
    let eligible_file = store
        .record_typed_with_source_app(&file_ok.to_string_lossy(), None, EntryKind::File)
        .unwrap()
        .id;

    // Not eligible: already has a thumbnail.
    let file_done = dir.join("already.mov");
    std::fs::write(&file_done, b"x").unwrap();
    let has_thumbnail = store
        .record_typed_with_source_app(&file_done.to_string_lossy(), None, EntryKind::File)
        .unwrap()
        .id;
    let thumb_path = dir.join("already-thumb.png");
    std::fs::write(&thumb_path, b"png").unwrap();
    store
        .set_thumbnail(has_thumbnail, &thumb_path, 4, 4)
        .unwrap();

    // Not eligible: names more than one file.
    let multi_a = dir.join("a.mov");
    let multi_b = dir.join("b.mov");
    std::fs::write(&multi_a, b"x").unwrap();
    std::fs::write(&multi_b, b"x").unwrap();
    let multi_file = store
        .record_typed_with_source_app(
            &format!("{}\n{}", multi_a.display(), multi_b.display()),
            None,
            EntryKind::File,
        )
        .unwrap()
        .id;

    // Not eligible: the named file does not exist.
    let missing_file = store
        .record_typed_with_source_app(
            &dir.join("missing.mov").to_string_lossy(),
            None,
            EntryKind::File,
        )
        .unwrap()
        .id;

    // Not eligible: secret.
    let secret_source = dir.join("secret.mov");
    std::fs::write(&secret_source, b"x").unwrap();
    let secret_file = store
        .record_typed_with_source_app(&secret_source.to_string_lossy(), None, EntryKind::File)
        .unwrap()
        .id;
    store
        .set_secret_ref(secret_file, Some("khapun-test-secret".into()))
        .unwrap();

    // Not eligible: a plain text entry.
    let text_entry = store.record("just some text").unwrap().id;

    // Not eligible: an `Image` entry whose saved file still exists.
    let image_media_ok = dir.join("ok.png");
    std::fs::write(&image_media_ok, b"png").unwrap();
    let image_fine = store
        .record_image("fine-hash", &image_media_ok, 2, 2, None, None)
        .unwrap()
        .id;

    // Eligible: an `Image` entry whose saved file is gone, but the
    // original it was copied from is still there.
    let image_gone = dir.join("gone.png"); // never written
    let image_source = dir.join("source.jpg");
    std::fs::write(&image_source, b"jpg").unwrap();
    let eligible_image = store
        .record_image("stale-hash", &image_gone, 3, 3, None, Some(&image_source))
        .unwrap()
        .id;

    // Not eligible: saved file gone and no original to fall back to.
    let image_no_source = dir.join("gone-no-source.png");
    let image_orphan = store
        .record_image("orphan-hash", &image_no_source, 1, 1, None, None)
        .unwrap()
        .id;

    // Not eligible: saved file gone and the original is also gone.
    let image_both_gone = dir.join("gone2.png");
    let image_source_gone = dir.join("source-gone.jpg");
    let image_dead = store
        .record_image(
            "dead-hash",
            &image_both_gone,
            1,
            1,
            None,
            Some(&image_source_gone),
        )
        .unwrap()
        .id;

    let candidates = store.thumbnail_backfill_candidates().unwrap();
    let mut got: Vec<(i64, EntryKind)> = candidates.iter().map(|c| (c.id, c.kind)).collect();
    got.sort_by_key(|(id, _)| *id);
    let mut want = vec![
        (eligible_file, EntryKind::File),
        (eligible_image, EntryKind::Image),
    ];
    want.sort_by_key(|(id, _)| *id);
    assert_eq!(got, want);

    let file_candidate = candidates.iter().find(|c| c.id == eligible_file).unwrap();
    assert_eq!(file_candidate.path, file_ok);
    let image_candidate = candidates.iter().find(|c| c.id == eligible_image).unwrap();
    assert_eq!(image_candidate.path, image_source);

    // Rows kept alive only so their ids above are meaningful and the
    // not-eligible assertion above is complete; silence unused warnings.
    let _ = (
        has_thumbnail,
        multi_file,
        missing_file,
        text_entry,
        image_fine,
        image_orphan,
        image_dead,
    );

    std::fs::remove_dir_all(&dir).unwrap();
}
