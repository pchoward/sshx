import { describe, expect, it } from "vitest";
import type { QueueItem } from "../api/types";
import { itemsFor, nextConflict, remaining } from "./queue";

let n = 0;
const item = (p: Partial<QueueItem>): QueueItem => ({
  id: ++n,
  batch: "b",
  target: { sessionId: null, host: "h", port: 22, username: "u" },
  direction: "upload",
  src: "/l/f",
  dst: "/r/f",
  isDir: false,
  size: 100,
  mtime: null,
  perms: null,
  state: "queued",
  doneBytes: 0,
  error: null,
  attempts: 0,
  started: false,
  choice: null,
  parent: null,
  writtenTo: null,
  existing: null,
  ...p,
});

describe("queue views", () => {
  const items = [
    item({ state: "running", doneBytes: 40 }),
    item({ state: "queued" }),
    item({ state: "paused" }),
    item({ state: "conflict", id: 50 }),
    item({ state: "failed" }),
    item({ state: "done" }),
    item({ state: "skipped" }),
    item({ state: "done", isDir: true }),
    item({ state: "queued", isDir: true, size: 0 }),
  ];

  it("splits items over the tabs and hides finished folders", () => {
    expect(itemsFor(items, "queued").map((i) => i.state)).toEqual(["running", "queued", "paused", "conflict", "queued"]);
    expect(itemsFor(items, "failed")).toHaveLength(1);
    expect(itemsFor(items, "done").map((i) => i.state)).toEqual(["done", "skipped"]);
  });

  it("counts what is left, using live progress when there is some", () => {
    expect(remaining(items, new Map())).toEqual({ files: 4, bytes: 60 + 300 });
    expect(remaining(items, new Map([[items[0].id, { doneBytes: 90 }]]))).toEqual({ files: 4, bytes: 10 + 300 });
  });

  it("asks about conflicts in order, skipping deferred ones", () => {
    const c2 = item({ state: "conflict", id: 60 });
    expect(nextConflict([...items, c2], new Set())?.id).toBe(50);
    expect(nextConflict([...items, c2], new Set([50]))?.id).toBe(60);
    expect(nextConflict(items, new Set([50]))).toBeNull();
  });
});
