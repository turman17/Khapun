# Khapun: multi-paste clipboard manager
Goal: copy many text snippets, open the buffer with a hotkey, pick several by number, paste them all with one click into the active app. Starred snippets (passwords, templates) live in their own window.
Users / context: Yuriy on macOS daily; Windows and Linux must work from the same codebase. Name: хапун, the Ukrainian folk "grabber" spirit: it grabs everything you copy. Binary: `khapun`.

## Acceptance criteria
- [ ] Every text copy in any app appears at the top of the History list within 0.5 s, numbered 1..N (newest = 1). Identical text re-copied moves to the top instead of duplicating. History is capped (default 500) and survives restart.
- [ ] Global hotkey (default Cmd/Ctrl+Shift+V) toggles the History popup over the current app without stealing the app's place in the window order.
- [ ] Multi-select by keyboard: holding Shift and typing digits selects entry N. Digits typed while Shift stays held build a multi-digit number (Shift+`4`,`0` = entry 40); the number commits on Shift release or after 400 ms idle. A chip shows the number being typed. Shift+digit on a selected entry deselects it. Keys are matched by physical key (`Digit1`), so `!` on US layout still means 1.
- [ ] Also: click toggles, Shift+click selects a range, Cmd/Ctrl+A selects all, Esc clears selection then closes.
- [ ] Selected entries show their selection order (①②③). Paste button or Enter: popup hides, focus returns to the previous app, the entries are joined (default: one newline between, options: blank line, space, none) and pasted via synthesized Cmd/Ctrl+V. With nothing selected, Enter pastes the highlighted entry.
- [ ] If paste cannot be synthesized (no Accessibility permission on macOS, Wayland without portal), the joined text is still placed on the clipboard and a toast says "Copied. Press Cmd+V to paste" with a link to the permission setting.
- [ ] Khapun's own paste writes do not create a new History entry.
- [ ] Star on any entry moves it to Favorites (it stays in History too). Favorites keep a user-set label, a manual order, and are never evicted by the history cap.
- [ ] Favorites open in a separate window (tray menu, or Cmd/Ctrl+Shift+F) with the same numbering and multi-select paste behaviour.
- [ ] A favorite can be marked Secret: list shows the label and `••••••`, content is revealed only while holding the eye button, content is stored in the OS keychain (macOS Keychain, Windows Credential Manager, Secret Service on Linux), not in the SQLite file, and it is excluded from search results by content.
- [ ] Search box filters the visible list; numbering follows the filtered list.
- [ ] Tray icon with: Open History, Open Favorites, Pause capture, Launch at login, Quit. Paused state visible in the icon.
- [ ] Runs on macOS 13+, Windows 10+, Ubuntu 22.04+ (X11 and Wayland) from one repo; CI builds all three.

## How to verify
- `scripts/verify.sh`: `cargo test` + `cargo clippy -D warnings` in `src-tauri`, `bun run typecheck`, `bun test` (selection state machine, join/separator, numbering under filter).
- Manual: `bun tauri dev`; copy 12 different lines in a text editor; hotkey; Shift+`1`, Shift+`1`,`2`, Shift+`3`; Enter → three entries pasted in that order, no new History entry created. Star one, open Favorites, mark Secret, confirm `••••••` and absence in `~/Library/Application Support/khapun/khapun.db` (`sqlite3 ... "select content from entries"`).
- Quit and relaunch: history and favorites intact.

## Out of scope (v1)
- Images, files, rich text (plain text only; HTML copies are stored as their text).
- Sync between machines, cloud, any network. No telemetry.
- Encryption of the non-secret history file. Snippet editing inside History (favorites get a label only). Drag-and-drop reorder (buttons move up/down).
- Linux `xdotool`-style paste on Wayland compositors without a portal: falls back to copy-only.

## Open questions
- (none; assumptions listed in the plan's Approach, change them there)
