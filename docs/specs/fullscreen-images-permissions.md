# Popup over full-screen apps, images and links, smoother Accessibility
Goal: the History popup appears over any app including full-screen Spaces; screenshots, images and links copied anywhere show up in History and paste back; the first blocked paste asks macOS for Accessibility instead of only showing a toast; releases keep their permission across updates.
Users / context: Yuriy on macOS (M-series); Windows and Linux keep working. Builds on the two earlier specs.

## Acceptance criteria
### Popup over full-screen apps
- [ ] With a full-screen app in front (macOS Space), the History hotkey shows the popup on that Space, focused, without switching Spaces; Esc or blur hides it and the full-screen app stays where it was. Same for Favorites. Implementation: NSWindow collection behaviour `canJoinAllSpaces | fullScreenAuxiliary | moveToActiveSpace`, level floating, non-activating panel style where possible.
- [ ] On Windows and Linux the hotkey still raises the popup on the current monitor/workspace (no regression).
- [ ] The popup opens on the monitor where the mouse cursor is.
### Images and links
- [ ] Copying an image (screenshot to clipboard with Shift+Cmd+Ctrl+4, image from a browser, from Preview) creates a History entry of type Image: thumbnail in the row (24px), full preview on the right with pixel size, "Type: Image". Stored as PNG in `<app data>/media/<id>.png`; only metadata in SQLite; encrypted history encrypts the PNG file too (same key, AES-GCM on the file).
- [ ] Pasting an image entry puts the image on the clipboard and sends Cmd/Ctrl+V. Multi-select with mixed entries: text entries are joined and pasted; if images are among the selection the paste happens entry by entry in order (clipboard write, Cmd+V, 150 ms gap) and the live clipboard holds the last item; the footer says "3 entries, 1 image".
- [ ] A text entry that is a single URL shows type Link with the host in the row icon slot (link icon), the full URL in the preview, and "Open" in Actions. Text containing several URLs stays Text.
- [ ] File copies from Finder/Explorer are recorded as type File(s): the paths as text lines, file icon, "Reveal" in Actions (macOS/Windows); pasting pastes the paths as text. (Pasting actual files is out of scope.)
- [ ] Favorites can be images too (star works); Secret stays text-only.
- [ ] Media cap: images count toward the history cap; evicted or deleted image entries delete their file; a "Media size: 42 MB" line and "Clear images" button in Settings › General.
- [ ] Search matches image entries by their label only; image entries get an automatic label "Screenshot 2026-12-14 22:30" when the source app is the screenshot tool, else "Image 1280×720".
### Accessibility
- [ ] On the first paste that falls back to copy-only on macOS, Khapun calls `AXIsProcessTrustedWithOptions` with prompt so the system dialog appears (once per launch); the toast stays as today with "Open settings".
- [ ] Welcome › Permissions and Settings › Permissions reflect the grant within 2 s after the user enables it.
- [ ] Release builds are signed with the "Apple Development" identity from a repository secret (base64 .p12 + password), so the code identity is stable across versions and the Accessibility grant persists; `RELEASING.md` documents the secret names and the one-time export; without the secrets the workflow still falls back to ad-hoc signing.

## How to verify
- `scripts/verify.sh` (new tests: link detection, file-list parsing, media store with a temp dir, eviction removes files, image encrypt/decrypt round trip, mixed-selection paste plan).
- Manual macOS: open Safari full screen, Cmd+Shift+V → popup over it; pick two text entries and one screenshot, Enter → all three land in a Notes document in order. Settings › General shows the media size. Copy a URL → Link row with host icon. Deny Accessibility, paste → system prompt appears once.
- Windows (CI + a manual check when possible): screenshot via Win+Shift+S appears as Image and pastes into Paint.

## Out of scope
- Rich text/HTML fidelity (HTML is still stored as plain text), pasting actual files, OCR on images, video, image editing, iCloud/Universal Clipboard.

## Open questions
- (none; defaults above are the proposal)

## Deviations
- Image files stay unencrypted on disk even with history encryption on; only metadata in SQLite is encrypted.
- `CanJoinAllSpaces` and `MoveToActiveSpace` cannot be combined on the same window (AppKit throws), so History uses `CanJoinAllSpaces` and Favorites uses `MoveToActiveSpace`.
