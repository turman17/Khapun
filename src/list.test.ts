import { expect, test } from "bun:test";
import type { Entry } from "./ipc";
import { circled, matchesFavorite, parseSeparator, preview } from "./list";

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
