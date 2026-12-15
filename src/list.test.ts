import { expect, test } from "bun:test";
import type { Entry, PermissionStatus } from "./ipc";
import {
  ACCESSIBILITY_HINT,
  circled,
  clipboardStatus,
  copiedLabel,
  dayLabel,
  fileKindLabel,
  footerStatus,
  groupByDay,
  imageLabel,
  joinTexts,
  kindActions,
  kindIcon,
  linkHost,
  matchesFavorite,
  multiPreviewLine,
  parseSeparator,
  preview,
  showAccessibilityBanner,
  textStats,
} from "./list";

const entry = (over: Partial<Entry>): Entry => ({
  id: 1,
  content: "",
  createdAt: "2026-01-01T00:00:00Z",
  lastUsedAt: "2026-01-01T00:00:00Z",
  isFavorite: true,
  label: null,
  position: 0,
  isSecret: false,
  sourceApp: null,
  kind: "text",
  mediaUrl: null,
  width: null,
  height: null,
  ...over,
});

test("preview collapses whitespace and trims", () => {
  expect(preview("  a\n\n\tb   c  ")).toBe("a b c");
});

test("preview cuts long text with an ellipsis", () => {
  const p = preview("x".repeat(500), 10);
  expect(p).toBe("xxxxxxxxxx…");
});

test("circled numbers cover 1..50, then fall back to parentheses", () => {
  expect(circled(1)).toBe("①");
  expect(circled(3)).toBe("③");
  expect(circled(20)).toBe("⑳");
  expect(circled(21)).toBe("㉑");
  expect(circled(35)).toBe("㉟");
  expect(circled(36)).toBe("㊱");
  expect(circled(50)).toBe("㊿");
  expect(circled(51)).toBe("(51)");
});

test("parseSeparator falls back to newline for unknown values", () => {
  expect(parseSeparator("blankLine")).toBe("blankLine");
  expect(parseSeparator("none")).toBe("none");
  expect(parseSeparator(null)).toBe("newline");
  expect(parseSeparator("tab")).toBe("newline");
});

test("favorites search matches label and non-secret content, case-insensitive", () => {
  const plain = entry({ content: "Hello World", label: "greeting" });
  const secret = entry({ content: "", label: "Bank PIN", isSecret: true });
  expect(matchesFavorite(plain, "")).toBe(true);
  expect(matchesFavorite(plain, "world")).toBe(true);
  expect(matchesFavorite(plain, "GREET")).toBe(true);
  expect(matchesFavorite(plain, "nope")).toBe(false);
  expect(matchesFavorite(secret, "bank")).toBe(true);
  expect(matchesFavorite(secret, "1234")).toBe(false);
});

test("favorites search never matches secret content even if present", () => {
  const leaked = entry({ content: "hunter2", label: "pw", isSecret: true });
  expect(matchesFavorite(leaked, "hunter")).toBe(false);
});

test("favorites search matches image entries by label only", () => {
  const image = entry({ kind: "image", content: "", label: "Screenshot 2026-12-14 22:30" });
  expect(matchesFavorite(image, "screenshot")).toBe(true);
  expect(matchesFavorite(image, "nope")).toBe(false);
});

test("kindIcon: secret and (outside Favorites) starred entries override the kind icon", () => {
  const link = entry({ kind: "link", isSecret: false, isFavorite: false });
  expect(kindIcon(link, false)).toBe("link");
  expect(kindIcon(entry({ kind: "file", isFavorite: false }), false)).toBe("file");
  expect(kindIcon(entry({ kind: "image", isFavorite: false }), false)).toBe("image");
  expect(kindIcon(entry({ kind: "text", isSecret: true, isFavorite: false }), false)).toBe("lock");
  expect(kindIcon(entry({ kind: "link", isFavorite: true }), false)).toBe("star");
  // Inside Favorites the kind icon wins even though every row there is a favorite.
  expect(kindIcon(entry({ kind: "link", isFavorite: true }), true)).toBe("link");
});

