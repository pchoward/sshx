// Toolbar (quick connect + actions), tab bar, status bar and per-tab overlays.

import { useState } from "react";
import { useApp, type Tab } from "../store/app";
import { parseTarget } from "../lib/tree";
import { IconPlay, IconRecord, IconRefresh, IconSearch, IconSidebar, IconStop, IconTheme } from "./Icons";

export function Toolbar() {
  const [host, setHost] = useState("");
  const [user, setUser] = useState("");
  const [port, setPort] = useState("22");
  const a = useApp.getState();
  const active = useApp((s) => s.tabs.find((t) => t.id === s.activeTabId));
  const theme = useApp((s) => s.theme);

  const go = () => {
    const t = parseTarget(host, user, Number(port) || 22);
    if (t.host) a.quickConnect(t.host, t.port, t.username);
  };
  const live = active && (active.state === "connected" || active.state === "connecting" || active.state === "authenticating");

  return (
    <div className="toolbar">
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
      <button className="icon" title="Disconnect" disabled={!live} onClick={() => active && a.disconnect(active.id)}><IconStop /></button>
      <button className="icon" title="Reconnect" disabled={!active || !!live} onClick={() => active && a.reconnect(active.id)}><IconRefresh /></button>
      <button
        className="icon"
        title={active?.logPath ? `Stop logging (${active.logPath})` : "Start logging"}
        disabled={!active || active.state !== "connected"}
        onClick={() => active && a.toggleLog(active.id)}
      >
        <IconRecord on={!!active?.logPath} />
      </button>
      <button className="icon" title="Find in scrollback (Ctrl+Shift+F)" disabled={!active} onClick={() => a.setFindOpen(true)}><IconSearch /></button>
      <button
        className="icon"
        title={`Theme: ${theme}`}
        onClick={() => a.setTheme(theme === "system" ? "dark" : theme === "dark" ? "light" : "system")}
      >
        <IconTheme />
      </button>
    </div>
  );
}

const stateLabel: Record<Tab["state"], string> = {
  connecting: "Connecting…",
  authenticating: "Authenticating…",
  connected: "Connected",
  disconnected: "Disconnected",
  failed: "Failed",
};

export function TabBar() {
  const tabs = useApp((s) => s.tabs);
  const activeId = useApp((s) => s.activeTabId);
  const a = useApp.getState();
  const [dragIdx, setDragIdx] = useState<number | null>(null);
  return (
    <div className="tabbar" role="tablist">
      {tabs.map((t, i) => (
        <div
          key={t.id}
          role="tab"
          aria-selected={t.id === activeId}
          className={`tab${t.id === activeId ? " active" : ""}`}
          onMouseDown={(e) => {
            if (e.button === 1) {
              e.preventDefault();
              a.closeTab(t.id);
            } else a.activateTab(t.id);
          }}
          draggable
          onDragStart={() => setDragIdx(i)}
          onDragOver={(e) => e.preventDefault()}
          onDrop={() => {
            if (dragIdx === null || dragIdx === i) return;
            const next = tabs.slice();
            const [m] = next.splice(dragIdx, 1);
            next.splice(i, 0, m);
            useApp.setState({ tabs: next });
            setDragIdx(null);
          }}
          title={`${t.title} — ${stateLabel[t.state]}`}
        >
          <span className={`dot ${t.state}`} />
          <span className="tab-title">{t.title}</span>
          {t.logPath && <span className="rec" title={`Logging to ${t.logPath}`}>●</span>}
          <button className="tab-close" title="Close" onMouseDown={(e) => e.stopPropagation()} onClick={() => a.closeTab(t.id)}>×</button>
        </div>
      ))}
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
      {i?.legacyAlgorithms && <span className="warn" title="This session allows weak legacy algorithms">⚠ legacy algorithms allowed</span>}
      {tab.logPath && <span className="rec" title={tab.logPath}>● logging</span>}
      <span className="spacer" />
      <span className="muted">{tab.terminal.backspace === "bs" ? "BS=^H" : "BS=^?"}</span>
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
  return (
    <div className={`overlay card ${tab.state}`}>
      <div className="overlay-title">{tab.error ? tab.error.message : "The connection was closed."}</div>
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
