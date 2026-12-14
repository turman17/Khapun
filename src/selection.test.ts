import { test, expect } from "bun:test";
import { Selection, type Clock, type SelectionState } from "./selection";

class FakeClock implements Clock {
  t = 0;
  private nextId = 1;
  private timers = new Map<number, { at: number; fn: () => void }>();
  now(): number {
    return this.t;
  }
  setTimeout(fn: () => void, ms: number): unknown {
    const id = this.nextId++;
    this.timers.set(id, { at: this.t + ms, fn });
    return id;
  }
  clearTimeout(handle: unknown): void {
    this.timers.delete(handle as number);
  }
  advance(ms: number): void {
    this.t += ms;
    for (const [id, timer] of [...this.timers].sort((a, b) => a[1].at - b[1].at)) {
      if (timer.at <= this.t && this.timers.has(id)) {
        this.timers.delete(id);
        timer.fn();
      }
    }
  }
  pending(): number {
    return this.timers.size;
  }
}

const ids = (n: number): number[] => Array.from({ length: n }, (_, i) => 100 + i);

function setup(n = 40, opts?: { idleMs?: number }) {
  const clock = new FakeClock();
  const changes: SelectionState[] = [];
  const sel = new Selection(clock, (s) => changes.push(s), opts);
  sel.setVisible(ids(n));
  changes.length = 0;
  return { clock, changes, sel };
}

type Key = { code: string; key: string; shiftKey: boolean; metaKey: boolean; ctrlKey: boolean };
const k = (code: string, mods: Partial<Key> = {}): Key => ({
  code,
  key: mods.key ?? code,
  shiftKey: false,
  metaKey: false,
  ctrlKey: false,
  ...mods,
});
const shiftDown = (sel: Selection) => sel.keyDown(k("ShiftLeft", { key: "Shift", shiftKey: true }));
const shiftUp = (sel: Selection) => sel.keyUp(k("ShiftLeft", { key: "Shift" }));
const sdigit = (sel: Selection, d: string) => sel.keyDown(k(`Digit${d}`, { key: "!", shiftKey: true }));
const typeShift = (sel: Selection, digits: string) => {
  shiftDown(sel);
  for (const d of digits) sdigit(sel, d);
  shiftUp(sel);
};

// Rule 1: physical key matching
test("digit matched by code, key ignored (Shift+1 gives '!')", () => {
  const { sel } = setup();
  typeShift(sel, "1");
  expect(sel.orderedSelectedIds()).toEqual([100]);
});

test("numpad digits work", () => {
  const { sel } = setup();
  shiftDown(sel);
  expect(sel.keyDown(k("Numpad3", { key: "3", shiftKey: true }))).toBe(true);
  shiftUp(sel);
  expect(sel.orderedSelectedIds()).toEqual([102]);
});

test("non-digit codes with shift are not treated as digits", () => {
  const { sel } = setup();
  shiftDown(sel);
  expect(sel.keyDown(k("KeyB", { key: "B", shiftKey: true }))).toBe(false);
  expect(sel.state().pendingDigits).toBe("");
});

// Rule 2: multi-digit numbers
test("Shift+4,0 commits 40 on release", () => {
  const { sel } = setup(40);
  shiftDown(sel);
  sdigit(sel, "4");
  sdigit(sel, "0");
  expect(sel.state().pendingDigits).toBe("40");
  expect(sel.orderedSelectedIds()).toEqual([]);
  shiftUp(sel);
  expect(sel.orderedSelectedIds()).toEqual([139]);
  expect(sel.state().pendingDigits).toBe("");
  expect(sel.state().shiftHeld).toBe(false);
});

test("Shift+1,2 commits 12", () => {
  const { sel } = setup(40);
  typeShift(sel, "12");
  expect(sel.orderedSelectedIds()).toEqual([111]);
});

