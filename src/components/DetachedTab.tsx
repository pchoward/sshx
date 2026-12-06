import { useEffect, useState } from "react";
import { emitTo } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { detachedEvents, receiveFrame, type DetachedAction, type DetachedSnapshot, type TerminalFrame } from "../lib/detachedProtocol";
import { useApp } from "../store/app";
import { onTransfersFinished, useQueue } from "../store/queue";
import { StatusBar, TabOverlay } from "./Chrome";
import { ConfirmDialog, Modal, PromptDialog } from "./Dialogs";
import { EditorView } from "./EditorView";
import { SftpView } from "./SftpView";
import { TerminalView } from "./TerminalView";

export function DetachedTab({ id }: { id: string }) {
  const tab = useApp((state) => state.tabs[0]);
  const prompt = useApp((state) => state.prompts[0]);
  const theme = useApp((state) => state.theme);
  const error = useApp((state) => state.error);
  const [systemDark, setSystemDark] = useState(() => matchMedia("(prefers-color-scheme: dark)").matches);
  const [confirmClose, setConfirmClose] = useState(false);
  const dark = theme === "system" ? systemDark : theme === "dark";
  const close = () => void getCurrentWebviewWindow().close().catch((issue) => useApp.getState().setError(String(issue)));

  useEffect(() => {
    const query = matchMedia("(prefers-color-scheme: dark)");
    const update = () => setSystemDark(query.matches);
    query.addEventListener("change", update);
    return () => query.removeEventListener("change", update);
  }, []);

  useEffect(() => {
    document.documentElement.dataset.theme = dark ? "dark" : "light";
  }, [dark]);

  useEffect(() => {
    const window = getCurrentWebviewWindow();
    const unlisten: (() => void)[] = [];
    let disposed = false;
    const handle = async (listen: Promise<() => void>) => {
      const un = await listen;
      if (disposed) un();
      else unlisten.push(un);
    };
    const send = (action: DetachedAction) => {
      void emitTo("main", detachedEvents.action, { id, action })
        .catch((issue) => useApp.getState().setError(String(issue)));
    };
    useApp.setState({
      reconnect: () => send({ type: "reconnect" }),
      disconnect: () => send({ type: "disconnect" }),
      closeTab: () => void window.close(),
      openLinkedSftp: async () => send({ type: "openFiles" }),
      openEditor: (_tab, path) => send({ type: "openEditor", path }),
      openTerminalHere: (_tab, path) => send({ type: "openTerminal", path }),
      runRemoteFile: (_tab, path) => send({ type: "runFile", path }),
      toggleBookmark: (target, path) => send({ type: "bookmark", target, path }),
      setFollow: (_tab, on) => send({ type: "follow", on }),
      answerPrompt: (id, answer) => send({ type: "prompt", id, answer }),
    });
    const initialize = async () => {
      await Promise.all([
        handle(window.listen<DetachedSnapshot>(detachedEvents.snapshot, ({ payload }) => {
          const local = useApp.getState().tabs[0];
          const tab = { ...payload.tab, dirty: local?.dirty };
          useApp.setState({
            tabs: [tab],
            activeTabId: tab.id,
            tree: payload.tree,
            prompts: payload.prompt ? [payload.prompt] : [],
            info: payload.info,
            theme: payload.theme,
            terminalScheme: payload.terminalScheme,
          });
        })),
        handle(window.listen<TerminalFrame>(detachedEvents.terminal, ({ payload }) => receiveFrame(payload))),
        handle(window.onCloseRequested((event) => {
          if (useApp.getState().tabs[0]?.dirty) {
            event.preventDefault();
            setConfirmClose(true);
          }
        })),
      ]);
      if (!disposed) await emitTo("main", detachedEvents.ready, { id });
    };
    void initialize().catch((issue) => useApp.getState().setError(String(issue)));
    void useQueue.getState().init();
    unlisten.push(onTransfersFinished(() => useApp.getState().bumpFs()));
    return () => { disposed = true; unlisten.forEach((stop) => stop()); };
  }, [id]);

  const focusMain = () => void emitTo("main", detachedEvents.action, { id, action: { type: "focusMain" } });
  const explicitClose = () => {
    setConfirmClose(false);
    useApp.getState().setDirty(id, false);
    close();
  };

  return <div className="app">
    <div className="toolbar">
      <strong>{tab?.title ?? "Opening tab…"}</strong>
      <span className="spacer" />
      <button onClick={focusMain}>Main window</button>
      {tab?.kind === "terminal" && tab.state === "connected" && (
        <button onClick={() => void useApp.getState().openLinkedSftp(id)}>Open files</button>
      )}
      <button onClick={close}>Return tab</button>
    </div>
    <div className="panes">
      {tab && <div className="pane" style={{ display: "flex" }}>
        {tab.kind === "terminal" ? <TerminalView tab={tab} active dark={dark} detached />
          : tab.kind === "sftp" ? <SftpView tab={tab} active detached onRemotePath={(path) => {
            void emitTo("main", detachedEvents.action, { id, action: { type: "remotePath", path } });
          }} />
          : <EditorView tab={tab} active dark={dark} />}
        <TabOverlay tab={tab} />
      </div>}
    </div>
    <StatusBar />
    {error && <div className="toast" role="alert">
      <span>{error}</span>
      <button onClick={() => useApp.getState().setError(null)}>×</button>
    </div>}
    {prompt && <PromptDialog key={prompt.id} prompt={prompt} />}
    <ConfirmDialog />
    {confirmClose && <Modal title="Unsaved changes" onClose={() => setConfirmClose(false)} footer={<>
      <button onClick={() => setConfirmClose(false)}>Keep editing</button>
      <button onClick={explicitClose}>Discard and return tab</button>
    </>}>Save your changes before returning to the main window.</Modal>}
  </div>;
}
