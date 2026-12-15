//! Clipboard watcher: polls the system clipboard for text, file lists and
//! images and reports each new copy once. The paste engine marks its own
//! writes with [`WatcherFlags::expect_own_write`] / [`WatcherFlags::expect_own_image`]
//! so they are not recorded; the tray toggles `paused`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::classify::{self, Classification};
use crate::clipboard_meta::{ClipboardMeta, Concealment, OsClipboardMeta};
use crate::ipc::EntryKind;
use crate::media::{decode_image_file, image_hash};
use crate::store::content_hash;

pub const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Without a clipboard change counter (Linux), file lists and images are
/// read every this many polls only (and right after text disappears):
/// decoding a screenshot 4 times a second would keep a core busy.
const MEDIA_RECHECK_POLLS: u32 = 8;

pub trait ClipboardSource {
    fn read_text(&mut self) -> Option<String>;
    fn read_image(&mut self) -> Option<ImageData> {
        None
    }
    /// Files copied in Finder/Explorer/a file manager (not their names as text).
    fn read_files(&mut self) -> Option<Vec<PathBuf>> {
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
        Some(ImageData {
            hash: image_hash(&image.bytes),
            rgba: image.bytes.into_owned(),
            width: image.width as u32,
            height: image.height as u32,
        })
    }
    /// public.file-url on macOS, CF_HDROP on Windows, text/uri-list on Linux.
    fn read_files(&mut self) -> Option<Vec<PathBuf>> {
        self.0
            .get()
            .file_list()
            .ok()
            .filter(|files| !files.is_empty())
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
    /// What the paste engine is about to write; the watcher skips that one
    /// change and clears the marker.
    own_write: Mutex<Option<OwnWrite>>,
}

#[derive(Debug, PartialEq, Eq)]
enum OwnWrite {
    /// Hash of the text.
    Text(String),
    /// An image. Not matched by hash: the OS stores it in its own format
    /// (premultiplied alpha), so the pixels read back may differ from those
    /// written; the next image change is ours.
    Image,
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
        *self.lock_own_write() = Some(OwnWrite::Text(content_hash(text)));
    }

    /// Mark the next image change as our own write so it is not recorded.
    pub fn expect_own_image(&self) {
        *self.lock_own_write() = Some(OwnWrite::Image);
    }

    pub fn clear_own_write(&self) {
        *self.lock_own_write() = None;
    }

    fn lock_own_write(&self) -> std::sync::MutexGuard<'_, Option<OwnWrite>> {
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
    /// The original file an `Image` entry was decoded from (a Finder/Explorer
    /// file copy); `None` for a clipboard bitmap copy (e.g. a screenshot).
    pub source_path: Option<PathBuf>,
}

pub struct Watcher {
    flags: Arc<WatcherFlags>,
    last_blocked_token: Option<u64>,
    blocked_without_token: bool,
    last_change_token: Option<u64>,
    last_image_hash: Option<String>,
    /// Polls since media was last read, when there is no change token.
    media_polls: u32,
}

