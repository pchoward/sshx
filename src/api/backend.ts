// The only module that talks to the Rust side. In a plain browser (vite dev
// without Tauri) it falls back to an in-memory mock so the UI can be developed
// and screenshotted without a backend.

import type {
  AppInfo,
  ConnectRequest,
  DirSize,
  Direction,
  Listing,
  LocalPlaces,
  PlanSummary,
  ConflictChoice,
  ItemState,
  QueueProgress,
  QueueSettings,
  QueueSnapshot,
  ForwardSpec,
  TunnelView,
  AttrRequest,
  EditFile,
  Stamp,
  SudoStage,
  WatchView,
  ChangeReport,
  SyncOptions,
  SyncPreview,
  SyncApplied,
  Prompt,
  PromptAnswer,
  SecretStatus,
  SessionTree,
  SessionProtection,
  ImportPreview,
  ImportSource,
  TabEvent,
  UpdateInfo,
  UpdateProgress,
  Uuid,
} from "./types";

export interface Backend {
  appInfo(): Promise<AppInfo>;
  updateCheck(): Promise<UpdateInfo | null>;
  /** Downloads, installs and restarts the app (never resolves on success). */
  updateInstall(onProgress: (p: UpdateProgress) => void): Promise<void>;
  updateOpenPage(): Promise<void>;
  sessionsLoad(): Promise<SessionTree>;
  sessionsSave(tree: SessionTree): Promise<void>;
  sessionsProtection(): Promise<SessionProtection>;
  sessionsUnlock(password: string): Promise<SessionTree>;
  sessionsSetProtection(current: string | null, password: string | null): Promise<SessionProtection>;
  pickImportFile(): Promise<string | null>;
  importPreview(source: ImportSource, path: string | null): Promise<ImportPreview>;
  importApply(id: Uuid, selected: Uuid[], folder: string, includePasswords: boolean): Promise<SessionTree>;
  importDiscard(id: Uuid): void;
  exportSessions(): Promise<void>;
  secretStatus(sessionId: Uuid): Promise<SecretStatus>;
  secretSet(sessionId: Uuid, kind: "password" | "passphrase" | "proxyPassword", value: string | null): Promise<void>;
  connect(req: ConnectRequest, onEvent: (ev: TabEvent) => void): Promise<void>;
  termInput(tabId: string, data: string, binary?: boolean): void;
  termResize(tabId: string, cols: number, rows: number): void;
  termClose(tabId: string): void;
  logToggle(tabId: string): Promise<string | null>;
  promptAnswer(id: number, answer: PromptAnswer): void;
  onPrompt(cb: (p: Prompt) => void): () => void;
  onPromptClosed(cb: (id: number) => void): () => void;
  pickKeyFile(): Promise<string | null>;
  pickFolder(title: string): Promise<string | null>;
  pickFiles(title: string): Promise<string[]>;

  // Remote files, on a live connection. Rejections carry a CmdError.
  fsList(connId: string, path: string): Promise<Listing>;
  fsMkdir(connId: string, path: string): Promise<void>;
  fsRename(connId: string, from: string, to: string): Promise<void>;
  fsRemove(connId: string, paths: string[], opId: string): Promise<void>;
  /** chmod / chown; owner and group by name or number. */
  fsChangeAttrs(connId: string, paths: string[], change: AttrRequest, opId: string): Promise<ChangeReport>;
  fsDirSize(connId: string, path: string, opId: string): Promise<DirSize>;
  /** Working directory of a terminal tab's shell, if it can be found. */
  termCwd(tabId: string): Promise<string | null>;
  termFollow(tabId: string, on: boolean): void;

  localPlaces(): Promise<LocalPlaces>;
  localList(path: string): Promise<Listing>;
  localMkdir(path: string): Promise<void>;
  localRename(from: string, to: string): Promise<void>;
  localRemove(paths: string[], opId: string): Promise<void>;
  localDirSize(path: string, opId: string): Promise<DirSize>;

