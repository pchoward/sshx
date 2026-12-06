import { create } from "zustand";
import { backend } from "../api/backend";
import type {
  AppInfo,
  CmdError,
  ConnInfo,
  Direction,
  PlanSummary,
  Prompt,
  PromptAnswer,
  SessionConfig,
  SessionTree,
  TabEvent,
  TabKind,
  TabState,
  TerminalSettings,
  TransferProgress,
  TreeNode,
  Uuid,
} from "../api/types";
import {
  cloneWithNewIds,
  collectSessions,
  findNode,
  insertNode,
  moveNode,
  newFolder,
  newSession,
  parentOf,
  removeNodes,
  updateNode,
  uuid,
  type DropPosition,
} from "../lib/tree";

export interface Tab {
  id: string;
  kind: TabKind;
  title: string;
  sessionId?: Uuid;
  quick?: { host: string; port: number; username: string };
  /** Open on this live connection (first attempt only; Reconnect logs in again). */
  reuseConnId?: string;
  /** Terminal: cd here at start. File browser: first remote folder. */
  startDir?: string;
  terminal: TerminalSettings;
  state: TabState;
  info?: ConnInfo;
  error?: { message: string; detail: string };
  logPath: string | null;
  /** Bumped to make the view (re)connect. */
  connectSeq: number;
  /** Terminal: last working directory the shell reported. */
  cwd?: string;
  /** File browser: the terminal tab it was opened from. */
  linkedTo?: string;
  /** File browser: follow the linked terminal's folder. */
  follow?: boolean;
}

export type TransferState = "planning" | "running" | "done" | "failed" | "stopped";

export interface Transfer {
  id: string;
  tabId: string;
  connId: string;
  direction: Direction;
  label: string;
  destDir: string;
  state: TransferState;
  summary?: PlanSummary;
  progress?: TransferProgress;
  startedAt?: number;
  error?: { message: string; detail: string };
}

/** A plan with existing files at the destination waits for the user. */
export interface ConflictAsk {
  transferId: string;
  summary: PlanSummary;
}

export interface ConfirmRequest {
  title: string;
  message: string;
  detail?: string;
  confirmLabel: string;
  danger?: boolean;
  onConfirm: () => void;
}

export type Theme = "system" | "light" | "dark";

interface AppStore {
  info: AppInfo | null;
  tree: SessionTree;
  selected: Set<Uuid>;
  anchor: Uuid | null;
  search: string;
  renaming: Uuid | null;
  tabs: Tab[];
  activeTabId: string | null;
  prompts: Prompt[];
  editing: { session: SessionConfig; isNew: boolean; parentId: Uuid | null } | null;
  confirm: ConfirmRequest | null;
  theme: Theme;
  sidebarCollapsed: boolean;
  findOpen: boolean;
  error: string | null;
  transfers: Transfer[];
  conflict: ConflictAsk | null;
  /** Bumped after changes to files, so the panes list again. */
  fsSeq: number;

  init(): Promise<void>;
  setTree(nodes: TreeNode[]): void;
  select(id: Uuid, mode: "single" | "toggle" | "range", visibleIds?: Uuid[]): void;
  setSearch(s: string): void;
  toggleFolder(id: Uuid): void;
  move(id: Uuid, targetId: Uuid, pos: DropPosition): void;
  addFolder(parentId: Uuid | null): void;
  rename(id: Uuid, name: string): void;
  setRenaming(id: Uuid | null): void;
  duplicate(id: Uuid): void;
  deleteSelected(): void;
  editSession(id: Uuid): void;
  newSessionDialog(parentId?: Uuid | null, partial?: Partial<SessionConfig>): void;
  saveEditing(session: SessionConfig): void;
  closeEditor(): void;

