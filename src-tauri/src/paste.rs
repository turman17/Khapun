use std::{path::PathBuf, thread, time::Duration};

use enigo::{Direction, Enigo, Key, Keyboard, Settings};

use crate::ipc::{Entry, EntryKind, PasteOutcome, Separator};
use crate::watcher::ImageData;

#[derive(Debug, thiserror::Error)]
pub enum PasteError {
    #[error("could not write to the clipboard")]
    Clipboard,
    #[error("could not synthesize the paste shortcut")]
    Keystrokes,
}

pub fn join(texts: &[String], sep: Separator) -> String {
    let separator = match sep {
        Separator::Newline => "\n",
        Separator::BlankLine => "\n\n",
        Separator::Space => " ",
        Separator::None => "",
    };
    texts.join(separator)
}

pub trait Clipboard {
    fn set_text(&mut self, s: &str) -> Result<(), PasteError>;
    fn set_image(&mut self, image: &ImageData) -> Result<(), PasteError>;
}

pub struct ArboardClipboard(arboard::Clipboard);

impl ArboardClipboard {
    pub fn new() -> Result<Self, PasteError> {
        arboard::Clipboard::new()
            .map(Self)
            .map_err(|_| PasteError::Clipboard)
    }
}

impl Clipboard for ArboardClipboard {
    fn set_text(&mut self, s: &str) -> Result<(), PasteError> {
        self.0.set_text(s).map_err(|_| PasteError::Clipboard)
    }
    fn set_image(&mut self, image: &ImageData) -> Result<(), PasteError> {
        self.0
            .set_image(arboard::ImageData {
                width: image.width as usize,
                height: image.height as usize,
                bytes: std::borrow::Cow::Borrowed(&image.rgba),
            })
            .map_err(|_| PasteError::Clipboard)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Text(String),
    Image(PathBuf),
}

pub fn plan(entries: &[Entry], separator: Separator) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut texts = Vec::new();
    let flush = |texts: &mut Vec<String>, steps: &mut Vec<Step>| {
        if !texts.is_empty() {
            steps.push(Step::Text(join(texts, separator)));
            texts.clear();
        }
    };
    for entry in entries {
        if entry.kind == EntryKind::Image {
            flush(&mut texts, &mut steps);
            if let Some(path) = entry.media_url.as_deref().and_then(asset_path) {
                steps.push(Step::Image(path));
            }
        } else {
            texts.push(entry.content.clone());
        }
    }
    flush(&mut texts, &mut steps);
    steps
}

/// What a step is about to put on the clipboard, so the watcher can skip it.
pub enum Written<'a> {
    Text(&'a str),
    Image,
}

/// Write one step to the clipboard, announcing it through `own_write` first.
pub fn write_step(
    step: &Step,
    clipboard: &mut dyn Clipboard,
    own_write: &mut dyn FnMut(Written<'_>),
) -> Result<(), PasteError> {
    match step {
        Step::Text(text) => {
            own_write(Written::Text(text));
            clipboard.set_text(text)
        }
        Step::Image(path) => {
            let image = crate::media::read_png(path).map_err(|_| PasteError::Clipboard)?;
            own_write(Written::Image);
            clipboard.set_image(&image)
        }
    }
}

/// Paste the steps in order: clipboard write, shortcut, 150 ms gap. When the
/// shortcut fails, the last step is left on the clipboard (the user pastes
/// it by hand) and the outcome is `CopiedOnly`.
pub fn execute_steps(
    steps: &[Step],
    clipboard: &mut dyn Clipboard,
    keys: &mut dyn Keystrokes,
    mut before_keys: impl FnMut(),
    mut own_write: impl FnMut(Written<'_>),
    can_paste: bool,
) -> Result<PasteOutcome, PasteError> {
    if !can_paste {
        if let Some(last) = steps.last() {
            write_step(last, clipboard, &mut own_write)?;
        }
        return Ok(PasteOutcome::CopiedOnly);
    }
    for (index, step) in steps.iter().enumerate() {
        write_step(step, clipboard, &mut own_write)?;
        if index == 0 {
            before_keys();
        }
        thread::sleep(Duration::from_millis(150));
        if keys.paste_shortcut().is_err() {
            if let Some(last) = steps.last().filter(|_| index + 1 < steps.len()) {
                write_step(last, clipboard, &mut own_write)?;
            }
            return Ok(PasteOutcome::CopiedOnly);
        }
        if index + 1 < steps.len() {
            thread::sleep(Duration::from_millis(150));
        }
    }
    Ok(PasteOutcome::Pasted)
}

fn asset_path(url: &str) -> Option<PathBuf> {
    let path = url
        .strip_prefix("asset://localhost")
        .or_else(|| url.strip_prefix("http://asset.localhost/"))?;
    Some(PathBuf::from(percent_decode(path)?))
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(
                u8::from_str_radix(std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?, 16).ok()?,
            );
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub trait Keystrokes {
    fn paste_shortcut(&mut self) -> Result<(), PasteError>;
}

pub struct EnigoKeystrokes;

impl Keystrokes for EnigoKeystrokes {
    fn paste_shortcut(&mut self) -> Result<(), PasteError> {
        let mut enigo = Enigo::new(&Settings::default()).map_err(|_| PasteError::Keystrokes)?;
        #[cfg(target_os = "macos")]
        let modifier = Key::Meta;
        #[cfg(not(target_os = "macos"))]
        let modifier = Key::Control;

        enigo
            .key(modifier, Direction::Press)
            .map_err(|_| PasteError::Keystrokes)?;
        // A virtual key code, so non-Latin layouts still send V and not
        // whatever key types "v" in the active layout.
        #[cfg(target_os = "macos")]
        let v = Key::Other(9); // kVK_ANSI_V
        #[cfg(target_os = "windows")]
        let v = Key::Other(0x56); // VK_V
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let v = Key::Unicode('v');
        let paste = enigo.key(v, Direction::Click);
        let release = enigo.key(modifier, Direction::Release);
        paste.map_err(|_| PasteError::Keystrokes)?;
        release.map_err(|_| PasteError::Keystrokes)
    }
}

pub fn can_synthesize() -> bool {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "ApplicationServices", kind = "framework")]
        unsafe extern "C" {
            fn AXIsProcessTrusted() -> bool;
        }
        // SAFETY: AXIsProcessTrusted has no arguments and returns a boolean.
        unsafe { AXIsProcessTrusted() }
    }
    // On Wayland, keys injected via XWayland never reach native apps.
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("WAYLAND_DISPLAY").is_none()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        true
    }
}