  transferPlan(connId: string, direction: Direction, sources: string[], destDir: string, planId: string): Promise<PlanSummary>;
  transferDiscard(planId: string): void;
  /** Queue a plan; `choice` answers its conflicts in advance (null = ask per file). */
  queueAdd(planId: string, choice: ConflictChoice | null): Promise<number>;
  /** Compare a local and a remote folder (direction = which side is the source). */
  syncPlan(connId: string, localDir: string, remoteDir: string, direction: Direction, options: SyncOptions, syncId: string): Promise<SyncPreview>;
  /** Run the chosen preview actions: deletes now, copies as a plan for queueAdd. */
  syncApply(syncId: string, chosen: number[], planId: string): Promise<SyncApplied>;
  syncDiscard(syncId: string): void;
  queueSnapshot(): Promise<QueueSnapshot>;
  queuePause(ids: number[]): void;
  /** Resume paused items, retry failed ones. */
  queueResume(ids: number[]): void;
  /** Remove items (running ones stop; partial files are deleted). */
  queueCancel(ids: number[]): void;
  queueClear(states: ItemState[]): void;
  queueAnswer(id: number, choice: ConflictChoice, applyToAll: boolean): void;
  queueSettings(settings: QueueSettings): void;
  /** Something in the queue changed: fetch a snapshot. */
  onQueueChanged(cb: () => void): () => void;
  onQueueProgress(cb: (p: QueueProgress) => void): () => void;
  tunnelList(): Promise<TunnelView[]>;
  /** Start a forward on a live connection; rejects with the reason (also kept in the list). */
  tunnelStart(connId: string, name: string, spec: ForwardSpec, savedId: Uuid | null): Promise<TunnelView>;
  tunnelStop(id: string): Promise<void>;
  onTunnelsChanged(cb: () => void): () => void;
  /** Open a text file for the built-in editor (refuses binary, non-UTF-8, > 5 MB). */
  editOpen(connId: string, path: string): Promise<EditFile>;
  /** Save; with `expect`, rejects with code "changed" if the server copy differs. */
  editSave(connId: string, path: string, text: string, bom: boolean, expect: Stamp | null): Promise<Stamp>;
  editStat(connId: string, path: string): Promise<Stamp | null>;
  /** Private copy in /tmp plus the `sudo cp` line to type into a terminal. */
  editStageSudo(connId: string, path: string, text: string, bom: boolean): Promise<SudoStage>;
  editStageDiscard(connId: string, tmp: string): Promise<void>;
  /** Download, open in the default app (or `command`), upload on every change. */
  editExternal(connId: string, path: string, command: string | null): Promise<WatchView>;
  editWatchList(): Promise<WatchView[]>;
  editWatchStop(id: string): Promise<void>;
  editWatchResolve(id: string, overwrite: boolean): Promise<void>;
  onWatchesChanged(cb: () => void): () => void;
  /** Keep a connection open while an editor tab uses it. */
  editHold(holder: string, connId: string): Promise<boolean>;
  editRelease(holder: string): void;
  /** Stop a long operation (delete, folder size, plan, transfer). */
  opCancel(opId: string): void;

  /** Files dragged in from the OS. Positions are CSS pixels in the window. */
  onFileDrop(cb: (ev: FileDropEvent) => void): () => void;
}

export type FileDropEvent =
  | { type: "over"; x: number; y: number; paths: string[] }
  | { type: "drop"; x: number; y: number; paths: string[] }
  | { type: "leave" };

export const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

