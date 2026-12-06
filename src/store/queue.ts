// The transfer queue as the backend reports it: a snapshot on every change
// plus frequent progress for running items. Planning (expanding folders)
// happens here before items reach the queue.

import { create } from "zustand";
import { backend } from "../api/backend";
import type { ConflictChoice, Direction, ItemState, QueueItem, QueueLogLine, QueueSettings } from "../api/types";

export type QueueTab = "queued" | "failed" | "done" | "log" | "tunnels" | "editing";

/** A transfer being prepared (folders listed) before it is queued. */
export interface Preparing {
  id: string;
  label: string;
  error?: { message: string; detail: string };
}

interface QueueStore {
  items: QueueItem[];
  settings: QueueSettings | null;
  log: QueueLogLine[];
  /** Live bytes and speed of running items. */
  live: Map<number, { doneBytes: number; bps: number }>;
  totalBps: number;
  preparing: Preparing[];
  open: boolean;
  tab: QueueTab;
  /** Conflicts the user closed without answering ("later"). */
  deferred: Set<number>;

  init(): Promise<void>;
  refresh(): Promise<void>;
  setOpen(open: boolean): void;
  setTab(tab: QueueTab): void;
  /** Expand folders and queue everything (conflicts are asked per file). */
  add(connId: string, direction: Direction, sources: string[], destDir: string): Promise<void>;
  stopPreparing(id: string): void;
  dismissPreparing(id: string): void;
  pause(ids: number[]): void;
  resume(ids: number[]): void;
  cancel(ids: number[]): void;
  clear(states: ItemState[]): void;
  answer(id: number, choice: ConflictChoice, applyToAll: boolean): void;
  defer(id: number): void;
  setSettings(s: QueueSettings): void;
}

const errInfo = (e: unknown) =>
  typeof e === "object" && e && "message" in e
    ? { message: String((e as { message: unknown }).message), detail: String((e as { detail?: unknown }).detail ?? "") }
    : { message: String(e), detail: "" };

const uuid = () => crypto.randomUUID();

let inited = false;
let refreshing: Promise<void> | null = null;
let again = false;
/** Done count at the last refresh: file panes list again when it grows. */
let lastDone = -1;
const doneListeners = new Set<() => void>();

/** Called when transfers finished (so file panes can list again). */
export function onTransfersFinished(cb: () => void) {
  doneListeners.add(cb);
  return () => doneListeners.delete(cb);
}

