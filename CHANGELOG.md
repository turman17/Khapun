# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/).

## [Unreleased]

### Added

- History window: every text copy recorded and numbered (newest = 1), capped at 500 entries, deduplicated by content, surviving restart.
- Global hotkeys: Cmd/Ctrl+Shift+V (History), Cmd/Ctrl+Shift+F (Favorites).
- Multi-select: click, Shift+click range, Shift+digit by number (multi-digit while Shift is held), Cmd/Ctrl+A, Esc to clear then close.
- Paste selected entries in one action, joined with a chosen separator (newline, blank line, space, none).
- Fallback to copy-only with a toast when the paste shortcut cannot be synthesized (no Accessibility permission on macOS, no portal on Wayland).
- Favorites window: starred entries with a label and manual order, excluded from the history cap.
- Secret favorites: content stored in the OS keychain, masked in the list, excluded from search.
- Tray menu: Open History, Open Favorites, Pause capture, Launch at login, Quit.
- `scripts/verify.sh` and CI building macOS, Windows and Ubuntu from one codebase.