async function tauriBackend(): Promise<Backend> {
  const { invoke, Channel } = await import("@tauri-apps/api/core");
  const { listen } = await import("@tauri-apps/api/event");
  const fire = (cmd: string, args: Record<string, unknown>) => {
    invoke(cmd, args).catch((e) => console.error(cmd, e));
  };
  const subscribe = <T,>(name: string, cb: (p: T) => void) => {
    const un = listen<T>(name, (e) => cb(e.payload));
    return () => {
      un.then((f) => f());
    };
  };
  return {
    appInfo: () => invoke("app_info"),
    updateCheck: () => invoke("update_check"),
    updateInstall: (onProgress) => {
      const ch = new Channel<UpdateProgress>();
      ch.onmessage = onProgress;
      return invoke("update_install", { onProgress: ch });
    },
    updateOpenPage: () => invoke("update_open_page"),
    sessionsLoad: () => invoke("sessions_load"),
    sessionsSave: (tree) => invoke("sessions_save", { tree }),
    sessionsProtection: () => invoke("sessions_protection"),
    sessionsUnlock: (password) => invoke("sessions_unlock", { password }),
    sessionsSetProtection: (current, password) => invoke("sessions_set_protection", { current, password }),
    pickImportFile: async () => {
      const { open } = await import("@tauri-apps/plugin-dialog");
      return open({ multiple: false, directory: false, title: "Choose a session import file" });
    },
    importPreview: (source, path) => invoke("import_preview", { source, path }),
    importApply: (id, selected, folder, includePasswords) => invoke("import_apply", { id, selected, folder, includePasswords }),
    importDiscard: (id) => fire("import_discard", { id }),
    exportSessions: async () => {
      const { save } = await import("@tauri-apps/plugin-dialog");
      const path = await save({ defaultPath: "sshx-sessions.json", filters: [{ name: "SSHX sessions", extensions: ["json"] }] });
      if (path) await invoke("export_sessions", { path });
    },
    secretStatus: (sessionId) => invoke("secret_status", { sessionId }),
    secretSet: (sessionId, kind, value) => invoke("secret_set", { sessionId, kindName: kind, value }),
    connect: (req, onEvent) => {
      const ch = new Channel<TabEvent>();
      ch.onmessage = onEvent;
      return invoke("connect", { req, onEvent: ch });
    },
    termInput: (tabId, data, binary) => fire("term_input", { tabId, data, binary: binary ?? false }),
    termResize: (tabId, cols, rows) => fire("term_resize", { tabId, cols, rows }),
    termClose: (tabId) => fire("term_close", { tabId }),
    logToggle: (tabId) => invoke("log_toggle", { tabId }),
    promptAnswer: (id, answer) => fire("prompt_answer", { id, answer }),
    onPrompt: (cb) => subscribe<Prompt>("prompt", cb),
    onPromptClosed: (cb) => subscribe<number>("prompt-closed", cb),
    pickKeyFile: async () => {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const r = await open({ multiple: false, directory: false, title: "Choose a private key" });
      return typeof r === "string" ? r : null;
    },
    pickFolder: async (title) => {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const r = await open({ multiple: false, directory: true, title });
      return typeof r === "string" ? r : null;
    },

    pickFiles: async (title) => {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const r = await open({ multiple: true, directory: false, title });
      return Array.isArray(r) ? r : typeof r === "string" ? [r] : [];
    },

    fsList: (connId, path) => invoke("fs_list", { connId, path }),
    fsMkdir: (connId, path) => invoke("fs_mkdir", { connId, path }),
    fsRename: (connId, from, to) => invoke("fs_rename", { connId, from, to }),
    fsRemove: (connId, paths, opId) => invoke("fs_remove", { connId, paths, opId }),
    fsChangeAttrs: (connId, paths, c, opId) => invoke("fs_change_attrs", { connId, paths, ...c, opId }),
    fsDirSize: (connId, path, opId) => invoke("fs_dir_size", { connId, path, opId }),
    termCwd: (tabId) => invoke("term_cwd", { tabId }),
    termFollow: (tabId, on) => fire("term_follow", { tabId, on }),

    localPlaces: () => invoke("local_places"),
    localList: (path) => invoke("local_list", { path }),
    localMkdir: (path) => invoke("local_mkdir", { path }),
    localRename: (from, to) => invoke("local_rename", { from, to }),
    localRemove: (paths, opId) => invoke("local_remove", { paths, opId }),
    localDirSize: (path, opId) => invoke("local_dir_size", { path, opId }),

    transferPlan: (connId, direction, sources, destDir, planId) =>
      invoke("transfer_plan", { connId, direction, sources, destDir, planId }),
    transferDiscard: (planId) => fire("transfer_discard", { planId }),
    queueAdd: (planId, choice) => invoke("queue_add", { planId, choice }),
    syncPlan: (connId, localDir, remoteDir, direction, options, syncId) => invoke("sync_plan", { connId, localDir, remoteDir, direction, options, syncId }),
    syncApply: (syncId, chosen, planId) => invoke("sync_apply", { syncId, chosen, planId }),
    syncDiscard: (syncId) => fire("sync_discard", { syncId }),
    queueSnapshot: () => invoke("queue_snapshot"),
    queuePause: (ids) => fire("queue_pause", { ids }),
    queueResume: (ids) => fire("queue_resume", { ids }),
    queueCancel: (ids) => fire("queue_cancel", { ids }),
    queueClear: (states) => fire("queue_clear", { states }),
    queueAnswer: (id, choice, applyToAll) => fire("queue_answer", { id, choice, applyToAll }),
    queueSettings: (settings) => fire("queue_settings", { settings }),
    onQueueChanged: (cb) => subscribe<null>("queue-changed", () => cb()),
    onQueueProgress: (cb) => subscribe<QueueProgress>("queue-progress", cb),
    tunnelList: () => invoke("tunnel_list"),
    tunnelStart: (connId, name, spec, savedId) => invoke("tunnel_start", { connId, name, spec, savedId }),
    tunnelStop: (id) => invoke("tunnel_stop", { id }),
    onTunnelsChanged: (cb) => subscribe<null>("tunnels-changed", () => cb()),
    editOpen: (connId, path) => invoke("edit_open", { connId, path }),
    editSave: (connId, path, text, bom, expect) => invoke("edit_save", { connId, path, text, bom, expect }),
    editStat: (connId, path) => invoke("edit_stat", { connId, path }),
    editStageSudo: (connId, path, text, bom) => invoke("edit_stage_sudo", { connId, path, text, bom }),
    editStageDiscard: (connId, tmp) => invoke("edit_stage_discard", { connId, tmp }),
    editExternal: (connId, path, command) => invoke("edit_external", { connId, path, command }),
    editWatchList: () => invoke("edit_watch_list"),
    editWatchStop: (id) => invoke("edit_watch_stop", { id }),
    editWatchResolve: (id, overwrite) => invoke("edit_watch_resolve", { id, overwrite }),
    onWatchesChanged: (cb) => subscribe<null>("edit-watches-changed", () => cb()),
    editHold: (holder, connId) => invoke("edit_hold", { holder, connId }),
    editRelease: (holder) => fire("edit_release", { holder }),
    opCancel: (opId) => fire("op_cancel", { opId }),

    onFileDrop: (cb) => {
      let paths: string[] = [];
      const un = import("@tauri-apps/api/webview").then(({ getCurrentWebview }) =>
        getCurrentWebview().onDragDropEvent((e) => {
          const p = e.payload;
          if (p.type === "leave") return cb({ type: "leave" });
          // Physical pixels from the OS; the DOM wants CSS pixels.
          const r = window.devicePixelRatio || 1;
          const x = p.position.x / r;
          const y = p.position.y / r;
          if (p.type === "enter") paths = p.paths;
          if (p.type === "drop") cb({ type: "drop", x, y, paths: p.paths });
          else cb({ type: "over", x, y, paths });
        }),
      );
      return () => {
        un.then((f) => f());
      };
    },
  };
}

let instance: Promise<Backend> | null = null;

export function backend(): Promise<Backend> {
  if (!instance) {
    instance = isTauri ? tauriBackend() : import("./mock").then((m) => m.mockBackend());
  }
  return instance;
}