test("imageLabel prefers the entry's label, else falls back to its pixel size", () => {
  expect(imageLabel(entry({ kind: "image", label: "Screenshot 2026-12-14 22:30" }))).toBe("Screenshot 2026-12-14 22:30");
  expect(imageLabel(entry({ kind: "image", label: null, width: 1280, height: 720 }))).toBe("Image 1280×720");
  expect(imageLabel(entry({ kind: "image", label: null, width: null, height: null }))).toBe("Image");
});

test("fileKindLabel reads the kind from the first path's extension, case-insensitively", () => {
  expect(fileKindLabel("/Users/dev/Downloads/report.pdf")).toBe("PDF");
  expect(fileKindLabel("/Users/dev/Movies/clip.MOV")).toBe("Video");
  expect(fileKindLabel("/Users/dev/Documents/notes.docx")).toBe("Document");
  expect(fileKindLabel("/Users/dev/bin/khapun")).toBe("File");
  expect(fileKindLabel("")).toBe("File");
  // Multi-file selections: the first line decides.
  expect(fileKindLabel("/a/video.mp4\n/b/other.txt")).toBe("Video");
});

test("linkHost extracts the host, or null if it doesn't parse as a URL", () => {
  expect(linkHost("https://github.com/turman17/khapun")).toBe("github.com");
  expect(linkHost("not a url")).toBeNull();
});

test("multiPreviewLine shows images as a bracketed placeholder between text lines", () => {
  expect(multiPreviewLine(entry({ kind: "text", content: "hello" }))).toBe("hello");
  expect(multiPreviewLine(entry({ kind: "text", content: "secret", isSecret: true }))).toBe("••••••");
  expect(multiPreviewLine(entry({ kind: "image", label: "Image 1280×720" }))).toBe("[Image 1280×720]");
});

test("kindActions: Open for links only, Reveal for files and images only", () => {
  expect(kindActions(entry({ kind: "text" })).map((i) => ("label" in i ? i.label : i.kind))).toEqual([]);
  const linkLabels = kindActions(entry({ kind: "link" })).map((i) => ("label" in i ? i.label : i.kind));
  expect(linkLabels).toEqual(["Open"]);
  const fileLabels = kindActions(entry({ kind: "file" })).map((i) => ("label" in i ? i.label : i.kind));
  expect(fileLabels.length).toBe(1);
  expect(fileLabels).not.toContain("Open");
  const imageLabels = kindActions(entry({ kind: "image" })).map((i) => ("label" in i ? i.label : i.kind));
  expect(imageLabels.length).toBe(1);
});

// Local-time dates so the day maths holds in any time zone. 14 Dec 2026 is a Monday.
const NOW = new Date(2026, 11, 14, 15, 55, 23);
const at = (y: number, m: number, d: number, h = 12, min = 0, s = 0): string => new Date(y, m, d, h, min, s).toISOString();

test("dayLabel: today, yesterday, weekday within a week, then a date", () => {
  expect(dayLabel(new Date(2026, 11, 14, 0, 0, 1), NOW)).toBe("Today");
  expect(dayLabel(new Date(2026, 11, 13, 23, 59), NOW)).toBe("Yesterday");
  expect(dayLabel(new Date(2026, 11, 12), NOW)).toBe("Saturday");
  expect(dayLabel(new Date(2026, 11, 8), NOW)).toBe("Tuesday");
  expect(dayLabel(new Date(2026, 11, 7), NOW)).toBe("7 Dec");
  expect(dayLabel(new Date(2025, 11, 31), NOW)).toBe("31 Dec 2025");
});

test("copiedLabel prefixes the day and pads the time", () => {
  expect(copiedLabel(at(2026, 11, 14, 15, 55, 23), NOW)).toBe("Today at 15:55:23");
  expect(copiedLabel(at(2026, 11, 13, 9, 5, 7), NOW)).toBe("Yesterday at 09:05:07");
});

