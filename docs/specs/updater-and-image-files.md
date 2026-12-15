# Auto-updates and image files
Goal: Khapun updates itself from GitHub Releases with one click; image files copied in Finder or Explorer show up as images, not as paths.

## Acceptance criteria
### Updater
- [ ] On launch (after 10 s) and every 6 hours, Khapun checks `https://github.com/turman17/Khapun/releases/latest/download/latest.json` (Tauri updater manifest, signed with the minisign key whose public key is in `tauri.conf.json`). No check when offline; failures are silent except in Settings › About ("Could not check: …").
- [ ] When a newer version exists: the tray shows "Update to 0.1.3…", Settings › About shows the version, release notes and an "Install update" button; a small non-blocking toast in the History popup once per version.
- [ ] "Install update" downloads with a progress bar, installs and relaunches (Tauri updater `download_and_install` + relaunch). On macOS the updater replaces the app bundle; on Windows the NSIS installer runs silently; on Linux AppImage replaces itself (deb users are told to download).
- [ ] Settings › General: "Check for updates automatically" toggle (default on) and "Check now".
- [ ] CI: the release workflow signs bundles with `TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (already set as secrets) and uploads `latest.json` plus `.sig` files via tauri-action (`includeUpdaterJson: true`). The `latest.json` covers darwin-aarch64, darwin-x86_64, windows-x86_64, linux-x86_64.
- [ ] A build without the signing secrets still succeeds (no updater artifacts); the app then reports "updates not available for this build".
### Image files
- [ ] Copying one or more image files (png, jpg, jpeg, gif, webp, bmp, tiff, heic) in Finder/Explorer creates Image entries (one per file, newest first), each with a thumbnail, the file name as label, pixel size, and `Reveal in Finder` pointing at the original file. The entry keeps the original path; the PNG copy in `media/` is used for preview and paste.
- [ ] Pasting such an entry puts both the file URL and the image bitmap on the clipboard, so Finder pastes the file and chats/editors paste the picture.
- [ ] Non-image file copies stay File entries with paths. Mixed selections keep the existing ordered paste.
- [ ] HEIC and other formats the `image` crate cannot decode fall back to a File entry (no crash).

## How to verify
- `scripts/verify.sh` with tests: update-check state machine (fake endpoint), manifest parse, image-file classification, decode fallback, paste clipboard contents (fake clipboard sees both file list and image).
- Manual: install 0.1.2 (already installed), tag 0.1.3 → the tray shows the update within 10 s of launch, Install → app relaunches as 0.1.3. Copy a `.jpg` in Finder → Image row with thumbnail; paste into Finder (file) and into Notes (picture).

## Out of scope
- Delta updates, update channels (beta), Homebrew/winget auto-update (they have their own), Linux deb auto-update.

## Open questions
- (none)
