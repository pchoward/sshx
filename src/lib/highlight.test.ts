import { describe, expect, it } from "vitest";
import { DEFAULT_HIGHLIGHTS, compileRules, findMatches, patternProblem, snippetData } from "./highlight";

describe("highlight", () => {
  const rules = compileRules(DEFAULT_HIGHLIGHTS);

  it("finds default matches, case-insensitive, whole words only", () => {
    const m = findMatches("ERROR: disk failed; warning: errorless", rules);
    expect(m.map((x) => [x.start, x.end, x.color])).toEqual([
      [0, 5, "#e5534b"],
      [12, 18, "#e5534b"],
      [20, 27, "#d29922"],
    ]);
  });

  it("skips disabled rules and earlier rules win overlaps", () => {
    const r = compileRules([
      { id: "1", pattern: "abc", color: "red", caseSensitive: true, enabled: true },
      { id: "2", pattern: "bcd", color: "blue", caseSensitive: true, enabled: true },
      { id: "3", pattern: "x", color: "green", caseSensitive: true, enabled: false },
      { id: "4", pattern: "(", color: "green", caseSensitive: true, enabled: true },
    ]);
    expect(findMatches("abcd x ABC", r)).toEqual([{ start: 0, end: 3, color: "red" }]);
  });

  it("explains bad patterns", () => {
    expect(patternProblem("(")).toBeTruthy();
    expect(patternProblem("a*")).toMatch(/empty/);
    expect(patternProblem("")).toMatch(/Enter/);
    expect(patternProblem("err")).toBeNull();
  });

  it("caps matches per line", () => {
    const r = compileRules([{ id: "1", pattern: "a", color: "red", caseSensitive: true, enabled: true }]);
    expect(findMatches("a".repeat(500), r).length).toBe(50);
  });

  it("snippet text: newlines become Enter", () => {
    expect(snippetData({ text: "ls -l", enter: true })).toBe("ls -l\r");
    expect(snippetData({ text: "a\nb\r\nc", enter: false })).toBe("a\rb\rc");
    expect(snippetData({ text: "x\n", enter: true })).toBe("x\r");
  });
});
