import { create } from "zustand";
import { backend } from "../api/backend";
import { onTransfersFinished, useQueue } from "./queue";
import { readTerminalScheme, storeTerminalScheme, type TerminalScheme } from "../lib/terminalSchemes";
import { readTerminalDefaults, storeTerminalDefaults, withDefaults, type TerminalDefaults } from "../lib/terminalDefaults";
import { createSplit, focusPane, splitRatio, type PaneSplit, type SplitDirection } from "../lib/paneLayout";
import type {
  AppInfo,
  CmdError,
  ConnInfo,
  Direction,
  Prompt,
  PromptAnswer,
  SavedForward,
  SessionConfig,
  Snippet,
  SessionTree,
  SessionProtection,
  TabEvent,
  TabKind,
  TabState,
  TerminalSettings,
  TreeNode,
  Uuid,
} from "../api/types";
import {
  cloneWithNewIds,
  collectSessions,
  findNode,
  mapTree,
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
  runPath?: string;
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
  /** Auto-reconnect after a dropped connection: next attempt and when. */
  retry?: { attempt: number; at: number };
  /** Editor: the remote file. */
  edit?: { connId: string; path: string };
  /** Editor: unsaved changes. */
  dirty?: boolean;
}

/** Terminals that broadcast typing reaches: connected terminal tabs. */
export const broadcastTargets = (tabs: Tab[]) => tabs.filter((t) => t.kind === "terminal" && t.state === "connected").map((t) => t.id);

