//! Clipboard watcher: polls the system clipboard for text and reports each new
//! copy once. The paste engine sets `suppress_next` before writing the
//! clipboard so its own write is not recorded; the tray toggles `paused`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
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
    pub suppress_next: AtomicBool,
}

pub struct Watcher {
    flags: Arc<WatcherFlags>,
}

impl Watcher {
    pub fn new(flags: Arc<WatcherFlags>) -> Self {
        Self { flags }
    }

    /// Read the clipboard once and return its text if it changed since the
    /// last poll and should be recorded. The hash is updated even when the
    /// change is dropped (paused, suppressed, blank), so it is never reported
    /// later.
    pub fn poll_once(
        &mut self,
        source: &mut dyn ClipboardSource,
        last_hash: &mut Option<String>,
    ) -> Option<String> {
        let text = source.read_text()?;
        let hash = content_hash(&text);
        if last_hash.as_deref() == Some(hash.as_str()) {
            return None;
        }
        *last_hash = Some(hash);
        if self.flags.suppress_next.swap(false, Ordering::SeqCst) {
            return None;
        }
        if self.flags.paused.load(Ordering::SeqCst) || text.trim().is_empty() {
            return None;
        }
        Some(text)
    }
}

/// Poll the system clipboard every [`POLL_INTERVAL`] on a background thread,
/// calling `on_new` for each new text copy.
pub fn spawn(flags: Arc<WatcherFlags>, on_new: impl Fn(String) + Send + 'static) -> JoinHandle<()> {
    thread::Builder::new()
        .name("khapun-watcher".into())
        .spawn(move || {
            let mut watcher = Watcher::new(flags);
            let mut source: Option<ArboardSource> = None;
            let mut last_hash = None;
            loop {
                // The clipboard can be briefly unavailable (e.g. no display
                // yet on Linux); retry on the next tick.
                if source.is_none() {
                    source = ArboardSource::new().ok();
                }
                if let Some(src) = source.as_mut() {
                    if let Some(text) = watcher.poll_once(src, &mut last_hash) {
                        on_new(text);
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
    fn suppress_next_skips_exactly_one_change() {
        let (flags, mut w, mut src, mut last) = setup();
        src.copy("before");
        w.poll_once(&mut src, &mut last);

        flags.suppress_next.store(true, Ordering::SeqCst);
        // No change yet: the flag stays armed.
        assert_eq!(w.poll_once(&mut src, &mut last), None);
        assert!(flags.suppress_next.load(Ordering::SeqCst));

        src.copy("pasted");
        assert_eq!(w.poll_once(&mut src, &mut last), None);
        assert!(!flags.suppress_next.load(Ordering::SeqCst));

        src.copy("user copy");
        assert_eq!(
            w.poll_once(&mut src, &mut last).as_deref(),
            Some("user copy")
        );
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
