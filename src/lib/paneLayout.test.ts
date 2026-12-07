import { describe, expect, it } from "vitest";
import { createSplit, focusPane, splitRatio } from "./paneLayout";

describe("split pane layout", () => {
  it("keeps pane positions when focus moves between visible tabs", () => {
    const split = createSplit(null, "sideBySide", "a", "b");
    expect(focusPane(split, "a", "b")).toBe(split);
    expect(focusPane(split, "b", "a")).toBe(split);
  });

  it("replaces the focused pane when opening a different tab", () => {
    const split = createSplit(null, "sideBySide", "a", "b");
    expect(focusPane(split, "a", "c")).toEqual({ ...split, first: "c" });
    expect(focusPane(split, "b", "c")).toEqual({ ...split, second: "c" });
  });

  it("rotates an existing split without swapping panes", () => {
    const split = createSplit(null, "sideBySide", "a", "b");
    expect(createSplit(split, "stacked", "b", "a")).toEqual({ ...split, direction: "stacked" });
    expect(splitRatio(0.1)).toBe(0.2);
    expect(splitRatio(0.9)).toBe(0.8);
  });
});
