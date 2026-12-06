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
}

export interface Folder {
  type: "folder";
  id: Uuid;
  name: string;
  expanded: boolean;
  children: TreeNode[];
}

export type TreeNode = Folder | SessionConfig;

export interface SessionTree {
  version: number;
  nodes: TreeNode[];
}

export type TabState = "connecting" | "authenticating" | "connected" | "disconnected" | "failed";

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

export type TabKind = "terminal" | "sftp";

export interface ConnectRequest {
  tabId: string;
  kind: TabKind;
  sessionId?: Uuid;
  quick?: { host: string; port: number; username: string };
  /** Open on this live connection instead of logging in again. */
  connId?: string;
  /** Terminal: cd here once the shell starts. */
  startDir?: string;
  cols: number;
  rows: number;
}

export interface SecretStatus {
  password: boolean;
  passphrase: boolean;
}

export interface AppInfo {
  version: string;
  dataDir: string;
  logDir: string;
  keychainAvailable: boolean;
  keychainError: string | null;
}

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

export interface TransferProgress {
  doneBytes: number;
  totalBytes: number;
  doneFiles: number;
  files: number;
  current: string;
}

export type TransferEvent =
  | ({ type: "progress" } & TransferProgress)
  | { type: "done"; error: string | null; detail: string | null; stopped: boolean };

/** Errors from file commands. */
export interface CmdError {
  message: string;
  detail: string;
}
