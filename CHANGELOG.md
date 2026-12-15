# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/).

## [Unreleased]

## [0.1.5] - 2026-12-15

### Fixed
- Windows build: clipboard handles for file and image paste; Linux and Windows lint fixes.
- The list and footer stay in place when the Accessibility banner hides.

## [0.1.4] - 2026-12-15

### Added
- Previews for copied files: videos, PDFs and documents get a thumbnail from the system (QuickLook on macOS, the shell on Windows) in the row and the preview pane.

## [0.1.3] - 2026-12-15

### Added
- Self-update: Khapun checks GitHub Releases on launch and every 6 hours; "Update to X…" in the tray and Install with progress in Settings › About; a toggle in Settings › General.
- Image files copied in Finder or Explorer (png, jpg, gif, webp, bmp, tiff) become image entries with thumbnails; pasting gives both the file and the picture.
- A banner in History and Favorites when macOS Accessibility is missing, with a Grant button that triggers the system prompt.

### Fixed
- No Dock icon: Khapun runs as a menu bar app (LSUIElement).
- "Grant Accessibility" opens the macOS dialog that adds Khapun to the list, not only the settings pane.

## [0.1.2] - 2026-12-15

### Fixed
- The History and Favorites popups are non-activating panels, so they appear over full-screen apps and no longer switch Spaces.
- A history file written by a newer Khapun shows a panel with "Start a fresh history" instead of crashing at launch.

## [0.1.1] - 2026-12-14

### Added

- History popup shows over full-screen apps on macOS, on the display under the mouse cursor.
- Images and screenshots recorded in History with thumbnails and a preview; pasting a selection with images sends each entry in order.
- Links (a copy that is a single URL) get an "Open" action; Finder/Explorer file copies are recorded as paths with a "Reveal" action.
- Media size and "Clear images" in Settings › General.
- The system Accessibility prompt appears on the first blocked paste, instead of only the toast.
- macOS releases are signed with a stable identity when the certificate secrets are set, so the Accessibility grant survives updates.

### Changed

- Image files on disk are not encrypted even when history encryption is on (see Security in the README).

## [0.1.0] - 2026-12-14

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
- Welcome window on first launch: what Khapun does, permission status with links to the system panes, starting options; reopen it from the tray.
- Settings window (tray > Settings…): launch at login, history size (100–2000), retention (forever, 7, 30, 90 days, checked hourly), default separator, clear history.
- Configurable hotkeys for History, Favorites and an optional "paste last entry", recorded in Settings; a shortcut in use elsewhere is refused and the old one kept.
- Copies marked concealed by password managers, or made in an ignored app, are not recorded; a counter shows how many were blocked; optionally keep them as Secrets.
- History encrypted at rest (AES-256-GCM, key in the OS keychain), on by default; existing history is encrypted on first launch and can be turned off in Settings.
- Tray template icon and matching app icon.
- Tag-driven installers for macOS (dmg), Windows (exe, msi) and Linux (deb, AppImage).
