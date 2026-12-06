// FileZilla-style transfer queue at the bottom of the window: Queued |
// Failed | Successful | Log, with per-item and bulk actions, settings, and
// the per-file "already exists" dialog.

import { useEffect, useState } from "react";
import { useWatches } from "../store/watches";
import { EditorCommandDialog, WatchesView } from "./WatchesView";
import type { ConflictChoice, QueueItem, QueueSettings } from "../api/types";
import { baseName, formatDate, formatEta, formatSize } from "../lib/files";
import { itemsFor, nextConflict, remaining, useQueue, type QueueTab } from "../store/queue";
import { useApp } from "../store/app";
import { findNode } from "../lib/tree";
import { Modal } from "./Dialogs";
import { IconChevron, IconDownload, IconUpload } from "./Icons";
import { AddTunnelDialog, TunnelsView } from "./TunnelsPanel";
import { useTunnels } from "../store/tunnels";

const MAX_ROWS = 500;

export function QueuePanel() {
  const q = useQueue();
  useEffect(() => {
    useQueue.getState().init();
    useTunnels.getState().init();
    useWatches.getState().init();
  }, []);
  const [showSettings, setShowSettings] = useState(false);
  const [addTunnel, setAddTunnel] = useState(false);
  const tunnelsUp = useTunnels((s) => s.list.filter((t) => t.running).length);
  const watching = useWatches((s) => s.list.length);
  const [editorCmd, setEditorCmd] = useState(false);
  const activeConn = useApp((s) => s.tabs.find((t) => t.id === s.activeTabId)?.info?.connId);

  const queued = itemsFor(q.items, "queued");
  const failed = itemsFor(q.items, "failed");
  const done = itemsFor(q.items, "done");
  const left = remaining(q.items, q.live);
  const running = queued.filter((i) => i.state === "running").length;
  const paused = queued.filter((i) => i.state === "paused");

  const head = (
    <div className="queue-head">
      <button className="icon" title={q.open ? "Hide transfers" : "Show transfers"} onClick={() => q.setOpen(!q.open)}>
        <IconChevron open={q.open} up />
      </button>
      <div className="seg" role="tablist" aria-label="Transfers">
        {(
          [
            ["queued", `Queued (${queued.filter((i) => !i.isDir).length + q.preparing.length})`],
            ["failed", `Failed (${failed.length})`],
            ["done", `Successful (${done.length})`],
            ["log", "Log"],
            ["tunnels", tunnelsUp ? `Tunnels (${tunnelsUp})` : "Tunnels"],
            ["editing", watching ? `Editing (${watching})` : "Editing"],
          ] as [QueueTab, string][]
        ).map(([t, label]) => (
          <button
            key={t}
            role="tab"
            aria-selected={q.open && q.tab === t}
            className={q.open && q.tab === t ? "on" : ""}
            data-testid={`queue-tab-${t}`}
            onClick={() => {
              q.setTab(t);
              q.setOpen(true);
            }}
          >
            {label}
          </button>
        ))}
      </div>
      {left.files > 0 && (
        <span className="muted queue-summary" data-testid="queue-summary">
          {running > 0 ? `${running} running · ` : ""}
          {left.files} file{left.files === 1 ? "" : "s"}, {formatSize(left.bytes)} left
          {q.totalBps > 0 ? ` · ${formatSize(q.totalBps)}/s · ${formatEta(left.bytes, q.totalBps)}` : ""}
        </span>
      )}
      <span className="spacer" />
      {q.open && q.tab === "queued" && queued.length > 0 && (
        <>
          {paused.length > 0 && (
            <button className="link small" onClick={() => q.resume(paused.map((i) => i.id))}>Resume all</button>
          )}
          {paused.length < queued.length && (
            <button className="link small" onClick={() => q.pause(queued.map((i) => i.id))}>Pause all</button>
          )}
          <button className="link small" onClick={() => q.cancel(queued.map((i) => i.id))}>Cancel all</button>
        </>
      )}
      {q.open && q.tab === "failed" && failed.length > 0 && (
        <>
          <button className="link small" onClick={() => q.resume(failed.map((i) => i.id))}>Retry all</button>
          <button className="link small" onClick={() => q.clear(["failed"])}>Clear</button>
        </>
      )}
      {q.open && q.tab === "done" && done.length > 0 && (
        <button className="link small" onClick={() => q.clear(["done", "skipped"])}>Clear successful</button>
      )}
      {q.open && q.tab === "tunnels" && (
        <button className="link small" data-testid="add-tunnel" onClick={() => setAddTunnel(true)}>Add tunnel…</button>
      )}
      {q.open && q.tab === "editing" && (
        <button className="link small" onClick={() => setEditorCmd(true)}>External editor…</button>
      )}
      {q.settings?.speedLimitKib ? <span className="muted small">limit {formatSize(q.settings.speedLimitKib * 1024)}/s</span> : null}
      <button className="link small" onClick={() => setShowSettings(true)}>Settings…</button>
    </div>
  );

  return (
    <div className={`queue${q.open ? " open" : ""}`} data-testid="queue">
      {head}
      {q.open && (
        <div className="queue-body">
          {q.tab === "editing" ? (
            <WatchesView />
          ) : q.tab === "tunnels" ? (
            <TunnelsView onAdd={() => setAddTunnel(true)} />
          ) : q.tab === "log" ? (
            <QueueLog />
          ) : (
            <QueueList tab={q.tab} items={q.tab === "queued" ? queued : q.tab === "failed" ? failed : done} />
          )}
        </div>
      )}
      {showSettings && q.settings && <SettingsDialog settings={q.settings} onClose={() => setShowSettings(false)} />}
      <QueueConflictDialog />
      {editorCmd && <EditorCommandDialog onClose={() => setEditorCmd(false)} />}
      {addTunnel && <AddTunnelDialog connId={activeConn} onClose={() => setAddTunnel(false)} />}
    </div>
  );
}