  openSession(id: Uuid, kind?: TabKind): void;
  /** Ctrl+Alt+S: a file browser on the terminal's connection, in its folder. */
  openLinkedSftp(termTabId: string): Promise<void>;
  /** A terminal on a file browser's connection, in `dir`. */
  openTerminalHere(tabId: string, dir: string): void;
  setFollow(tabId: string, on: boolean): void;
  connectSelected(): void;
  quickConnect(host: string, port: number, username: string): void;
  closeTab(id: string): void;
  /** Disconnect but keep the tab (for Reconnect). */
  disconnect(id: string): void;
  activateTab(id: string): void;
  reconnect(id: string): void;
  onTabEvent(id: string, ev: Exclude<TabEvent, { type: "data" }>): void;
  toggleLog(id: string): Promise<void>;

  pushPrompt(p: Prompt): void;
  answerPrompt(id: number, answer: PromptAnswer): void;
  dropPrompt(id: number): void;

  askConfirm(c: ConfirmRequest | null): void;
  setTheme(t: Theme): void;
  toggleSidebar(): void;
  setFindOpen(open: boolean): void;
  setError(e: string | null): void;

  /** Plan, ask about existing files if any, then run. */
  transfer(tabId: string, direction: Direction, sources: string[], destDir: string): Promise<void>;
  resolveConflict(choice: "overwrite" | "skip" | "cancel"): void;
  stopTransfer(id: string): void;
  clearTransfers(tabId: string): void;
  bumpFs(): void;
}

export const errInfo = (e: unknown): { message: string; detail: string } =>
  typeof e === "object" && e && "message" in e
    ? { message: String((e as CmdError).message), detail: String((e as CmdError).detail ?? "") }
    : { message: String(e), detail: "" };

const defaultTerminal = newSession().terminal;