test("groupByDay keeps order and starts a group at each new day", () => {
  const list = [
    entry({ id: 5, lastUsedAt: at(2026, 11, 14, 15) }),
    entry({ id: 4, lastUsedAt: at(2026, 11, 14, 8) }),
    entry({ id: 3, lastUsedAt: at(2026, 11, 13, 22) }),
    entry({ id: 2, lastUsedAt: at(2026, 11, 10) }),
    entry({ id: 1, lastUsedAt: at(2026, 10, 2) }),
  ];
  const groups = groupByDay(list, NOW);
  expect(groups.map((g) => g.title)).toEqual(["Today", "Yesterday", "Thursday", "2 Nov"]);
  expect(groups.map((g) => g.entries.map((e) => e.id))).toEqual([[5, 4], [3], [2], [1]]);
  expect(groupByDay([], NOW)).toEqual([]);
});

test("textStats counts code points and whitespace-separated words", () => {
  expect(textStats("")).toEqual({ characters: 0, words: 0 });
  expect(textStats("  hello   world\n")).toEqual({ characters: 16, words: 2 });
  expect(textStats("Хапун хапає")).toEqual({ characters: 11, words: 2 });
  expect(textStats("a😀b")).toEqual({ characters: 3, words: 1 });
});

test("joinTexts joins in order with the chosen separator", () => {
  expect(joinTexts(["b", "a", "c"], "newline")).toBe("b\na\nc");
  expect(joinTexts(["b", "a"], "blankLine")).toBe("b\n\na");
  expect(joinTexts(["b", "a"], "space")).toBe("b a");
  expect(joinTexts(["b", "a"], "none")).toBe("ba");
  expect(textStats(joinTexts(["one two", "three"], "newline"))).toEqual({ characters: 13, words: 3 });
});

test("clipboardStatus names the count and the paste shortcut", () => {
  expect(clipboardStatus(0, true)).toBe("Nothing selected");
  expect(clipboardStatus(1, true)).toBe("1 entry on clipboard · ⌘V anywhere");
  expect(clipboardStatus(3, false)).toBe("3 entries on clipboard · Ctrl+V anywhere");
});

test("clipboardStatus switches to the in-order paste hint when images are ticked", () => {
  expect(clipboardStatus(3, true, 1)).toBe("3 entries, 1 image · Enter pastes in order");
  expect(clipboardStatus(4, true, 2)).toBe("4 entries, 2 images · Enter pastes in order");
  expect(clipboardStatus(1, false, 1)).toBe("1 entry, 1 image · Enter pastes in order");
});

const permission = (over: Partial<PermissionStatus>): PermissionStatus => ({
  kind: "accessibility",
  state: "granted",
  detail: "",
  ...over,
});

test("showAccessibilityBanner: macOS only, and only while Accessibility is not granted", () => {
  const denied = [permission({ state: "notGranted" }), permission({ kind: "keychain", state: "granted" })];
  const granted = [permission({ state: "granted" }), permission({ kind: "keychain", state: "notGranted" })];
  expect(showAccessibilityBanner(true, denied)).toBe(true);
  expect(showAccessibilityBanner(false, denied)).toBe(false);
  expect(showAccessibilityBanner(true, granted)).toBe(false);
  expect(showAccessibilityBanner(true, [])).toBe(false);
});

test("footerStatus: the Accessibility hint overrides the clipboard status while the banner is shown", () => {
  expect(footerStatus(0, true, 0, true)).toBe(ACCESSIBILITY_HINT);
  expect(footerStatus(2, true, 0, true)).toBe(ACCESSIBILITY_HINT);
  expect(footerStatus(0, true, 0, false)).toBe(clipboardStatus(0, true, 0));
  expect(footerStatus(2, true, 1, false)).toBe(clipboardStatus(2, true, 1));
});