function QueueList({ tab, items }: { tab: QueueTab; items: QueueItem[] }) {
  const preparing = useQueue((s) => s.preparing);
  const shown = items.slice(0, MAX_ROWS);
  if (!items.length && !(tab === "queued" && preparing.length)) {
    return <div className="queue-empty muted">{tab === "queued" ? "Nothing waiting. Drag files between the panes to copy them." : tab === "failed" ? "No failed transfers." : "No finished transfers yet."}</div>;
  }
  return (
    <div className="queue-list" role="table">
      {tab === "queued" &&
        preparing.map((p) => (
          <div key={p.id} className={`qrow preparing${p.error ? " failed" : ""}`} role="row">
            <span className="qdir" />
            <span className="qname" title={p.label}>{p.label}</span>
            <span className="qstatus">{p.error ? p.error.message : "Listing folders…"}</span>
            <span className="qactions">
              {p.error ? (
                <button className="link small" onClick={() => useQueue.getState().dismissPreparing(p.id)}>Dismiss</button>
              ) : (
                <button className="link small" onClick={() => useQueue.getState().stopPreparing(p.id)}>Cancel</button>
              )}
            </span>
          </div>
        ))}
      {shown.map((i) => (
        <QueueRow key={i.id} item={i} />
      ))}
      {items.length > MAX_ROWS && <div className="queue-empty muted">… and {items.length - MAX_ROWS} more</div>}
    </div>
  );
}

const stateLabel: Record<QueueItem["state"], string> = {
  queued: "Waiting",
  running: "",
  paused: "Paused",
  conflict: "Already exists: waiting for your answer",
  failed: "Failed",
  done: "Done",
  skipped: "Skipped",
};

/** Is a tab connected to this item's server? (The queue only runs on open connections.) */
const useConnected = (t: QueueItem["target"]) =>
  useApp((s) =>
    s.tabs.some(
      (tab) => tab.state === "connected" && tab.info?.host === t.host && tab.info.port === t.port && tab.info.username === t.username,
    ),
  );

/** Open the saved session (or a quick connection) for a waiting item's server. */
function connectTo(t: QueueItem["target"]) {
  const a = useApp.getState();
  if (t.sessionId && findNode(a.tree.nodes, t.sessionId)?.type === "session") a.openSession(t.sessionId, "sftp");
  else a.quickConnect(t.host, t.port, t.username);
}

