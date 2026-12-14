# History and Favorites window design

Reference: `reference-raycast-clipboard.png` (Raycast clipboard history on macOS). Match its layout and feel, not its branding.

## Layout (both windows, same shell)
- Window: 880x540 (min 720x420), frameless, rounded 12px corners, translucent background with system vibrancy on macOS (`windowEffects` popover/hudWindow in tauri.conf.json, `transparent: true`), plain dark/light surface elsewhere. Resizable; size persisted.
- Top bar (56px): back chevron (hidden in History, in Favorites it goes to History), large filter input "Type to filter entries..." (22px, no border), right side a dropdown "All Types" placeholder (disabled for now, text only) and nothing else.
- Body: two columns split 38/62 with a 1px hairline.
  - Left: list grouped by day ("Today", "Yesterday", weekday or date). Rows 52px: document icon in a 32px rounded square, one-line preview 17px, number badge on the right ("1".."N"), selection order badge ①②③ replacing the number when selected. Highlighted row: filled rounded rect. Selected rows: tinted. Secret favorites: lock icon and "••••••".
  - Right: preview of the highlighted entry in monospace 14px, scrollable, max height 55%; below it "Information" section with rows separated by hairlines: Source (app name if known, else hidden), Type (Text), Characters, Words, Copied (relative "Today at 15:55:23"), and for favorites: Label (editable inline), Secret (toggle). When several entries are selected, the preview shows the joined text that would be pasted, in order, with the chosen separator.
- Footer (56px, floating pill bottom-right): primary button "Paste N" with ⏎ glyph; "Actions ⌘K" opens a small menu: Star/Unstar, Secret on/off, Copy only, Delete, Select all, Clear selection, Separator (newline / blank line / space / none). Bottom-left: separator indicator.

## Behaviour (unchanged)
All keyboard behaviour from the spec stays: Shift+digits, Shift+click range, Cmd/Ctrl+A, Enter, Esc. Arrow keys move the highlight and update the right pane. Cmd/Ctrl+K opens Actions. Typing in the filter never steals Shift+digit selection.

## Visual tokens
System font (SF on macOS, Segoe on Windows, system-ui on Linux), 15px base, 17px list rows, 22px filter. Light and dark via prefers-color-scheme. No emoji icons: inline SVG (document, lock, star, chevron, list).
