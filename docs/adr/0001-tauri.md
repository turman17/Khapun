# 1. Use Tauri 2

## Context

Khapun needs to run on macOS, Windows and Linux from one codebase, with a small footprint for a background tray app, and it needs OS-level access for clipboard polling, synthesized paste and the system keychain.

## Decision

Build on Tauri 2: a Rust core (clipboard, SQLite storage, keychain, paste synthesis, tray, hotkeys) with a thin vanilla TypeScript + Vite UI for the two list windows. Rust owns everything stateful; the UI only invokes IPC commands and re-renders.

## Consequences

- One codebase and CI matrix (mac/win/ubuntu) instead of three native builds.
- The UI has no framework to justify: two list windows don't need React or Svelte.
- OS-specific behavior (paste synthesis, keychain backend, autostart) stays behind `cfg(target_os)` in a few Rust modules; the rest of the core is portable.
- The WebView ships with the OS (WebKit, WebView2, WebKitGTK), keeping the binary small without bundling Chromium.

## Alternatives rejected

- **Native Swift** (as used for Domovy): best platform fit, but macOS-only; Windows and Linux would need separate rewrites.
- **Electron**: cross-platform, but bundles Chromium per app, which is out of proportion for a clipboard list.
- **Rust + egui**: cross-platform and small, but immediate-mode UI would take more effort than the two simple list views need.
