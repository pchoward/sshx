// Terminal defaults from Appearance: new sessions and Quick connect start with
// them. Saved sessions keep their own settings unless the user applies the
// defaults to all of them. Stored with the UI preferences, not sessions.json.

import type { TerminalSettings } from "../api/types";

export const defaultKeys = ["fontFamily", "fontSize", "scrollback", "cursorStyle", "cursorBlink", "bell", "copyOnSelect", "rightClickPaste"] as const;
export type TerminalDefaults = Pick<TerminalSettings, (typeof defaultKeys)[number]>;

export const factoryDefaults: TerminalDefaults = {
  fontFamily: "Cascadia Mono, Consolas, Menlo, DejaVu Sans Mono, monospace",
  fontSize: 14,
  scrollback: 10000,
  cursorStyle: "block",
  cursorBlink: true,
  bell: "visual",
  copyOnSelect: false,
  rightClickPaste: false,
};

/** Common monospace fonts, offered as suggestions (any installed font works). */
export const fontSuggestions = [
  "Cascadia Mono", "Cascadia Code", "Consolas", "Lucida Console", "Courier New",
  "Menlo", "SF Mono", "Monaco", "DejaVu Sans Mono", "Ubuntu Mono", "Liberation Mono",
  "JetBrains Mono", "Fira Code", "Source Code Pro", "Hack", "IBM Plex Mono",
];

const KEY = "sshx.terminalDefaults";

/** Keep only valid values; anything else falls back to the factory default. */
export function cleanDefaults(value: unknown): TerminalDefaults {
  const v = value && typeof value === "object" ? (value as Record<string, unknown>) : {};
  const d = { ...factoryDefaults };
  if (typeof v.fontFamily === "string" && v.fontFamily.trim()) d.fontFamily = v.fontFamily.trim();
  if (typeof v.fontSize === "number" && Number.isFinite(v.fontSize)) d.fontSize = Math.min(48, Math.max(6, Math.round(v.fontSize)));
  if (typeof v.scrollback === "number" && Number.isFinite(v.scrollback)) d.scrollback = Math.min(1_000_000, Math.max(0, Math.round(v.scrollback)));
  if (v.cursorStyle === "block" || v.cursorStyle === "underline" || v.cursorStyle === "bar") d.cursorStyle = v.cursorStyle;
  if (v.bell === "none" || v.bell === "sound" || v.bell === "visual") d.bell = v.bell;
  for (const k of ["cursorBlink", "copyOnSelect", "rightClickPaste"] as const) if (typeof v[k] === "boolean") d[k] = v[k];
  return d;
}

export function readTerminalDefaults(): TerminalDefaults {
  try {
    return cleanDefaults(JSON.parse(localStorage.getItem(KEY) ?? "null"));
  } catch {
    return { ...factoryDefaults };
  }
}

export function storeTerminalDefaults(d: TerminalDefaults) {
  localStorage.setItem(KEY, JSON.stringify(cleanDefaults(d)));
}

/** The defaults' fields copied onto a session's settings (others unchanged). */
export function withDefaults(t: TerminalSettings, d: TerminalDefaults): TerminalSettings {
  return { ...t, ...cleanDefaults(d) };
}

/** Text for a font-family setting: quote names with spaces, add a fallback. */
export function fontStack(name: string): string {
  const n = name.trim();
  if (!n) return factoryDefaults.fontFamily;
  if (n.includes(",")) return n;
  return `${/\s/.test(n) ? `"${n}"` : n}, monospace`;
}
