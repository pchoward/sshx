// Pure operations on the session tree (no React, unit-tested).

import type { Folder, SessionConfig, TreeNode, Uuid } from "../api/types";

export const uuid = (): Uuid =>
  typeof crypto !== "undefined" && "randomUUID" in crypto
    ? crypto.randomUUID()
    : "xxxxxxxx-xxxx-4xxx-8xxx-xxxxxxxxxxxx".replace(/x/g, () => ((Math.random() * 16) | 0).toString(16));

export function newSession(partial: Partial<SessionConfig> = {}): SessionConfig {
  return {
    type: "session",
    id: uuid(),
    name: "",
    host: "",
    port: 22,
    username: "",
    auth: { agent: true, keyPath: null, password: true, keyboardInteractive: true },
    legacyAlgorithms: false,
    keepaliveSecs: 30,
    jumpSession: null,
    proxy: null,
    autoReconnect: true,
    forwards: [],
    snippets: [],
    terminal: {
      fontFamily: "Cascadia Mono, Consolas, Menlo, DejaVu Sans Mono, monospace",
      fontSize: 14,
      scrollback: 10000,
      cursorStyle: "block",
      cursorBlink: true,
      backspace: "del",
      bell: "visual",
      answerback: "",
      copyOnSelect: false,
      rightClickPaste: false,
    },
    logging: { enabled: false, pathTemplate: "%S_%Y%M%D_%h%m%s.log", timestamps: false },
    ...partial,
  };
}

export function newFolder(name = "New folder"): Folder {
  return { type: "folder", id: uuid(), name, expanded: true, children: [] };
}

export function findNode(nodes: TreeNode[], id: Uuid): TreeNode | null {
  for (const n of nodes) {
    if (n.id === id) return n;
    if (n.type === "folder") {
      const f = findNode(n.children, id);
      if (f) return f;
    }
  }
  return null;
}

/** Parent folder id of a node (null = root), or undefined if not found. */
export function parentOf(nodes: TreeNode[], id: Uuid, parent: Uuid | null = null): Uuid | null | undefined {
  for (const n of nodes) {
    if (n.id === id) return parent;
    if (n.type === "folder") {
      const p = parentOf(n.children, id, n.id);
      if (p !== undefined) return p;
    }
  }
  return undefined;
}

export function mapTree(nodes: TreeNode[], f: (n: TreeNode) => TreeNode): TreeNode[] {
  return nodes.map((n) => {
    const m = f(n);
    return m.type === "folder" ? { ...m, children: mapTree(m.children, f) } : m;
  });
}

export function updateNode(nodes: TreeNode[], id: Uuid, patch: (n: TreeNode) => TreeNode): TreeNode[] {
  return mapTree(nodes, (n) => (n.id === id ? patch(n) : n));
}

export function removeNodes(nodes: TreeNode[], ids: Set<Uuid>): TreeNode[] {
  return nodes
    .filter((n) => !ids.has(n.id))
    .map((n) => (n.type === "folder" ? { ...n, children: removeNodes(n.children, ids) } : n));
}

/** Insert into folder `parentId` (null = root) at `index` (clamped; -1 = end). */
export function insertNode(nodes: TreeNode[], parentId: Uuid | null, index: number, node: TreeNode): TreeNode[] {
  const put = (list: TreeNode[]) => {
    const copy = list.slice();
    const i = index < 0 || index > copy.length ? copy.length : index;
    copy.splice(i, 0, node);
    return copy;
  };
  if (parentId === null) return put(nodes);
  return mapTree(nodes, (n) => (n.id === parentId && n.type === "folder" ? { ...n, children: put(n.children) } : n));
}

export function isDescendant(nodes: TreeNode[], ancestorId: Uuid, id: Uuid): boolean {
  const a = findNode(nodes, ancestorId);
  return !!a && a.type === "folder" && findNode(a.children, id) !== null;
}

export type DropPosition = "before" | "after" | "inside";

/** Move `id` relative to `targetId`. Returns the tree unchanged for invalid moves. */
export function moveNode(nodes: TreeNode[], id: Uuid, targetId: Uuid, pos: DropPosition): TreeNode[] {
  if (id === targetId || isDescendant(nodes, id, targetId)) return nodes;
  const node = findNode(nodes, id);
  const target = findNode(nodes, targetId);
  if (!node || !target) return nodes;
  if (pos === "inside" && target.type !== "folder") return nodes;
  const without = removeNodes(nodes, new Set([id]));
  if (pos === "inside") return insertNode(without, targetId, -1, node);
  const parent = parentOf(without, targetId) ?? null;
  const siblings = parent === null ? without : (findNode(without, parent) as Folder).children;
  const idx = siblings.findIndex((n) => n.id === targetId);
  return insertNode(without, parent, pos === "before" ? idx : idx + 1, node);
}

/** Sessions in the given selection; a selected folder contributes all its sessions. */
export function collectSessions(nodes: TreeNode[], ids: Set<Uuid>): SessionConfig[] {
  const out: SessionConfig[] = [];
  const seen = new Set<Uuid>();
  const walk = (list: TreeNode[], inSelected: boolean) => {
    for (const n of list) {
      const sel = inSelected || ids.has(n.id);
      if (n.type === "session") {
        if (sel && !seen.has(n.id)) {
          seen.add(n.id);
          out.push(n);
        }
      } else walk(n.children, sel);
    }
  };
  walk(nodes, false);
  return out;
}

/** Case-insensitive search over name, host and user; returns matching sessions with their folder path. */
export function searchSessions(nodes: TreeNode[], query: string): { session: SessionConfig; path: string[] }[] {
  const q = query.trim().toLowerCase();
  const out: { session: SessionConfig; path: string[] }[] = [];
  const walk = (list: TreeNode[], path: string[]) => {
    for (const n of list) {
      if (n.type === "folder") walk(n.children, [...path, n.name]);
      else if (!q || [n.name, n.host, n.username, `${n.username}@${n.host}`].some((s) => s.toLowerCase().includes(q)))
        out.push({ session: n, path });
    }
  };
  walk(nodes, []);
  return out;
}

/** Rows in display order, skipping children of collapsed folders. */
export function visibleRows(nodes: TreeNode[], depth = 0): { node: TreeNode; depth: number }[] {
  return nodes.flatMap((n) => [
    { node: n, depth },
    ...(n.type === "folder" && n.expanded ? visibleRows(n.children, depth + 1) : []),
  ]);
}

/** Deep copy with fresh ids (for "Duplicate"). */
export function cloneWithNewIds(n: TreeNode): TreeNode {
  if (n.type === "session") return { ...structuredClone(n), id: uuid(), name: n.name + " (copy)" };
  return { ...n, id: uuid(), name: n.name + " (copy)", children: n.children.map(cloneWithNewIds) };
}

/** Parse quick-connect input: `user@host:port`, `host:port`, `[v6]:port`. */
export function parseTarget(input: string, defaultUser = "", defaultPort = 22) {
  let s = input.trim();
  let username = defaultUser;
  const at = s.lastIndexOf("@");
  if (at > 0) {
    username = s.slice(0, at);
    s = s.slice(at + 1);
  }
  let host = s;
  let port = defaultPort;
  const v6 = s.match(/^\[([^\]]+)\](?::(\d+))?$/);
  if (v6) {
    host = v6[1];
    if (v6[2]) port = Number(v6[2]);
  } else if ((s.match(/:/g) ?? []).length === 1) {
    const [h, p] = s.split(":");
    host = h;
    if (/^\d+$/.test(p)) port = Number(p);
  }
  return { host, port, username };
}