test("Shift+5,3 with 40 entries commits 5 then 3", () => {
  const { sel } = setup(40);
  shiftDown(sel);
  sdigit(sel, "5");
  sdigit(sel, "3");
  expect(sel.orderedSelectedIds()).toEqual([104]);
  expect(sel.state().pendingDigits).toBe("3");
  shiftUp(sel);
  expect(sel.orderedSelectedIds()).toEqual([104, 102]);
});

test("idle timer commits pending number", () => {
  const { sel, clock } = setup(40);
  shiftDown(sel);
  sdigit(sel, "7");
  clock.advance(399);
  expect(sel.orderedSelectedIds()).toEqual([]);
  clock.advance(1);
  expect(sel.orderedSelectedIds()).toEqual([106]);
  expect(sel.state().pendingDigits).toBe("");
  expect(sel.state().shiftHeld).toBe(true);
});

test("idle timer restarts on each digit", () => {
  const { sel, clock } = setup(40);
  shiftDown(sel);
  sdigit(sel, "1");
  clock.advance(300);
  sdigit(sel, "5");
  clock.advance(300);
  expect(sel.state().pendingDigits).toBe("15");
  clock.advance(100);
  expect(sel.orderedSelectedIds()).toEqual([114]);
});

test("custom idleMs is respected", () => {
  const { sel, clock } = setup(40, { idleMs: 100 });
  shiftDown(sel);
  sdigit(sel, "2");
  clock.advance(100);
  expect(sel.orderedSelectedIds()).toEqual([101]);
});

test("Shift release cancels the idle timer", () => {
  const { sel, clock } = setup(40);
  typeShift(sel, "2");
  expect(clock.pending()).toBe(0);
});

test("digits after idle commit start a new number", () => {
  const { sel, clock } = setup(40);
  shiftDown(sel);
  sdigit(sel, "1");
  clock.advance(400);
  sdigit(sel, "2");
  shiftUp(sel);
  expect(sel.orderedSelectedIds()).toEqual([100, 101]);
});

test("leading 0 is ignored when fewer than 10 entries", () => {
  const { sel } = setup(9);
  shiftDown(sel);
  sdigit(sel, "0");
  expect(sel.state().pendingDigits).toBe("");
  shiftUp(sel);
  expect(sel.orderedSelectedIds()).toEqual([]);
});

test("Shift+0 alone selects entry 10 when there are at least 10 entries", () => {
  const { sel } = setup(12);
  typeShift(sel, "0");
  expect(sel.orderedSelectedIds()).toEqual([109]);
});

// Rule 3: toggling, range, highlight
test("committing a selected entry deselects it", () => {
  const { sel } = setup();
  typeShift(sel, "1");
  typeShift(sel, "2");
  typeShift(sel, "1");
  expect(sel.orderedSelectedIds()).toEqual([101]);
});

test("selection keeps the order of selection", () => {
  const { sel } = setup();
  typeShift(sel, "3");
  typeShift(sel, "1");
  typeShift(sel, "2");
  expect(sel.orderedSelectedIds()).toEqual([102, 100, 101]);
  expect(sel.selectionBadge(102)).toBe(1);
  expect(sel.selectionBadge(101)).toBe(3);
  expect(sel.selectionBadge(105)).toBeNull();
});

test("out-of-range numbers are ignored", () => {
  const { sel } = setup(3);
  typeShift(sel, "5");
  expect(sel.orderedSelectedIds()).toEqual([]);
});

test("commit moves the highlight to the entry", () => {
  const { sel } = setup();
  typeShift(sel, "7");
  expect(sel.state().highlighted).toBe(106);
});

// Rule 4: digits without shift
test("digit without Shift is not handled and changes nothing", () => {
  const { sel, changes } = setup();
  expect(sel.keyDown(k("Digit1", { key: "1" }))).toBe(false);
  expect(sel.orderedSelectedIds()).toEqual([]);
  expect(changes.length).toBe(0);
});

test("Shift+digit is handled", () => {
  const { sel } = setup();
  shiftDown(sel);
  expect(sdigit(sel, "1")).toBe(true);
});

