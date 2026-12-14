use khapun_lib::ipc::{ListQuery, MoveDirection};
use khapun_lib::store::{Store, StoreError, HISTORY_CAP};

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

    assert_eq!(store.evict(2).unwrap(), 2);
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
