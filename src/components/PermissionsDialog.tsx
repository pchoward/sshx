// chmod / chown dialog for remote files (one or many, optionally recursive).

import { useState } from "react";
import { backend } from "../api/backend";
import type { ChangeReport, FileEntry, Recurse } from "../api/types";
import { bitStates, octalOf, parseOctal, symbolic, toChange, type Tri } from "../lib/perms";
import { uuid } from "../lib/tree";
import { useApp } from "../store/app";
import { Modal } from "./Dialogs";

const ROWS: [string, number[]][] = [
  ["Owner", [0o400, 0o200, 0o100]],
  ["Group", [0o40, 0o20, 0o10]],
  ["Others", [0o4, 0o2, 0o1]],
];
const SPECIAL: [string, number, string][] = [
  ["Set user ID", 0o4000, "Runs as the file's owner"],
  ["Set group ID", 0o2000, "Runs as the file's group; new files in a folder get its group"],
  ["Sticky", 0o1000, "In a folder: only owners can delete their files"],
];

function TriBox({ state, onChange, label }: { state: Tri; onChange: (s: Tri) => void; label: string }) {
  return (
    <input
      type="checkbox"
      aria-label={label}
      title={state === "mixed" ? `${label}: differs between the selected items (left as is)` : label}
      checked={state === "on"}
      ref={(el) => {
        if (el) el.indeterminate = state === "mixed";
      }}
      // Clicking cycles on → off (→ mixed again only by Reset).
      onChange={() => onChange(state === "on" ? "off" : "on")}
    />
  );
}

export function PermissionsDialog({ connId, entries, onClose }: { connId: string; entries: FileEntry[]; onClose: () => void }) {
  const initial = bitStates(entries.map((e) => e.permissions ?? 0));
  const [states, setStates] = useState(initial);
  const [octal, setOctal] = useState(octalOf(initial) ?? "");
  const same = (f: (e: FileEntry) => string | null) => {
    const v = entries.map(f);
    return v.every((x) => x === v[0]) ? (v[0] ?? "") : "";
  };
  const [owner, setOwner] = useState(same((e) => e.owner));
  const [group, setGroup] = useState(same((e) => e.group));
  const anyDir = entries.some((e) => e.kind === "dir");
  const [recurse, setRecurse] = useState<Recurse>("none");
  const [busy, setBusy] = useState<string | null>(null);
  const [report, setReport] = useState<ChangeReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const permsChanged = [...states].some(([b, s]) => s !== initial.get(b));
  const ownerChanged = owner.trim() !== same((e) => e.owner) && owner.trim() !== "";
  const groupChanged = group.trim() !== same((e) => e.group) && group.trim() !== "";
  const anything = permsChanged || ownerChanged || groupChanged || recurse !== "none";

  const setBit = (b: number, s: Tri) => {
    const n = new Map(states);
    n.set(b, s);
    setStates(n);
    setOctal(octalOf(n) ?? "");
  };

  const apply = async () => {
    const opId = uuid();
    setBusy(opId);
    setError(null);
    try {
      const r = await (await backend()).fsChangeAttrs(
        connId,
        entries.map((e) => e.path),
        { mode: permsChanged || recurse !== "none" ? toChange(states) : null, owner: ownerChanged ? owner.trim() : null, group: groupChanged ? group.trim() : null, recurse },
        opId,
      );
      useApp.getState().bumpFs();
      if (r.failed) setReport(r);
      else onClose();
    } catch (e) {
      setError((e as { message?: string })?.message ?? String(e));
    } finally {
      setBusy(null);
    }
  };

  if (report) {
    return (
      <Modal
        title="Some items were not changed"
        onClose={onClose}
        footer={<button className="primary" onClick={onClose}>Close</button>}
      >
        <p>
          {report.changed} changed, {report.failed} failed{report.skipped ? `, ${report.skipped} skipped (links or filtered out)` : ""}.
        </p>
        <pre className="detail">
          {report.errors.map(([p, why]) => `${why}: ${p}`).join("\n")}
          {report.failed > report.errors.length ? `\n… ${report.failed - report.errors.length} more` : ""}
        </pre>
      </Modal>
    );
  }

  const title = entries.length === 1 ? `Permissions: ${entries[0].name}` : `Permissions: ${entries.length} items`;
  return (
    <Modal
      title={title}
      onClose={() => (busy ? undefined : onClose())}
      footer={
        <>
          <button onClick={() => { setStates(initial); setOctal(octalOf(initial) ?? ""); }} disabled={!!busy}>Reset</button>
          <span className="spacer" />
          {busy ? (
            <button onClick={() => backend().then((b) => b.opCancel(busy))}>Stop</button>
          ) : (
            <button onClick={onClose}>Cancel</button>
          )}
          <button className="primary" disabled={!anything || !!busy} onClick={apply} data-testid="perm-apply">
            {busy ? "Applying…" : "Apply"}
          </button>
        </>
      }
    >
      <div className="perm-grid" data-testid="perm-grid">
        <span />
        <span className="muted">Read</span>
        <span className="muted">Write</span>
        <span className="muted">{anyDir ? "Execute / enter" : "Execute"}</span>
        {ROWS.map(([who, bits]) => (
          <div key={who} className="perm-row">
            <span>{who}</span>
            {bits.map((b, i) => (
              <TriBox key={b} label={`${who} ${["read", "write", "execute"][i]}`} state={states.get(b)!} onChange={(s) => setBit(b, s)} />
            ))}
          </div>
        ))}
      </div>
      <div className="perm-special">
        {SPECIAL.map(([label, b, hint]) => (
          <label key={b} className="check" title={hint}>
            <TriBox label={label} state={states.get(b)!} onChange={(s) => setBit(b, s)} />
            {label}
          </label>
        ))}
      </div>
      <div className="perm-line">
        <label className="field">
          <span>Octal</span>
          <div className="field-ctl">
            <input
              className="perm-octal"
              aria-label="Octal"
              value={octal}
              placeholder={octalOf(states) === null ? "mixed" : ""}
              onChange={(e) => {
                setOctal(e.target.value);
                const p = parseOctal(e.target.value);
                if (p) setStates(p);
              }}
            />
            <code className="muted">{symbolic(states)}</code>
          </div>
        </label>
      </div>
      <label className="field">
        <span>Owner</span>
        <div className="field-ctl">
          <input value={owner} aria-label="Owner" placeholder={entries.length > 1 ? "(mixed – unchanged)" : ""} onChange={(e) => setOwner(e.target.value)} />
        </div>
      </label>
      <label className="field">
        <span>Group</span>
        <div className="field-ctl">
          <input value={group} aria-label="Group" placeholder={entries.length > 1 ? "(mixed – unchanged)" : ""} onChange={(e) => setGroup(e.target.value)} />
        </div>
      </label>
      <p className="muted small">Name or number. Changing the owner usually needs root; you can change the group to one you belong to.</p>
      {anyDir && (
        <label className="field">
          <span>Also inside folders</span>
          <div className="field-ctl">
            <select value={recurse} aria-label="Recurse" onChange={(e) => setRecurse(e.target.value as Recurse)}>
              <option value="none">No, only the selected items</option>
              <option value="all">Yes, files and folders</option>
              <option value="filesOnly">Yes, files only</option>
              <option value="dirsOnly">Yes, folders only</option>
            </select>
          </div>
        </label>
      )}
      {recurse !== "none" && <p className="muted small">Mixed boxes stay as they are on each item. Symbolic links are skipped.</p>}
      {error && <p className="tdanger">{error}</p>}
    </Modal>
  );
}