function QueueRow({ item: i }: { item: QueueItem }) {
  const live = useQueue((s) => s.live.get(i.id));
  const connected = useConnected(i.target);
  const [open, setOpen] = useState(false);
  const q = useQueue.getState();
  const doneBytes = live?.doneBytes ?? i.doneBytes;
  const pct = i.size ? Math.min(100, (doneBytes / i.size) * 100) : i.state === "done" ? 100 : 0;
  const up = i.direction === "upload";
  const [local, remote] = up ? [i.src, i.writtenTo ?? i.dst] : [i.writtenTo ?? i.dst, i.src];
  const server = `${i.target.username}@${i.target.host}${i.target.port !== 22 ? ":" + i.target.port : ""}`;
  let status = stateLabel[i.state];
  if (i.state === "running") {
    status = i.isDir ? "Creating folder" : `${formatSize(doneBytes)} of ${formatSize(i.size)}`;
    if (live && live.bps > 0) status += ` · ${formatSize(live.bps)}/s · ${formatEta(i.size - doneBytes, live.bps)}`;
  } else if (i.state === "failed" && i.error) status = i.error.message;
  else if (i.state === "queued" && !connected) status = `Waiting for a connection to ${server}`;
  else if (i.state === "queued" && i.error) status = `Will retry: ${i.error.message}`;
  else if (i.state === "queued" && i.started) status = `Waiting (resumes at ${formatSize(i.doneBytes)})`;
  else if (i.state === "done" && i.writtenTo) status = `Done, saved as ${baseName(i.writtenTo)}`;

  return (
    <div className={`qrow ${i.state}`} role="row" data-state={i.state} data-testid="queue-row" title={`${local}\n${up ? "→" : "←"} ${server}:${remote}`}>
      <span className="qdir" title={up ? "Upload" : "Download"}>{up ? <IconUpload /> : <IconDownload />}</span>
      <span className="qname">
        <span className="qfile">{baseName(i.src)}{i.isDir ? "/" : ""}</span>
        <span className="muted small qpath">{up ? `→ ${server}:${parentOf(remote)}` : `→ ${parentOf(local)}`}</span>
      </span>
      <span className="qsize muted">{i.isDir ? "" : formatSize(i.size)}</span>
      <div className="bar"><div style={{ width: `${pct}%` }} /></div>
      <span className="qstatus" title={i.error?.detail || status}>{status}</span>
      <span className="qactions">
        {(i.state === "queued" || i.state === "running") && (
          <button className="link small" onClick={() => q.pause([i.id])}>Pause</button>
        )}
        {i.state === "queued" && !connected && (
          <button className="link small" onClick={() => connectTo(i.target)} title="Items wait for an open connection; they never connect on their own">
            Connect
          </button>
        )}
        {i.state === "paused" && <button className="link small" onClick={() => q.resume([i.id])}>Resume</button>}
        {i.state === "failed" && <button className="link small" onClick={() => q.resume([i.id])}>Retry</button>}
        {i.state === "conflict" && (
          <button
            className="link small"
            onClick={() => useQueue.setState((s) => ({ deferred: new Set([...s.deferred].filter((d) => d !== i.id)) }))}
          >
            Answer…
          </button>
        )}
        {i.state === "failed" && i.error?.detail && (
          <button className="link small" onClick={() => setOpen((v) => !v)}>{open ? "Hide" : "Details"}</button>
        )}
        {!["done", "skipped"].includes(i.state) && (
          <button className="link small" onClick={() => q.cancel([i.id])}>Cancel</button>
        )}
      </span>
      {open && <pre className="detail selectable">{i.error?.detail}</pre>}
    </div>
  );
}

const parentOf = (p: string) => p.replace(/[\\/][^\\/]*$/, "") || "/";

function QueueLog() {
  const log = useQueue((s) => s.log);
  return (
    <div className="queue-log selectable" data-testid="queue-log">
      {log.length === 0 && <div className="muted">Nothing yet.</div>}
      {log
        .slice()
        .reverse()
        .map((l, n) => (
          <div key={log.length - n} className={l.error ? "err" : ""}>
            <span className="muted">{new Date(l.time).toLocaleTimeString()}</span> {l.text}
          </div>
        ))}
    </div>
  );
}

// ---------------------------------------------------------------- settings

