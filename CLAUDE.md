# Khapun

Cross-platform clipboard manager: copy many snippets, open the buffer with a hotkey, pick several by number, paste them all at once. Starred snippets (passwords, templates) live in a Favorites window. Name: хапун, the Ukrainian "grabber" spirit. Binary: `khapun`, bundle id `dev.turman17.khapun`.

Read `docs/specs/clipboard-manager.md` (what and acceptance criteria) and `docs/plans/clipboard-manager.md` (tasks, file ownership) before changing anything.

## Stack

- Tauri 2: Rust core in `src-tauri/`, WebView UI in `src/` (vanilla TypeScript + Vite, no framework). Package manager: `bun`.
- macOS 13+, Windows 10+, Ubuntu 22.04+ from one repo; CI builds all three.
- Rust: `arboard` (clipboard), `rusqlite` bundled (history), `keyring` (secrets), `enigo` (synthesized paste), plugins `global-shortcut` and `autostart`. No network except the update check against GitHub Releases (tauri-plugin-updater); no telemetry.
- Dependencies: avoid. Anything new needs a one-line reason in the PR.

## Architecture

- Rust owns everything stateful: clipboard polling, storage, keychain, paste synthesis, tray, hotkeys. The UI is a thin list view; it never touches the clipboard or the filesystem.
- The IPC contract is `src/ipc.ts` + `src-tauri/src/ipc.rs`: identical shapes (serde `rename_all = "camelCase"`), command list documented at the top of both. Change them together.
- UI gets data by invoking commands and re-queries on the `history-changed` event.
- Two windows: `history` (frameless popup, always on top, hides on blur) and `favorites` (normal window). Both hide instead of closing; the tray and hotkeys bring them back.
- OS-specific code stays behind `cfg(target_os)` in one module; the rest is portable.

## Development

- `scripts/verify.sh` is the gate: bun typecheck + tests, `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`. Run it before saying done.
- `bun tauri dev` for manual checks; never leave it running from an agent session.
- Tests never touch the real clipboard, keychain or SQLite file: clipboard, keychain and paste sit behind traits with in-memory fakes; the store is tested on an in-memory database.
- Secrets never go to the SQLite file, logs or error messages.

## Code style

- Match existing code. Small modules, explicit types, no speculative abstractions.
- Rust errors are typed (`thiserror`) and user-explainable; commands return `Result<_, String>` only at the IPC boundary.
- TypeScript: `strict`, no `any`, pure logic (selection, numbering) in modules with unit tests; DOM code thin.

## Git

- Conventional Commits: `type(scope): summary`, imperative, under 72 chars. Types: feat, fix, refactor, chore, docs, test.
- Never commit unless asked. No AI attribution, no `Co-Authored-By`, no emoji.
