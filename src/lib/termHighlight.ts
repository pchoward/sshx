// Applies highlight rules to an xterm as decorations (colours only; the text
// and what was received are unchanged). Scans each line once when the
// cursor has moved past it, plus the cursor line on every write.
// Lines in the alternate screen (vim, top, less) are left alone.

import type { IDecoration, IMarker, Terminal } from "@xterm/xterm";
import { findMatches, type CompiledRule } from "./highlight";

const MAX_DECORATIONS = 4000;
const RESCAN_LINES = 1000;

export class Highlighter {
  private rules: CompiledRule[] = [];
  private decos: IDecoration[] = [];
  private cursorDecos: IDecoration[] = [];
  private scanFrom: IMarker | null = null;
  private pending = 0;
  private sub: { dispose(): void };

  constructor(private t: Terminal) {
    this.sub = t.onWriteParsed(() => this.schedule());
  }

  setRules(rules: CompiledRule[]) {
    this.rules = rules;
    this.clear();
    const b = this.t.buffer.active;
    if (b.type === "normal") this.scan(Math.max(0, b.baseY + b.cursorY - RESCAN_LINES));
  }

  dispose() {
    this.sub.dispose();
    cancelAnimationFrame(this.pending);
    this.clear();
  }

  private clear() {
    for (const d of [...this.decos, ...this.cursorDecos]) d.dispose();
    this.decos = [];
    this.cursorDecos = [];
    this.scanFrom?.dispose();
    this.scanFrom = null;
  }

  private schedule() {
    if (this.pending || !this.rules.length) return;
    this.pending = requestAnimationFrame(() => {
      this.pending = 0;
      const b = this.t.buffer.active;
      if (b.type !== "normal") return;
      const from = this.scanFrom && this.scanFrom.line >= 0 ? this.scanFrom.line : Math.max(0, b.baseY + b.cursorY - this.t.rows);
      this.scan(from);
    });
  }

  /** Decorate finished lines from `from` up to the cursor; redo the cursor line. */
  private scan(from: number) {
    const b = this.t.buffer.active;
    const cursor = b.baseY + b.cursorY;
    for (const d of this.cursorDecos) d.dispose();
    this.cursorDecos = [];
    for (let y = from; y < cursor; y++) this.decos.push(...this.line(y, cursor));
    this.cursorDecos = this.line(cursor, cursor);
    this.scanFrom?.dispose();
    this.scanFrom = this.t.registerMarker(0) ?? null;
    // Oldest first out when there are too many.
    if (this.decos.length > MAX_DECORATIONS) for (const d of this.decos.splice(0, this.decos.length - MAX_DECORATIONS)) d.dispose();
  }

  private line(y: number, cursor: number): IDecoration[] {
    const line = this.t.buffer.active.getLine(y);
    if (!line) return [];
    // Text with the column of each character (wide characters take 2 cells).
    let text = "";
    const col: number[] = [];
    for (let x = 0; x < line.length; x++) {
      const cell = line.getCell(x);
      if (!cell || cell.getWidth() === 0) continue;
      const ch = cell.getChars() || " ";
      for (let i = 0; i < ch.length; i++) col.push(x);
      text += ch;
    }
    text = text.trimEnd();
    if (!text) return [];
    const out: IDecoration[] = [];
    for (const m of findMatches(text, this.rules)) {
      const marker = this.t.registerMarker(y - cursor);
      if (!marker) continue;
      const x = col[m.start];
      const end = (col[m.end - 1] ?? x) + (line.getCell(col[m.end - 1] ?? x)?.getWidth() ?? 1);
      const d = this.t.registerDecoration({ marker, x, width: Math.max(1, end - x), foregroundColor: m.color, layer: "top" });
      if (d) {
        d.onDispose(() => marker.dispose());
        out.push(d);
      } else marker.dispose();
    }
    return out;
  }
}
