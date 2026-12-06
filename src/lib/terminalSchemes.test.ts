import { describe, expect, it } from "vitest";
import { parseTerminalSchemes, readTerminalScheme, storeTerminalScheme } from "./terminalSchemes";

describe("terminal scheme import", () => {
  it("reads Windows Terminal settings JSONC and maps purple and cursor", () => {
    const source = `{
      // Custom schemes
      "schemes": [
        {"name":"https://example.test", "foreground":"#eee", "background":"#000",
         "purple":"#aa00aa", "brightPurple":"#f0f", "cursorColor":"#0f0",},
        {"name":"Second", "foreground":"#fff", "background":"#222",},
      ],
    }`;
    const schemes = parseTerminalSchemes(source, "settings.json");
    expect(schemes).toHaveLength(2);
    expect(schemes[0]).toEqual({
      name: "https://example.test",
      theme: { foreground: "#eee", background: "#000", magenta: "#aa00aa", brightMagenta: "#f0f", cursor: "#0f0" },
    });
  });

  it("reads iTerm plist RGB components and preserves selection colors", () => {
    const rgb = (r: number, g: number, b: number) => `<dict>
      <key>Red Component</key><real>${r}</real>
      <key>Green Component</key><real>${g}</real>
      <key>Blue Component</key><real>${b}</real>
    </dict>`;
    const text = `<plist version="1.0"><dict>
      <key>Foreground Color</key>${rgb(0.5, 1, 0)}
      <key>Background Color</key>${rgb(0, 0, 0)}
      <key>Selected Text Color</key>${rgb(1, 1, 1)}
      <key>Ansi 9 Color</key>${rgb(1, 0, 0)}
    </dict></plist>`;
    expect(parseTerminalSchemes(text, "Work.itermcolors")).toEqual([{
      name: "Work",
      theme: { foreground: "#80ff00", background: "#000000", selectionForeground: "#ffffff", brightRed: "#ff0000" },
    }]);
  });

  it("filters invalid colors and round trips the active preference", () => {
    expect(() => parseTerminalSchemes('{"background":"bad","foreground":"#eee"}', "scheme.json")).toThrow();
    const [scheme] = parseTerminalSchemes('{"background":"#000","foreground":"#eee","red":"bad"}', "scheme.json");
    storeTerminalScheme(scheme);
    expect(readTerminalScheme()).toEqual(scheme);
    storeTerminalScheme(null);
    expect(readTerminalScheme()).toBeNull();
  });
});
