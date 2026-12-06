// Compare the two panes' folders and sync them: options → preview with a
// checkbox per change → deletes run, copies go to the transfer queue.

import { useMemo, useState } from "react";
import { backend } from "../api/backend";
import type { Direction, SyncAction, SyncOptions, SyncPreview } from "../api/types";
import { formatDate, formatSize } from "../lib/files";
import { uuid } from "../lib/tree";
import { useApp } from "../store/app";
import { useQueue } from "../store/queue";
import { Modal } from "./Dialogs";

const LABEL: Record<SyncAction["kind"], string> = { create: "New", update: "Replace", delete: "Delete", keep: "Leave" };

/** Default selection: everything except "leave as is". */
export const defaultChosen = (actions: SyncAction[]) => new Set(actions.flatMap((a, i) => (a.kind === "keep" ? [] : [i])));

export function SyncDialog({ connId, localDir, remoteDir, server, onClose }: { connId: string; localDir: string; remoteDir: string; server: string; onClose: () => void }) {
  const [direction, setDirection] = useState<Direction>("upload");
  const [opts, setOpts] = useState<SyncOptions>({ mode: "update", compare: "sizeAndTime", toleranceSecs: 2, includeHidden: true });
  const [busy, setBusy] = useState<string | null>(null);
  const [preview, setPreview] = useState<SyncPreview | null>(null);
  const [chosen, setChosen] = useState<Set<number>>(new Set());
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<string | null>(null);

  const close = () => {
    if (preview) backend().then((b) => b.syncDiscard(preview.syncId));
    onClose();
  };
  const compare = async () => {
    const id = uuid();
    setBusy(id);
    setError(null);
    try {
      const p = await (await backend()).syncPlan(connId, localDir, remoteDir, direction, opts, id);
      setPreview(p);
      setChosen(defaultChosen(p.actions));
    } catch (e) {
      const m = (e as { message?: string })?.message ?? String(e);
      if (m !== "Stopped") setError(m);
    } finally {
      setBusy(null);
    }
  };
  const run = async () => {
    if (!preview) return;
    setBusy("apply");
    try {
      const b = await backend();
      const planId = uuid();
      const r = await b.syncApply(preview.syncId, [...chosen], planId);
      if (r.plan) {
        await b.queueAdd(planId, "overwrite");
        useQueue.getState().setTab("queued");
        useQueue.getState().setOpen(true);
      }
      useApp.getState().bumpFs();
      const parts = [
        r.plan ? `${r.plan.files} file${r.plan.files === 1 ? "" : "s"} (${formatSize(r.plan.totalBytes)}) queued` : null,
        r.deleted ? `${r.deleted} deleted` : null,
      ].filter(Boolean);
      if (r.deleteErrors.length) setResult(`${parts.join(", ")}. Not deleted:\n${r.deleteErrors.map(([p, w]) => `${w}: ${p}`).join("\n")}`);
      else onClose();
    } catch (e) {
      setError((e as { message?: string })?.message ?? String(e));
    } finally {
      setBusy(null);
      setPreview(null);
    }
  };

  const stats = useMemo(() => {
    const sel = preview?.actions.filter((_, i) => chosen.has(i)) ?? [];
    const copies = sel.filter((a) => (a.kind === "create" || a.kind === "update") && !a.isDir);
    return {
      copies: copies.length,
      bytes: copies.reduce((t, a) => t + (a.src?.size ?? 0), 0),
      deletes: sel.filter((a) => a.kind === "delete").length,
    };
  }, [preview, chosen]);

  const src = direction === "upload" ? `This computer: ${localDir}` : `${server}: ${remoteDir}`;
  const dst = direction === "upload" ? `${server}: ${remoteDir}` : `This computer: ${localDir}`;

  if (result) {
    return (
      <Modal title="Sync" onClose={onClose} footer={<button className="primary" onClick={onClose}>Close</button>}>
        <pre className="detail">{result}</pre>
      </Modal>
    );
  }

  return (
    <Modal
      wide
      title="Compare and sync folders"
      onClose={() => !busy && close()}
      footer={
        preview ? (
          <>
            <button onClick={() => setPreview(null)} disabled={!!busy}>Back</button>
            <span className="spacer" />
            <span className="muted small">
              {stats.copies} to copy ({formatSize(stats.bytes)}){stats.deletes ? `, ${stats.deletes} to delete` : ""}
            </span>
            <button onClick={close} disabled={!!busy}>Cancel</button>
            <button className={stats.deletes ? "danger" : "primary"} disabled={!chosen.size || !!busy} onClick={run} data-testid="sync-run">
              {stats.deletes ? "Sync and delete" : "Sync"}
            </button>
          </>
        ) : (
          <>
            <span className="spacer" />
            {busy ? <button onClick={() => backend().then((b) => b.opCancel(busy))}>Stop</button> : <button onClick={close}>Cancel</button>}
            <button className="primary" disabled={!!busy || !localDir || !remoteDir} onClick={compare} data-testid="sync-compare">
              {busy ? "Comparing…" : "Compare"}
            </button>
          </>
        )
      }
    >
      {!preview ? (
        <div className="sync-opts">
          <label className="field">
            <span>Direction</span>
            <div className="field-ctl">
              <select value={direction} aria-label="Direction" onChange={(e) => setDirection(e.target.value as Direction)}>
                <option value="upload">This computer → server (upload)</option>
                <option value="download">Server → this computer (download)</option>
              </select>
            </div>
          </label>
          <p className="sync-paths">
            <span>From</span> <code>{src}</code>
            <br />
            <span>To</span> <code>{dst}</code>
          </p>
          <label className="field">
            <span>Mode</span>
            <div className="field-ctl">
              <select value={opts.mode} aria-label="Mode" onChange={(e) => setOpts({ ...opts, mode: e.target.value as SyncOptions["mode"] })}>
                <option value="update">Update: copy new and newer files, delete nothing</option>
                <option value="mirror">Mirror: make the destination the same (deletes extra files)</option>
              </select>
            </div>
          </label>
          <label className="field">
            <span>Same file if</span>
            <div className="field-ctl">
              <select value={opts.compare} onChange={(e) => setOpts({ ...opts, compare: e.target.value as SyncOptions["compare"] })}>
                <option value="sizeAndTime">Same size and modification time (±2 s)</option>
                <option value="sizeOnly">Same size</option>
              </select>
            </div>
          </label>
          <label className="check">
            <input type="checkbox" checked={opts.includeHidden} onChange={(e) => setOpts({ ...opts, includeHidden: e.target.checked })} />
            Include hidden files (names starting with a dot)
          </label>
          <p className="muted small">Nothing changes until you check the list and press Sync. Links are not followed.</p>
          {error && <p className="tdanger">{error}</p>}
        </div>
      ) : (
        <>
          <p className="muted small">
            {preview.actions.length === 0 ? "The folders are already in sync." : `${preview.actions.length} difference${preview.actions.length === 1 ? "" : "s"}`}
            {preview.same ? ` · ${preview.same} identical file${preview.same === 1 ? "" : "s"}` : ""}
            {preview.skipped.length ? ` · ${preview.skipped.length} links or special files skipped` : ""}
          </p>
          {preview.actions.length > 0 && (
            <div className="sync-list" role="table" data-testid="sync-list">
              <div className="sync-row head" role="row">
                <input
                  type="checkbox"
                  aria-label="All"
                  checked={chosen.size === preview.actions.length}
                  onChange={(e) => setChosen(e.target.checked ? new Set(preview.actions.map((_, i) => i)) : new Set())}
                />
                <span>Action</span>
                <span>Path</span>
                <span>Source</span>
                <span>Destination</span>
                <span>Why</span>
              </div>
              {preview.actions.map((a, i) => (
                <label key={i} className={`sync-row ${a.kind}`} role="row">
                  <input
                    type="checkbox"
                    checked={chosen.has(i)}
                    onChange={(e) => {
                      const n = new Set(chosen);
                      if (e.target.checked) n.add(i);
                      else n.delete(i);
                      setChosen(n);
                    }}
                  />
                  <span className="sync-kind">{LABEL[a.kind]}</span>
                  <span className="mono" title={a.path}>{a.path}{a.isDir ? "/" : ""}</span>
                  <span className="muted">{a.src ? (a.src.isDir ? "folder" : `${formatSize(a.src.size)} · ${a.src.mtime ? formatDate(a.src.mtime) : "?"}`) : "—"}</span>
                  <span className="muted">{a.dst ? (a.dst.isDir ? "folder" : `${formatSize(a.dst.size)} · ${a.dst.mtime ? formatDate(a.dst.mtime) : "?"}`) : "—"}</span>
                  <span className="muted">{a.reason}</span>
                </label>
              ))}
            </div>
          )}
          {error && <p className="tdanger">{error}</p>}
        </>
      )}
    </Modal>
  );
}