export const useQueue = create<QueueStore>((set, get) => ({
  items: [],
  settings: null,
  log: [],
  live: new Map(),
  totalBps: 0,
  preparing: [],
  open: localStorage.getItem("sshx.queueOpen") === "1",
  tab: "queued",
  deferred: new Set(),

  async init() {
    if (inited) return;
    inited = true;
    const b = await backend();
    b.onQueueChanged(() => get().refresh());
    b.onQueueProgress((p) => {
      const live = new Map(p.items.map((i) => [i.id, { doneBytes: i.doneBytes, bps: i.bps }]));
      set({ live, totalBps: p.totalBps });
    });
    await get().refresh();
  },

  // Coalesce: at most one snapshot in flight, one more queued behind it.
  async refresh() {
    if (refreshing) {
      again = true;
      return refreshing;
    }
    refreshing = (async () => {
      do {
        again = false;
        const snap = await (await backend()).queueSnapshot();
        const running = new Set(snap.items.filter((i) => i.state === "running").map((i) => i.id));
        const live = new Map([...get().live].filter(([id]) => running.has(id)));
        const ids = new Set(snap.items.map((i) => i.id));
        const deferred = new Set([...get().deferred].filter((id) => ids.has(id)));
        set({ items: snap.items, settings: snap.settings, log: snap.log, live, deferred, totalBps: running.size ? get().totalBps : 0 });
        const done = snap.items.filter((i) => i.state === "done").length;
        if (done !== lastDone) {
          if (lastDone >= 0) doneListeners.forEach((cb) => cb());
          lastDone = done;
        }
      } while (again);
    })().finally(() => {
      refreshing = null;
    });
    return refreshing;
  },

  setOpen(open) {
    localStorage.setItem("sshx.queueOpen", open ? "1" : "0");
    set({ open });
  },
  setTab: (tab) => set({ tab }),

  async add(connId, direction, sources, destDir) {
    if (!sources.length) return;
    const id = uuid();
    const name = sources.length === 1 ? `"${sources[0].split(/[\\/]/).filter(Boolean).pop()}"` : `${sources.length} items`;
    const label = `${direction === "upload" ? "Upload" : "Download"} ${name} to ${destDir}`;
    set((s) => ({ preparing: [...s.preparing, { id, label }], open: true, tab: s.tab === "log" ? "queued" : s.tab }));
    localStorage.setItem("sshx.queueOpen", "1");
    const b = await backend();
    try {
      await b.transferPlan(connId, direction, sources, destDir, id);
      await b.queueAdd(id, null);
      set((s) => ({ preparing: s.preparing.filter((p) => p.id !== id) }));
    } catch (e) {
      const err = errInfo(e);
      set((s) => ({
        preparing:
          err.message === "Stopped"
            ? s.preparing.filter((p) => p.id !== id)
            : s.preparing.map((p) => (p.id === id ? { ...p, error: err } : p)),
      }));
    }
  },

  stopPreparing(id) {
    backend().then((b) => {
      b.opCancel(id);
      b.transferDiscard(id);
    });
    set((s) => ({ preparing: s.preparing.filter((p) => p.id !== id) }));
  },
  dismissPreparing: (id) => set((s) => ({ preparing: s.preparing.filter((p) => p.id !== id) })),

  pause: (ids) => void backend().then((b) => b.queuePause(ids)),
  resume: (ids) => void backend().then((b) => b.queueResume(ids)),
  cancel: (ids) => void backend().then((b) => b.queueCancel(ids)),
  clear: (states) => void backend().then((b) => b.queueClear(states)),
  answer(id, choice, applyToAll) {
    backend().then((b) => b.queueAnswer(id, choice, applyToAll));
    // Hide it right away; the snapshot confirms.
    set((s) => ({
      items: s.items.map((i) =>
        i.id === id || (applyToAll && i.state === "conflict" && i.batch === s.items.find((x) => x.id === id)?.batch)
          ? { ...i, state: "queued" as const, existing: null }
          : i,
      ),
    }));
  },
  defer: (id) => set((s) => ({ deferred: new Set([...s.deferred, id]) })),
  setSettings(settings) {
    set({ settings });
    backend().then((b) => b.queueSettings(settings));
  },
}));

// ---- derived views (pure, for components and tests)

export const QUEUED_STATES: ItemState[] = ["queued", "running", "paused", "conflict"];
export const FAILED_STATES: ItemState[] = ["failed"];
export const DONE_STATES: ItemState[] = ["done", "skipped"];

export function itemsFor(items: QueueItem[], tab: QueueTab): QueueItem[] {
  const states = tab === "queued" ? QUEUED_STATES : tab === "failed" ? FAILED_STATES : DONE_STATES;
  // Folders that already existed are "done" without doing anything: hide them.
  return items.filter((i) => states.includes(i.state) && !(i.isDir && i.state === "done"));
}

/** Bytes left and the files still to copy, over everything not finished. */
export function remaining(items: QueueItem[], live: Map<number, { doneBytes: number }>) {
  let bytes = 0;
  let files = 0;
  for (const i of items) {
    if (i.isDir || !QUEUED_STATES.includes(i.state)) continue;
    files++;
    bytes += Math.max(0, i.size - (live.get(i.id)?.doneBytes ?? i.doneBytes));
  }
  return { bytes, files };
}

/** The conflict to ask about now, if any. */
export function nextConflict(items: QueueItem[], deferred: Set<number>) {
  return items.find((i) => i.state === "conflict" && !deferred.has(i.id)) ?? null;
}
