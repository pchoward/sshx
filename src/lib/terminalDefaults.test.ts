import { beforeEach, describe, expect, it } from "vitest";
import { cleanDefaults, factoryDefaults, fontStack, readTerminalDefaults, storeTerminalDefaults, withDefaults } from "./terminalDefaults";
import { newSession } from "./tree";

beforeEach(() => localStorage.clear());

describe("terminal defaults", () => {
  it("falls back to factory defaults for missing or bad values", () => {
    expect(readTerminalDefaults()).toEqual(factoryDefaults);
    expect(cleanDefaults({ fontSize: 400, scrollback: -5, cursorStyle: "triangle", bell: 3, cursorBlink: "yes" }))
      .toEqual({ ...factoryDefaults, fontSize: 48, scrollback: 0 });
    localStorage.setItem("sshx.terminalDefaults", "{not json");
    expect(readTerminalDefaults()).toEqual(factoryDefaults);
  });
  it("new sessions start from the stored defaults", () => {
    storeTerminalDefaults({ ...factoryDefaults, fontFamily: "Fira Code, monospace", fontSize: 16, cursorStyle: "bar" });
    const t = newSession().terminal;
    expect(t).toMatchObject({ fontFamily: "Fira Code, monospace", fontSize: 16, cursorStyle: "bar", backspace: "del", answerback: "" });
  });
  it("applying defaults keeps per-device settings", () => {
    const t = { ...newSession().terminal, backspace: "bs" as const, answerback: "vt100", fontSize: 9 };
    const r = withDefaults(t, { ...factoryDefaults, fontSize: 18 });
    expect(r).toMatchObject({ backspace: "bs", answerback: "vt100", fontSize: 18 });
  });
  it("builds a font stack from a name", () => {
    expect(fontStack("JetBrains Mono")).toBe('"JetBrains Mono", monospace');
    expect(fontStack("Consolas")).toBe("Consolas, monospace");
    expect(fontStack("Menlo, monospace")).toBe("Menlo, monospace");
    expect(fontStack("  ")).toBe(factoryDefaults.fontFamily);
  });
});
