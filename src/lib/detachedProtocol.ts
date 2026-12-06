import type { AppInfo, Prompt, SessionTree } from "../api/types";
import type { Tab, Theme } from "../store/app";
import type { TerminalScheme } from "./terminalSchemes";

export const detachedPrefix = "session-tab-";
export const detachedEvents = {
  ready: "sshx-tab-window-ready",
  snapshot: "sshx-tab-window-snapshot",
  terminal: "sshx-tab-window-terminal",
  action: "sshx-tab-window-action",
} as const;

export interface DetachedSnapshot {
  tab: Tab;
  tree: SessionTree;
  prompt: Prompt | null;
  info: AppInfo | null;
  theme: Theme;
  terminalScheme: TerminalScheme | null;
}

export type TerminalFrame =
  | { kind: "snapshot"; content: string; cols: number; rows: number }
  | { kind: "data"; data: string };

export type DetachedAction =
  | { type: "openFiles" | "focusMain" | "reconnect" | "disconnect" }
  | { type: "openEditor" | "openTerminal" | "runFile"; path: string }
  | { type: "bookmark"; target: string | null; path: string }
  | { type: "remotePath"; path: string }
  | { type: "follow"; on: boolean }
  | { type: "prompt"; id: number; answer: import("../api/types").PromptAnswer };

// One ordered stream per detached window. The initial terminal snapshot can
// arrive before React has mounted the renderer.
let onFrame: ((frame: TerminalFrame) => void) | undefined;
const frames: TerminalFrame[] = [];

export function receiveFrame(frame: TerminalFrame) {
  if (onFrame) onFrame(frame);
  else frames.push(frame);
}

export function subscribeFrames(listener: (frame: TerminalFrame) => void) {
  onFrame = listener;
  for (const frame of frames.splice(0)) listener(frame);
  return () => { if (onFrame === listener) onFrame = undefined; };
}