export const useApp = create<AppStore>((set, get) => {
  const persist = (nodes: TreeNode[]) => {
    const tree = { ...get().tree, nodes };
    set({ tree });
    backend()
      .then((b) => b.sessionsSave(tree))
      .catch((e) => set({ error: `Could not save sessions: ${e}` }));
  };

  const openTab = (tab: Omit<Tab, "id" | "state" | "logPath" | "connectSeq">) => {
    const t: Tab = { ...tab, id: uuid(), state: "connecting", logPath: null, connectSeq: 1 };
    set((s) => ({ tabs: [...s.tabs, t], activeTabId: t.id }));
    return t.id;
  };

  const patchTab = (id: string, patch: Partial<Tab>) =>
    set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, ...patch } : t)) }));

  const patchTransfer = (id: string, patch: Partial<Transfer>) =>
    set((s) => ({ transfers: s.transfers.map((t) => (t.id === id ? { ...t, ...patch } : t)) }));

  const runTransfer = async (id: string, overwrite: boolean) => {
    patchTransfer(id, { state: "running", startedAt: Date.now() });
    try {
      await (await backend()).transferStart(id, overwrite, (ev) => {
        if (ev.type === "progress") {
          const { type: _t, ...progress } = ev;
          patchTransfer(id, { progress });
        } else {
          patchTransfer(id, {
            state: ev.stopped ? "stopped" : ev.error ? "failed" : "done",
            error: ev.error ? { message: ev.error, detail: ev.detail ?? "" } : undefined,
          });
          get().bumpFs();
        }
      });
    } catch (e) {
      patchTransfer(id, { state: "failed", error: errInfo(e) });
    }
  };

  /** A live tab on the same connection target, to share its connection. */
  const liveConn = (sessionId?: Uuid) =>
    sessionId ? get().tabs.find((t) => t.sessionId === sessionId && t.state === "connected" && t.info)?.info?.connId : undefined;

  return {
    info: null,
    tree: { version: 1, nodes: [] },
    selected: new Set(),
    anchor: null,
    search: "",
    renaming: null,
    tabs: [],
    activeTabId: null,
    prompts: [],
    editing: null,
    confirm: null,
    theme: (localStorage.getItem("sshx.theme") as Theme) || "system",
    sidebarCollapsed: false,
    findOpen: false,
    error: null,
    transfers: [],
    conflict: null,
    fsSeq: 0,

    async init() {
      const b = await backend();
      b.onPrompt((p) => get().pushPrompt(p));
      b.onPromptClosed((id) => get().dropPrompt(id));
      try {
        const [info, tree] = await Promise.all([b.appInfo(), b.sessionsLoad()]);
        set({ info, tree });
      } catch (e) {
        set({ error: String(e) });
      }
    },

    setTree: (nodes) => persist(nodes),

    select(id, mode, visibleIds) {
      const { selected, anchor } = get();
      if (mode === "single") return set({ selected: new Set([id]), anchor: id });
      if (mode === "toggle") {
        const next = new Set(selected);
        if (next.has(id)) next.delete(id);
        else next.add(id);
        return set({ selected: next, anchor: id });
      }
      if (!visibleIds || !anchor) return set({ selected: new Set([id]), anchor: id });
      const a = visibleIds.indexOf(anchor);
      const b = visibleIds.indexOf(id);
      if (a < 0 || b < 0) return set({ selected: new Set([id]), anchor: id });
      set({ selected: new Set(visibleIds.slice(Math.min(a, b), Math.max(a, b) + 1)) });
    },

    setSearch: (search) => set({ search }),

    toggleFolder(id) {
      persist(updateNode(get().tree.nodes, id, (n) => (n.type === "folder" ? { ...n, expanded: !n.expanded } : n)));
    },

    move(id, targetId, pos) {
      const { tree, selected } = get();
      // Dragging one of several selected rows moves all of them (in display order).
      const ids = selected.has(id) ? [...selected] : [id];
      let nodes = tree.nodes;
      const order = pos === "after" ? ids.slice().reverse() : ids;
      for (const m of order) nodes = moveNode(nodes, m, targetId, pos);
      if (nodes !== tree.nodes) persist(nodes);
    },

    addFolder(parentId) {
      const f = newFolder();
      persist(insertNode(get().tree.nodes, parentId, -1, f));
      set({ selected: new Set([f.id]), anchor: f.id, renaming: f.id });
    },

    rename(id, name) {
      const n = name.trim();
      set({ renaming: null });
      if (n) persist(updateNode(get().tree.nodes, id, (x) => ({ ...x, name: n })));
    },

    setRenaming: (renaming) => set({ renaming }),

    duplicate(id) {
      const nodes = get().tree.nodes;
      const n = findNode(nodes, id);
      if (!n) return;
      const parent = parentOf(nodes, id) ?? null;
      const siblings = parent === null ? nodes : (findNode(nodes, parent) as { children: TreeNode[] }).children;
      const copy = cloneWithNewIds(n);
      persist(insertNode(nodes, parent, siblings.findIndex((x) => x.id === id) + 1, copy));
      set({ selected: new Set([copy.id]), anchor: copy.id });
    },

    deleteSelected() {
      const { selected, tree } = get();
      if (!selected.size) return;
      const items = [...selected].map((id) => findNode(tree.nodes, id)).filter(Boolean) as TreeNode[];
      const count = collectSessions(tree.nodes, selected).length;
      const what = items.length === 1 ? `"${items[0].name || "(unnamed)"}"` : `${items.length} items`;
      get().askConfirm({
        title: "Delete",
        message: `Delete ${what}?`,
        detail: count ? `${count} saved session(s) and their saved passwords will be removed.` : undefined,
        confirmLabel: "Delete",
        danger: true,
        onConfirm: () => {
          persist(removeNodes(get().tree.nodes, selected));
          set({ selected: new Set() });
        },
      });
    },

    editSession(id) {
      const n = findNode(get().tree.nodes, id);
      if (n?.type === "session") set({ editing: { session: structuredClone(n), isNew: false, parentId: null } });
    },

    newSessionDialog(parentId = null, partial = {}) {
      // Default parent: the selected folder, or the folder of the selected session.
      let parent = parentId;
      if (parent === null) {
        const { selected, tree } = get();
        const first = [...selected][0];
        const n = first ? findNode(tree.nodes, first) : null;
        parent = n ? (n.type === "folder" ? n.id : (parentOf(tree.nodes, n.id) ?? null)) : null;
      }
      set({ editing: { session: newSession(partial), isNew: true, parentId: parent } });
    },

    saveEditing(session) {
      const ed = get().editing;
      if (!ed) return;
      const name = session.name.trim() || session.host;
      const s = { ...session, name };
      const nodes = ed.isNew
        ? insertNode(get().tree.nodes, ed.parentId, -1, s)
        : updateNode(get().tree.nodes, s.id, () => s);
      persist(nodes);
      set({ editing: null, selected: new Set([s.id]), anchor: s.id });
    },

    closeEditor: () => set({ editing: null }),

    openSession(id, kind = "terminal") {
      const n = findNode(get().tree.nodes, id);
      if (n?.type !== "session") return;
      // A second tab for a session that is already open shares its connection.
      openTab({
        kind,
        title: n.name || n.host,
        sessionId: n.id,
        terminal: n.terminal,
        reuseConnId: kind === "sftp" ? liveConn(n.id) : undefined,
      });
    },

    async openLinkedSftp(termTabId) {
      const term = get().tabs.find((t) => t.id === termTabId);
      if (!term || term.kind !== "terminal") return;
      if (term.state !== "connected" || !term.info) {
        set({ error: "Connect the terminal first, then open its file browser." });
        return;
      }
      const b = await backend();
      const cwd = (await b.termCwd(termTabId).catch(() => null)) ?? term.cwd;
      const existing = get().tabs.find((t) => t.kind === "sftp" && t.linkedTo === termTabId && t.state === "connected");
      if (existing) {
        // Reuse the linked browser: show it in the terminal's folder.
        patchTab(existing.id, { startDir: cwd ?? existing.startDir, connectSeq: existing.connectSeq });
        set({ activeTabId: existing.id });
        if (cwd) window.dispatchEvent(new CustomEvent("sshx:navigate", { detail: { tabId: existing.id, path: cwd } }));
        return;
      }
      openTab({
        kind: "sftp",
        title: term.title,
        sessionId: term.sessionId,
        quick: term.quick,
        terminal: term.terminal,
        reuseConnId: term.info.connId,
        startDir: cwd ?? undefined,
        linkedTo: termTabId,
        follow: false,
      });
    },

    openTerminalHere(tabId, dir) {
      const t = get().tabs.find((x) => x.id === tabId);
      if (!t?.info) return;
      openTab({
        kind: "terminal",
        title: t.title,
        sessionId: t.sessionId,
        quick: t.quick ?? (t.sessionId ? undefined : { host: t.info.host, port: t.info.port, username: t.info.username }),
        terminal: t.terminal,
        reuseConnId: t.info.connId,
        startDir: dir,
      });
    },

    setFollow(tabId, on) {
      const t = get().tabs.find((x) => x.id === tabId);
      if (!t?.linkedTo) return;
      patchTab(tabId, { follow: on });
      backend().then((b) => b.termFollow(t.linkedTo!, on));
    },

    connectSelected() {
      const { tree, selected } = get();
      for (const s of collectSessions(tree.nodes, selected)) get().openSession(s.id);
    },

    quickConnect(host, port, username) {
      if (!host) return;
      openTab({
        kind: "terminal",
        title: username ? `${username}@${host}` : host,
        quick: { host, port, username },
        terminal: defaultTerminal,
      });
    },

    closeTab(id) {
      backend().then((b) => b.termClose(id));
      set((s) => {
        const idx = s.tabs.findIndex((t) => t.id === id);
        const tabs = s.tabs.filter((t) => t.id !== id);
        const activeTabId =
          s.activeTabId === id ? (tabs[Math.min(idx, tabs.length - 1)]?.id ?? null) : s.activeTabId;
        // A browser that followed this terminal can't any more.
        const unlinked = tabs.map((t) => (t.linkedTo === id ? { ...t, linkedTo: undefined, follow: false } : t));
        return { tabs: unlinked, activeTabId, prompts: s.prompts.filter((p) => p.tabId !== id) };
      });
      // Stop this tab's transfers.
      for (const tr of get().transfers) if (tr.tabId === id && (tr.state === "running" || tr.state === "planning")) get().stopTransfer(tr.id);
      set((s) => ({ transfers: s.transfers.filter((tr) => tr.tabId !== id) }));
    },

    disconnect(id) {
      backend().then((b) => b.termClose(id));
    },

    activateTab: (id) => set({ activeTabId: id }),

    reconnect(id) {
      const t = get().tabs.find((x) => x.id === id);
      // A reconnect logs in again rather than reusing a connection that may be gone.
      if (t) patchTab(id, { connectSeq: t.connectSeq + 1, state: "connecting", error: undefined, info: undefined, reuseConnId: undefined });
    },

    onTabEvent(id, ev) {
      switch (ev.type) {
        case "state":
          return patchTab(id, { state: ev.state });
        case "connected": {
          const { type: _t, ...info } = ev;
          return patchTab(id, { info, error: undefined });
        }
        case "error":
          return patchTab(id, { error: { message: ev.message, detail: ev.detail } });
        case "log":
          return patchTab(id, { logPath: ev.path });
        case "cwd":
          return patchTab(id, { cwd: ev.path });
        case "exit":
          return;
      }
    },

    async toggleLog(id) {
      try {
        const path = await (await backend()).logToggle(id);
        patchTab(id, { logPath: path });
      } catch (e) {
        set({ error: String(e) });
      }
    },

    // Prompts are shown one at a time; the tab of the visible prompt is brought to front.
    pushPrompt: (p) =>
      set((s) => ({ prompts: [...s.prompts, p], activeTabId: s.prompts.length ? s.activeTabId : p.tabId })),

    answerPrompt(id, answer) {
      backend().then((b) => b.promptAnswer(id, answer));
      get().dropPrompt(id);
    },

    dropPrompt: (id) =>
      set((s) => {
        const prompts = s.prompts.filter((p) => p.id !== id);
        return { prompts, activeTabId: prompts[0]?.tabId ?? s.activeTabId };
      }),

    askConfirm: (confirm) => set({ confirm }),

    setTheme(theme) {
      localStorage.setItem("sshx.theme", theme);
      set({ theme });
    },

    toggleSidebar: () => set((s) => ({ sidebarCollapsed: !s.sidebarCollapsed })),
    setFindOpen: (findOpen) => set({ findOpen }),
    setError: (error) => set({ error }),

    async transfer(tabId, direction, sources, destDir) {
      const tab = get().tabs.find((t) => t.id === tabId);
      const connId = tab?.info?.connId;
      if (!connId || !sources.length) return;
      const id = uuid();
      const name = sources.length === 1 ? `"${sources[0].split(/[\\/]/).filter(Boolean).pop()}"` : `${sources.length} items`;
      const label = `${direction === "upload" ? "Upload" : "Download"} ${name} to ${destDir}`;
      set((s) => ({ transfers: [...s.transfers, { id, tabId, connId, direction, label, destDir, state: "planning" }] }));
      let summary: PlanSummary;
      try {
        summary = await (await backend()).transferPlan(connId, direction, sources, destDir, id);
      } catch (e) {
        const err = errInfo(e);
        patchTransfer(id, err.message === "Stopped" ? { state: "stopped" } : { state: "failed", error: err });
        return;
      }
      patchTransfer(id, { summary });
      if (summary.conflicts > 0) set({ conflict: { transferId: id, summary } });
      else runTransfer(id, false);
    },

    resolveConflict(choice) {
      const c = get().conflict;
      if (!c) return;
      set({ conflict: null });
      if (choice === "cancel") {
        backend().then((b) => b.transferDiscard(c.transferId));
        set((s) => ({ transfers: s.transfers.filter((t) => t.id !== c.transferId) }));
      } else runTransfer(c.transferId, choice === "overwrite");
    },

    stopTransfer(id) {
      const tr = get().transfers.find((t) => t.id === id);
      if (!tr) return;
      backend().then((b) => b.opCancel(id));
      if (get().conflict?.transferId === id) get().resolveConflict("cancel");
    },

    clearTransfers(tabId) {
      set((s) => ({
        transfers: s.transfers.filter((t) => t.tabId !== tabId || t.state === "running" || t.state === "planning"),
      }));
    },

    bumpFs: () => set((s) => ({ fsSeq: s.fsSeq + 1 })),
  };
});

// Dev builds: inspect the store from the console / test scripts.
if (import.meta.env.DEV) (window as unknown as { __sshx: typeof useApp }).__sshx = useApp;
