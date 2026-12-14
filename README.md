# Khapun

A clipboard manager that keeps everything you copy, numbered, so you can paste several things at once.

Name: хапун, the Ukrainian folk "grabber" spirit — it grabs everything you copy.

## What it does

- **History.** Every text copy gets a numbered entry (newest = 1). Hold Shift and type digits to select entries by number — Shift+4, Shift+0 selects entry 40. Paste all selected in one click or Enter, joined with the separator you pick (newline, blank line, space, or nothing).
- **Favorites.** A separate window for starred entries, with a label and manual order you set yourself.
- **Secrets.** A favorite can be marked Secret: its content moves to the OS keychain, the list shows `••••••`, and search never matches it.
- **Tray.** Open History, Open Favorites, Pause capture, Launch at login, Quit.
- Plain text only, offline, no telemetry.

## Shortcuts

| Keys | Action |
|---|---|
| Cmd/Ctrl+Shift+V | Open/close History |
| Cmd/Ctrl+Shift+F | Open/close Favorites |
| Shift + digits | Select entry by number (multi-digit while Shift is held) |
| Shift+click | Select a range |
| Cmd/Ctrl+A | Select all |
| Enter | Paste the selection (or the highlighted entry if nothing is selected) |
| Esc | Clear selection, then close |

## Install

Pre-built binaries: not yet; build from source.

```bash
bun install
bun tauri dev      # run locally
bun tauri build    # release build
```

Prerequisites:

- Rust (stable; pinned via `rust-toolchain.toml`)
- [bun](https://bun.sh)
- Linux only, Tauri 2 system dependencies:
  ```bash
  sudo apt-get install -y \
    libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev \
    libayatana-appindicator3-dev librsvg2-dev \
    libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libdbus-1-dev
  ```

## Permissions

Pasting works by synthesizing Cmd/Ctrl+V. On macOS this needs Accessibility permission; on Linux Wayland it needs a compositor that supports the RemoteDesktop portal. Without either, Khapun still copies the joined text to the clipboard and shows a toast ("Copied. Press Cmd+V to paste") instead of failing.

## Where data lives

- History and favorites: a SQLite file in the app data dir, e.g. `~/Library/Application Support/dev.turman17.khapun/khapun.db` on macOS.
- Secrets: the OS keychain (macOS Keychain, Windows Credential Manager, Secret Service on Linux) under the service name `khapun`, never in the SQLite file.

## Development

- `scripts/verify.sh` runs the full check: bun typecheck + tests, `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`.
- CI builds macOS, Windows and Ubuntu on every push and pull request.
- `docs/specs/clipboard-manager.md` is the spec (what and acceptance criteria); `docs/plans/clipboard-manager.md` is the plan (tasks, file ownership).

## License

GPL-3.0. (LICENSE file to be added.)
