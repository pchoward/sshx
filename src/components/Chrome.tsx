// Toolbar (quick connect + actions), tab bar, status bar and per-tab overlays.

import { useEffect, useState } from "react";
import { MAX_RETRIES, useApp, type Tab } from "../store/app";
import { parseTarget } from "../lib/tree";
import { beginPointerDrag, consumeDragClick, useDrag } from "../lib/drag";
import { IconBroadcast, IconButtons, IconFiles, IconPlay, IconRecord, IconRefresh, IconSearch, IconSidebar, IconStop, IconTheme } from "./Icons";
import { AppearanceDialog } from "./AppearanceDialog";
import { isTauri } from "../api/backend";
import { detachTabWindow } from "../lib/tabWindows";
import { ImportDialog } from "./ImportDialog";
import { SessionProtectionDialog } from "./SessionProtection";
import { useUpdates } from "../store/updates";

export function Toolbar() {
  const [host, setHost] = useState("");
  const [user, setUser] = useState("");
  const [port, setPort] = useState("22");
  const a = useApp.getState();
  const active = useApp((s) => s.tabs.find((t) => t.id === s.activeTabId));
  const [appearance, setAppearance] = useState(false);
  const [menu, setMenu] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [protectionOpen, setProtectionOpen] = useState(false);
  const buttonBar = useApp((s) => s.buttonBar);
  const broadcast = useApp((s) => s.broadcast);

  const go = () => {
    const t = parseTarget(host, user, Number(port) || 22);
    if (t.host) a.quickConnect(t.host, t.port, t.username);
  };
  const live = active && (active.state === "connected" || active.state === "connecting" || active.state === "authenticating");

  return (
    <div className="toolbar">
      <div className="app-menu">
        <button aria-expanded={menu} onClick={() => setMenu((open) => !open)}>Menu</button>
        {menu && <>
          <div className="menu-backdrop" onClick={() => setMenu(false)} />
          <div className="menu" onKeyDown={(event) => { if (event.key === "Escape") setMenu(false); }}>
            <button autoFocus onClick={() => { setMenu(false); a.newSessionDialog(); }}>New session…</button>
            <button onClick={() => { setMenu(false); setImportOpen(true); }}>Import sessions…</button>
            <button onClick={() => {
              setMenu(false);
              void a.exportSessions().catch((error) => a.setError(String(error)));
            }}>Export sessions…</button>
            <hr />
            <button onClick={() => { setMenu(false); setAppearance(true); }}>Appearance…</button>
            <button onClick={() => { setMenu(false); setProtectionOpen(true); }}>Session protection…</button>
            <button onClick={() => { setMenu(false); useUpdates.getState().openDialog(true); void useUpdates.getState().check(); }}>Check for updates…</button>
            <button disabled={!active} onClick={() => { setMenu(false); if (active) a.closeTab(active.id); }}>Close tab</button>
          </div>
        </>}
      </div>
      <button className="icon" title="Show/hide sessions" onClick={() => a.toggleSidebar()}><IconSidebar /></button>
      <form className="quick" onSubmit={(e) => { e.preventDefault(); go(); }}>
        <span className="quick-label">Quick connect</span>
        <input className="q-host" placeholder="host or user@host:port" value={host} onChange={(e) => setHost(e.target.value)} />
        <input className="q-user" placeholder="user" value={user} onChange={(e) => setUser(e.target.value)} />
        <input className="q-port" placeholder="22" value={port} onChange={(e) => setPort(e.target.value.replace(/\D/g, ""))} />
        <button className="icon primary" type="submit" title="Connect" disabled={!host.trim()}><IconPlay /></button>
        <button
          type="button"
          className="link small"
          title="Save these details as a session"
          disabled={!host.trim()}
          onClick={() => {
            const t = parseTarget(host, user, Number(port) || 22);
            a.newSessionDialog(null, { host: t.host, port: t.port, username: t.username, name: t.host });
          }}
        >
          Save…
        </button>
      </form>
      <div className="spacer" />
      <button
        className="icon"
        title={active?.kind === "sftp" && active.linkedTo ? "Back to the terminal (Ctrl+Alt+S)" : "Open a file browser in the shell's folder (Ctrl+Alt+S)"}
        disabled={!active || (active.kind === "terminal" ? active.state !== "connected" : !active.linkedTo)}
        onClick={() => {
          if (active?.kind === "terminal") a.openLinkedSftp(active.id);
          else if (active?.linkedTo) a.activateTab(active.linkedTo);
        }}
      >
        <IconFiles />
      </button>
      <button className="icon" title="Disconnect" disabled={!live} onClick={() => active && a.disconnect(active.id)}><IconStop /></button>
      <button className="icon" title="Reconnect" disabled={!active || !!live} onClick={() => active && a.reconnect(active.id)}><IconRefresh /></button>
      <button
        className="icon"
        title={active?.logPath ? `Stop logging (${active.logPath})` : "Start logging"}
        disabled={!active || active.kind !== "terminal" || active.state !== "connected"}
        onClick={() => active && a.toggleLog(active.id)}
      >
        <IconRecord on={!!active?.logPath} />
      </button>
      <button
        className={`icon${buttonBar ? " on" : ""}`}
        title={buttonBar ? "Hide the button bar" : "Show the button bar (snippets)"}
        aria-pressed={buttonBar}
        data-testid="toggle-buttonbar"
        onClick={() => a.toggleButtonBar()}
      >
        <IconButtons />
      </button>
      <button
        className={`icon${broadcast ? " on danger" : ""}`}
        title={broadcast ? "Stop sending to all terminals" : "Send typing to all connected terminals"}
        aria-pressed={broadcast}
        data-testid="toggle-broadcast"
        onClick={() => a.setBroadcast(!broadcast)}
      >
        <IconBroadcast />
      </button>
      <button className="icon" title="Find in scrollback (Ctrl+Shift+F)" disabled={!active || active.kind !== "terminal"} onClick={() => a.setFindOpen(true)}><IconSearch /></button>
      <button
        className="icon"
        title="Appearance"
        aria-label="Appearance"
        onClick={() => setAppearance(true)}
      >
        <IconTheme />
      </button>
      {appearance && <AppearanceDialog onClose={() => setAppearance(false)} />}
      {importOpen && <ImportDialog onClose={() => setImportOpen(false)} />}
      {protectionOpen && <SessionProtectionDialog onClose={() => setProtectionOpen(false)} />}
    </div>
  );
}

