import { useEffect, useState } from "react";
import { EditorView } from "./components/EditorView";
import { useApp } from "./store/app";
import { SessionTree } from "./components/SessionTree";
import { StatusBar, TabBar, TabOverlay, Toolbar } from "./components/Chrome";
import { TerminalView } from "./components/TerminalView";
import { SftpView } from "./components/SftpView";
import { ConfirmDialog, PromptDialog, SessionEditor } from "./components/Dialogs";
import { QueuePanel } from "./components/QueuePanel";
import { ButtonBar } from "./components/ButtonBar";
import { useDrag } from "./lib/drag";

function useDark() {
  const theme = useApp((s) => s.theme);
  const [sys, setSys] = useState(() => window.matchMedia("(prefers-color-scheme: dark)").matches);
  useEffect(() => {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const f = (e: MediaQueryListEvent) => setSys(e.matches);
    mq.addEventListener("change", f);
    return () => mq.removeEventListener("change", f);
  }, []);
  return theme === "system" ? sys : theme === "dark";
}

export function App() {
  const tabs = useApp((s) => s.tabs);
  const activeId = useApp((s) => s.activeTabId);
  const prompts = useApp((s) => s.prompts);
  const collapsed = useApp((s) => s.sidebarCollapsed);
  const buttonBar = useApp((s) => s.buttonBar);
  const error = useApp((s) => s.error);
  const dark = useDark();

  useEffect(() => {
    useApp.getState().init();
  }, []);

  useEffect(() => {
    document.documentElement.dataset.theme = dark ? "dark" : "light";
  }, [dark]);

  // Global shortcuts. The terminal handles its own Ctrl+Shift+C/V/F.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const s = useApp.getState();
      if (e.ctrlKey && e.shiftKey && e.code === "KeyT") {
        e.preventDefault();
        s.newSessionDialog();
      } else if (e.ctrlKey && e.shiftKey && e.code === "KeyW" && s.activeTabId) {
        e.preventDefault();
        s.closeTab(s.activeTabId);
      } else if (e.ctrlKey && e.altKey && e.code === "KeyS" && !e.getModifierState("AltGraph")) {
        // AltGr is Ctrl+Alt on Windows; AltGr+S types a letter on some layouts.
        e.preventDefault();
        const t = s.tabs.find((x) => x.id === s.activeTabId);
        if (t?.kind === "terminal") s.openLinkedSftp(t.id);
        else if (t?.linkedTo) s.activateTab(t.linkedTo);
      } else if (e.ctrlKey && e.code === "Tab" && s.tabs.length > 1) {
        e.preventDefault();
        const i = s.tabs.findIndex((t) => t.id === s.activeTabId);
        const n = (i + (e.shiftKey ? -1 : 1) + s.tabs.length) % s.tabs.length;
        s.activateTab(s.tabs[n].id);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  const prompt = prompts[0];

  return (
    <div className="app">
      <Toolbar />
      <div className="main">
        {!collapsed && <SessionTree />}
        <div className="workspace">
          <TabBar />
          {buttonBar && <ButtonBar />}
          <div className="panes">
            {tabs.length === 0 && (
              <div className="empty">
                <h2>sshx</h2>
                <p>Double-click a saved session, or use Quick connect above.</p>
                <p className="muted small">Ctrl+Shift+T new session · Ctrl+Tab next tab · Ctrl+Shift+W close tab · Ctrl+Shift+F find · Ctrl+Alt+S files</p>
              </div>
            )}
            {tabs.map((t) => (
              <div key={t.id} className="pane" style={{ display: t.id === activeId ? "flex" : "none" }}>
                {t.kind === "editor" ? (
                  <EditorView tab={t} active={t.id === activeId} dark={dark} />
                ) : t.kind === "sftp" ? (
                  <SftpView tab={t} active={t.id === activeId} />
                ) : (
                  <TerminalView tab={t} active={t.id === activeId} dark={dark} />
                )}
                {t.id === activeId && <TabOverlay tab={t} />}
              </div>
            ))}
          </div>
        </div>
      </div>
      <QueuePanel />
      <StatusBar />
      {error && (
        <div className="toast" role="alert">
          <span>{error}</span>
          <button onClick={() => useApp.getState().setError(null)}>×</button>
        </div>
      )}
      {prompt && <PromptDialog key={prompt.id} prompt={prompt} />}
      <SessionEditor />
      <ConfirmDialog />
      <DragGhost />
    </div>
  );
}

function DragGhost() {
  const d = useDrag((s) => s.drag);
  if (!d || !d.label) return null;
  return (
    <div className="drag-ghost" style={{ left: d.x + 12, top: d.y + 8 }}>
      {d.label}
    </div>
  );
}