function SettingsDialog({ settings, onClose }: { settings: QueueSettings; onClose: () => void }) {
  const [s, setS] = useState(settings);
  const num = (v: string, min: number, max: number) => Math.min(max, Math.max(min, Math.floor(Number(v) || 0)));
  const save = () => {
    useQueue.getState().setSettings(s);
    onClose();
  };
  return (
    <Modal
      title="Transfer settings"
      onClose={onClose}
      footer={
        <>
          <button onClick={onClose}>Cancel</button>
          <button className="primary" onClick={save} data-testid="queue-settings-save">Save</button>
        </>
      }
    >
      <div className="form">
        <label className="field">
          <span>Transfers at once</span>
          <input type="number" min={1} max={10} value={s.maxRunning} onChange={(e) => setS({ ...s, maxRunning: num(e.target.value, 1, 10) })} />
        </label>
        <label className="field">
          <span>At once per server</span>
          <input type="number" min={1} max={10} value={s.perConnection} onChange={(e) => setS({ ...s, perConnection: num(e.target.value, 1, 10) })} />
        </label>
        <label className="field">
          <span>Speed limit (KB/s, 0 = none)</span>
          <input
            type="number"
            min={0}
            value={s.speedLimitKib}
            data-testid="queue-speed-limit"
            onChange={(e) => setS({ ...s, speedLimitKib: num(e.target.value, 0, 10_000_000) })}
          />
        </label>
        <label className="field">
          <span>Retries after a network error</span>
          <input type="number" min={0} max={10} value={s.autoRetries} onChange={(e) => setS({ ...s, autoRetries: num(e.target.value, 0, 10) })} />
        </label>
        <label className="check">
          <input type="checkbox" checked={s.preserveMtime} onChange={(e) => setS({ ...s, preserveMtime: e.target.checked })} />
          Keep modification times
        </label>
        <label className="check">
          <input type="checkbox" checked={s.preservePerms} onChange={(e) => setS({ ...s, preservePerms: e.target.checked })} />
          Copy permissions (uploads to the server, downloads on macOS/Linux)
        </label>
        <label className="check" title="One request at a time. Slower; for servers that misbehave with many requests in flight.">
          <input type="checkbox" checked={s.compatMode} onChange={(e) => setS({ ...s, compatMode: e.target.checked })} />
          Compatibility mode (slow, for old or unusual servers)
        </label>
      </div>
    </Modal>
  );
}

// ---------------------------------------------------------------- conflicts

const CHOICES: [ConflictChoice, string, string][] = [
  ["overwrite", "Overwrite", "Replace the existing file"],
  ["overwriteIfNewer", "Overwrite if newer", "Replace it only if the file being copied is newer"],
  ["resume", "Resume", "Continue the existing file from where it stops (if it is smaller)"],
  ["rename", "Rename", "Keep both: copy as “name (1)”"],
  ["skip", "Skip", "Leave the existing file and don't copy this one"],
];

export function QueueConflictDialog() {
  const item = useQueue((s) => nextConflict(s.items, s.deferred));
  const count = useQueue((s) => (item ? s.items.filter((i) => i.state === "conflict" && i.batch === item.batch).length : 0));
  const [choice, setChoice] = useState<ConflictChoice>("overwrite");
  const [all, setAll] = useState(false);
  if (!item) return null;
  const q = useQueue.getState();
  const ex = item.existing;
  const newer = item.mtime !== null && ex?.mtime != null ? item.mtime > ex.mtime : null;
  const answer = () => {
    q.answer(item.id, choice, all);
    setAll(false);
  };
  return (
    <Modal
      title="File already exists"
      onClose={() => q.defer(item.id)}
      wide
      footer={
        <>
          <label className="check" style={{ marginRight: "auto" }}>
            <input type="checkbox" checked={all} onChange={(e) => setAll(e.target.checked)} data-testid="conflict-all" />
            Do this for all files in this transfer{count > 1 ? ` (${count} waiting)` : ""}
          </label>
          <button onClick={() => q.defer(item.id)}>Later</button>
          <button className="primary" autoFocus onClick={answer} data-testid="conflict-ok">OK</button>
        </>
      }
    >
      <p className="selectable mono small">{item.dst}</p>
      <table className="conflict-table">
        <tbody>
          <tr>
            <th>Existing</th>
            <td>{ex ? formatSize(ex.size) : "?"}</td>
            <td>{ex?.mtime != null ? formatDate(ex.mtime) : ""}</td>
          </tr>
          <tr>
            <th>New</th>
            <td>{formatSize(item.size)}</td>
            <td>
              {item.mtime !== null ? formatDate(item.mtime) : ""}
              {newer !== null && <span className="muted"> ({newer ? "newer" : "not newer"})</span>}
            </td>
          </tr>
        </tbody>
      </table>
      <div className="choices" role="radiogroup">
        {CHOICES.map(([c, label, hint]) => (
          <label key={c} className="check" title={hint}>
            <input type="radio" name="conflict" checked={choice === c} onChange={() => setChoice(c)} data-testid={`conflict-${c}`} />
            {label} <span className="muted small">{hint}</span>
          </label>
        ))}
      </div>
    </Modal>
  );
}
