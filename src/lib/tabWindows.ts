import { isTauri } from "../api/backend";
import { watchDetachedTerminal } from "../components/TerminalView";
import { rememberRemotePath, useApp } from "../store/app";
import { detachedEvents, detachedPrefix, type DetachedAction, type DetachedSnapshot } from "./detachedProtocol";

const openWindows = new Set<string>();

export async function detachTabWindow(id: string) {
  if (!isTauri || openWindows.has(id)) return;
  const tab = useApp.getState().tabs.find((t) => t.id === id);
  if (!tab) return;
  if (tab.kind === "editor" && tab.dirty) {
    useApp.getState().setError("Save the editor before moving it to another window.");
    return;
  }
  openWindows.add(id);
  const label = detachedPrefix + id;
  const unlisten: (() => void)[] = [];
  let sent = Promise.resolve();
  let attached = false;
  const dispose = () => {
    if (!openWindows.delete(id)) return;
    for (const stop of unlisten) stop();
    if (attached) useApp.getState().reattachTab(id);
  };
  try {
    const { WebviewWindow, getCurrentWebviewWindow } = await import("@tauri-apps/api/webviewWindow");
    const { emitTo } = await import("@tauri-apps/api/event");
    const mainWindow = getCurrentWebviewWindow();
    const send = <T,>(event: string, payload: T) => {
      sent = sent.then(() => emitTo(label, event, payload)).catch(() => {});
    };
    const snapshot = (state: ReturnType<typeof useApp.getState>) => {
      const tab = state.tabs.find((candidate) => candidate.id === id);
      if (!tab) return;
      const prompt = state.prompts[0];
      const payload: DetachedSnapshot = {
        tab,
        tree: state.tree,
        prompt: prompt?.tabId === id ? prompt : null,
        info: state.info,
        theme: state.theme,
        terminalScheme: state.terminalScheme,
      };
      send(detachedEvents.snapshot, payload);
    };
    unlisten.push(await mainWindow.listen<{ id: string }>(detachedEvents.ready, ({ payload }) => {
      if (payload.id !== id || !openWindows.has(id) || attached) return;
      attached = true;
      useApp.getState().detachTab(id);
      snapshot(useApp.getState());
      if (tab.kind === "terminal") {
        unlisten.push(watchDetachedTerminal(id, (frame) => send(detachedEvents.terminal, frame)));
      }
      unlisten.push(useApp.subscribe((state, previous) => {
        if (
          state.tabs.find((t) => t.id === id) !== previous.tabs.find((t) => t.id === id)
          || state.prompts[0] !== previous.prompts[0]
          || state.tree !== previous.tree
          || state.theme !== previous.theme
          || state.terminalScheme !== previous.terminalScheme
        ) snapshot(state);
      }));
    }));
    unlisten.push(await mainWindow.listen<{ id: string; action: DetachedAction }>(detachedEvents.action, ({ payload }) => {
      if (payload.id !== id || !attached) return;
      const state = useApp.getState();
      const action = payload.action;
      switch (action.type) {
        case "focusMain": void mainWindow.setFocus().catch(() => {}); break;
        case "openFiles": void mainWindow.setFocus().catch(() => {}); void state.openLinkedSftp(id); break;
        case "openEditor": void mainWindow.setFocus().catch(() => {}); state.openEditor(id, action.path); break;
        case "openTerminal": void mainWindow.setFocus().catch(() => {}); state.openTerminalHere(id, action.path); break;
        case "runFile": void mainWindow.setFocus().catch(() => {}); state.runRemoteFile(id, action.path); break;
        case "reconnect": state.reconnect(id); break;
        case "disconnect": state.disconnect(id); break;
        case "bookmark": state.toggleBookmark(action.target, action.path); break;
        case "remotePath": rememberRemotePath(id, action.path); break;
        case "follow": state.setFollow(id, action.on); break;
        case "prompt": {
          if (state.prompts[0]?.tabId === id && state.prompts[0].id === action.id) {
            state.answerPrompt(action.id, action.answer);
          }
          break;
        }
      }
    }));
    const child = new WebviewWindow(label, {
      url: "index.html",
      title: `${tab.title} – sshx`,
      width: 960,
      height: 660,
      minWidth: 500,
      minHeight: 330,
    });
    unlisten.push(await child.once("tauri://destroyed", dispose));
    unlisten.push(await child.once("tauri://error", ({ payload }) => {
      dispose();
      useApp.getState().setError(`Could not open tab window: ${String(payload)}`);
    }));
  } catch (error) {
    dispose();
    useApp.getState().setError(String(error));
  }
}
