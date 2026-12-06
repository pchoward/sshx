// The only module that talks to the Rust side. In a plain browser (vite dev
// without Tauri) it falls back to an in-memory mock so the UI can be developed
// and screenshotted without a backend.

import type {
  AppInfo,
  ConnectRequest,
  Prompt,
  PromptAnswer,
  SecretStatus,
  SessionTree,
  TabEvent,
  Uuid,
} from "./types";

export interface Backend {
  appInfo(): Promise<AppInfo>;
  sessionsLoad(): Promise<SessionTree>;
  sessionsSave(tree: SessionTree): Promise<void>;
  secretStatus(sessionId: Uuid): Promise<SecretStatus>;
  secretSet(sessionId: Uuid, kind: "password" | "passphrase", value: string | null): Promise<void>;
  connect(req: ConnectRequest, onEvent: (ev: TabEvent) => void): Promise<void>;
  termInput(tabId: string, data: string, binary?: boolean): void;
  termResize(tabId: string, cols: number, rows: number): void;
  termClose(tabId: string): void;
  logToggle(tabId: string): Promise<string | null>;
  promptAnswer(id: number, answer: PromptAnswer): void;
  onPrompt(cb: (p: Prompt) => void): () => void;
  onPromptClosed(cb: (id: number) => void): () => void;
  pickKeyFile(): Promise<string | null>;
}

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
    sessionsLoad: () => invoke("sessions_load"),
    sessionsSave: (tree) => invoke("sessions_save", { tree }),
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
  };
}

let instance: Promise<Backend> | null = null;

export function backend(): Promise<Backend> {
  if (!instance) {
    instance = isTauri ? tauriBackend() : import("./mock").then((m) => m.mockBackend());
  }
  return instance;
}
