// Port forwarding: the "Tunnels" tab of the bottom dock (running tunnels,
// a session's saved forwards that aren't running, Add tunnel…) and the
// forward editor shared with the session editor.

import { useEffect, useMemo, useState } from "react";
import type { ForwardKind, SavedForward, TunnelView, Uuid } from "../api/types";
import { formatSize } from "../lib/files";
import { findNode } from "../lib/tree";
import { useApp } from "../store/app";
import { defaultForward, forwardProblem, notRunning, specOf, useTunnels } from "../store/tunnels";
import { Modal } from "./Dialogs";

interface LiveConn {
  connId: string;
  label: string;
  sessionId: Uuid | null;
}

/** Open connections (one per connection, whichever tabs share it). */
function useLiveConns(): LiveConn[] {
  const tabs = useApp((s) => s.tabs);
  return useMemo(() => {
    const out = new Map<string, LiveConn>();
    for (const t of tabs)
      if (t.state === "connected" && t.info && !out.has(t.info.connId)) {
        const i = t.info;
        out.set(i.connId, { connId: i.connId, label: `${i.username}@${i.host}${i.port === 22 ? "" : ":" + i.port}`, sessionId: i.sessionId });
      }
    return [...out.values()];
  }, [tabs]);
}

function savedForwards(sessionId: Uuid | null): SavedForward[] {
  if (!sessionId) return [];
  const n = findNode(useApp.getState().tree.nodes, sessionId);
  return n?.type === "session" ? (n.forwards ?? []) : [];
}

export function TunnelsView({ onAdd }: { onAdd: () => void }) {
  const list = useTunnels((s) => s.list);
  const conns = useLiveConns();
  useApp((s) => s.tree); // saved forwards come from the tree
  // Traffic counters: refresh while visible.
  useEffect(() => {
    const t = setInterval(() => useTunnels.getState().refresh(), 1000);
    return () => clearInterval(t);
  }, []);

  const idle = conns.flatMap((c) => notRunning(savedForwards(c.sessionId), c.connId, list).map((f) => ({ c, f })));
  if (!list.length && !idle.length) {
    return (
      <div className="queue-empty muted">
        No tunnels. <button className="link small" onClick={onAdd} disabled={!conns.length}>Add tunnel…</button>
        {!conns.length && " (connect to a server first)"} Forwards saved in a session start when it connects.
      </div>
    );
  }
  return (
    <div className="queue-list" role="table" data-testid="tunnels">
      {list.map((t) => (
        <TunnelRow key={t.id} t={t} />
      ))}
      {idle.map(({ c, f }) => (
        <div key={c.connId + f.id} className="trow idle" role="row">
          <span className="tdot" title="Not running" />
          <span className="tname">{f.name || "(unnamed)"}</span>
          <span className="tdesc">{describe(f)}</span>
          <span className="muted">{c.label}</span>
          <span className="muted">saved, not running</span>
          <span className="qactions">
            <button
              className="link small"
              onClick={async () => {
                const err = await useTunnels.getState().start(c.connId, f.name, specOf(f), f.id);
                if (err) useApp.getState().setError(err);
              }}
            >
              Start
            </button>
          </span>
        </div>
      ))}
    </div>
  );
}

function TunnelRow({ t }: { t: TunnelView }) {
  const state = t.error ? "failed" : t.running ? "running" : "stopped";
  const port = t.spec.bindPort === 0 && t.running ? ` (port ${t.boundPort})` : "";
  return (
    <div className={`trow ${state}`} role="row" data-testid="tunnel-row">
      <span className="tdot" title={state} />
      <span className="tname">{t.name || "(unnamed)"}</span>
      <span className="tdesc" title={t.description}>
        {t.description}
        {port}
      </span>
      <span className="muted">{t.server}</span>
      <span className="tstats">
        {t.error ? (
          <span className="tdanger" title={t.error}>{t.error}</span>
        ) : (
          <>
            {t.active} open · {t.total} total · ↑{formatSize(t.sent)} ↓{formatSize(t.received)}
            {t.failed > 0 && (
              <span className="tdanger" title={t.lastError ?? ""}>
                {" "}· {t.failed} failed
              </span>
            )}
          </>
        )}
      </span>
      <span className="qactions">
        {t.spec.kind === "dynamic" && t.running && (
          <button className="link small" title="Copy the proxy address for a browser or tool" onClick={() => navigator.clipboard?.writeText(`socks5://${t.spec.bindHost}:${t.boundPort}`)}>
            Copy address
          </button>
        )}
        <button className="link small" onClick={() => useTunnels.getState().stop(t.id)}>{t.error ? "Dismiss" : "Stop"}</button>
      </span>
    </div>
  );
}

export function describe(f: SavedForward | TunnelView["spec"]): string {
  const bind = `${f.bindHost}:${f.bindPort || "any"}`;
  if (f.kind === "local") return `L ${bind} → ${f.targetHost}:${f.targetPort}`;
  if (f.kind === "remote") return `R ${bind} (server) → ${f.targetHost}:${f.targetPort}`;
  return `D ${bind} (SOCKS5)`;
}

const KINDS: [ForwardKind, string, string][] = [
  ["local", "Local", "Listen on this computer; the server connects to the target. Example: reach a database that only the server can see."],
  ["remote", "Remote", "The server listens; this computer connects to the target. Example: show a local web app to the server."],
  ["dynamic", "Dynamic (SOCKS)", "A SOCKS5 proxy on this computer; every connection goes out from the server. Point a browser at it."],
];

