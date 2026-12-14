use std::{thread, time::Duration};

use enigo::{Direction, Enigo, Key, Keyboard, Settings};

use crate::ipc::{PasteOutcome, Separator};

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
        let paste = enigo.key(Key::Unicode('v'), Direction::Click);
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
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("WAYLAND_DISPLAY").is_none() || std::env::var_os("DISPLAY").is_some()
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
    thread::sleep(Duration::from_millis(120));
    keys.paste_shortcut()?;
    Ok(PasteOutcome::Pasted)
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

    #[test]
    fn joins_texts_with_each_separator() {
        let texts = vec!["one".to_string(), "two".to_string(), "three".to_string()];
        assert_eq!(join(&texts, Separator::Newline), "one\ntwo\nthree");
        assert_eq!(join(&texts, Separator::BlankLine), "one\n\ntwo\n\nthree");
        assert_eq!(join(&texts, Separator::Space), "one two three");
        assert_eq!(join(&texts, Separator::None), "onetwothree");
    }

    #[derive(Default)]
    struct FakeClipboard(Option<String>);

    impl Clipboard for FakeClipboard {
        fn set_text(&mut self, text: &str) -> Result<(), PasteError> {
            self.0 = Some(text.to_string());
            Ok(())
        }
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
