import { expect, test } from "bun:test";
import { SEPARATORS } from "./ipc";

test("separator list matches the Rust enum", () => {
  expect([...SEPARATORS]).toEqual(["newline", "blankLine", "space", "none"]);
});