impl Watcher {
    pub fn new(flags: Arc<WatcherFlags>) -> Self {
        Self {
            flags,
            last_blocked_token: None,
            blocked_without_token: false,
            last_change_token: None,
            last_image_hash: None,
            media_polls: 0,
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

    /// Check metadata and source app before reading clipboard text where
    /// possible. Wraps [`Watcher::poll_once_multi`] with the usual
    /// at-most-one-clip result; a Finder/Explorer copy of several image files
    /// is the one case with more than one, handled by
    /// [`spawn_with_new_text`] via `poll_once_multi` directly.
    pub fn poll_once_with(
        &mut self,
        source: &mut dyn ClipboardSource,
        meta: &dyn ClipboardMeta,
        source_app: Option<String>,
        last_hash: &mut Option<String>,
    ) -> Option<NewClip> {
        self.poll_once_multi(source, meta, source_app, last_hash)
            .into_iter()
            .next()
    }

    /// Like [`Watcher::poll_once_with`], but a copy of several image files
    /// (all with an image extension) is reported as one `NewClip` per file,
    /// oldest first: recording them in that order leaves History showing
    /// them newest-first in the original list order.
    pub fn poll_once_multi(
        &mut self,
        source: &mut dyn ClipboardSource,
        meta: &dyn ClipboardMeta,
        source_app: Option<String>,
        last_hash: &mut Option<String>,
    ) -> Vec<NewClip> {
        let token = meta.change_token();
        if token.is_some() && token == self.last_change_token {
            return Vec::new();
        }
        let config = self.flags.config();
        let concealed = if config.honour_concealed {
            meta.concealed()
        } else {
            Concealment::Plain
        };
        // Fail closed: do not read, and keep the change unseen so the next
        // poll checks it again.
        if concealed == Concealment::Unknown {
            return Vec::new();
        }
        self.last_change_token = token;
        if concealed == Concealment::Concealed {
            self.count_blocked(meta);
            *last_hash = None;
            self.flags.clear_own_write();
            return Vec::new();
        }
        let ignored = source_app
            .as_deref()
            .is_some_and(|app| is_ignored_app(&config.ignored_apps, app));
        if ignored && !config.ignored_as_secret {
            self.count_blocked(meta);
            *last_hash = None;
            self.flags.clear_own_write();
            return Vec::new();
        }
        self.clear_blocked_marker();
        let text = source.read_text().filter(|text| !text.trim().is_empty());
        // Without a change token, reading the file list on every poll with
        // text would be a round trip to the owner each time; Linux file
        // managers put the paths in the text anyway.
        let media_due = text.is_none() && self.media_due(token);
        let files = if media_due || (text.is_some() && token.is_some()) {
            source.read_files()
        } else {
            None
        };
        if text.is_some() {
            self.media_polls = 0;
        }
        // Finder puts the file names in the text and the paths in the file
        // list; Explorer puts only the list.
        let files = files.filter(|files| text.as_deref().is_none_or(|t| names_files(t, files)));
        let (text, kind, image_files) = match files {
            Some(files) => match classify::classify_paths(files.clone()) {
                Classification::ImageFiles(paths) => {
                    (Some(join_paths(&files)), EntryKind::File, Some(paths))
                }
                _ => (Some(join_paths(&files)), EntryKind::File, None),
            },
            None => match text {
                Some(text) => match classify::classify(&text) {
                    Classification::ImageFiles(paths) => (Some(text), EntryKind::File, Some(paths)),
                    Classification::Text => (Some(text), EntryKind::Text, None),
                    Classification::Link(_) => (Some(text), EntryKind::Link, None),
                    Classification::File(_) => (Some(text), EntryKind::File, None),
                },
                None => (None, EntryKind::Text, None),
            },
        };
        let Some(text) = text else {
            *last_hash = None;
            if !media_due {
                return Vec::new();
            }
            return self
                .poll_image(source, source_app, ignored, &config)
                .into_iter()
                .collect();
        };
        self.last_image_hash = None;
        let hash = content_hash(&text);
        let mut own_write = self.flags.lock_own_write();
        let own_hash = |own: &Option<OwnWrite>| match own {
            Some(OwnWrite::Text(own)) => own == &hash,
            _ => false,
        };
        if last_hash.as_deref() == Some(hash.as_str()) {
            if own_hash(&own_write) {
                *own_write = None;
            }
            return Vec::new();
        }
        *last_hash = Some(hash.clone());
        if own_hash(&own_write.take()) {
            return Vec::new();
        }
        drop(own_write);
        if self.flags.paused.load(Ordering::SeqCst) {
            return Vec::new();
        }
        let as_secret = ignored && config.ignored_as_secret;
        if let Some(paths) = image_files {
            return decode_image_files(paths, source_app, as_secret);
        }
        vec![NewClip {
            kind,
            text,
            image: None,
            source_app,
            as_secret,
            source_path: None,
        }]
    }

    /// The clipboard holds no text: report a new image, unless it is the
    /// one we just wrote.
    fn poll_image(
        &mut self,
        source: &mut dyn ClipboardSource,
        source_app: Option<String>,
        ignored: bool,
        config: &WatcherConfig,
    ) -> Option<NewClip> {
        let image = source.read_image()?;
        let own = {
            let mut own_write = self.flags.lock_own_write();
            match own_write.take() {
                Some(OwnWrite::Image) => true,
                // A text marker is stale once something else is copied.
                _ => false,
            }
        };
        if own
            || self.last_image_hash.as_deref() == Some(&image.hash)
            || self.flags.paused.load(Ordering::SeqCst)
        {
            self.last_image_hash = Some(image.hash);
            return None;
        }
        self.last_image_hash = Some(image.hash.clone());
        Some(NewClip {
            kind: EntryKind::Image,
            text: String::new(),
            image: Some(image),
            source_app,
            as_secret: ignored && config.ignored_as_secret,
            source_path: None,
        })
    }

    /// Whether to read the file list and image this poll: always after a
    /// change token moved, else every [`MEDIA_RECHECK_POLLS`] polls (and on
    /// the first poll after text was on the clipboard).
    fn media_due(&mut self, token: Option<u64>) -> bool {
        if token.is_some() {
            return true;
        }
        let due = self.media_polls == 0;
        self.media_polls = (self.media_polls + 1) % MEDIA_RECHECK_POLLS;
        due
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

/// Whether every line of `text` is one of `files`, by path or by name.
fn names_files(text: &str, files: &[PathBuf]) -> bool {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .all(|line| {
            files.iter().any(|file| {
                file.as_os_str() == line
                    || file.file_name().is_some_and(|name| name == line)
                    || crate::classify::file_path(line).is_some_and(|path| &path == file)
            })
        })
}

fn join_paths(files: &[PathBuf]) -> String {
    files
        .iter()
        .map(|file| file.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Decode each image file into its own `Image` clip (falling back to a
/// `File` clip for a path the `image` crate cannot decode, e.g. HEIC),
/// oldest first: recording them in that order leaves History showing them
/// newest-first in the original list order.
fn decode_image_files(
    paths: Vec<PathBuf>,
    source_app: Option<String>,
    as_secret: bool,
) -> Vec<NewClip> {
    paths
        .into_iter()
        .rev()
        .map(|path| match decode_image_file(&path) {
            Some(image) => NewClip {
                kind: EntryKind::Image,
                text: String::new(),
                image: Some(image),
                source_app: source_app.clone(),
                as_secret,
                source_path: Some(path),
            },
            None => NewClip {
                kind: EntryKind::File,
                text: path.to_string_lossy().into_owned(),
                image: None,
                source_app: source_app.clone(),
                as_secret,
                source_path: None,
            },
        })
        .collect()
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
                    } else {
                        for new_clip in watcher.poll_once_multi(
                            src,
                            &OsClipboardMeta,
                            source_app,
                            &mut last_hash,
                        ) {
                            on_new(new_clip);
                        }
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

    /// A clipboard with text, files and an image, each optional.
    #[derive(Default)]
    struct RichSource {
        text: Option<String>,
        files: Option<Vec<PathBuf>>,
        image: Option<ImageData>,
        image_reads: usize,
    }

    impl ClipboardSource for RichSource {
        fn read_text(&mut self) -> Option<String> {
            self.text.clone()
        }
        fn read_image(&mut self) -> Option<ImageData> {
            self.image_reads += 1;
            self.image.clone()
        }
        fn read_files(&mut self) -> Option<Vec<PathBuf>> {
            self.files.clone()
        }
    }

    fn image(hash: &str) -> ImageData {
        ImageData {
            rgba: vec![1, 2, 3, 4],
            width: 1,
            height: 1,
            hash: hash.into(),
        }
    }

    /// Plain clipboard whose change counter is `0`.
    struct Token(u64);

    impl ClipboardMeta for Token {
        fn concealed(&self) -> Concealment {
            Concealment::Plain
        }
        fn change_token(&self) -> Option<u64> {
            Some(self.0)
        }
    }

    #[test]
    fn unknown_concealment_does_not_consume_the_change_token() {
        struct UnknownAt(u64);
        impl ClipboardMeta for UnknownAt {
            fn concealed(&self) -> Concealment {
                Concealment::Unknown
            }
            fn change_token(&self) -> Option<u64> {
                Some(self.0)
            }
        }
        let (_, mut watcher, mut src, mut last) = setup();
        src.copy("busy clipboard");
        assert!(watcher
            .poll_once_with(&mut Unreadable, &UnknownAt(5), None, &mut last)
            .is_none());
        // Same change, now readable: recorded on the retry.
        assert_eq!(
            watcher
                .poll_once_with(&mut src, &Token(5), None, &mut last)
                .unwrap()
                .text,
            "busy clipboard"
        );
    }

    #[test]
    fn own_image_write_is_not_recorded_but_the_next_image_is() {
        let (flags, mut watcher, _, mut last) = setup();
        let mut src = RichSource {
            image: Some(image("pasted")),
            ..Default::default()
        };
        flags.expect_own_image();
        assert!(watcher
            .poll_once_with(&mut src, &Token(1), None, &mut last)
            .is_none());
        // Same image seen again (e.g. no token on Linux): still not recorded.
        assert!(watcher
            .poll_once_with(&mut src, &Token(2), None, &mut last)
            .is_none());
        src.image = Some(image("user copy"));
        let new = watcher
            .poll_once_with(&mut src, &Token(3), None, &mut last)
            .unwrap();
        assert_eq!(new.kind, EntryKind::Image);
    }

    #[test]
    fn stale_image_marker_is_dropped_by_a_text_copy() {
        let (flags, mut watcher, _, mut last) = setup();
        let mut src = RichSource {
            text: Some("text".into()),
            ..Default::default()
        };
        flags.expect_own_image();
        assert!(watcher
            .poll_once_with(&mut src, &Token(1), None, &mut last)
            .is_some());
        src.text = None;
        src.image = Some(image("user image"));
        assert!(watcher
            .poll_once_with(&mut src, &Token(2), None, &mut last)
            .is_some());
    }

    #[test]
    fn finder_copy_is_recorded_as_file_paths_not_the_name() {
        let (_, mut watcher, _, mut last) = setup();
        let mut src = RichSource {
            text: Some("report.pdf".into()),
            files: Some(vec![PathBuf::from("/Users/x/Downloads/report.pdf")]),
            // Finder also offers the file icon as an image.
            image: Some(image("icon")),
            ..Default::default()
        };
        let new = watcher
            .poll_once_with(&mut src, &Token(1), None, &mut last)
            .unwrap();
        assert_eq!(new.kind, EntryKind::File);
        assert_eq!(new.text, "/Users/x/Downloads/report.pdf");
        assert_eq!(src.image_reads, 0);
    }

    #[test]
    fn explorer_copy_without_text_is_recorded_as_files() {
        let (_, mut watcher, _, mut last) = setup();
        let mut src = RichSource {
            files: Some(vec![
                PathBuf::from("/a/one.txt"),
                PathBuf::from("/b/two.txt"),
            ]),
            ..Default::default()
        };
        let new = watcher
            .poll_once_with(&mut src, &Token(1), None, &mut last)
            .unwrap();
        assert_eq!(new.kind, EntryKind::File);
        assert_eq!(new.text, "/a/one.txt\n/b/two.txt");
        assert!(watcher
            .poll_once_with(&mut src, &Token(1), None, &mut last)
            .is_none());
    }

    #[test]
    fn text_that_is_not_the_file_names_stays_text() {
        let (_, mut watcher, _, mut last) = setup();
        let mut src = RichSource {
            text: Some("some words".into()),
            files: Some(vec![PathBuf::from("/a/report.pdf")]),
            ..Default::default()
        };
        let new = watcher
            .poll_once_with(&mut src, &Token(1), None, &mut last)
            .unwrap();
        assert_eq!(new.kind, EntryKind::Text);
        assert_eq!(new.text, "some words");
    }

    #[test]
    fn without_a_change_token_images_are_read_only_now_and_then() {
        let (_, mut watcher, _, mut last) = setup();
        let mut src = RichSource {
            image: Some(image("screenshot")),
            ..Default::default()
        };
        assert!(watcher
            .poll_once_with(&mut src, &PLAIN, None, &mut last)
            .is_some());
        for _ in 0..(2 * MEDIA_RECHECK_POLLS) {
            assert!(watcher
                .poll_once_with(&mut src, &PLAIN, None, &mut last)
                .is_none());
        }
        assert_eq!(src.image_reads, 3);
        // Text copied then replaced by an image: read on the next poll.
        src.text = Some("t".into());
        assert!(watcher
            .poll_once_with(&mut src, &PLAIN, None, &mut last)
            .is_some());
        src.text = None;
        src.image = Some(image("next"));
        assert!(watcher
            .poll_once_with(&mut src, &PLAIN, None, &mut last)
            .is_some());
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("khapun-watcher-{name}-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A real, tiny, valid PNG on disk (the `image` crate sniffs the format
    /// from its content, not the file name, so the chosen extension here
    /// only has to be one classify.rs treats as an image).
    fn temp_image(dir: &std::path::Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(
            &path,
            crate::media::encode_png_bytes(&[9, 8, 7, 255], 1, 1).unwrap(),
        )
        .unwrap();
        path
    }

    #[test]
    fn copying_several_image_files_records_one_image_clip_each_newest_first() {
        let dir = temp_dir("multi");
        let a = temp_image(&dir, "a.png");
        let b = temp_image(&dir, "b.jpg");
        let (_, mut watcher, _, mut last) = setup();
        let mut src = RichSource {
            files: Some(vec![a.clone(), b.clone()]),
            ..Default::default()
        };
        let clips = watcher.poll_once_multi(&mut src, &Token(1), None, &mut last);
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].kind, EntryKind::Image);
        assert_eq!(clips[0].source_path.as_deref(), Some(b.as_path()));
        assert_eq!(clips[1].kind, EntryKind::Image);
        assert_eq!(clips[1].source_path.as_deref(), Some(a.as_path()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_the_image_crate_cannot_decode_falls_back_to_a_file_clip() {
        let dir = temp_dir("fallback");
        let good = temp_image(&dir, "good.png");
        let bad = dir.join("bad.heic");
        std::fs::write(&bad, b"not actually an image").unwrap();
        let (_, mut watcher, _, mut last) = setup();
        let mut src = RichSource {
            files: Some(vec![good.clone(), bad.clone()]),
            ..Default::default()
        };
        let clips = watcher.poll_once_multi(&mut src, &Token(1), None, &mut last);
        assert_eq!(clips.len(), 2);
        // Reversed order: the undecodable file (last in the list) comes first.
        assert_eq!(clips[0].kind, EntryKind::File);
        assert_eq!(clips[0].text, bad.to_string_lossy());
        assert!(clips[0].source_path.is_none());
        assert_eq!(clips[1].kind, EntryKind::Image);
        assert_eq!(clips[1].source_path.as_deref(), Some(good.as_path()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mixed_image_and_non_image_files_stay_a_single_file_entry() {
        let dir = temp_dir("mixed");
        let image = temp_image(&dir, "a.png");
        let doc = dir.join("doc.pdf");
        std::fs::write(&doc, b"pdf bytes").unwrap();
        let (_, mut watcher, _, mut last) = setup();
        let mut src = RichSource {
            files: Some(vec![image, doc]),
            ..Default::default()
        };
        let clips = watcher.poll_once_multi(&mut src, &Token(1), None, &mut last);
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].kind, EntryKind::File);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
