import { useEffect, useState } from "react";
import { backend } from "../api/backend";
import type { ImportPreview, ImportSource, TreeNode, Uuid } from "../api/types";
import { useApp } from "../store/app";
import { Modal } from "./Dialogs";

const sources: { id: ImportSource; label: string }[] = [
  { id: "openSsh", label: "OpenSSH config" },
  { id: "putty", label: "PuTTY" },
  { id: "winScp", label: "WinSCP" },
  { id: "fileZilla", label: "FileZilla Site Manager" },
  { id: "secureCrt", label: "SecureCRT" },
  { id: "sshx", label: "SSHX JSON" },
];

function sessionIds(nodes: TreeNode[]): Uuid[] {
  return nodes.flatMap((node) => node.type === "folder" ? sessionIds(node.children) : [node.id]);
}

function PreviewTree({ nodes, selected, toggle }: {
  nodes: TreeNode[];
  selected: Set<Uuid>;
  toggle: (ids: Uuid[], next: boolean) => void;
}) {
  return <ul className="import-tree">
    {nodes.map((node) => {
      const ids = node.type === "folder" ? sessionIds(node.children) : [node.id];
      const count = ids.filter((id) => selected.has(id)).length;
      return <li key={node.id}>
        <label>
          <input
            type="checkbox"
            checked={count === ids.length}
            ref={(input) => { if (input) input.indeterminate = count > 0 && count < ids.length; }}
            onChange={(event) => toggle(ids, event.target.checked)}
          />
          <span>{node.name || "(unnamed)"}</span>
          {node.type === "session" && <span className="muted">{node.host}:{node.port}</span>}
        </label>
        {node.type === "folder" && <PreviewTree nodes={node.children} selected={selected} toggle={toggle} />}
      </li>;
    })}
  </ul>;
}

export function ImportDialog({ onClose }: { onClose: () => void }) {
  const [source, setSource] = useState<ImportSource>("openSsh");
  const [preview, setPreview] = useState<ImportPreview | null>(null);
  const [selected, setSelected] = useState<Set<Uuid>>(new Set());
  const [folder, setFolder] = useState("Imported sessions");
  const [includePasswords, setIncludePasswords] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const canUseRegistry = /Windows/i.test(navigator.userAgent) && (source === "putty" || source === "winScp");
  const previewId = preview?.id;
  useEffect(() => () => {
    if (previewId) void backend().then((b) => b.importDiscard(previewId));
  }, [previewId]);

  const load = async (pick: "file" | "folder" | "default") => {
    setBusy(true);
    setError("");
    try {
      const b = await backend();
      const path = pick === "file" ? await b.pickImportFile() : pick === "folder" ? await b.pickFolder("Choose the SecureCRT Sessions folder") : null;
      if (pick !== "default" && !path) return;
      const next = await b.importPreview(source, path);
      setPreview(next);
      setSelected(new Set(sessionIds(next.nodes)));
      setIncludePasswords(false);
    } catch (error) {
      setError(String(error));
    } finally {
      setBusy(false);
    }
  };

  const apply = async () => {
    if (!preview) return;
    setBusy(true);
    setError("");
    try {
      await useApp.getState().applyImport(preview.id, [...selected], folder, includePasswords);
      onClose();
    } catch (error) {
      setError(String(error));
      setBusy(false);
    }
  };
  const toggle = (ids: Uuid[], checked: boolean) => setSelected((previous) => {
    const next = new Set(previous);
    for (const id of ids) {
      if (checked) next.add(id);
      else next.delete(id);
    }
    return next;
  });

  return <Modal
    title="Import sessions"
    wide
    onClose={busy ? undefined : onClose}
    footer={<>
      <button onClick={onClose} disabled={busy}>Cancel</button>
      <button className="primary" disabled={busy || !selected.size || !folder.trim()} onClick={() => void apply()}>
        Import {selected.size ? selected.size : ""} {selected.size === 1 ? "session" : "sessions"}
      </button>
    </>}
  >
    <label className="import-field">Source
      <select autoFocus value={source} disabled={busy} onChange={(event) => {
        setSource(event.target.value as ImportSource);
        setPreview(null);
        setSelected(new Set());
        setIncludePasswords(false);
        setError("");
      }}>
        {sources.map(({ id, label }) => <option key={id} value={id}>{label}</option>)}
      </select>
    </label>
    <div className="import-actions">
      <button disabled={busy} onClick={() => void load("file")}>Choose file…</button>
      {source === "secureCrt" && <button disabled={busy} onClick={() => void load("folder")}>Choose Sessions folder…</button>}
      {source === "openSsh" && <button disabled={busy} onClick={() => void load("default")}>Read ~/.ssh/config</button>}
      {canUseRegistry && <button disabled={busy} onClick={() => void load("default")}>Read Windows registry</button>}
    </div>
    {busy && <p role="status">Working…</p>}
    {error && <p role="alert" className="danger-text">{error}</p>}
    {preview && (preview.nodes.length ? <>
      <div className="import-preview" aria-label="Session preview">
        <PreviewTree nodes={preview.nodes} selected={selected} toggle={toggle} />
      </div>
      <label className="import-field">Import into new folder
        <input value={folder} onChange={(event) => setFolder(event.target.value)} disabled={busy} />
      </label>
      {preview.passwordIds.length > 0 && <label className="import-consent">
        <input type="checkbox" checked={includePasswords} onChange={(event) => setIncludePasswords(event.target.checked)} disabled={busy} />
        Import available passwords into the OS keychain
      </label>}
      {preview.unavailablePasswords > 0 && (
        <p className="muted">{preview.unavailablePasswords} saved passwords could not be read. You can enter them when connecting.</p>
      )}
      {(source === "openSsh" || source === "sshx") && <p className="muted">Required jump hosts are included with selected sessions.</p>}
    </> : <p>No SSH sessions found in this source.</p>)}
  </Modal>;
}