/** Auto-reconnect: attempts after a dropped connection, waiting 2, 4, 8, 16, 30, 30… s. */
export const MAX_RETRIES = 10;
export const retryDelay = (attempt: number) => Math.min(30, 2 ** attempt) * 1000;
/** Errors that another try won't fix: wrong login, changed host key, bad settings. */
export const isRetriable = (message: string) =>
  !/^(Authentication|The server's host key|Host key|Jump host .*(Authentication|host key))/i.test(message) &&
  !/(user name or password|rejected|cancel)/i.test(message);

const retryTimers = new Map<string, ReturnType<typeof setTimeout>>();
const stopTimer = (id: string) => {
  clearTimeout(retryTimers.get(id));
  retryTimers.delete(id);
};
/** File browser: last remote folder, so a reconnect returns there. */
const lastPaths = new Map<string, string>();
export const rememberRemotePath = (tabId: string, path: string) => {
  if (!path || lastPaths.get(tabId) === path) return;
  lastPaths.set(tabId, path);
  useApp.setState((state) => ({
    tabs: state.tabs.map((tab) => tab.id === tabId ? { ...tab, cwd: path } : tab),
  }));
};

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
  split: PaneSplit | null;
  detached: ReadonlySet<string>;
  sessionProtection: SessionProtection | null;
  editorReloads: Readonly<Record<string, number>>;
  prompts: Prompt[];
  editing: { session: SessionConfig; isNew: boolean; parentId: Uuid | null } | null;
  confirm: ConfirmRequest | null;
  theme: Theme;
  terminalScheme: TerminalScheme | null;
  /** Appearance → terminal defaults (new sessions and Quick connect). */
  terminalDefaults: TerminalDefaults;
  sidebarCollapsed: boolean;
  /** Snippet button bar above the terminal. */
  buttonBar: boolean;
  /** Typing (and buttons) go to every connected terminal. */
  broadcast: boolean;
  toggleButtonBar(): void;
  setBroadcast(on: boolean): void;
  /** Type into a terminal, or into all connected terminals in broadcast mode. */
  typeInto(tabId: string, data: string): void;
  /** Save global snippets / highlight rules (kept in the session file). */
  saveTreeExtras(patch: Pick<SessionTree, "snippets" | "highlights" | "bookmarks">): void;
  toggleBookmark(target: string | null, path: string): void;
  /** Save a session's own snippets. */
  setSessionSnippets(sessionId: Uuid, snippets: Snippet[]): void;
  findOpen: boolean;
  error: string | null;
  /** Bumped after changes to files, so the panes list again. */
  fsSeq: number;

  init(): Promise<void>;
  setTree(nodes: TreeNode[]): void;
  applyImport(id: Uuid, selected: Uuid[], folder: string, includePasswords: boolean): Promise<void>;
  exportSessions(): Promise<void>;
  unlockSessions(password: string): Promise<void>;
  protectSessions(current: string | null, password: string | null): Promise<void>;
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
  /** Save a port forward in a session (from the Tunnels panel). */
  addForward(sessionId: Uuid, f: SavedForward): void;
  closeEditor(): void;

  openSession(id: Uuid, kind?: TabKind): void;
  /** Ctrl+Alt+S: a file browser on the terminal's connection, in its folder. */
  openLinkedSftp(termTabId: string): Promise<void>;
  /** A terminal on a file browser's connection, in `dir`. */
  openTerminalHere(tabId: string, dir: string): void;
  runRemoteFile(tabId: string, path: string): void;
  setFollow(tabId: string, on: boolean): void;
  connectSelected(): void;
  quickConnect(host: string, port: number, username: string): void;
  /** Closes at once unless an editor has unsaved changes (then asks; `force` skips that). */
  closeTab(id: string, force?: boolean): void;
  /** Open a remote file in an editor tab on the connection of tab `fromTabId`. */
  openEditor(fromTabId: string, path: string): void;
  setDirty(id: string, dirty: boolean): void;
  /** Disconnect but keep the tab (for Reconnect). */
  disconnect(id: string): void;
  activateTab(id: string): void;
  splitWith(id: string, direction: SplitDirection): void;
  resizeSplit(ratio: number): void;
  closeSplit(): void;
  detachTab(id: string): void;
  reattachTab(id: string): void;
  reconnect(id: string): void;
  /** Stop auto-reconnecting; the tab stays, with its Reconnect button. */
  cancelReconnect(id: string): void;
  onTabEvent(id: string, ev: Exclude<TabEvent, { type: "data" }>): void;
  toggleLog(id: string): Promise<void>;

  pushPrompt(p: Prompt): void;
  answerPrompt(id: number, answer: PromptAnswer): void;
  dropPrompt(id: number): void;

  askConfirm(c: ConfirmRequest | null): void;
  setTheme(t: Theme): void;
  setTerminalScheme(scheme: TerminalScheme | null): void;
  setTerminalDefaults(d: TerminalDefaults): void;
  /** Copy the terminal defaults into every saved session; returns how many. */
  applyTerminalDefaultsToAll(): number;
  toggleSidebar(): void;
  setFindOpen(open: boolean): void;
  setError(e: string | null): void;

  /** Queue a copy on this tab's connection (folders are expanded first). */
  transfer(tabId: string, direction: Direction, sources: string[], destDir: string): Promise<void>;
  bumpFs(): void;
}

export const errInfo = (e: unknown): { message: string; detail: string } =>
  typeof e === "object" && e && "message" in e
    ? { message: String((e as CmdError).message), detail: String((e as CmdError).detail ?? "") }
    : { message: String(e), detail: "" };

function activate(state: AppStore, id: string) {
  if (state.detached.has(id)) return { activeTabId: state.activeTabId, split: state.split };
  return { activeTabId: id, split: focusPane(state.split, state.activeTabId, id) };
}

