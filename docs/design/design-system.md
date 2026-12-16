# Khapun design system (native macOS, Raycast-like)

Direction chosen 2026-12-14: feel like a built-in macOS utility. Windows and Linux get the same layout on flat surfaces.

## Tokens (CSS custom properties on :root, dark via prefers-color-scheme)
- Font: -apple-system, "SF Pro Text", system-ui, "Segoe UI", Ubuntu, sans-serif. Mono: "SF Mono", ui-monospace, Menlo, Consolas.
- Sizes: 11 (caption), 12 (secondary), 13 (body, list rows), 15 (section title), 20 (page title). Line-height 1.35. No text above 20px anywhere except the Welcome hero (24).
- Spacing scale: 4, 8, 12, 16, 24, 32. Row height 36 (list), 44 (settings rows). Window padding 16.
- Radius: 6 (controls), 8 (cards, rows), 12 (window).
- Colours (light / dark): bg window rgba(246,246,246,.86) / rgba(30,30,30,.86) over vibrancy; surface #fff / #262626; hairline rgba(0,0,0,.08) / rgba(255,255,255,.1); text #1d1d1f / #f5f5f7; secondary #6e6e73 / #98989d; accent: system blue #0a66ff / #3b82f6 for selection and primary buttons; amber #e0a21b only for the star and the icon; danger #d93025.
- Shadows: none inside windows; the popup window itself has the system shadow.
- Motion: 120 ms ease-out for hover/selection, 160 ms for window content fade-in; respect prefers-reduced-motion.

## Components
- Filter bar: 44px, 15px text, no border, magnifier icon left, placeholder "Search history".
- List row: 36px, 13px, icon 20px in a 24px slot, one-line preview, right side: number in secondary colour; on hover a 18px empty circle; ticked: filled accent circle with white order number. Highlighted row: accent at 12% alpha, no border.
- Group header: 11px uppercase secondary, 8px top padding.
- Preview pane: 12px mono, 1.5 line-height, max 55% height; Information rows 13px, label secondary, value primary, hairline between.
- Footer: 44px, hairline top; left: separator chip (12px) and status; right: primary button "Paste" (accent, white text, 13px, ⏎ glyph) and secondary "Actions ⌘K".
- Buttons: 28px high, radius 6, 13px; primary accent, secondary surface with hairline, plain (link-style, no border/background, accent text, underline on hover).
- Permission recheck row (Welcome/Settings card, History/Favorites banner): the action buttons in one wrapping flex row (gap 8px), a secondary-colour note line below for the standing hint and the transient status ("Still not granted", the reset hint).
- Toggles: macOS-style switch 26x16. Inputs: 28px, radius 6, hairline, focus ring accent 2px.
- Cards (Welcome permissions, Settings groups): surface, radius 8, hairline, 12px padding, no shadow.
- Nav (Settings): 180px column, 13px items, selected = accent 12% pill.
- Welcome: 24px hero title, 13px body, max 440px text width, progress dots 6px, footer buttons right.
- Empty states: centered icon 32px secondary, one line 13px, one hint 12px.
- Locked/alert panels: card with danger-tinted icon, title 15px, text 13px, buttons.

## Rules
- One accent. No gradients, no emoji, no drop shadows on elements.
- Every window must look right at its minimum size with no horizontal scroll.
- Windows/Linux: replace vibrancy with solid bg (#f6f6f6 / #1e1e1e); nothing else changes.
