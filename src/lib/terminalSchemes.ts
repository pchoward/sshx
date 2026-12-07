import type { ITheme } from "@xterm/xterm";

const ansi = [
  "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
  "brightBlack", "brightRed", "brightGreen", "brightYellow", "brightBlue", "brightMagenta", "brightCyan", "brightWhite",
] as const;
const colors = ["background", "foreground", "cursor", "cursorAccent", "selectionBackground", "selectionForeground", ...ansi] as const;

export interface TerminalScheme {
  name: string;
  theme: ITheme;
}

const record = (value: unknown): Record<string, unknown> | undefined =>
  value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : undefined;
const hex = (value: unknown): string | undefined =>
  typeof value === "string" && /^#(?:[a-f\d]{3}|[a-f\d]{6})$/i.test(value) ? value : undefined;

function windowsScheme(value: unknown, fallback: string): TerminalScheme | undefined {
  const scheme = record(value);
  if (!scheme) return;
  const theme: ITheme = {};
  for (const key of colors) {
    const color = hex(scheme[key]);
    if (color) theme[key] = color;
  }
  for (const [from, to] of [
    ["purple", "magenta"], ["brightPurple", "brightMagenta"], ["cursorColor", "cursor"],
  ] as const) {
    const color = hex(scheme[from]);
    if (color) theme[to] = color;
  }
  if (!theme.background || !theme.foreground) return;
  return { name: typeof scheme.name === "string" && scheme.name.trim() ? scheme.name.trim() : fallback, theme };
}

function parseWindows(input: string, fallback: string): TerminalScheme[] {
  // Windows Terminal settings permit comments and trailing commas. Keep quoted
  // strings intact when removing either, including URLs and escaped quotes.
  const stringsOrComments = /"(?:\\[\s\S]|[^"\\])*"|\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g;
  const uncommented = input.replace(stringsOrComments, (token) => token.startsWith('"') ? token : " ");
  const stringsOrTrailing = /"(?:\\[\s\S]|[^"\\])*"|,(?=\s*[}\]])/g;
  const value: unknown = JSON.parse(uncommented.replace(stringsOrTrailing, (token) => token === "," ? "" : token));
  const embedded = record(value)?.schemes;
  const candidates: unknown[] = Array.isArray(value) ? value : Array.isArray(embedded) ? embedded : [value];
  return candidates.flatMap((entry) => {
    const result = windowsScheme(entry, fallback);
    return result ? [result] : [];
  });
}

function plistDict(dict: Element): Map<string, Element> {
  const result = new Map<string, Element>();
  const children = Array.from(dict.children);
  for (let index = 0; index + 1 < children.length; index += 2) {
    const key = children[index];
    if (key.tagName === "key") result.set(key.textContent ?? "", children[index + 1]);
  }
  return result;
}

function itermColor(element: Element | undefined): string | undefined {
  if (element?.tagName !== "dict") return;
  const channels = plistDict(element);
  const rgb = ["Red Component", "Green Component", "Blue Component"].map((key) => {
    const channel = channels.get(key)?.textContent?.trim();
    return channel ? Number(channel) : NaN;
  });
  if (rgb.some((value) => !Number.isFinite(value) || value < 0 || value > 1)) return;
  return "#" + rgb.map((value) => Math.round(value * 255).toString(16).padStart(2, "0")).join("");
}

function parseIterm(input: string, name: string): TerminalScheme[] {
  const root = new DOMParser().parseFromString(input, "application/xml");
  const dict = root.documentElement.tagName === "plist" ? root.documentElement.firstElementChild : null;
  if (root.querySelector("parsererror") || dict?.tagName !== "dict") {
    throw new Error("Invalid iTerm2 color preset");
  }
  const values = plistDict(dict);
  const mapping = [
    ["Background Color", "background"], ["Foreground Color", "foreground"],
    ["Cursor Color", "cursor"], ["Cursor Text Color", "cursorAccent"],
    ["Selection Color", "selectionBackground"], ["Selected Text Color", "selectionForeground"],
  ] as const;
  const theme: ITheme = {};
  for (const [from, to] of mapping) {
    const color = itermColor(values.get(from));
    if (color) theme[to] = color;
  }
  ansi.forEach((key, index) => {
    const color = itermColor(values.get(`Ansi ${index} Color`));
    if (color) theme[key] = color;
  });
  return theme.background && theme.foreground ? [{ name, theme }] : [];
}

export function parseTerminalSchemes(input: string, filename: string): TerminalScheme[] {
  const text = input.replace(/^\uFEFF/, "").trim();
  const name = filename.replace(/\.[^.]+$/, "") || "Imported scheme";
  let schemes: TerminalScheme[];
  if (text.startsWith("<") || filename.toLowerCase().endsWith(".itermcolors")) {
    schemes = parseIterm(text, name);
  } else {
    try {
      schemes = parseWindows(text, name);
    } catch {
      throw new Error("Invalid Windows Terminal scheme JSON");
    }
  }
  if (!schemes.length) throw new Error("No schemes with valid foreground and background colors were found");
  return schemes;
}

const preferenceKey = "sshx.terminalScheme";

export function readTerminalScheme(): TerminalScheme | null {
  try {
    const stored = record(JSON.parse(localStorage.getItem(preferenceKey) ?? "null"));
    return windowsScheme({ ...record(stored?.theme), name: stored?.name }, "Imported scheme") ?? null;
  } catch {
    return null;
  }
}

export function storeTerminalScheme(scheme: TerminalScheme | null) {
  if (scheme) localStorage.setItem(preferenceKey, JSON.stringify(scheme));
  else localStorage.removeItem(preferenceKey);
}
