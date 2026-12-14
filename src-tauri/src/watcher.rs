//! Clipboard watcher: polls the system clipboard for text and reports each new
//! copy once. The paste engine marks its own write with [`WatcherFlags::expect_own_write`]
//! so that text is not recorded; the tray toggles `paused`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::classify::{self, Classification};
use crate::clipboard_meta::{ClipboardMeta, Concealment, OsClipboardMeta};
use crate::ipc::EntryKind;
use crate::store::content_hash;
use sha2::{Digest, Sha256};

pub const POLL_INTERVAL: Duration = Duration::from_millis(250);

pub trait ClipboardSource {
    fn read_text(&mut self) -> Option<String>;
    fn read_image(&mut self) -> Option<ImageData> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageData {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub hash: String,
}

pub struct ArboardSource(arboard::Clipboard);

impl ArboardSource {
    pub fn new() -> Result<Self, arboard::Error> {
        arboard::Clipboard::new().map(Self)
    }
}

impl ClipboardSource for ArboardSource {
    fn read_text(&mut self) -> Option<String> {
        self.0.get_text().ok()
    }
    fn read_image(&mut self) -> Option<ImageData> {
        let image = self.0.get_image().ok()?;
        let hash = Sha256::digest(image.bytes.as_ref())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Some(ImageData {
            rgba: image.bytes.into_owned(),
            width: image.width as u32,
            height: image.height as u32,
            hash,
        })
    }
}

#[derive(Debug, Clone)]
pub struct WatcherConfig {
    pub honour_concealed: bool,
    pub ignored_apps: Vec<String>,
    pub ignored_as_secret: bool,
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self {
            honour_concealed: true,
            ignored_apps: vec![
                "1Password".into(),
                "Bitwarden".into(),
                "KeePassXC".into(),
                "Dashlane".into(),
                "LastPass".into(),
                "NordPass".into(),
                "Proton Pass".into(),
                "Enpass".into(),
                "Keychain Access".into(),
                "Passwords".into(),
            ],
            ignored_as_secret: false,
        }
    }
}

#[derive(Debug, Default)]
pub struct WatcherFlags {
    pub paused: AtomicBool,
    pub blocked: AtomicU64,
    config: Mutex<WatcherConfig>,
    /// Hash of the text the paste engine is about to write; the watcher skips
    /// that one change and clears the marker.
    own_write: Mutex<Option<String>>,
}

