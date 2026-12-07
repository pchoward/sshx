import { describe, expect, it } from "vitest";
import { builtinSchemes } from "./builtinSchemes";

const keys = ["background", "foreground", "cursor",
  "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
  "brightBlack", "brightRed", "brightGreen", "brightYellow", "brightBlue", "brightMagenta", "brightCyan", "brightWhite"] as const;

// WCAG relative luminance / contrast ratio.
const lum = (hex: string) => {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a: string, b: string) => {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
};

describe("built-in schemes", () => {
  it("has unique names", () => {
    expect(new Set(builtinSchemes.map((s) => s.name)).size).toBe(builtinSchemes.length);
    expect(builtinSchemes.length).toBeGreaterThanOrEqual(15);
  });
  it.each(builtinSchemes.map((s) => [s.name, s] as const))("%s has every colour as #rrggbb", (_n, s) => {
    for (const k of keys) expect(s.theme[k], k).toMatch(/^#[0-9a-f]{6}$/);
  });
  it.each(builtinSchemes.map((s) => [s.name, s] as const))("%s has readable text", (_n, s) => {
    expect(contrast(s.theme.foreground!, s.theme.background!)).toBeGreaterThan(4);
  });
});
