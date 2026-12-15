<div align="center">
  <img src="docs/design/khapun-logo.png" width="96" height="96" alt="Khapun icon">

  # Khapun

  Copy many things, paste them all at once.

  хапун, the Ukrainian spirit that grabs what you copy.

  [![Release](https://img.shields.io/github/v/release/turman17/Khapun?cacheSeconds=300)](https://github.com/turman17/Khapun/releases/latest)
  [![Downloads](https://img.shields.io/github/downloads/turman17/Khapun/total?label=downloads&cacheSeconds=300)](https://github.com/turman17/Khapun/releases)
  [![CI](https://img.shields.io/github/actions/workflow/status/turman17/Khapun/ci.yml?branch=main)](https://github.com/turman17/Khapun/actions/workflows/ci.yml)
  [![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)
  [![Platforms](https://img.shields.io/badge/platforms-macOS%2013%2B%20%C2%B7%20Windows%2010%2B%20%C2%B7%20Ubuntu%2022.04%2B-lightgrey)](#install)

  **Download:**
  [macOS (Apple silicon)](https://github.com/turman17/Khapun/releases/latest/download/Khapun_0.1.5_aarch64.dmg) ·
  [macOS (Intel)](https://github.com/turman17/Khapun/releases/latest/download/Khapun_0.1.5_x64.dmg) ·
  [Windows](https://github.com/turman17/Khapun/releases/latest/download/Khapun_0.1.5_x64-setup.exe) ·
  [Linux (AppImage)](https://github.com/turman17/Khapun/releases/latest/download/Khapun_0.1.5_amd64.AppImage) ·
  [Linux (.deb)](https://github.com/turman17/Khapun/releases/latest/download/Khapun_0.1.5_amd64.deb) ·
  [All releases](https://github.com/turman17/Khapun/releases/latest)

  Latest: **v0.1.5** · [what's new](CHANGELOG.md)

</div>

![Khapun's History window in dark mode: numbered clipboard entries, selection circles and a live preview](docs/design/shots/history-dark.png)

| Welcome | Settings |
|---|---|
| ![Welcome window, light mode: what Khapun does and its hotkeys](docs/design/shots/welcome-light.png) | ![Settings window, dark mode: General, Hotkeys, Security, Permissions](docs/design/shots/settings-dark.png) |

## Status

Hand-tested on macOS. Windows and Linux currently only compile and pass CI as of 0.1.0; they have not been run by hand yet.

| Feature | macOS | Windows | Linux |
|---|---|---|---|
| History & multi-paste | tested | built in CI, not yet hand-tested | built in CI, not yet hand-tested |
| Images, links & files in History | tested | built in CI, not yet hand-tested | built in CI, not yet hand-tested |
| Popup over full-screen apps | built in CI, manual hand test pending | n/a | n/a |
| Direct paste (Accessibility) | tested | built in CI, not yet hand-tested | limited (Wayland) |
| Password-manager blocking | tested | built in CI, not yet hand-tested | limited under Wayland |
| Encrypted history | tested | built in CI, not yet hand-tested | built in CI, not yet hand-tested |
| Settings & hotkeys | tested | built in CI, not yet hand-tested | built in CI, not yet hand-tested |
| Launch at login | tested | built in CI, not yet hand-tested | built in CI, not yet hand-tested |
| Installers | tested | built in CI, not yet hand-tested | built in CI, not yet hand-tested |

## How it works

- A global hotkey opens History, with every copy numbered (newest = 1).
- Hold Shift and type digits to select entries by number — multi-digit works while Shift stays held (Shift+4, Shift+0 selects entry 40).
- Selected entries show a filled circle with their order; hover shows an empty circle to tick.
- The clipboard keeps updating live while History is open, so a fresh copy appears as entry 1 without closing the window.
- Enter pastes the selection, joined with your separator; Cmd/Ctrl+Enter copies it instead of pasting.
- Favorites keep starred entries in their own window; a favorite can be marked Secret, moving its content to the OS keychain.
- Screenshots and copied images show up with a thumbnail and preview; a single-URL copy becomes a Link with "Open", and Finder/Explorer file copies become Files with "Reveal".
- On macOS the History hotkey raises the popup over full-screen apps too, on the display under the mouse cursor.

## Shortcuts

| Keys | Action |
|---|---|
| Cmd/Ctrl+Shift+V | Open/close History |
| Cmd/Ctrl+Shift+F | Open/close Favorites |
| Shift + digits | Select entry by number (multi-digit while Shift is held) |
| Shift+click | Select a range |
| Cmd/Ctrl+A | Select all |
| Enter | Paste the selection (or the highlighted entry if nothing is selected) |
| Cmd/Ctrl+Enter | Copy the selection instead of pasting |
| Esc | Clear selection, then close |

## Install

| System | Download | First run |
|---|---|---|
| macOS 13+, Apple silicon | `Khapun_<version>_aarch64.dmg` | Drag Khapun to Applications and open it. If macOS says it "cannot be opened" or "is damaged", run `xattr -dr com.apple.quarantine /Applications/Khapun.app` once, then open it again. Grant Accessibility when the Welcome window asks; once releases are signed with a stable identity (see [RELEASING.md](RELEASING.md)), that grant persists across updates. |
| macOS 13+, Intel | `Khapun_<version>_x64.dmg` | Same as above. |
| Windows 10+ (x64) | `Khapun_<version>_x64-setup.exe` (or `.msi`) | Unsigned for now; SmartScreen shows **More info → Run anyway**. |
| Ubuntu 22.04+ / Debian (x64) | `Khapun_<version>_amd64.deb` | `sudo apt install ./Khapun_<version>_amd64.deb` |
| Other Linux (x64) | `Khapun_<version>_amd64.AppImage` | `chmod +x Khapun_*.AppImage`, then run it. |

Homebrew on macOS: `brew install --cask turman17/tap/khapun`, then the same `xattr` line.

### Updates

From 0.1.3 on, Khapun checks GitHub Releases 10 seconds after launch and every 6 hours (Settings › General › "Check for updates automatically"; Settings › About has "Check for updates"). When a newer version exists, the tray shows "Update to <version>…" and History shows a toast once; Install downloads the signed update, replaces the app and relaunches it. The check fetches one file, `latest.json`, from GitHub and sends nothing about you. Homebrew users can keep using `brew upgrade`; `.deb` installs are told to download the new package; the AppImage updates itself. 0.1.2 and older have no updater: install 0.1.3 by hand once. On macOS, if Khapun is in a folder you cannot write to, the update asks for an administrator password.

Linux on Wayland: global hotkeys and synthesized paste depend on the compositor. Where unavailable, open Khapun from the tray and it copies the joined text for you to paste with Ctrl+V. X11 works fully.

### Build from source

```bash
bun install
bun tauri dev      # run locally
bun tauri build    # release build; installers land in src-tauri/target/release/bundle
```

Prerequisites: Rust (stable, pinned via `rust-toolchain.toml`), [bun](https://bun.sh), and on Linux the Tauri 2 system packages from `.github/workflows/ci.yml`:

```bash
sudo apt-get install -y \
  libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev \
  libayatana-appindicator3-dev librsvg2-dev \
  libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libdbus-1-dev
```

Cutting a release: see [RELEASING.md](RELEASING.md).

## Security

- Copies marked concealed or transient by password managers, and copies made while an app on the ignore list (1Password, Bitwarden, KeePassXC, Dashlane, LastPass, NordPass, Proton Pass, Enpass, Keychain Access, Passwords) is in front, are not recorded. Settings shows how many were blocked.
- On Linux under Wayland, Khapun only sees the frontmost app through XWayland, so the ignore list can miss native Wayland apps; the `x-kde-passwordManagerHint` flag (set by KeePassXC) is still honored either way.
- Encryption at rest (on by default): entry text and labels in `khapun.db` are AES-256-GCM, key in the OS keychain (service `khapun`, account `history-key`). Not covered: timestamps, source app name, favorite order, and a hash of each entry used to spot re-copies.
- Image files under `<app data>/media/` are stored unencrypted on disk even with history encryption on.

## Where data lives

- History and favorites: a SQLite file in the app data dir, e.g. `~/Library/Application Support/dev.turman17.khapun/khapun.db` on macOS.
- Secrets: the OS keychain (macOS Keychain, Windows Credential Manager, Secret Service on Linux) under the service `khapun`, never in the SQLite file.

## Development

- `scripts/verify.sh` runs the full check: bun typecheck + tests, `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`.
- `docs/specs/clipboard-manager.md` and `docs/specs/onboarding-settings-security.md` are the specs (what and acceptance criteria); `docs/plans/` holds the matching plans.
- `docs/design/design-system.md` is the visual language (tokens, components) the UI follows.

## License

GPL-3.0, see [LICENSE](LICENSE).