impl WatcherFlags {
    pub fn config(&self) -> WatcherConfig {
        self.config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn update_config(&self, config: WatcherConfig) {
        *self.config.lock().unwrap_or_else(|e| e.into_inner()) = config;
    }

    pub fn blocked_count(&self) -> u64 {
        self.blocked.load(Ordering::SeqCst)
    }

    /// Mark `text` as our own clipboard write so it is not recorded.
    pub fn expect_own_write(&self, text: &str) {
        *self.lock_own_write() = Some(content_hash(text));
    }

    pub fn clear_own_write(&self) {
        *self.lock_own_write() = None;
    }

    fn lock_own_write(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.own_write.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct NewClip {
    pub kind: EntryKind,
    pub text: String,
    pub image: Option<ImageData>,
    pub source_app: Option<String>,
    pub as_secret: bool,
}

pub struct Watcher {
    flags: Arc<WatcherFlags>,
    last_blocked_token: Option<u64>,
    blocked_without_token: bool,
    last_change_token: Option<u64>,
    last_image_hash: Option<String>,
}

impl Watcher {
    pub fn new(flags: Arc<WatcherFlags>) -> Self {
        Self {
            flags,
            last_blocked_token: None,
            blocked_without_token: false,
            last_change_token: None,
            last_image_hash: None,
        }
    }

    /// Remember what is on the clipboard at launch so it is not recorded.
    pub fn prime(&mut self, source: &mut dyn ClipboardSource, last_hash: &mut Option<String>) {
        let _ = self.prime_with(source, &Unconcealed, None, last_hash);
    }

    /// `false` when the concealed check could not run; call again next tick.
    pub fn prime_with(
        &mut self,
        source: &mut dyn ClipboardSource,
        meta: &dyn ClipboardMeta,
        source_app: Option<&str>,
        last_hash: &mut Option<String>,
    ) -> bool {
        let config = self.flags.config();
        let concealed = if config.honour_concealed {
            meta.concealed()
        } else {
            Concealment::Plain
        };
        if concealed == Concealment::Unknown {
            return false;
        }
        self.last_change_token = meta.change_token();
        if concealed == Concealment::Concealed
            || (source_app.is_some_and(|app| is_ignored_app(&config.ignored_apps, app))
                && !config.ignored_as_secret)
        {
            self.count_blocked(meta);
            *last_hash = None;
            return true;
        }
        self.clear_blocked_marker();
        *last_hash = source.read_text().map(|text| content_hash(&text));
        if last_hash.is_none() {
            self.last_image_hash = source.read_image().map(|image| image.hash);
        }
        true
    }

    /// Compatibility wrapper for callers that only need the clipboard text.
    pub fn poll_once(
        &mut self,
        source: &mut dyn ClipboardSource,
        last_hash: &mut Option<String>,
    ) -> Option<String> {
        self.poll_once_with(source, &Unconcealed, None, last_hash)
            .map(|new| new.text)
    }

    /// Check metadata and source app before reading clipboard text where possible.
    pub fn poll_once_with(
        &mut self,
        source: &mut dyn ClipboardSource,
        meta: &dyn ClipboardMeta,
        source_app: Option<String>,
        last_hash: &mut Option<String>,
    ) -> Option<NewClip> {
        let token = meta.change_token();
        if token.is_some() && token == self.last_change_token {
            return None;
        }
        if token.is_some() {
            self.last_change_token = token;
        }
        let config = self.flags.config();
        if config.honour_concealed {
            match meta.concealed() {
                Concealment::Concealed => {
                    self.count_blocked(meta);
                    *last_hash = None;
                    self.flags.clear_own_write();
                    return None;
                }
                // Fail closed: do not read; the next poll checks again.
                Concealment::Unknown => return None,
                Concealment::Plain => {}
            }
        }
        let ignored = source_app
            .as_deref()
            .is_some_and(|app| is_ignored_app(&config.ignored_apps, app));
        if ignored && !config.ignored_as_secret {
            self.count_blocked(meta);
            *last_hash = None;
            self.flags.clear_own_write();
            return None;
        }
        self.clear_blocked_marker();
        let Some(text) = source.read_text().filter(|text| !text.trim().is_empty()) else {
            *last_hash = None;
            let image = source.read_image()?;
            if self.last_image_hash.as_deref() == Some(&image.hash)
                || self.flags.paused.load(Ordering::SeqCst)
            {
                return None;
            }
            self.last_image_hash = Some(image.hash.clone());
            return Some(NewClip {
                kind: EntryKind::Image,
                text: String::new(),
                image: Some(image),
                source_app,
                as_secret: ignored && config.ignored_as_secret,
            });
        };
        self.last_image_hash = None;
        let hash = content_hash(&text);
        let mut own_write = self.flags.lock_own_write();
        if last_hash.as_deref() == Some(hash.as_str()) {
            if own_write.as_deref() == Some(hash.as_str()) {
                *own_write = None;
            }
            return None;
        }
        *last_hash = Some(hash);
        if own_write.take() == *last_hash {
            return None;
        }
        drop(own_write);
        if self.flags.paused.load(Ordering::SeqCst) || text.trim().is_empty() {
            return None;
        }
        let kind = match classify::classify(&text) {
            Classification::Text => EntryKind::Text,
            Classification::Link(_) => EntryKind::Link,
            Classification::File(_) => EntryKind::File,
        };
        Some(NewClip {
            kind,
            text,
            image: None,
            source_app,
            as_secret: ignored && config.ignored_as_secret,
        })
    }

    fn count_blocked(&mut self, meta: &dyn ClipboardMeta) {
        match meta.change_token() {
            Some(token) => {
                if self.last_blocked_token != Some(token) {
                    self.flags.blocked.fetch_add(1, Ordering::SeqCst);
                }
                self.last_blocked_token = Some(token);
                self.blocked_without_token = false;
            }
            None if !self.blocked_without_token => {
                self.flags.blocked.fetch_add(1, Ordering::SeqCst);
                self.blocked_without_token = true;
            }
            None => {}
        }
    }

    fn clear_blocked_marker(&mut self) {
        self.last_blocked_token = None;
        self.blocked_without_token = false;
    }
}

struct Unconcealed;

impl ClipboardMeta for Unconcealed {
    fn concealed(&self) -> Concealment {
        Concealment::Plain
    }
}

/// Whether `app` is on the ignore list. An entry matches whole words of the
/// app name, case-insensitively: "Bitwarden" matches "com.bitwarden.desktop"
/// and "Proton Pass" matches "proton-pass", but "Pass" does not match "Compass".
fn is_ignored_app(ignored_apps: &[String], app: &str) -> bool {
    let app = words(app);
    ignored_apps.iter().any(|ignored| {
        let needle = words(ignored);
        !needle.is_empty() && app.windows(needle.len()).any(|run| run == needle)
    })
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Poll the system clipboard every [`POLL_INTERVAL`] on a background thread,
/// calling `on_new` for each new text copy.
pub fn spawn(
    flags: Arc<WatcherFlags>,
    on_new: impl Fn(String, Option<String>) + Send + 'static,
) -> JoinHandle<()> {
    spawn_with_new_text(flags, move |new_text| {
        on_new(new_text.text, new_text.source_app)
    })
}

/// Spawn a watcher that preserves the secret marker for the storage caller.
pub fn spawn_with_new_text(
    flags: Arc<WatcherFlags>,
    on_new: impl Fn(NewClip) + Send + 'static,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("khapun-watcher".into())
        .spawn(move || {
            let mut watcher = Watcher::new(flags);
            let mut source: Option<ArboardSource> = None;
            let mut last_hash = None;
            let mut primed = false;
            loop {
                if source.is_none() {
                    source = ArboardSource::new().ok();
                }
                if let Some(src) = source.as_mut() {
                    let source_app = crate::frontmost::frontmost_app_name();
                    if !primed {
                        primed = watcher.prime_with(
                            src,
                            &OsClipboardMeta,
                            source_app.as_deref(),
                            &mut last_hash,
                        );
                    } else if let Some(new_text) =
                        watcher.poll_once_with(src, &OsClipboardMeta, source_app, &mut last_hash)
                    {
                        on_new(new_text);
                    }
                }
                thread::sleep(POLL_INTERVAL);
            }
        })
        .expect("failed to start the clipboard watcher thread")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeSource(Option<String>);

    impl FakeSource {
        fn copy(&mut self, text: &str) {
            self.0 = Some(text.to_owned());
        }
    }

    impl ClipboardSource for FakeSource {
        fn read_text(&mut self) -> Option<String> {
            self.0.clone()
        }
    }

    struct FakeMeta(Concealment);

    impl ClipboardMeta for FakeMeta {
        fn concealed(&self) -> Concealment {
            self.0
        }
    }

    const PLAIN: FakeMeta = FakeMeta(Concealment::Plain);
    const CONCEALED: FakeMeta = FakeMeta(Concealment::Concealed);
    const UNKNOWN: FakeMeta = FakeMeta(Concealment::Unknown);

    struct VersionedMeta(u64);

    impl ClipboardMeta for VersionedMeta {
        fn concealed(&self) -> Concealment {
            Concealment::Concealed
        }

        fn change_token(&self) -> Option<u64> {
            Some(self.0)
        }
    }

    fn setup() -> (Arc<WatcherFlags>, Watcher, FakeSource, Option<String>) {
        let flags = Arc::new(WatcherFlags::default());
        (
            flags.clone(),
            Watcher::new(flags),
            FakeSource::default(),
            None,
        )
    }

    fn poll(
        watcher: &mut Watcher,
        src: &mut FakeSource,
        app: Option<&str>,
        last: &mut Option<String>,
    ) -> Option<NewClip> {
        watcher.poll_once_with(src, &PLAIN, app.map(str::to_owned), last)
    }

    #[test]
    fn change_detected_once() {
        let (_, mut w, mut src, mut last) = setup();
        assert_eq!(poll(&mut w, &mut src, None, &mut last), None);
        src.copy("hello");
        assert_eq!(
            poll(&mut w, &mut src, None, &mut last).unwrap().text,
            "hello"
        );
        assert_eq!(poll(&mut w, &mut src, None, &mut last), None);
    }

    #[test]
    fn concealed_copy_is_skipped_before_text_read_and_counted() {
        struct Unreadable;
        impl ClipboardSource for Unreadable {
            fn read_text(&mut self) -> Option<String> {
                panic!("concealed clipboard was read")
            }
        }
        let (flags, mut watcher, mut src, mut last) = setup();
        assert!(watcher
            .poll_once_with(&mut Unreadable, &CONCEALED, None, &mut last)
            .is_none());
        assert_eq!(flags.blocked_count(), 1);
        assert!(watcher
            .poll_once_with(&mut Unreadable, &CONCEALED, None, &mut last)
            .is_none());
        assert_eq!(flags.blocked_count(), 1);
        src.copy("not concealed");
        assert_eq!(
            poll(&mut watcher, &mut src, None, &mut last).unwrap().text,
            "not concealed"
        );
    }

    struct Unreadable;

    impl ClipboardSource for Unreadable {
        fn read_text(&mut self) -> Option<String> {
            panic!("clipboard was read")
        }
    }

    #[test]
    fn unknown_concealment_skips_the_poll_and_retries() {
        let (flags, mut watcher, mut src, mut last) = setup();
        assert!(watcher
            .poll_once_with(&mut Unreadable, &UNKNOWN, None, &mut last)
            .is_none());
        assert_eq!(flags.blocked_count(), 0);
        src.copy("readable now");
        assert_eq!(
            watcher
                .poll_once_with(&mut src, &PLAIN, None, &mut last)
                .unwrap()
                .text,
            "readable now"
        );
    }

    #[test]
    fn unknown_concealment_at_launch_is_not_primed() {
        let (_, mut watcher, _, mut last) = setup();
        assert!(!watcher.prime_with(&mut Unreadable, &UNKNOWN, None, &mut last));
        let mut src = FakeSource::default();
        src.copy("at launch");
        assert!(watcher.prime_with(&mut src, &PLAIN, None, &mut last));
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_none());
    }

    #[test]
    fn ignore_list_matches_whole_words_only() {
        let list: Vec<String> = ["Pass", "Proton Pass", "Bitwarden"]
            .map(String::from)
            .to_vec();
        assert!(is_ignored_app(&list, "com.bitwarden.desktop"));
        assert!(is_ignored_app(&list, "BITWARDEN"));
        assert!(is_ignored_app(&list, "proton-pass"));
        assert!(is_ignored_app(&list, "Pass"));
        assert!(!is_ignored_app(&list, "Compass"));
        assert!(!is_ignored_app(&list, "Passwords"));
        assert!(!is_ignored_app(&["  ".into()], "Anything"));
    }

    #[test]
    fn blocked_count_tracks_distinct_clipboard_change_tokens() {
        struct Unreadable;
        impl ClipboardSource for Unreadable {
            fn read_text(&mut self) -> Option<String> {
                panic!("concealed clipboard was read")
            }
        }
        let (flags, mut watcher, _, mut last) = setup();
        for token in [17, 17, 18] {
            watcher.poll_once_with(&mut Unreadable, &VersionedMeta(token), None, &mut last);
        }
        assert_eq!(flags.blocked_count(), 2);
    }

    #[test]
    fn ignored_app_match_is_case_insensitive_by_word_and_counted() {
        let (flags, mut watcher, mut src, mut last) = setup();
        src.copy("password");
        assert!(poll(
            &mut watcher,
            &mut src,
            Some("com.bitwarden.desktop"),
            &mut last
        )
        .is_none());
        assert_eq!(flags.blocked_count(), 1);
    }

    #[test]
    fn ignored_app_can_be_recorded_as_secret() {
        let (flags, mut watcher, mut src, mut last) = setup();
        let mut config = flags.config();
        config.ignored_as_secret = true;
        flags.update_config(config);
        src.copy("password");
        let result = poll(&mut watcher, &mut src, Some("Bitwarden"), &mut last).unwrap();
        assert!(result.as_secret);
        assert_eq!(flags.blocked_count(), 0);
    }

    #[test]
    fn non_ignored_app_is_recorded_normally() {
        let (_, mut watcher, mut src, mut last) = setup();
        src.copy("normal");
        let result = poll(&mut watcher, &mut src, Some("TextEdit"), &mut last).unwrap();
        assert!(!result.as_secret);
    }

    #[test]
    fn concealed_check_can_be_disabled_live() {
        let (flags, mut watcher, mut src, mut last) = setup();
        let mut config = flags.config();
        config.honour_concealed = false;
        flags.update_config(config);
        src.copy("allowed by setting");
        let result = watcher
            .poll_once_with(&mut src, &CONCEALED, None, &mut last)
            .unwrap();
        assert_eq!(result.text, "allowed by setting");
        assert_eq!(flags.blocked_count(), 0);
    }

    #[test]
    fn live_ignore_config_applies_to_the_next_poll() {
        let (flags, mut watcher, mut src, mut last) = setup();
        let mut config = flags.config();
        config.ignored_apps.clear();
        flags.update_config(config);
        src.copy("copy");
        assert!(poll(&mut watcher, &mut src, Some("Bitwarden"), &mut last).is_some());

        let mut config = flags.config();
        config.ignored_apps.push(" bitwarden ".into());
        flags.update_config(config);
        src.copy("next copy");
        assert!(poll(&mut watcher, &mut src, Some("Bitwarden"), &mut last).is_none());
        assert_eq!(flags.blocked_count(), 1);
    }

    #[test]
    fn paused_blank_and_own_write_are_skipped() {
        let (flags, mut watcher, mut src, mut last) = setup();
        flags.paused.store(true, Ordering::SeqCst);
        src.copy("paused");
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_none());
        flags.paused.store(false, Ordering::SeqCst);
        src.copy("  ");
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_none());
        flags.expect_own_write("own");
        src.copy("own");
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_none());
    }

