// Mirrors of the Rust types in crates/core/src/sessions.rs and src-tauri/src/events.rs.

export type Uuid = string;

export interface AuthConfig {
  agent: boolean;
  keyPath: string | null;
  password: boolean;
  keyboardInteractive: boolean;
}

export interface TerminalSettings {
  fontFamily: string;
  fontSize: number;
  scrollback: number;
  cursorStyle: "block" | "underline" | "bar";
  cursorBlink: boolean;
  backspace: "del" | "bs";
  bell: "none" | "sound" | "visual";
  answerback: string;
  copyOnSelect: boolean;
  rightClickPaste: boolean;
}

export interface LogSettings {
  enabled: boolean;
  pathTemplate: string;
  timestamps: boolean;
}

export interface SessionConfig {
  type: "session";
  id: Uuid;
  name: string;
  host: string;
  port: number;
  username: string;
  auth: AuthConfig;
  legacyAlgorithms: boolean;
  keepaliveSecs: number;
  terminal: TerminalSettings;
  logging: LogSettings;
  /** Reach this server through another saved session (chains allowed). */
  jumpSession: Uuid | null;
  /** SOCKS5 / HTTP proxy for this server or its first jump host. */
  proxy: ProxySettings | null;
  autoReconnect: boolean;
  forwards: SavedForward[];
  snippets: Snippet[];
}

export interface ProxySettings {
  kind: "socks5" | "http";
  host: string;
  port: number;
  /** Empty = no login; the password is in the keychain. */
  username: string;
}

export interface Folder {
  type: "folder";
  id: Uuid;
  name: string;
  expanded: boolean;
  children: TreeNode[];
}

export type TreeNode = Folder | SessionConfig;
export type SessionProtection = "off" | "locked" | "unlocked";

export type ImportSource = "openSsh" | "putty" | "winScp" | "fileZilla" | "secureCrt" | "sshx";

export interface ImportPreview {
  id: Uuid;
  nodes: TreeNode[];
  passwordIds: Uuid[];
  unavailablePasswords: number;
}

export interface SessionTree {
  version: number;
  nodes: TreeNode[];
  /** Button bar entries for every session. */
  snippets?: Snippet[];
  /** Highlighting rules; absent = built-in defaults. */
  highlights?: HighlightRule[] | null;
  bookmarks?: Bookmark[];
}

/** A folder bookmark; target null = this computer, else "user@host:port". */
export interface Bookmark {
  id: Uuid;
  name: string;
  path: string;
  target: string | null;
}

export interface Snippet {
  id: Uuid;
  name: string;
  /** Line breaks are sent as Enter. */
  text: string;
  /** Press Enter after the text. */
  enter: boolean;
}

export interface HighlightRule {
  id: Uuid;
  pattern: string;
  color: string;
  caseSensitive: boolean;
  enabled: boolean;
}

/** "lost": the connection dropped by itself (not exit / close). */
export type TabState = "connecting" | "authenticating" | "connected" | "disconnected" | "lost" | "failed";

/** What a connection reports; shared by every tab on it. */
export interface ConnInfo {
  connId: string;
  host: string;
  port: number;
  username: string;
  hostKeyAlgorithm: string;
  hostKeyFingerprint: string;
  legacyAlgorithms: boolean;
  kex: string | null;
  cipher: string | null;
  /** null for AEAD ciphers */
  mac: string | null;
  keepaliveSecs: number;
  sessionId: Uuid | null;
  /** "via bastion", "via SOCKS5 proxy p:1080 → bastion"; null when direct. */
  route: string | null;
  autoReconnect: boolean;
}

export type TabEvent =
  | { type: "state"; state: TabState }
  | ({ type: "connected" } & ConnInfo)
  | { type: "cwd"; path: string }
  | { type: "data"; data: string }
  | { type: "error"; message: string; detail: string }
  | { type: "log"; path: string | null }
  | { type: "exit"; code: number | null };

