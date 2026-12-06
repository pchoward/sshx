// chmod dialog logic: each permission bit is on, off or mixed (when the
// selected files differ). Mixed bits are left as they are on each file.

import type { ModeChange } from "../api/types";

export type Tri = "on" | "off" | "mixed";

/** Bits in dialog order: special, then owner / group / others × r w x. */
export const BITS = [0o4000, 0o2000, 0o1000, 0o400, 0o200, 0o100, 0o40, 0o20, 0o10, 0o4, 0o2, 0o1];

export function bitStates(modes: number[]): Map<number, Tri> {
  const out = new Map<number, Tri>();
  for (const b of BITS) {
    const n = modes.filter((m) => m & b).length;
    out.set(b, n === 0 ? "off" : n === modes.length ? "on" : "mixed");
  }
  return out;
}

export function toChange(states: Map<number, Tri>): ModeChange {
  let set = 0;
  let clear = 0;
  for (const [b, s] of states) {
    if (s === "on") set |= b;
    else if (s === "off") clear |= b;
  }
  return { set, clear };
}

/** Octal text for the states, or null when some bit is mixed. */
export function octalOf(states: Map<number, Tri>): string | null {
  if ([...states.values()].includes("mixed")) return null;
  const { set } = toChange(states);
  return (set > 0o777 ? set.toString(8).padStart(4, "0") : set.toString(8).padStart(3, "0"));
}

/** Parse "644" / "0755" / "4755" into states, or null if not octal. */
export function parseOctal(text: string): Map<number, Tri> | null {
  const t = text.trim();
  if (!/^[0-7]{3,4}$/.test(t)) return null;
  const m = parseInt(t, 8);
  return new Map(BITS.map((b) => [b, m & b ? "on" : "off"]));
}

/** `rwxr-xr-x` with s/t; `?` for mixed bits. */
export function symbolic(states: Map<number, Tri>): string {
  const g = (b: number) => states.get(b)!;
  const ch = (b: number, c: string) => (g(b) === "mixed" ? "?" : g(b) === "on" ? c : "-");
  const x = (b: number, special: number, on: string, off: string) => {
    const xs = g(b);
    const ss = g(special);
    if (xs === "mixed" || ss === "mixed") return "?";
    if (ss === "on") return xs === "on" ? on : off;
    return xs === "on" ? "x" : "-";
  };
  return (
    ch(0o400, "r") + ch(0o200, "w") + x(0o100, 0o4000, "s", "S") +
    ch(0o40, "r") + ch(0o20, "w") + x(0o10, 0o2000, "s", "S") +
    ch(0o4, "r") + ch(0o2, "w") + x(0o1, 0o1000, "t", "T")
  );
}