pub fn paste(
    text: &str,
    clipboard: &mut dyn Clipboard,
    keys: &mut dyn Keystrokes,
    before_keys: impl FnOnce(),
) -> Result<PasteOutcome, PasteError> {
    paste_with_capability(text, clipboard, keys, before_keys, can_synthesize())
}

fn paste_with_capability(
    text: &str,
    clipboard: &mut dyn Clipboard,
    keys: &mut dyn Keystrokes,
    before_keys: impl FnOnce(),
    can_paste: bool,
) -> Result<PasteOutcome, PasteError> {
    clipboard.set_text(text)?;
    if !can_paste {
        return Ok(PasteOutcome::CopiedOnly);
    }
    before_keys();
    thread::sleep(Duration::from_millis(150));
    // The text is already on the clipboard, so the user can still paste it.
    match keys.paste_shortcut() {
        Ok(()) => Ok(PasteOutcome::Pasted),
        Err(_) => Ok(PasteOutcome::CopiedOnly),
    }
}

pub fn open_accessibility_settings() {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn entry(kind: EntryKind, content: &str, media_url: Option<&str>) -> Entry {
        Entry {
            id: 1,
            content: content.into(),
            created_at: String::new(),
            last_used_at: String::new(),
            is_favorite: false,
            label: None,
            position: None,
            is_secret: false,
            source_app: None,
            kind,
            media_url: media_url.map(str::to_owned),
            width: None,
            height: None,
        }
    }

    #[test]
    fn joins_texts_with_each_separator() {
        let texts = vec!["one".to_string(), "two".to_string(), "three".to_string()];
        assert_eq!(join(&texts, Separator::Newline), "one\ntwo\nthree");
        assert_eq!(join(&texts, Separator::BlankLine), "one\n\ntwo\n\nthree");
        assert_eq!(join(&texts, Separator::Space), "one two three");
        assert_eq!(join(&texts, Separator::None), "onetwothree");
    }

    #[test]
    fn mixed_plan_joins_consecutive_text_and_keeps_each_image_as_a_step() {
        let entries = vec![
            entry(EntryKind::Text, "one", None),
            entry(EntryKind::Link, "https://example.com", None),
            entry(EntryKind::Image, "", Some("asset://localhost/tmp/a.png")),
            entry(EntryKind::File, "/tmp/a", None),
            entry(EntryKind::Image, "", Some("asset://localhost/tmp/b.png")),
        ];
        assert_eq!(
            plan(&entries, Separator::Newline),
            vec![
                Step::Text("one\nhttps://example.com".into()),
                Step::Image(PathBuf::from("/tmp/a.png")),
                Step::Text("/tmp/a".into()),
                Step::Image(PathBuf::from("/tmp/b.png")),
            ]
        );
    }

    #[derive(Default)]
    struct FakeClipboard(Option<String>);

    impl Clipboard for FakeClipboard {
        fn set_text(&mut self, text: &str) -> Result<(), PasteError> {
            self.0 = Some(text.to_string());
            Ok(())
        }
        fn set_image(&mut self, image: &ImageData) -> Result<(), PasteError> {
            self.0 = Some(format!("image {}x{}", image.width, image.height));
            Ok(())
        }
    }

    /// A 2x1 PNG in a fresh temp dir; the caller removes the dir.
    fn temp_png() -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("khapun-paste-{}", rand::random::<u64>()));
        let media = crate::media::MediaStore::new(&dir).unwrap();
        let (path, _) = media.save_png(&[1, 2, 3, 255, 4, 5, 6, 255], 2, 1).unwrap();
        (dir, path)
    }

    /// Fails the shortcut from the `fail_from`-th call on.
    struct CountingKeystrokes {
        calls: usize,
        fail_from: usize,
    }

    impl Keystrokes for CountingKeystrokes {
        fn paste_shortcut(&mut self) -> Result<(), PasteError> {
            self.calls += 1;
            if self.calls >= self.fail_from {
                Err(PasteError::Keystrokes)
            } else {
                Ok(())
            }
        }
    }

    fn marks(written: &[String]) -> Vec<&str> {
        written.iter().map(String::as_str).collect()
    }

    #[test]
    fn steps_paste_in_order_and_mark_each_write_as_our_own() {
        let (dir, png) = temp_png();
        let steps = [Step::Text("a".into()), Step::Image(png)];
        let mut clipboard = FakeClipboard::default();
        let mut keys = CountingKeystrokes {
            calls: 0,
            fail_from: usize::MAX,
        };
        let mut written = Vec::new();
        let outcome = execute_steps(
            &steps,
            &mut clipboard,
            &mut keys,
            || {},
            |w| {
                written.push(match w {
                    Written::Text(t) => format!("text {t}"),
                    Written::Image => "image".to_string(),
                })
            },
            true,
        )
        .unwrap();
        assert_eq!(outcome, PasteOutcome::Pasted);
        assert_eq!(keys.calls, 2);
        assert_eq!(marks(&written), ["text a", "image"]);
        assert_eq!(clipboard.0.as_deref(), Some("image 2x1"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_shortcut_leaves_the_last_item_on_the_clipboard() {
        let (dir, png) = temp_png();
        let steps = [
            Step::Text("a".into()),
            Step::Text("b".into()),
            Step::Image(png),
        ];
        let mut clipboard = FakeClipboard::default();
        let mut keys = CountingKeystrokes {
            calls: 0,
            fail_from: 1,
        };
        let mut written = 0;
        let outcome = execute_steps(
            &steps,
            &mut clipboard,
            &mut keys,
            || {},
            |_| written += 1,
            true,
        )
        .unwrap();
        assert_eq!(outcome, PasteOutcome::CopiedOnly);
        assert_eq!(keys.calls, 1);
        assert_eq!(written, 2);
        assert_eq!(clipboard.0.as_deref(), Some("image 2x1"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn without_paste_permission_only_the_last_item_is_copied() {
        let steps = [Step::Text("a".into()), Step::Text("b".into())];
        let mut clipboard = FakeClipboard::default();
        let mut keys = CountingKeystrokes {
            calls: 0,
            fail_from: usize::MAX,
        };
        let outcome =
            execute_steps(&steps, &mut clipboard, &mut keys, || {}, |_| {}, false).unwrap();
        assert_eq!(outcome, PasteOutcome::CopiedOnly);
        assert_eq!(keys.calls, 0);
        assert_eq!(clipboard.0.as_deref(), Some("b"));
    }

    #[derive(Default)]
    struct FakeKeystrokes(usize);

    impl Keystrokes for FakeKeystrokes {
        fn paste_shortcut(&mut self) -> Result<(), PasteError> {
            self.0 += 1;
            Ok(())
        }
    }

    #[test]
    fn paste_copies_text_then_hides_and_sends_shortcut() {
        let mut clipboard = FakeClipboard::default();
        let mut keys = FakeKeystrokes::default();
        let before_keys_called = Cell::new(false);

        let outcome = paste_with_capability(
            "hello",
            &mut clipboard,
            &mut keys,
            || {
                before_keys_called.set(true);
            },
            true,
        )
        .unwrap();

        assert_eq!(clipboard.0.as_deref(), Some("hello"));
        assert_eq!(keys.0, 1);
        assert!(before_keys_called.get());
        assert_eq!(outcome, PasteOutcome::Pasted);
    }

    struct FailingKeystrokes;

    impl Keystrokes for FailingKeystrokes {
        fn paste_shortcut(&mut self) -> Result<(), PasteError> {
            Err(PasteError::Keystrokes)
        }
    }

    #[test]
    fn keystroke_failure_after_clipboard_write_is_copied_only() {
        let mut clipboard = FakeClipboard::default();
        let before_keys_called = Cell::new(false);

        let outcome = paste_with_capability(
            "hello",
            &mut clipboard,
            &mut FailingKeystrokes,
            || before_keys_called.set(true),
            true,
        )
        .unwrap();

        assert_eq!(clipboard.0.as_deref(), Some("hello"));
        assert!(before_keys_called.get());
        assert_eq!(outcome, PasteOutcome::CopiedOnly);
    }

    #[test]
    fn paste_returns_copied_only_without_hiding_or_sending_shortcut() {
        let mut clipboard = FakeClipboard::default();
        let mut keys = FakeKeystrokes::default();
        let before_keys_called = Cell::new(false);

        let outcome = paste_with_capability(
            "hello",
            &mut clipboard,
            &mut keys,
            || {
                before_keys_called.set(true);
            },
            false,
        )
        .unwrap();

        assert_eq!(clipboard.0.as_deref(), Some("hello"));
        assert_eq!(keys.0, 0);
        assert!(!before_keys_called.get());
        assert_eq!(outcome, PasteOutcome::CopiedOnly);
    }
}
