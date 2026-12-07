import { useEffect, useState, type CSSProperties, type PointerEvent } from "react";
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
import { UnlockSessions } from "./components/SessionProtection";
import { UpdateBanner, UpdateDialog } from "./components/Updates";
import { useUpdates } from "./store/updates";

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
  const split = useApp((s) => s.split);
  const detached = useApp((s) => s.detached);
  const editorReloads = useApp((s) => s.editorReloads);
  const sessionProtection = useApp((s) => s.sessionProtection);
  const prompts = useApp((s) => s.prompts);
  const collapsed = useApp((s) => s.sidebarCollapsed);
  const buttonBar = useApp((s) => s.buttonBar);
  const error = useApp((s) => s.error);
  const dark = useDark();

  useEffect(() => {
    useApp.getState().init();
    // Quietly look for a newer version a few seconds after start (errors stay silent).
    if (!useUpdates.getState().auto) return;
    const timer = setTimeout(() => void useUpdates.getState().check(), 5000);
    return () => clearTimeout(timer);
  }, []);

  useEffect(() => {
    document.documentElement.dataset.theme = dark ? "dark" : "light";
  }, [dark]);

  // Global shortcuts. The terminal handles its own Ctrl+Shift+C/V/F.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const s = useApp.getState();
      if (!s.sessionProtection || s.sessionProtection === "locked") return;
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
      } else if (e.ctrlKey && e.code === "Tab") {
        const tabs = s.tabs.filter((tab) => !s.detached.has(tab.id));
        if (tabs.length < 2) return;
        e.preventDefault();
        const i = tabs.findIndex((t) => t.id === s.activeTabId);
        const n = (i + (e.shiftKey ? -1 : 1) + tabs.length) % tabs.length;
        s.activateTab(tabs[n].id);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  const prompt = prompts[0] && !detached.has(prompts[0].tabId) ? prompts[0] : null;
  const splitPercent = (split?.ratio ?? 0.5) * 100;
  const sideBySide = split?.direction === "sideBySide";
  const resize = (event: PointerEvent<HTMLDivElement>) => {
    if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
    const rect = event.currentTarget.parentElement!.getBoundingClientRect();
    useApp.getState().resizeSplit(sideBySide
      ? (event.clientX - rect.left) / rect.width
      : (event.clientY - rect.top) / rect.height);
  };
  if (!sessionProtection) return <div className="app"><div className="empty" role="status">{error ?? "Loading saved sessions…"}</div></div>;
  if (sessionProtection === "locked") return <div className="app"><UnlockSessions /></div>;

  return (
    <div className="app">
      <Toolbar />
      <UpdateBanner />
      <UpdateDialog />
      <div className="main">
        {!collapsed && <SessionTree />}
        <div className="workspace">
          <TabBar />
          {buttonBar && <ButtonBar />}
          <div className="panes">
            {tabs.every((tab) => detached.has(tab.id)) && (
              <div className="empty">
                <h2>sshx</h2>
                <p>Double-click a saved session, or use Quick connect above.</p>
                <p className="muted small">Ctrl+Shift+T new session · Ctrl+Tab next tab · Ctrl+Shift+W close tab · Ctrl+Shift+F find · Ctrl+Alt+S files</p>
              </div>
            )}
            {tabs.map((t) => {
              const active = t.id === activeId;
              const first = t.id === split?.first;
              const second = t.id === split?.second;
              const visible = !detached.has(t.id) && (split ? first || second : active);
              const style: CSSProperties = { display: visible ? "flex" : "none" };
              if (split && visible) {
                const edge = `calc(${splitPercent}% + 3px)`;
                const extent = `calc(${100 - splitPercent}% + 3px)`;
                style.inset = sideBySide
                  ? first ? `0 ${extent} 0 0` : `0 0 0 ${edge}`
                  : first ? `0 0 ${extent} 0` : `${edge} 0 0 0`;
              }
              const focus = () => { if (visible && !active) useApp.getState().activateTab(t.id); };
              return <div key={t.id} className="pane" style={style} onPointerDownCapture={focus} onFocusCapture={focus}>
                {t.kind === "editor" ? (
                  <EditorView key={editorReloads[t.id] ?? 0} tab={t} active={active} dark={dark} />
                ) : t.kind === "sftp" ? (
                  <SftpView tab={t} active={visible} />
                ) : (
                  <TerminalView tab={t} active={active} visible={visible} dark={dark} />
                )}
                {visible && <TabOverlay tab={t} />}
              </div>;
            })}
            {split && <div
              className={`pane-divider ${sideBySide ? "vertical" : "horizontal"}`}
              role="separator"
              aria-label="Resize split panes"
              aria-orientation={sideBySide ? "vertical" : "horizontal"}
              aria-valuemin={20}
              aria-valuemax={80}
              aria-valuenow={Math.round(splitPercent)}
              tabIndex={0}
              style={sideBySide ? { left: `calc(${splitPercent}% - 3px)` } : { top: `calc(${splitPercent}% - 3px)` }}
              onPointerDown={(event) => { event.currentTarget.setPointerCapture(event.pointerId); }}
              onPointerMove={resize}
              onKeyDown={(event) => {
                const decrease = sideBySide ? "ArrowLeft" : "ArrowUp";
                const increase = sideBySide ? "ArrowRight" : "ArrowDown";
                if (event.key === decrease || event.key === increase) {
                  event.preventDefault();
                  useApp.getState().resizeSplit(split.ratio + (event.key === increase ? 0.05 : -0.05));
                }
              }}
            />}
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
