import { describe, expect, it } from "vitest";
import { applyProgress, bannerVisible, type UpdateStatus } from "./updates";

const info = { version: "1.1.0", currentVersion: "1.0.0", notes: null, date: null, manualReason: null };

describe("update progress", () => {
  it("tracks download then install", () => {
    let s: UpdateStatus = { kind: "available" };
    s = applyProgress(s, { kind: "started", total: 100 });
    s = applyProgress(s, { kind: "chunk", downloaded: 40 });
    expect(s).toEqual({ kind: "downloading", downloaded: 40, total: 100 });
    expect(applyProgress(s, { kind: "installing" })).toEqual({ kind: "installing" });
  });
});

describe("update banner", () => {
  const base = { status: { kind: "available" } as UpdateStatus, info, skipped: null, dialogOpen: false };
  it("shows a found update", () => expect(bannerVisible(base)).toBe(true));
  it("hides a skipped version", () => expect(bannerVisible({ ...base, skipped: "1.1.0" })).toBe(false));
  it("shows a newer version than the skipped one", () => expect(bannerVisible({ ...base, skipped: "1.0.5" })).toBe(true));
  it("hides while the dialog is open", () => expect(bannerVisible({ ...base, dialogOpen: true })).toBe(false));
  it("hides without an update", () => expect(bannerVisible({ ...base, info: null, status: { kind: "current" } })).toBe(false));
  it("stays during a download even if skipped", () =>
    expect(bannerVisible({ ...base, skipped: "1.1.0", status: { kind: "downloading", downloaded: 1, total: null } })).toBe(true));
});