const stateLabel: Record<Tab["state"], string> = {
  connecting: "Connecting…",
  authenticating: "Authenticating…",
  connected: "Connected",
  disconnected: "Disconnected",
  lost: "Connection lost",
  failed: "Failed",
};

export function TabBar() {
  const allTabs = useApp((s) => s.tabs);
  const detached = useApp((s) => s.detached);
  const tabs = allTabs.filter((tab) => !detached.has(tab.id));
  const activeId = useApp((s) => s.activeTabId);
  const split = useApp((s) => s.split);
  const [paneMenu, setPaneMenu] = useState<{ id: string; x: number; y: number } | null>(null);
  const over = useDrag((s) => s.over);
  const a = useApp.getState();

  // Reorder with pointer events (HTML5 drag is off in the webview, see lib/drag.ts).
  const target = (el: Element | null, x: number) => {
    const t = el?.closest<HTMLElement>("[data-tab-id]");
    if (!t) return null;
    const r = t.getBoundingClientRect();
    return { id: t.dataset.tabId!, after: x > r.left + r.width / 2 };
  };
  const startDrag = (e: React.PointerEvent, id: string, title: string) =>
    beginPointerDrag(e, {
      onStart: () => ({ kind: "tab", label: title, data: id }),
      onMove: (x, _y, el) => {
        const t = target(el, x);
        const k = t ? `tab|${t.id}|${t.after ? "after" : "before"}` : null;
        if (useDrag.getState().over !== k) useDrag.setState({ over: k });
      },
      onDrop: (x, y, el) => {
        const t = target(el, x);
        if (!t) {
          const bar = document.querySelector(".tabbar")?.getBoundingClientRect();
          if (bar && (y > bar.bottom + 35 || y < bar.top - 35)) void detachTabWindow(id);
          return;
        }
        if (t.id === id) return;
        const next = useApp.getState().tabs.slice();
        const from = next.findIndex((x) => x.id === id);
        const [m] = next.splice(from, 1);
        const to = next.findIndex((x) => x.id === t.id) + (t.after ? 1 : 0);
        next.splice(to, 0, m);
        useApp.setState({ tabs: next });
      },
    });

  return (
    <div className="tabbar" role="tablist">
      {tabs.map((t) => (
        <div
          key={t.id}
          role="tab"
          data-tab-id={t.id}
          aria-selected={t.id === activeId}
          tabIndex={t.id === activeId ? 0 : -1}
          className={`tab${t.id === activeId ? " active" : ""}${over === `tab|${t.id}|before` ? " drop-before" : ""}${over === `tab|${t.id}|after` ? " drop-after" : ""}`}
          onPointerDown={(e) => {
            if (e.button === 1) {
              e.preventDefault();
              a.closeTab(t.id);
              return;
            }
            if (e.button !== 0) return;
            a.activateTab(t.id);
            startDrag(e, t.id, t.title);
          }}
          onContextMenu={(event) => {
            event.preventDefault();
            setPaneMenu({ id: t.id, x: Math.min(event.clientX, window.innerWidth - 210), y: event.clientY });
          }}
          onKeyDown={(event) => {
            if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
              event.preventDefault();
              const rect = event.currentTarget.getBoundingClientRect();
              setPaneMenu({ id: t.id, x: Math.min(rect.left, window.innerWidth - 210), y: rect.bottom });
            }
          }}
          onClick={() => consumeDragClick()}
          title={t.kind === "editor" ? `${t.edit?.path}${t.dirty ? " (unsaved)" : ""}` : `${t.title} — ${t.kind === "sftp" ? "files, " : ""}${stateLabel[t.state]}`}
        >
          <span className={`dot ${t.state}`} />
          {t.kind === "sftp" && <span className="tab-kind" aria-label="File browser"><IconFiles /></span>}
          {t.kind === "editor" && <span className="tab-kind" aria-label="Editor">✎</span>}
          <span className="tab-title">{t.title}</span>
          {t.dirty && <span className="tab-dirty" title="Unsaved changes">●</span>}
          {t.logPath && <span className="rec" title={`Logging to ${t.logPath}`}>●</span>}
          <button className="tab-close" title="Close" onPointerDown={(e) => e.stopPropagation()} onClick={() => a.closeTab(t.id)}>×</button>
        </div>
      ))}
      {paneMenu && <>
        <div className="menu-backdrop" onClick={() => setPaneMenu(null)} />
        <div className="menu" style={{ left: paneMenu.x, top: paneMenu.y }} onKeyDown={(event) => {
          if (event.key === "Escape") setPaneMenu(null);
        }}>
          {(["sideBySide", "stacked"] as const).map((direction) => <button
            key={direction}
            autoFocus={direction === "sideBySide"}
            disabled={tabs.length < 2}
            onClick={() => {
              const other = paneMenu.id !== activeId ? paneMenu.id : tabs.find((t) => t.id !== activeId)?.id;
              if (other) a.splitWith(other, direction);
              setPaneMenu(null);
            }}
          >{direction === "sideBySide" ? "Split side by side" : "Split top and bottom"}</button>)}
          {split && <button onClick={() => { a.closeSplit(); setPaneMenu(null); }}>Close split</button>}
          {isTauri && <button onClick={() => {
            void detachTabWindow(paneMenu.id);
            setPaneMenu(null);
          }}>Move to new window</button>}
        </div>
      </>}
    </div>
  );
}

