// Pure multi-select state machine for the History/Favorites lists. No DOM, no Tauri.

export type Separator = "newline" | "blankLine" | "space" | "none"; // mirror of src/ipc.ts

export interface SelectionState {
  visibleIds: readonly number[];
  selected: readonly number[];
  highlighted: number | null;
  pendingDigits: string;
  shiftHeld: boolean;
}

export interface Clock {
  now(): number;
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

export interface KeyEventLike {
  code: string;
  key: string;
  shiftKey: boolean;
  metaKey: boolean;
  ctrlKey: boolean;
}

const DIGIT_CODE = /^(?:Digit|Numpad)([0-9])$/;
const isShiftCode = (code: string): boolean => code === "ShiftLeft" || code === "ShiftRight";

export class Selection {
  private visibleIds: number[] = [];
  private selected: number[] = [];
  private highlighted: number | null = null;
  private pendingDigits = "";
  private shiftHeld = false;
  private timer: unknown = null;
  private readonly idleMs: number;

  constructor(
    private readonly clock: Clock,
    private readonly onChange: (s: SelectionState) => void,
    opts?: { idleMs?: number },
  ) {
    this.idleMs = opts?.idleMs ?? 400;
  }

  state(): SelectionState {
    return {
      visibleIds: [...this.visibleIds],
      selected: [...this.selected],
      highlighted: this.highlighted,
      pendingDigits: this.pendingDigits,
      shiftHeld: this.shiftHeld,
    };
  }

  orderedSelectedIds(): number[] {
    return [...this.selected];
  }

  displayNumber(id: number): number | null {
    const i = this.visibleIds.indexOf(id);
    return i < 0 ? null : i + 1;
  }

  selectionBadge(id: number): number | null {
    const i = this.selected.indexOf(id);
    return i < 0 ? null : i + 1;
  }

  setVisible(ids: number[]): void {
    this.visibleIds = [...ids];
    const visible = new Set(ids);
    this.selected = this.selected.filter((id) => visible.has(id));
    if (this.highlighted === null || !visible.has(this.highlighted)) {
      this.highlighted = ids[0] ?? null;
    }
    this.emit();
  }

  keyDown(e: KeyEventLike): boolean {
    if (isShiftCode(e.code)) {
      if (!this.shiftHeld) {
        this.shiftHeld = true;
        this.emit();
      }
      return false;
    }
    const digit = DIGIT_CODE.exec(e.code)?.[1];
    if (digit !== undefined) {
      if (!e.shiftKey || e.metaKey || e.ctrlKey) return false;
      this.shiftHeld = true;
      this.typeDigit(digit);
      this.emit();
      return true;
    }
    if (e.code === "KeyA" && (e.metaKey || e.ctrlKey)) {
      this.selectAll();
      return true;
    }
    if (e.code === "Escape") {
      if (this.selected.length === 0 && this.pendingDigits === "") return false;
      this.clear();
      return true;
    }
    if (e.code === "ArrowDown" || e.code === "ArrowUp") {
      this.moveHighlight(e.code === "ArrowDown" ? 1 : -1);
      return true;
    }
    return false;
  }

  keyUp(e: KeyEventLike): void {
    if (!isShiftCode(e.code)) return;
    this.shiftHeld = false;
    this.commitPending();
    this.emit();
  }

  /** Window blur: forget Shift and pending digits without committing. */
  reset(): void {
    this.cancelTimer();
    this.shiftHeld = false;
    this.pendingDigits = "";
    this.emit();
  }

  /** Plain click: move the highlight without touching the ticked set. */
  highlight(id: number): void {
    if (!this.visibleIds.includes(id)) return;
    this.highlighted = id;
    this.emit();
  }

  /** Tick-circle click or Cmd/Ctrl+click: toggle the tick and highlight. */
  click(id: number): void {
    if (!this.visibleIds.includes(id)) return;
    this.toggle(id);
    this.highlighted = id;
    this.emit();
  }

  shiftClick(id: number): void {
    const to = this.visibleIds.indexOf(id);
    if (to < 0) return;
    const anchor = this.highlighted ?? this.selected.at(-1) ?? id;
    const from = this.visibleIds.indexOf(anchor);
    const [lo, hi] = from < 0 ? [to, to] : [Math.min(from, to), Math.max(from, to)];
    this.appendUnselected(this.visibleIds.slice(lo, hi + 1));
    this.highlighted = id;
    this.emit();
  }

  selectAll(): void {
    this.appendUnselected(this.visibleIds);
    this.emit();
  }

  clear(): void {
    this.cancelTimer();
    this.selected = [];
    this.pendingDigits = "";
    this.emit();
  }

  moveHighlight(delta: 1 | -1): void {
    if (this.visibleIds.length === 0) return;
    const i = this.highlighted === null ? -1 : this.visibleIds.indexOf(this.highlighted);
    const next = i < 0 ? 0 : Math.min(Math.max(i + delta, 0), this.visibleIds.length - 1);
    this.highlighted = this.visibleIds[next] ?? null;
    this.emit();
  }

  private typeDigit(d: string): void {
    const max = this.visibleIds.length;
    // A lone "0" stands for entry 10, so it can't be extended into a larger number.
    if (this.pendingDigits !== "" && (this.pendingDigits === "0" || Number(this.pendingDigits + d) > max)) {
      this.commitPending();
    }
    if (this.pendingDigits === "" && d === "0" && max < 10) return;
    this.pendingDigits += d;
    this.cancelTimer();
    this.timer = this.clock.setTimeout(() => {
      this.timer = null;
      this.commitPending();
      this.emit();
    }, this.idleMs);
  }

  private commitPending(): void {
    this.cancelTimer();
    if (this.pendingDigits === "") return;
    const n = this.pendingDigits === "0" ? 10 : Number(this.pendingDigits);
    this.pendingDigits = "";
    const id = this.visibleIds[n - 1];
    if (n < 1 || id === undefined) return;
    this.toggle(id);
    this.highlighted = id;
  }

  private toggle(id: number): void {
    const i = this.selected.indexOf(id);
    if (i < 0) this.selected.push(id);
    else this.selected.splice(i, 1);
  }

  private appendUnselected(ids: readonly number[]): void {
    const have = new Set(this.selected);
    for (const id of ids) if (!have.has(id)) this.selected.push(id);
  }

  private cancelTimer(): void {
    if (this.timer !== null) {
      this.clock.clearTimeout(this.timer);
      this.timer = null;
    }
  }

  private emit(): void {
    this.onChange(this.state());
  }
}