export interface KbdPrompt {
  text: string;
  echo: boolean;
}

export type PromptKind =
  | { kind: "hostKeyUnknown"; host: string; port: number; algorithm: string; fingerprint: string }
  | {
      kind: "hostKeyChanged";
      host: string;
      port: number;
      algorithm: string;
      fingerprint: string;
      oldFingerprint: string;
      knownHostsFile: string;
      line: number;
    }
  | { kind: "password"; userAtHost: string; attempt: number; canSave: boolean }
  | { kind: "passphrase"; keyPath: string; attempt: number; canSave: boolean }
  | { kind: "keyboardInteractive"; name: string; instructions: string; prompts: KbdPrompt[] };

export type Prompt = { id: number; tabId: string } & PromptKind;

export type PromptAnswer =
  | { kind: "cancel" }
  | { kind: "hostKey"; decision: "once" | "save" }
  | { kind: "secret"; value: string; save: boolean }
  | { kind: "responses"; values: string[] }
  | { kind: "ack" };

/** `editor` tabs are UI-only: they use a connection that a terminal or file browser opened. */
export type TabKind = "terminal" | "sftp" | "editor";

export interface ConnectRequest {
  tabId: string;
  kind: TabKind;
  sessionId?: Uuid;
  quick?: { host: string; port: number; username: string };
  /** Open on this live connection instead of logging in again. */
  connId?: string;
  /** Terminal: cd here once the shell starts. */
  startDir?: string;
  runPath?: string;
  cols: number;
  rows: number;
}

export interface SecretStatus {
  password: boolean;
  passphrase: boolean;
  proxyPassword: boolean;
}

export interface AppInfo {
  version: string;
  dataDir: string;
  logDir: string;
  keychainAvailable: boolean;
  keychainError: string | null;
}

// ---- updates (src-tauri/src/updater.rs)
export interface UpdateInfo {
  version: string;
  currentVersion: string;
  notes: string | null;
  date: string | null;
  /** Set when this copy can't install updates itself (e.g. the portable .exe). */
  manualReason: string | null;
}
export type UpdateProgress =
  | { kind: "started"; total: number | null }
  | { kind: "chunk"; downloaded: number }
  | { kind: "installing" };

// ---- files (crates/core/src/fs.rs, src-tauri/src/files.rs)

export type FileKind = "file" | "dir" | "symlink" | "other";

export interface FileEntry {
  name: string;
  path: string;
  kind: FileKind;
  size: number;
  mtime: number | null;
  permissions: number | null;
  owner: string | null;
  group: string | null;
  linkTarget: string | null;
  targetIsDir: boolean;
  hidden: boolean;
}

export interface Listing {
  path: string;
  parent: string | null;
  entries: FileEntry[];
  scpFallback: boolean;
}

export interface LocalPlaces {
  home: string;
  roots: string[];
  temp: string;
  separator: string;
}

export interface DirSize {
  bytes: number;
  files: number;
  dirs: number;
  errors: number;
}

export type Direction = "upload" | "download";

export interface PlanSummary {
  planId: string;
  files: number;
  totalBytes: number;
  conflicts: number;
  conflictExamples: string[];
  skipped: string[];
}

// ---- transfer queue (mirrors sshx_core::queue and src-tauri/src/queue.rs)

export type ItemState = "queued" | "running" | "paused" | "conflict" | "failed" | "done" | "skipped";
export type ConflictChoice = "overwrite" | "overwriteIfNewer" | "resume" | "rename" | "skip";

export interface QueueTarget {
  sessionId: Uuid | null;
  host: string;
  port: number;
  username: string;
}

export interface QueueItem {
  id: number;
  batch: string;
  target: QueueTarget;
  direction: Direction;
  src: string;
  dst: string;
  isDir: boolean;
  size: number;
  mtime: number | null;
  perms: number | null;
  state: ItemState;
  doneBytes: number;
  error: CmdError | null;
  attempts: number;
  started: boolean;
  choice: ConflictChoice | null;
  parent: number | null;
  writtenTo: string | null;
  /** The file at the destination, while in "conflict". */
  existing: { size: number; mtime: number | null } | null;
}