export function StatusBar() {
  const tab = useApp((s) => s.tabs.find((t) => t.id === s.activeTabId));
  const info = useApp((s) => s.info);
  if (!tab) {
    return (
      <div className="statusbar">
        <span>sshx {info?.version}</span>
        {info && !info.keychainAvailable && <span className="warn" title={info.keychainError ?? ""}>Keychain unavailable: passwords can't be saved</span>}
      </div>
    );
  }
  const i = tab.info;
  return (
    <div className="statusbar">
      <span className={`dot ${tab.state}`} />
      <span>{stateLabel[tab.state]}</span>
      {i && <span>{i.username}@{i.host}{i.port !== 22 ? `:${i.port}` : ""}</span>}
      {i && <span className="mono" title={i.hostKeyFingerprint}>{i.hostKeyAlgorithm} {i.hostKeyFingerprint.slice(0, 19)}…</span>}
      {i?.cipher && (
        <span className="mono" title={`Key exchange: ${i.kex}\nCipher: ${i.cipher}${i.mac ? `\nMAC: ${i.mac}` : " (authenticated encryption)"}`}>
          {i.kex} · {i.cipher}{i.mac ? ` · ${i.mac}` : ""}
        </span>
      )}
      {i && i.keepaliveSecs > 0 && <span className="muted">keepalive {i.keepaliveSecs}s</span>}
      {tab.cwd && <span className="status-cwd mono" title={tab.cwd}>{tab.cwd}</span>}
      {i?.route && <span className="muted" data-testid="route" title={i.route}>{i.route}</span>}
      {i?.legacyAlgorithms && <span className="warn" title="This session allows weak legacy algorithms">⚠ legacy algorithms allowed</span>}
      {tab.logPath && <span className="rec" title={tab.logPath}>● logging</span>}
      <span className="spacer" />
      {tab.kind === "sftp" ? (
        <span className="muted">SFTP{tab.linkedTo && tab.follow ? " · following terminal" : ""}</span>
      ) : (
        <span className="muted">{tab.terminal.backspace === "bs" ? "BS=^H" : "BS=^?"}</span>
      )}
    </div>
  );
}

/** Shown over a terminal that is connecting, failed or disconnected. */
export function TabOverlay({ tab }: { tab: Tab }) {
  const a = useApp.getState();
  const [open, setOpen] = useState(false);
  if (tab.state === "connected") return null;
  if (tab.state === "connecting" || tab.state === "authenticating") {
    return <div className="overlay subtle"><div className="spinner" /> {stateLabel[tab.state]}</div>;
  }
  if (tab.retry) return <Reconnecting tab={tab} />;
  return (
    <div className={`overlay card ${tab.state}`}>
      <div className="overlay-title">
        {tab.error ? tab.error.message : tab.state === "lost" ? "The connection was lost." : "The connection was closed."}
      </div>
      {tab.error?.detail && (
        <details open={open} onToggle={(e) => setOpen((e.target as HTMLDetailsElement).open)}>
          <summary>Technical details</summary>
          <pre className="detail selectable">{tab.error.detail}</pre>
        </details>
      )}
      <div className="overlay-actions">
        <button className="primary" onClick={() => a.reconnect(tab.id)}>Reconnect</button>
        <button onClick={() => a.closeTab(tab.id)}>Close tab</button>
      </div>
    </div>
  );
}

/** Auto-reconnect countdown over a tab whose connection dropped. */
function Reconnecting({ tab }: { tab: Tab }) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 250);
    return () => clearInterval(t);
  }, []);
  const a = useApp.getState();
  const r = tab.retry!;
  const secs = Math.max(0, Math.ceil((r.at - now) / 1000));
  const busy = tab.state === "connecting" || tab.state === "authenticating";
  return (
    <div className="overlay card lost" data-testid="reconnecting">
      <div className="overlay-title">The connection was lost.</div>
      <p>
        {busy ? "Reconnecting…" : `Reconnecting in ${secs} s`} (attempt {r.attempt} of {MAX_RETRIES})
        {tab.error && !busy ? <span className="muted"> · last try: {tab.error.message}</span> : null}
      </p>
      <div className="overlay-actions">
        <button className="primary" disabled={busy} onClick={() => a.reconnect(tab.id)}>Reconnect now</button>
        <button onClick={() => a.cancelReconnect(tab.id)}>Stop</button>
        <button onClick={() => a.closeTab(tab.id)}>Close tab</button>
      </div>
    </div>
  );
}

