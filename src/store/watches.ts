// Remote files open in an external editor (uploaded when saved there), and
// the editor command setting (empty = the system's default app).

import { create } from "zustand";
import { backend } from "../api/backend";
import type { WatchView } from "../api/types";

const KEY = "sshx.externalEditor";
/** Command line for external editing, `{file}` = the local copy; null = default app. */
export const externalCommand = (): string | null => localStorage.getItem(KEY)?.trim() || null;
export const setExternalCommand = (c: string) => (c.trim() ? localStorage.setItem(KEY, c.trim()) : localStorage.removeItem(KEY));

interface WatchStore {
  list: WatchView[];
  init(): void;
  refresh(): Promise<void>;
  open(connId: string, path: string): Promise<string | null>;
  stop(id: string): void;
  resolve(id: string, overwrite: boolean): void;
}

let started = false;

export const useWatches = create<WatchStore>((set, get) => ({
  list: [],
  init() {
    if (started) return;
    started = true;
    backend().then((b) => b.onWatchesChanged(() => get().refresh()));
    get().refresh();
  },
  async refresh() {
    set({ list: await (await backend()).editWatchList() });
  },
  /** Returns the error message, or null. */
  async open(connId, path) {
    try {
      await (await backend()).editExternal(connId, path, externalCommand());
      return null;
    } catch (e) {
      return (e as { message?: string })?.message ?? String(e);
    } finally {
      get().refresh();
    }
  },
  stop(id) {
    backend()
      .then((b) => b.editWatchStop(id))
      .then(() => get().refresh());
  },
  resolve(id, overwrite) {
    backend()
      .then((b) => b.editWatchResolve(id, overwrite))
      .then(() => get().refresh());
  },
}));