// Rule 5: mouse
test("click toggles and highlights", () => {
  const { sel } = setup();
  sel.click(105);
  expect(sel.orderedSelectedIds()).toEqual([105]);
  expect(sel.state().highlighted).toBe(105);
  sel.click(105);
  expect(sel.orderedSelectedIds()).toEqual([]);
});

test("highlight moves the highlight without ticking", () => {
  const { sel, changes } = setup();
  sel.click(101);
  sel.highlight(105);
  expect(sel.state().highlighted).toBe(105);
  expect(sel.orderedSelectedIds()).toEqual([101]);
  sel.highlight(105);
  expect(sel.orderedSelectedIds()).toEqual([101]);
  expect(changes.at(-1)?.highlighted).toBe(105);
});

test("highlight ignores ids that are not visible", () => {
  const { sel, changes } = setup(5);
  sel.highlight(999);
  expect(sel.state().highlighted).toBe(100);
  expect(changes).toHaveLength(0);
});

test("shiftClick ranges from a plain-click highlight", () => {
  const { sel } = setup();
  sel.highlight(102);
  sel.shiftClick(104);
  expect(sel.orderedSelectedIds()).toEqual([102, 103, 104]);
});

test("shiftClick selects range from highlight in visual order", () => {
  const { sel } = setup();
  sel.click(105);
  sel.shiftClick(102);
  expect(sel.orderedSelectedIds()).toEqual([105, 102, 103, 104]);
  expect(sel.state().highlighted).toBe(102);
});

test("shiftClick on an id that is not visible does nothing", () => {
  const clock = new FakeClock();
  const s2 = new Selection(clock, () => {});
  s2.shiftClick(1);
  expect(s2.orderedSelectedIds()).toEqual([]);
  s2.setVisible([1, 2, 3, 4]);
  s2.click(2);
  s2.shiftClick(9);
  expect(s2.orderedSelectedIds()).toEqual([2]);
  s2.shiftClick(4);
  expect(s2.orderedSelectedIds()).toEqual([2, 3, 4]);
});

test("shiftClick anchors on the default highlight (first entry)", () => {
  const clock = new FakeClock();
  const s = new Selection(clock, () => {});
  s.setVisible([1, 2, 3]);
  s.shiftClick(3);
  expect(s.orderedSelectedIds()).toEqual([1, 2, 3]);
});

// Rule 6: selectAll / clear
test("selectAll keeps existing order then appends the rest in visual order", () => {
  const { sel } = setup(4);
  sel.click(102);
  sel.selectAll();
  expect(sel.orderedSelectedIds()).toEqual([102, 100, 101, 103]);
});

test("clear empties selection and pending digits", () => {
  const { sel } = setup();
  sel.click(101);
  shiftDown(sel);
  sdigit(sel, "3");
  sel.clear();
  expect(sel.state().selected).toEqual([]);
  expect(sel.state().pendingDigits).toBe("");
  shiftUp(sel);
  expect(sel.orderedSelectedIds()).toEqual([]);
});

// Rule 7: keyboard shortcuts
test("Cmd+A and Ctrl+A select all", () => {
  const a = setup(3);
  expect(a.sel.keyDown(k("KeyA", { key: "a", metaKey: true }))).toBe(true);
  expect(a.sel.orderedSelectedIds()).toEqual([100, 101, 102]);
  const b = setup(2);
  expect(b.sel.keyDown(k("KeyA", { key: "a", ctrlKey: true }))).toBe(true);
  expect(b.sel.orderedSelectedIds()).toEqual([100, 101]);
});

test("plain A is not handled", () => {
  const { sel } = setup(3);
  expect(sel.keyDown(k("KeyA", { key: "a" }))).toBe(false);
  expect(sel.orderedSelectedIds()).toEqual([]);
});

test("Escape clears selection first, then is passed through", () => {
  const { sel } = setup();
  sel.click(100);
  expect(sel.keyDown(k("Escape", { key: "Escape" }))).toBe(true);
  expect(sel.orderedSelectedIds()).toEqual([]);
  expect(sel.keyDown(k("Escape", { key: "Escape" }))).toBe(false);
});

