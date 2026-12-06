import { describe, expect, it } from "vitest";
import type { FileEntry } from "../api/types";
import {
  breadcrumbs,
  filterEntries,
  formatEta,
  formatSize,
  joinPath,
  modeString,
  nameProblem,
  octal,
  parentPath,
  rangeSelect,
  sortEntries,
  uniqueName,
} from "./files";

const e = (name: string, over: Partial<FileEntry> = {}): FileEntry => ({
  name,
  path: "/x/" + name,
  kind: "file",
  size: 0,
  mtime: 0,
  permissions: 0o644,
  owner: "u",
  group: "g",
  linkTarget: null,
  targetIsDir: false,
  hidden: name.startsWith("."),
  ...over,
});

describe("sorting and filtering", () => {
  const list = [
    e("file10.txt", { size: 5 }),
    e("file2.txt", { size: 50 }),
    e("Zdir", { kind: "dir" }),
    e("adir", { kind: "dir" }),
    e("link", { kind: "symlink", targetIsDir: true }),
    e(".hidden", { size: 1 }),
  ];
  it("puts folders and folder links first, natural order", () => {
    expect(sortEntries(list, { key: "name", asc: true }).map((x) => x.name)).toEqual([
      "adir", "link", "Zdir", ".hidden", "file2.txt", "file10.txt",
    ]);
  });
  it("sorts by size descending, folders still first", () => {
    expect(sortEntries(list, { key: "size", asc: false }).map((x) => x.name).slice(3)).toEqual([
      "file2.txt", "file10.txt", ".hidden",
    ]);
  });
  it("filters hidden files and by substring or wildcard", () => {
    expect(filterEntries(list, "", false).map((x) => x.name)).not.toContain(".hidden");
    expect(filterEntries(list, "FILE1", true).map((x) => x.name)).toEqual(["file10.txt"]);
    expect(filterEntries(list, "*.txt", true).map((x) => x.name)).toEqual(["file10.txt", "file2.txt"]);
    expect(filterEntries(list, "file?.txt", true).map((x) => x.name)).toEqual(["file2.txt"]);
  });
});

describe("formatting", () => {
  it("sizes", () => {
    expect(formatSize(512)).toBe("512 B");
    expect(formatSize(1536)).toBe("1.5 KB");
    expect(formatSize(300 * 1024 * 1024)).toBe("300 MB");
  });
  it("modes", () => {
    expect(modeString(0o755)).toBe("rwxr-xr-x");
    expect(modeString(0o4755)).toBe("rwsr-xr-x");
    expect(modeString(0o1777)).toBe("rwxrwxrwt");
    expect(modeString(0o2640)).toBe("rw-r-S---");
    expect(octal(0o755)).toBe("0755");
  });
  it("eta", () => {
    expect(formatEta(1000, 100)).toBe("10s");
    expect(formatEta(100 * 125, 100)).toBe("2m 5s");
    expect(formatEta(1, 0)).toBe("");
  });
});

describe("paths", () => {
  it("posix", () => {
    expect(joinPath("/home/u", "a", "/")).toBe("/home/u/a");
    expect(joinPath("/", "a", "/")).toBe("/a");
    expect(parentPath("/home/u", "/")).toBe("/home");
    expect(parentPath("/home", "/")).toBe("/");
    expect(parentPath("/", "/")).toBeNull();
    expect(breadcrumbs("/srv/data", "/").map((c) => c.path)).toEqual(["/", "/srv", "/srv/data"]);
  });
  it("windows", () => {
    expect(joinPath("C:\\Users", "me", "\\")).toBe("C:\\Users\\me");
    expect(joinPath("C:\\", "x", "\\")).toBe("C:\\x");
    expect(parentPath("C:\\Users\\me", "\\")).toBe("C:\\Users");
    expect(parentPath("C:\\Users", "\\")).toBe("C:\\");
    expect(parentPath("C:\\", "\\")).toBeNull();
    expect(breadcrumbs("C:\\Users\\me", "\\")).toEqual([
      { label: "C:", path: "C:\\" },
      { label: "Users", path: "C:\\Users" },
      { label: "me", path: "C:\\Users\\me" },
    ]);
  });
  it("names", () => {
    expect(uniqueName("New folder", ["New folder", "New folder (2)"])).toBe("New folder (3)");
    expect(nameProblem("a/b", false)).toBeTruthy();
    expect(nameProblem("a:b", true)).toBeTruthy();
    expect(nameProblem("a:b", false)).toBeNull();
    expect(nameProblem("  ", false)).toBeTruthy();
  });
  it("range selection", () => {
    const order = ["a", "b", "c", "d"];
    expect([...rangeSelect(order, "d", "b")]).toEqual(["b", "c", "d"]);
    expect([...rangeSelect(order, null, "c")]).toEqual(["c"]);
  });
});
