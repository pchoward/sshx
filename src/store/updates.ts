// Update state: check at startup (unless turned off), banner + dialog.

import { create } from "zustand";
import { backend } from "../api/backend";
import type { UpdateInfo, UpdateProgress } from "../api/types";

const AUTO_KEY = "sshx.updateCheck";
const SKIP_KEY = "sshx.updateSkip";

export type UpdateStatus =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "current" }
  | { kind: "available" }
  | { kind: "downloading"; downloaded: number; total: number | null }
  | { kind: "installing" }
  | { kind: "error"; message: string };

interface UpdateStore {
  status: UpdateStatus;
  info: UpdateInfo | null;
  dialogOpen: boolean;
  /** Check automatically when the app starts. */
  auto: boolean;
  /** Version the user said "skip" to: no banner for it. */
  skipped: string | null;
  check: () => Promise<void>;
  install: () => Promise<void>;
  setAuto: (on: boolean) => void;
  skip: () => void;
  openDialog: (open: boolean) => void;
}

const errText = (e: unknown) => (typeof e === "string" ? e : e instanceof Error ? e.message : String(e));

export function applyProgress(status: UpdateStatus, p: UpdateProgress): UpdateStatus {
  switch (p.kind) {
    case "started":
      return { kind: "downloading", downloaded: 0, total: p.total };
    case "chunk":
      return { kind: "downloading", downloaded: p.downloaded, total: status.kind === "downloading" ? status.total : null };
    case "installing":
      return { kind: "installing" };
  }
}

export const useUpdates = create<UpdateStore>((set, get) => ({
  status: { kind: "idle" },
  info: null,
  dialogOpen: false,
  auto: localStorage.getItem(AUTO_KEY) !== "0",
  skipped: localStorage.getItem(SKIP_KEY),
  check: async () => {
    const busy = get().status.kind;
    if (busy === "checking" || busy === "downloading" || busy === "installing") return;
    set({ status: { kind: "checking" } });
    try {
      const info = await (await backend()).updateCheck();
      set({ info, status: info ? { kind: "available" } : { kind: "current" } });
    } catch (e) {
      set({ status: { kind: "error", message: errText(e) } });
    }
  },
  install: async () => {
    if (!get().info || get().info?.manualReason) return;
    set({ status: { kind: "downloading", downloaded: 0, total: null } });
    try {
      await (await backend()).updateInstall((p) => set({ status: applyProgress(get().status, p) }));
    } catch (e) {
      set({ status: { kind: "error", message: errText(e) } });
    }
  },
  setAuto: (on) => {
    localStorage.setItem(AUTO_KEY, on ? "1" : "0");
    set({ auto: on });
  },
  skip: () => {
    const v = get().info?.version;
    if (v) localStorage.setItem(SKIP_KEY, v);
    set({ skipped: v ?? null, dialogOpen: false });
  },
  openDialog: (open) => set({ dialogOpen: open }),
}));

/** Show the banner: an update the user hasn't skipped, or one in progress. */
export function bannerVisible(s: Pick<UpdateStore, "status" | "info" | "skipped" | "dialogOpen">): boolean {
  if (s.dialogOpen || !s.info) return false;
  if (s.status.kind === "downloading" || s.status.kind === "installing") return true;
  return s.status.kind === "available" && s.info.version !== s.skipped;
}