/** Fields of one forward (used in the Add dialog and the session editor). */
export function ForwardEditor({ f, onChange, compact }: { f: SavedForward; onChange: (f: SavedForward) => void; compact?: boolean }) {
  const up = (p: Partial<SavedForward>) => onChange({ ...f, ...p });
  const num = (v: string) => Math.max(0, Math.min(65535, Number(v.replace(/\D/g, "")) || 0));
  return (
    <div className={`fwd-editor${compact ? " compact" : ""}`} data-testid="forward-editor">
      <div className="fwd-line">
        <select value={f.kind} aria-label="Kind" title={KINDS.find((k) => k[0] === f.kind)?.[2]} onChange={(e) => up({ kind: e.target.value as ForwardKind })}>
          {KINDS.map(([k, label]) => (
            <option key={k} value={k}>{label}</option>
          ))}
        </select>
        <input className="fwd-name" placeholder="Name (optional)" value={f.name} onChange={(e) => up({ name: e.target.value })} />
      </div>
      <div className="fwd-line">
        <span className="fwd-label">{f.kind === "remote" ? "Server listens on" : "Listen on"}</span>
        <input className="fwd-host" aria-label="Listen address" value={f.bindHost} onChange={(e) => up({ bindHost: e.target.value.trim() })} />
        <span>:</span>
        <input className="fwd-port" aria-label="Listen port" placeholder={f.kind === "remote" ? "port" : "0 = any"} value={f.bindPort || ""} onChange={(e) => up({ bindPort: num(e.target.value) })} />
        {f.kind !== "dynamic" && (
          <>
            <span className="fwd-label">→ {f.kind === "remote" ? "this computer connects to" : "server connects to"}</span>
            <input className="fwd-host" aria-label="Target host" value={f.targetHost} onChange={(e) => up({ targetHost: e.target.value.trim() })} />
            <span>:</span>
            <input className="fwd-port" aria-label="Target port" placeholder="port" value={f.targetPort || ""} onChange={(e) => up({ targetPort: num(e.target.value) })} />
          </>
        )}
      </div>
      {!compact && <p className="muted small">{KINDS.find((k) => k[0] === f.kind)?.[2]}</p>}
    </div>
  );
}

export function AddTunnelDialog({ onClose, connId: initial }: { onClose: () => void; connId?: string }) {
  const conns = useLiveConns();
  const [connId, setConnId] = useState(initial && conns.some((c) => c.connId === initial) ? initial : (conns[0]?.connId ?? ""));
  const [f, setF] = useState<SavedForward>(defaultForward);
  const [save, setSave] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const conn = conns.find((c) => c.connId === connId);
  const problem = forwardProblem(f) ?? (conn ? null : "Connect to a server first");

  const go = async () => {
    if (problem || !conn) return;
    setBusy(true);
    setError(null);
    if (save && conn.sessionId) useApp.getState().addForward(conn.sessionId, f);
    const err = await useTunnels.getState().start(conn.connId, f.name, specOf(f), save ? f.id : null);
    setBusy(false);
    if (err) setError(err);
    else onClose();
  };

  return (
    <Modal
      title="Add tunnel"
      onClose={onClose}
      footer={
        <>
          <button onClick={onClose}>Cancel</button>
          <button className="primary" disabled={!!problem || busy} onClick={go} title={problem ?? ""}>Start</button>
        </>
      }
    >
      <label className="field">
        <span>Connection</span>
        <div className="field-ctl">
          <select value={connId} onChange={(e) => setConnId(e.target.value)}>
            {conns.map((c) => (
              <option key={c.connId} value={c.connId}>{c.label}</option>
            ))}
          </select>
        </div>
      </label>
      <ForwardEditor f={f} onChange={setF} />
      {conn?.sessionId && (
        <label className="check">
          <input type="checkbox" checked={save} onChange={(e) => setSave(e.target.checked)} />
          Save in the session and start it on every connect
        </label>
      )}
      {(error || problem) && <p className={error ? "tdanger" : "muted small"}>{error ?? problem}</p>}
    </Modal>
  );
}

/** Saved forwards list for the session editor. */
export function SessionForwards({ forwards, onChange }: { forwards: SavedForward[]; onChange: (f: SavedForward[]) => void }) {
  return (
    <div className="fwd-list">
      {forwards.length === 0 && <p className="muted">No port forwards. They start when the session connects, and can be started and stopped in the Tunnels panel.</p>}
      {forwards.map((f, i) => {
        const problem = forwardProblem(f);
        return (
          <div key={f.id} className="fwd-item">
            <ForwardEditor compact f={f} onChange={(n) => onChange(forwards.map((x, j) => (j === i ? n : x)))} />
            <div className="fwd-line">
              <label className="check">
                <input type="checkbox" checked={f.autoStart} onChange={(e) => onChange(forwards.map((x, j) => (j === i ? { ...x, autoStart: e.target.checked } : x)))} />
                Start on connect
              </label>
              {problem && <span className="tdanger small">{problem}</span>}
              <span className="spacer" />
              <button className="link small" onClick={() => onChange(forwards.filter((_, j) => j !== i))}>Remove</button>
            </div>
          </div>
        );
      })}
      <button onClick={() => onChange([...forwards, defaultForward()])}>Add forward</button>
    </div>
  );
}