export const useApp = create<AppStore>((set, get) => {
  let sessionWrite = Promise.resolve();
  const serializeSessionWrite = (write: () => Promise<void>) => {
    const result = sessionWrite.then(write);
    sessionWrite = result.catch(() => {});
    return result;
  };
  const persist = (nodes: TreeNode[]) => {
    const tree = { ...get().tree, nodes };
    set({ tree });
    serializeSessionWrite(async () => (await backend()).sessionsSave(tree))
      .catch((e) => set({ error: `Could not save sessions: ${e}` }));
  };

  const openTab = (tab: Omit<Tab, "id" | "state" | "logPath" | "connectSeq">) => {
    const t: Tab = { ...tab, id: uuid(), state: "connecting", logPath: null, connectSeq: 1 };
    set((s) => ({ tabs: [...s.tabs, t], ...activate(s, t.id) }));
    return t.id;
  };

  const patchTab = (id: string, patch: Partial<Tab>) =>
    set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, ...patch } : t)) }));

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
    split: null,
    detached: new Set(),
    sessionProtection: null,
    editorReloads: {},
    prompts: [],
    editing: null,
    confirm: null,
    theme: (localStorage.getItem("sshx.theme") as Theme) || "system",
    terminalScheme: readTerminalScheme(),
    terminalDefaults: readTerminalDefaults(),
    sidebarCollapsed: false,
    buttonBar: localStorage.getItem("sshx.buttonBar") === "1",
    broadcast: false,
    findOpen: false,
    error: null,
    fsSeq: 0,

    async init() {
      const b = await backend();
      onTransfersFinished(() => get().bumpFs());
      useQueue.getState().init();
      b.onPrompt((p) => get().pushPrompt(p));
      b.onPromptClosed((id) => get().dropPrompt(id));
      try {
        const [info, sessionProtection] = await Promise.all([b.appInfo(), b.sessionsProtection()]);
        if (sessionProtection === "locked") {
          set({ info, sessionProtection });
        } else {
          set({ info, sessionProtection, tree: await b.sessionsLoad() });
        }
      } catch (e) {
        set({ error: String(e) });
      }
    },

    setTree: (nodes) => persist(nodes),
    applyImport: (id, selected, folder, includePasswords) => serializeSessionWrite(async () => {
      const tree = await (await backend()).importApply(id, selected, folder, includePasswords);
      set({ tree });
    }),
    exportSessions: async () => {
      await sessionWrite;
      await (await backend()).exportSessions();
    },
    unlockSessions: async (password) => {
      const tree = await (await backend()).sessionsUnlock(password);
      set({ tree, sessionProtection: "unlocked" });
    },
    protectSessions: (current, password) => serializeSessionWrite(async () => {
      const sessionProtection = await (await backend()).sessionsSetProtection(current, password);
      set({ sessionProtection });
    }),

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

    addForward(sessionId, f) {
      persist(updateNode(get().tree.nodes, sessionId, (n) => (n.type === "session" ? { ...n, forwards: [...(n.forwards ?? []), f] } : n)));
    },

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
        get().activateTab(existing.id);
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

    openEditor(fromTabId, path) {
      const from = get().tabs.find((t) => t.id === fromTabId);
      if (!from?.info) return;
      const connId = from.info.connId;
      const open = get().tabs.find((t) => t.kind === "editor" && t.edit?.connId === connId && t.edit.path === path);
      if (open) return get().activateTab(open.id);
      const t: Tab = {
        id: uuid(),
        kind: "editor",
        title: path.split("/").pop() || path,
        sessionId: from.sessionId,
        quick: from.quick,
        terminal: from.terminal,
        state: "connected",
        info: from.info,
        logPath: null,
        connectSeq: 1,
        // The terminal a sudo save types into (if it's on the same connection).
        linkedTo: from.kind === "terminal" ? from.id : from.linkedTo,
        edit: { connId, path },
      };
      set((s) => ({ tabs: [...s.tabs, t], ...activate(s, t.id) }));
    },

    setDirty: (id, dirty) => {
      if (get().tabs.find((t) => t.id === id)?.dirty !== dirty) patchTab(id, { dirty });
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

    runRemoteFile(tabId, path) {
      get().askConfirm({
        title: "Run in terminal",
        message: `Run ${path} in a new terminal on this server?`,
        confirmLabel: "Run",
        onConfirm: () => {
          const tab = get().tabs.find((candidate) => candidate.id === tabId);
          if (!tab?.info || tab.state !== "connected") {
            set({ error: "Connect the file browser before running a remote file." });
            return;
          }
          openTab({
            kind: "terminal",
            title: tab.title,
            sessionId: tab.sessionId,
            quick: tab.quick ?? (tab.sessionId ? undefined : {
              host: tab.info.host, port: tab.info.port, username: tab.info.username,
            }),
            terminal: tab.terminal,
            reuseConnId: tab.info.connId,
            startDir: path.slice(0, path.lastIndexOf("/")) || "/",
            runPath: path,
          });
        },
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
        terminal: newSession().terminal,
      });
    },

    closeTab(id, force) {
      const tab = get().tabs.find((t) => t.id === id);
      if (tab?.kind === "editor") {
        if (tab.dirty && !force) {
          get().activateTab(id);
          get().askConfirm({
            title: "Unsaved changes",
            message: `Close ${tab.title} without saving?`,
            detail: "Your changes will be lost.",
            confirmLabel: "Close without saving",
            danger: true,
            onConfirm: () => get().closeTab(id, true),
          });
          return;
        }
        backend().then((b) => b.editRelease(id));
      }
      stopTimer(id);
      lastPaths.delete(id);
      backend().then((b) => b.termClose(id));
      set((s) => {
        const idx = s.tabs.findIndex((t) => t.id === id);
        const tabs = s.tabs.filter((t) => t.id !== id);
        const partner = s.split?.first === id ? s.split.second : s.split?.second === id ? s.split.first : null;
        const local = tabs.filter((tab) => !s.detached.has(tab.id));
        const activeTabId = s.activeTabId === id
          ? (partner ?? local[Math.min(idx, local.length - 1)]?.id ?? null)
          : s.activeTabId;
        // A browser that followed this terminal can't any more.
        const unlinked = tabs.map((t) => (t.linkedTo === id ? { ...t, linkedTo: undefined, follow: false } : t));
        return { tabs: unlinked, activeTabId, split: partner ? null : s.split, prompts: s.prompts.filter((p) => p.tabId !== id) };
      });
    },

    disconnect(id) {
      stopTimer(id);
      patchTab(id, { retry: undefined });
      backend().then((b) => b.termClose(id));
    },

    activateTab: (id) => set((s) => s.activeTabId === id ? s : activate(s, id)),
    splitWith: (id, direction) => set((s) => {
      if (!s.activeTabId || s.detached.has(id) || !s.tabs.some((tab) => tab.id === id)) return s;
      return { split: createSplit(s.split, direction, s.activeTabId, id) };
    }),
    resizeSplit: (ratio) => set((s) => s.split ? { split: { ...s.split, ratio: splitRatio(ratio) } } : s),
    closeSplit: () => set({ split: null }),
    detachTab: (id) => set((s) => {
      const detached = new Set(s.detached).add(id);
      const partner = s.split?.first === id ? s.split.second : s.split?.second === id ? s.split.first : null;
      const fallback = partner ?? s.tabs.find((tab) => !detached.has(tab.id))?.id ?? null;
      return { detached, split: partner ? null : s.split, activeTabId: s.activeTabId === id ? fallback : s.activeTabId };
    }),
    reattachTab: (id) => set((s) => {
      const detached = new Set(s.detached);
      detached.delete(id);
      const editorReloads = { ...s.editorReloads, [id]: (s.editorReloads[id] ?? 0) + 1 };
      return { detached, editorReloads, activeTabId: id, split: focusPane(s.split, s.activeTabId, id) };
    }),

    reconnect(id) {
      const t = get().tabs.find((x) => x.id === id);
      stopTimer(id);
      if (!t) return;
      // Come back where we were: the shell's last folder, the browser's last folder.
      const startDir = (t.kind === "sftp" ? lastPaths.get(id) : t.cwd) ?? t.startDir;
      // A reconnect logs in again rather than reusing a connection that may be gone.
      patchTab(id, {
        connectSeq: t.connectSeq + 1,
        state: "connecting",
        error: undefined,
        info: undefined,
        reuseConnId: undefined,
        runPath: undefined,
        startDir,
        retry: t.retry ? { ...t.retry, at: Date.now() } : undefined,
      });
    },

    cancelReconnect(id) {
      stopTimer(id);
      patchTab(id, { retry: undefined });
    },

    onTabEvent(id, ev) {
      const schedule = (attempt: number) => {
        stopTimer(id);
        const at = Date.now() + retryDelay(attempt);
        patchTab(id, { retry: { attempt, at } });
        retryTimers.set(id, setTimeout(() => get().reconnect(id), at - Date.now()));
      };
      switch (ev.type) {
        case "state": {
          const t = get().tabs.find((x) => x.id === id);
          patchTab(id, { state: ev.state });
          if (!t) return;
          if (ev.state === "lost" && (t.info?.autoReconnect ?? true)) schedule(1);
          else if (ev.state === "connected" || ev.state === "disconnected") get().cancelReconnect(id);
          else if (ev.state === "failed" && t.retry) {
            const msg = get().tabs.find((x) => x.id === id)?.error?.message ?? "";
            if (t.retry.attempt < MAX_RETRIES && isRetriable(msg)) schedule(t.retry.attempt + 1);
            else get().cancelReconnect(id);
          }
          return;
        }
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
      set((s) => ({ prompts: [...s.prompts, p], ...(s.prompts.length ? {} : activate(s, p.tabId)) })),

    answerPrompt(id, answer) {
      backend().then((b) => b.promptAnswer(id, answer));
      get().dropPrompt(id);
    },

    dropPrompt: (id) =>
      set((s) => {
        const prompts = s.prompts.filter((p) => p.id !== id);
        return { prompts, ...(prompts[0] ? activate(s, prompts[0].tabId) : {}) };
      }),

    askConfirm: (confirm) => set({ confirm }),

    setTheme(theme) {
      localStorage.setItem("sshx.theme", theme);
      set({ theme });
    },
    setTerminalScheme(terminalScheme) {
      storeTerminalScheme(terminalScheme);
      set({ terminalScheme });
    },
    setTerminalDefaults(terminalDefaults) {
      storeTerminalDefaults(terminalDefaults);
      set({ terminalDefaults: readTerminalDefaults() });
    },
    applyTerminalDefaultsToAll() {
      const d = get().terminalDefaults;
      let n = 0;
      const nodes = mapTree(get().tree.nodes, (node) => {
        if (node.type !== "session") return node;
        n++;
        return { ...node, terminal: withDefaults(node.terminal, d) };
      });
      if (n) persist(nodes);
      return n;
    },

    toggleButtonBar() {
      const on = !get().buttonBar;
      localStorage.setItem("sshx.buttonBar", on ? "1" : "0");
      set({ buttonBar: on });
    },
    setBroadcast: (on) => set({ broadcast: on }),
    typeInto(tabId, data) {
      const ids = get().broadcast ? broadcastTargets(get().tabs) : [tabId];
      backend().then((b) => ids.forEach((id) => b.termInput(id, data, false)));
    },
    saveTreeExtras(patch) {
      const tree = { ...get().tree, ...patch };
      set({ tree });
      serializeSessionWrite(async () => (await backend()).sessionsSave(tree))
        .catch((e) => set({ error: `Could not save settings: ${e}` }));
    },
    toggleBookmark(target, path) {
      const list = get().tree.bookmarks ?? [];
      const hit = list.find((b) => b.target === target && b.path === path);
      const name = path.split(/[\\/]/).filter(Boolean).pop() || path;
      get().saveTreeExtras({ bookmarks: hit ? list.filter((b) => b !== hit) : [...list, { id: uuid(), name, path, target }] });
    },
    setSessionSnippets(sessionId, snippets) {
      persist(updateNode(get().tree.nodes, sessionId, (n) => (n.type === "session" ? { ...n, snippets } : n)));
    },
    toggleSidebar: () => set((s) => ({ sidebarCollapsed: !s.sidebarCollapsed })),
    setFindOpen: (findOpen) => set({ findOpen }),
    setError: (error) => set({ error }),

    async transfer(tabId, direction, sources, destDir) {
      const connId = get().tabs.find((t) => t.id === tabId)?.info?.connId;
      if (!connId || !sources.length) return;
      await useQueue.getState().add(connId, direction, sources, destDir);
    },

    bumpFs: () => set((s) => ({ fsSeq: s.fsSeq + 1 })),
  };
});

// Dev builds: inspect the store from the console / test scripts.
if (import.meta.env.DEV) (window as unknown as { __sshx: typeof useApp }).__sshx = useApp;