export interface QueueSettings {
  maxRunning: number;
  perConnection: number;
  /** KiB/s; 0 = unlimited. */
  speedLimitKib: number;
  preserveMtime: boolean;
  preservePerms: boolean;
  /** One request at a time, for servers that mishandle pipelining. */
  compatMode: boolean;
  autoRetries: number;
}

export interface QueueLogLine {
  time: number;
  error: boolean;
  text: string;
}

export interface QueueSnapshot {
  items: QueueItem[];
  settings: QueueSettings;
  log: QueueLogLine[];
}

export interface QueueProgress {
  items: { id: number; doneBytes: number; bps: number }[];
  totalBps: number;
}

/** Errors from file commands. */
export interface CmdError {
  message: string;
  detail: string;
  /** `denied`: permission denied (sudo may help); `changed`: the file changed on the server. */
  code?: "denied" | "changed";
}

// ---- editing remote files ----
/** What a file looked like on the server (for "changed since you opened it"). */
export interface Stamp {
  size: number;
  mtime: number | null;
}
export interface EditFile {
  /** Real path (links resolved). */
  path: string;
  text: string;
  bom: boolean;
  stamp: Stamp;
}
export interface SudoStage {
  tmp: string;
  /** Line to type into a terminal (ends with Enter). */
  command: string;
}
export type WatchState = "watching" | "uploading" | "conflict" | "error";
/** A remote file open in an external editor. */
export interface WatchView {
  id: string;
  connId: string;
  server: string;
  remote: string;
  local: string;
  state: WatchState;
  message: string | null;
  uploads: number;
  lastUpload: number | null;
}

// ---- port forwarding ----
export type ForwardKind = "local" | "remote" | "dynamic";
export interface ForwardSpec {
  kind: ForwardKind;
  bindHost: string;
  bindPort: number;
  targetHost: string;
  targetPort: number;
}
/** A forward saved in a session (flattened spec). */
export interface SavedForward extends ForwardSpec {
  id: Uuid;
  name: string;
  autoStart: boolean;
}
export interface TunnelView {
  id: string;
  connId: string;
  server: string;
  sessionId: Uuid | null;
  savedId: Uuid | null;
  name: string;
  spec: ForwardSpec;
  description: string;
  boundPort: number;
  running: boolean;
  error: string | null;
  active: number;
  total: number;
  failed: number;
  sent: number;
  received: number;
  lastError: string | null;
}

// ---- chmod / chown ----
/** Bits to set and to clear; others stay as they are. */
export interface ModeChange {
  set: number;
  clear: number;
}
export type Recurse = "none" | "all" | "filesOnly" | "dirsOnly";
export interface AttrRequest {
  mode: ModeChange | null;
  owner: string | null;
  group: string | null;
  recurse: Recurse;
}
export interface ChangeReport {
  changed: number;
  skipped: number;
  failed: number;
  errors: [string, string][];
}

// ---- folder compare / sync ----
export type SyncMode = "update" | "mirror";
export interface SyncOptions {
  mode: SyncMode;
  compare: "sizeAndTime" | "sizeOnly";
  toleranceSecs: number;
  includeHidden: boolean;
}
export interface SyncMeta {
  isDir: boolean;
  size: number;
  mtime: number | null;
  perms: number | null;
}
export type SyncActionKind = "create" | "update" | "delete" | "keep";
export interface SyncAction {
  path: string;
  kind: SyncActionKind;
  isDir: boolean;
  src: SyncMeta | null;
  dst: SyncMeta | null;
  reason: string;
}
export interface SyncPreview {
  syncId: string;
  actions: SyncAction[];
  same: number;
  skipped: string[];
}
export interface SyncApplied {
  deleted: number;
  deleteErrors: [string, string][];
  plan: PlanSummary | null;
}