    #[test]
    fn same_text_recopied_is_not_reemitted() {
        let (_, mut watcher, mut src, mut last) = setup();
        src.copy("a");
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_some());
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_none());
    }

    #[test]
    fn paused_changes_are_not_reported_after_unpausing() {
        let (flags, mut watcher, mut src, mut last) = setup();
        flags.paused.store(true, Ordering::SeqCst);
        src.copy("paused");
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_none());
        flags.paused.store(false, Ordering::SeqCst);
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_none());
        src.copy("next");
        assert_eq!(
            poll(&mut watcher, &mut src, None, &mut last).unwrap().text,
            "next"
        );
    }

    #[test]
    fn own_write_skips_exactly_that_change() {
        let (flags, mut watcher, mut src, mut last) = setup();
        src.copy("before");
        poll(&mut watcher, &mut src, None, &mut last);
        flags.expect_own_write("pasted");
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_none());
        src.copy("pasted");
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_none());
        src.copy("user copy");
        assert_eq!(
            poll(&mut watcher, &mut src, None, &mut last).unwrap().text,
            "user copy"
        );
    }

    #[test]
    fn pasting_current_text_does_not_swallow_the_next_copy() {
        let (flags, mut watcher, mut src, mut last) = setup();
        src.copy("foo");
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_some());
        flags.expect_own_write("foo");
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_none());
        src.copy("bar");
        assert_eq!(
            poll(&mut watcher, &mut src, None, &mut last).unwrap().text,
            "bar"
        );
    }

    #[test]
    fn stale_own_write_marker_is_dropped_on_another_change() {
        let (flags, mut watcher, mut src, mut last) = setup();
        flags.expect_own_write("never written");
        src.copy("user copy");
        assert_eq!(
            poll(&mut watcher, &mut src, None, &mut last).unwrap().text,
            "user copy"
        );
        src.copy("never written");
        assert_eq!(
            poll(&mut watcher, &mut src, None, &mut last).unwrap().text,
            "never written"
        );
    }

    #[test]
    fn text_present_at_launch_is_not_recorded() {
        let (_, mut watcher, mut src, mut last) = setup();
        src.copy("copied before launch");
        watcher.prime(&mut src, &mut last);
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_none());
        src.copy("new");
        assert_eq!(
            poll(&mut watcher, &mut src, None, &mut last).unwrap().text,
            "new"
        );
    }

    #[test]
    fn same_text_after_non_text_copy_is_reported_again() {
        let (_, mut watcher, mut src, mut last) = setup();
        src.copy("a");
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_some());
        src.0 = None;
        assert!(poll(&mut watcher, &mut src, None, &mut last).is_none());
        src.copy("a");
        assert_eq!(
            poll(&mut watcher, &mut src, None, &mut last).unwrap().text,
            "a"
        );
    }

    #[test]
    fn blank_text_is_ignored() {
        let (_, mut watcher, mut src, mut last) = setup();
        for value in ["  \n\t", ""] {
            src.copy(value);
            assert!(poll(&mut watcher, &mut src, None, &mut last).is_none());
        }
    }

    #[test]
    fn image_clipboard_is_recorded_once_after_text_probe_fails() {
        struct ImageSource(Option<ImageData>);
        impl ClipboardSource for ImageSource {
            fn read_text(&mut self) -> Option<String> {
                None
            }
            fn read_image(&mut self) -> Option<ImageData> {
                self.0.clone()
            }
        }
        let (_, mut watcher, _, mut last) = setup();
        let image = ImageData {
            rgba: vec![1, 2, 3, 4],
            width: 1,
            height: 1,
            hash: "hash".into(),
        };
        let mut source = ImageSource(Some(image));
        let first = watcher
            .poll_once_with(&mut source, &PLAIN, Some("Preview".into()), &mut last)
            .unwrap();
        assert_eq!(first.kind, EntryKind::Image);
        assert_eq!(first.image.as_ref().unwrap().width, 1);
        assert!(watcher
            .poll_once_with(&mut source, &PLAIN, Some("Preview".into()), &mut last)
            .is_none());
    }
}