test("Escape clears pending digits", () => {
  const { sel } = setup();
  shiftDown(sel);
  sdigit(sel, "4");
  expect(sel.keyDown(k("Escape", { key: "Escape", shiftKey: true }))).toBe(true);
  expect(sel.state().pendingDigits).toBe("");
});

test("ArrowDown/ArrowUp move the highlight and clamp at the ends", () => {
  const { sel } = setup(3);
  expect(sel.keyDown(k("ArrowDown", { key: "ArrowDown" }))).toBe(true);
  expect(sel.state().highlighted).toBe(101);
  sel.moveHighlight(1);
  sel.moveHighlight(1);
  expect(sel.state().highlighted).toBe(102);
  expect(sel.keyDown(k("ArrowUp", { key: "ArrowUp" }))).toBe(true);
  expect(sel.state().highlighted).toBe(101);
  sel.moveHighlight(-1);
  sel.moveHighlight(-1);
  expect(sel.state().highlighted).toBe(100);
});

test("Enter is not handled", () => {
  const { sel } = setup();
  sel.click(100);
  expect(sel.keyDown(k("Enter", { key: "Enter" }))).toBe(false);
  expect(sel.orderedSelectedIds()).toEqual([100]);
});

// Rule 8: onChange
test("onChange fires on changes including idle commit", () => {
  const { sel, clock, changes } = setup();
  sel.click(100);
  expect(changes.at(-1)?.selected).toEqual([100]);
  shiftDown(sel);
  sdigit(sel, "2");
  expect(changes.at(-1)?.pendingDigits).toBe("2");
  const before = changes.length;
  clock.advance(400);
  expect(changes.length).toBe(before + 1);
  expect(changes.at(-1)?.selected).toEqual([100, 101]);
  expect(changes.at(-1)?.pendingDigits).toBe("");
});

// Rule 9: shift release / reset
test("Shift release with nothing pending only clears shiftHeld", () => {
  const { sel } = setup();
  shiftDown(sel);
  expect(sel.state().shiftHeld).toBe(true);
  shiftUp(sel);
  expect(sel.state().shiftHeld).toBe(false);
  expect(sel.orderedSelectedIds()).toEqual([]);
});

test("ShiftRight release also commits", () => {
  const { sel } = setup();
  shiftDown(sel);
  sdigit(sel, "9");
  sel.keyUp(k("ShiftRight", { key: "Shift" }));
  expect(sel.orderedSelectedIds()).toEqual([108]);
});

test("reset clears shift and pending without committing", () => {
  const { sel, clock } = setup();
  shiftDown(sel);
  sdigit(sel, "4");
  sel.reset();
  expect(sel.state().shiftHeld).toBe(false);
  expect(sel.state().pendingDigits).toBe("");
  clock.advance(1000);
  expect(sel.orderedSelectedIds()).toEqual([]);
});

// setVisible / numbering under filter
test("setVisible drops hidden selections, keeps order, and renumbers", () => {
  const { sel } = setup(5);
  sel.click(103);
  sel.click(100);
  sel.click(102);
  sel.setVisible([102, 103, 104]);
  expect(sel.orderedSelectedIds()).toEqual([103, 102]);
  expect(sel.displayNumber(104)).toBe(3);
  expect(sel.displayNumber(100)).toBeNull();
  expect(sel.state().highlighted).toBe(102);
});

test("numbering follows the filtered list", () => {
  const { sel } = setup(5);
  sel.setVisible([103, 104]);
  typeShift(sel, "2");
  expect(sel.orderedSelectedIds()).toEqual([104]);
});

test("setVisible falls back highlight to first, or null when empty", () => {
  const { sel } = setup(5);
  sel.click(104);
  sel.setVisible([101, 102]);
  expect(sel.state().highlighted).toBe(101);
  sel.setVisible([]);
  expect(sel.state().highlighted).toBeNull();
});
