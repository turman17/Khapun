//! Clipboard watcher: polls the system clipboard for text and reports each new
//! copy once. The paste engine marks its own write with [`WatcherFlags::expect_own_write`]
//! so that text is not recorded; the tray toggles `paused`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::store::content_hash;

pub const POLL_INTERVAL: Duration = Duration::from_millis(250);

pub trait ClipboardSource {
    fn read_text(&mut self) -> Option<String>;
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
}

#[derive(Debug, Default)]
pub struct WatcherFlags {
    pub paused: AtomicBool,
    /// Hash of the text the paste engine is about to write; the watcher skips
    /// that one change and clears the marker.
    own_write: Mutex<Option<String>>,
}

impl WatcherFlags {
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

pub struct Watcher {
    flags: Arc<WatcherFlags>,
}

impl Watcher {
    pub fn new(flags: Arc<WatcherFlags>) -> Self {
        Self { flags }
    }

    /// Remember what is on the clipboard at launch so it is not recorded.
    pub fn prime(&self, source: &mut dyn ClipboardSource, last_hash: &mut Option<String>) {
        *last_hash = source.read_text().map(|text| content_hash(&text));
    }

    /// Read the clipboard once and return its text if it changed since the
    /// last poll and should be recorded. The hash is updated even when the
    /// change is dropped (paused, own write, blank), so it is never reported
    /// later.
    pub fn poll_once(
        &mut self,
        source: &mut dyn ClipboardSource,
        last_hash: &mut Option<String>,
    ) -> Option<String> {
        let Some(text) = source.read_text() else {
            // Non-text copy: the next text copy counts as new, even if it
            // matches the last one, so it is bumped to the top.
            *last_hash = None;
            return None;
        };
        let hash = content_hash(&text);
        let mut own_write = self.flags.lock_own_write();
        if last_hash.as_deref() == Some(hash.as_str()) {
            // Pasting the text already on the clipboard changes nothing;
            // drop the marker so it cannot swallow a later copy.
            if own_write.as_deref() == Some(hash.as_str()) {
                *own_write = None;
            }
            return None;
        }
        *last_hash = Some(hash);
        // Any change consumes the marker: either it was our write, or the
        // user copied something else and the marker is stale.
        if own_write.take() == *last_hash {
            return None;
        }
        drop(own_write);
        if self.flags.paused.load(Ordering::SeqCst) || text.trim().is_empty() {
            return None;
        }
        Some(text)
    }
}

/// Poll the system clipboard every [`POLL_INTERVAL`] on a background thread,
/// calling `on_new` for each new text copy.
pub fn spawn(
    flags: Arc<WatcherFlags>,
    on_new: impl Fn(String, Option<String>) + Send + 'static,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("khapun-watcher".into())
        .spawn(move || {
            let mut watcher = Watcher::new(flags);
            let mut source: Option<ArboardSource> = None;
            let mut last_hash = None;
            let mut primed = false;
            loop {
                // The clipboard can be briefly unavailable (e.g. no display
                // yet on Linux); retry on the next tick.
                if source.is_none() {
                    source = ArboardSource::new().ok();
                }
                if let (false, Some(src)) = (primed, source.as_mut()) {
                    watcher.prime(src, &mut last_hash);
                    primed = true;
                }
                if let Some(src) = source.as_mut() {
                    if let Some(text) = watcher.poll_once(src, &mut last_hash) {
                        on_new(text, crate::frontmost::frontmost_app_name());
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

    fn setup() -> (Arc<WatcherFlags>, Watcher, FakeSource, Option<String>) {
        let flags = Arc::new(WatcherFlags::default());
        (
            flags.clone(),
            Watcher::new(flags),
            FakeSource::default(),
            None,
        )
    }

    #[test]
    fn change_detected_once() {
        let (_, mut w, mut src, mut last) = setup();
        assert_eq!(w.poll_once(&mut src, &mut last), None);
        src.copy("hello");
        assert_eq!(w.poll_once(&mut src, &mut last).as_deref(), Some("hello"));
        assert_eq!(w.poll_once(&mut src, &mut last), None);
        src.copy("world");
        assert_eq!(w.poll_once(&mut src, &mut last).as_deref(), Some("world"));
    }

    #[test]
    fn same_text_recopied_is_not_reemitted() {
        let (_, mut w, mut src, mut last) = setup();
        src.copy("a");
        w.poll_once(&mut src, &mut last);
        src.copy("a");
        assert_eq!(w.poll_once(&mut src, &mut last), None);
    }

    #[test]
    fn paused_drops_changes_for_good() {
        let (flags, mut w, mut src, mut last) = setup();
        flags.paused.store(true, Ordering::SeqCst);
        src.copy("secret");
        assert_eq!(w.poll_once(&mut src, &mut last), None);
        flags.paused.store(false, Ordering::SeqCst);
        assert_eq!(w.poll_once(&mut src, &mut last), None);
        src.copy("next");
        assert_eq!(w.poll_once(&mut src, &mut last).as_deref(), Some("next"));
    }

    #[test]
    fn own_write_skips_exactly_that_change() {
        let (flags, mut w, mut src, mut last) = setup();
        src.copy("before");
        w.poll_once(&mut src, &mut last);

        flags.expect_own_write("pasted");
        // No change yet: the marker stays armed.
        assert_eq!(w.poll_once(&mut src, &mut last), None);
        src.copy("pasted");
        assert_eq!(w.poll_once(&mut src, &mut last), None);

        src.copy("user copy");
        assert_eq!(
            w.poll_once(&mut src, &mut last).as_deref(),
            Some("user copy")
        );
    }

    #[test]
    fn pasting_the_current_clipboard_text_does_not_swallow_the_next_copy() {
        let (flags, mut w, mut src, mut last) = setup();
        src.copy("foo");
        assert_eq!(w.poll_once(&mut src, &mut last).as_deref(), Some("foo"));

        flags.expect_own_write("foo");
        src.copy("foo");
        assert_eq!(w.poll_once(&mut src, &mut last), None);

        src.copy("bar");
        assert_eq!(w.poll_once(&mut src, &mut last).as_deref(), Some("bar"));
    }

    #[test]
    fn stale_own_write_marker_is_dropped_on_any_change() {
        let (flags, mut w, mut src, mut last) = setup();
        flags.expect_own_write("never written");
        src.copy("user copy");
        assert_eq!(
            w.poll_once(&mut src, &mut last).as_deref(),
            Some("user copy")
        );
        src.copy("never written");
        assert_eq!(
            w.poll_once(&mut src, &mut last).as_deref(),
            Some("never written")
        );
    }

    #[test]
    fn text_present_at_launch_is_not_recorded() {
        let (_, mut w, mut src, mut last) = setup();
        src.copy("copied before launch");
        w.prime(&mut src, &mut last);
        assert_eq!(w.poll_once(&mut src, &mut last), None);
        src.copy("new");
        assert_eq!(w.poll_once(&mut src, &mut last).as_deref(), Some("new"));
    }

    #[test]
    fn same_text_after_a_non_text_copy_is_reported_again() {
        let (_, mut w, mut src, mut last) = setup();
        src.copy("a");
        assert_eq!(w.poll_once(&mut src, &mut last).as_deref(), Some("a"));
        src.0 = None; // e.g. an image
        assert_eq!(w.poll_once(&mut src, &mut last), None);
        src.copy("a");
        assert_eq!(w.poll_once(&mut src, &mut last).as_deref(), Some("a"));
    }

    #[test]
    fn blank_text_is_ignored() {
        let (_, mut w, mut src, mut last) = setup();
        src.copy("  \n\t");
        assert_eq!(w.poll_once(&mut src, &mut last), None);
        src.copy("");
        assert_eq!(w.poll_once(&mut src, &mut last), None);
    }
}
