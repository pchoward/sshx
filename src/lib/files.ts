// Pure helpers for the file panes (no React, no backend): sorting,
// filtering, formatting and path handling for POSIX and Windows paths.

import type { FileEntry } from "../api/types";

export type SortKey = "name" | "size" | "mtime" | "permissions" | "owner" | "group";
export interface Sort {
  key: SortKey;
  asc: boolean;
}

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

export const isDirLike = (e: FileEntry) => e.kind === "dir" || (e.kind === "symlink" && e.targetIsDir);

/** Folders (and links to folders) first, then by key; ties by name. */
export function sortEntries(entries: FileEntry[], sort: Sort): FileEntry[] {
  const dir = sort.asc ? 1 : -1;
  const val = (e: FileEntry): string | number =>
    sort.key === "name" ? e.name
    : sort.key === "size" ? (isDirLike(e) ? -1 : e.size)
    : sort.key === "mtime" ? (e.mtime ?? 0)
    : sort.key === "permissions" ? (e.permissions ?? 0)
    : sort.key === "owner" ? (e.owner ?? "")
    : (e.group ?? "");
  return entries.slice().sort((a, b) => {
    const da = isDirLike(a), db = isDirLike(b);
    if (da !== db) return da ? -1 : 1;
    const va = val(a), vb = val(b);
    const c = typeof va === "number" && typeof vb === "number" ? va - vb : collator.compare(String(va), String(vb));
    return c !== 0 ? c * dir : collator.compare(a.name, b.name);
  });
}

/** Case-insensitive substring filter; `*` and `?` work as wildcards. */
export function filterEntries(entries: FileEntry[], filter: string, showHidden: boolean): FileEntry[] {
  const f = filter.trim();
  let match: (n: string) => boolean = () => true;
  if (f) {
    if (/[*?]/.test(f)) {
      const re = new RegExp("^" + f.replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*/g, ".*").replace(/\?/g, ".") + "$", "i");
      match = (n) => re.test(n);
    } else {
      const lf = f.toLowerCase();
      match = (n) => n.toLowerCase().includes(lf);
    }
  }
  return entries.filter((e) => (showHidden || !e.hidden) && match(e.name));
}

export function formatSize(n: number): string {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}

/** `rwxr-xr-x` incl. setuid/setgid/sticky. */
export function modeString(mode: number): string {
  const bits = "rwxrwxrwx";
  let s = "";
  for (let i = 0; i < 9; i++) s += mode & (1 << (8 - i)) ? bits[i] : "-";
  const special = (pos: number, flag: number, ch: string) => {
    if (!(mode & flag)) return;
    s = s.slice(0, pos) + (s[pos] === "x" ? ch : ch.toUpperCase()) + s.slice(pos + 1);
  };
  special(2, 0o4000, "s");
  special(5, 0o2000, "s");
  special(8, 0o1000, "t");
  return s;
}

export const octal = (mode: number) => (mode & 0o7777).toString(8).padStart(4, "0");

export function formatDate(secs: number | null, now = new Date()): string {
  if (secs === null) return "";
  const d = new Date(secs * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  const date = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  const time = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  return d.getFullYear() === now.getFullYear() || now.getTime() - d.getTime() < 180 * 86400e3 ? `${date} ${time}` : date;
}

// ---- paths. `sep` is "/" for remote and POSIX local, "\\" for Windows local.

export const isWinPath = (p: string) => /^[A-Za-z]:[\\/]|^\\\\/.test(p);

export function joinPath(dir: string, name: string, sep: string): string {
  return dir.endsWith(sep) || dir.endsWith("/") ? dir + name : dir + sep + name;
}

export function parentPath(path: string, sep: string): string | null {
  const t = path.length > 1 ? path.replace(/[\\/]+$/, "") : path;
  if (sep === "/") {
    if (t === "/" || t === "") return null;
    const i = t.lastIndexOf("/");
    return i <= 0 ? "/" : t.slice(0, i);
  }
  if (/^[A-Za-z]:$/.test(t) || /^[A-Za-z]:\\?$/.test(path)) return null;
  const i = Math.max(t.lastIndexOf("\\"), t.lastIndexOf("/"));
  if (i < 0) return null;
  const p = t.slice(0, i);
  return /^[A-Za-z]:$/.test(p) ? p + "\\" : p;
}

export interface Crumb {
  label: string;
  path: string;
}

/** Clickable path segments, root first. */
export function breadcrumbs(path: string, sep: string): Crumb[] {
  if (sep === "/") {
    const parts = path.split("/").filter(Boolean);
    const out: Crumb[] = [{ label: "/", path: "/" }];
    let acc = "";
    for (const p of parts) {
      acc += "/" + p;
      out.push({ label: p, path: acc });
    }
    return out;
  }
  const parts = path.split(/[\\/]/).filter(Boolean);
  if (!parts.length) return [];
  const out: Crumb[] = [{ label: parts[0], path: parts[0] + "\\" }];
  let acc = parts[0];
  for (const p of parts.slice(1)) {
    acc += "\\" + p;
    out.push({ label: p, path: acc });
  }
  return out;
}

export const baseName = (p: string) => p.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || p;

/** "New folder", "New folder (2)", … not clashing with `names`. */
export function uniqueName(base: string, names: Iterable<string>): string {
  const taken = new Set(names);
  if (!taken.has(base)) return base;
  for (let i = 2; ; i++) if (!taken.has(`${base} (${i})`)) return `${base} (${i})`;
}

/** A name the user typed for rename/new folder; null if acceptable. */
export function nameProblem(name: string, windows: boolean): string | null {
  const n = name.trim();
  if (!n) return "Enter a name";
  if (n === "." || n === "..") return "That name is reserved";
  if (n.includes("/")) return "A name can't contain /";
  if (windows && /[<>:"\\|?*]/.test(n)) return 'A name can\'t contain < > : " \\ | ? *';
  return null;
}

/** Shift-click range in the visible order, from the anchor to `to`. */
export function rangeSelect(order: string[], anchor: string | null, to: string): Set<string> {
  const b = order.indexOf(to);
  const a = anchor ? order.indexOf(anchor) : -1;
  if (a < 0 || b < 0) return new Set([to]);
  return new Set(order.slice(Math.min(a, b), Math.max(a, b) + 1));
}

export function formatEta(bytesLeft: number, bytesPerSec: number): string {
  if (bytesPerSec <= 0) return "";
  const s = Math.ceil(bytesLeft / bytesPerSec);
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s`;
  return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
}
