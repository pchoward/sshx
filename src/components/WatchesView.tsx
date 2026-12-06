// "Editing" tab of the bottom panel: remote files open in an external
// editor, uploaded each time they're saved there.

import { useState } from "react";
import type { WatchView } from "../api/types";
import { formatDate } from "../lib/files";
import { externalCommand, setExternalCommand, useWatches } from "../store/watches";
import { Modal } from "./Dialogs";

const STATE: Record<WatchView["state"], string> = {
  watching: "Watching",
  uploading: "Uploading…",
  conflict: "Changed on the server too",
  error: "Problem",
};

export function WatchesView() {
  const list = useWatches((s) => s.list);
  const w = useWatches.getState();
  if (!list.length) {
    return (
      <p className="muted small queue-empty">
        Files you open in an external editor (file browser → right-click → Edit in external editor) are listed here. Each time you save
        there, sshx uploads the file.
      </p>
    );
  }
  return (
    <div className="watch-list" data-testid="watch-list">
      {list.map((x) => (
        <div key={x.id} className={`watch-row ${x.state}`} data-testid="watch-row" data-state={x.state} data-uploads={x.uploads}>
          <span className="mono" title={x.local}>
            {x.server}:{x.remote}
          </span>
          <span className="muted small">
            {STATE[x.state]}
            {x.uploads ? ` · uploaded ${x.uploads}×, last ${formatDate(x.lastUpload!)}` : ""}
            {x.message ? ` · ${x.message}` : ""}
          </span>
          <span className="spacer" />
          {x.state === "conflict" && (
            <>
              <button className="link small danger-text" onClick={() => w.resolve(x.id, true)}>Upload mine</button>
              <button className="link small" onClick={() => w.resolve(x.id, false)}>Take the server's</button>
            </>
          )}
          <button className="link small" onClick={() => w.stop(x.id)} title="Stop uploading and delete the local copy">Stop</button>
        </div>
      ))}
    </div>
  );
}

export function EditorCommandDialog({ onClose }: { onClose: () => void }) {
  const [cmd, setCmd] = useState(externalCommand() ?? "");
  return (
    <Modal
      title="External editor"
      onClose={onClose}
      footer={
        <>
          <span className="spacer" />
          <button onClick={onClose}>Cancel</button>
          <button
            className="primary"
            onClick={() => {
              setExternalCommand(cmd);
              onClose();
            }}
          >
            Save
          </button>
        </>
      }
    >
      <label className="field">
        <span>Command</span>
        <div className="field-ctl">
          <input autoFocus value={cmd} spellCheck={false} placeholder="(the system's default app)" onChange={(e) => setCmd(e.target.value)} />
        </div>
      </label>
      <p className="muted small">
        Leave empty to use the app your system opens the file type with. Otherwise e.g. <code>code --wait</code>, <code>notepad++</code> or{" "}
        <code>"C:\Program Files\Sublime Text\subl.exe" {"{file}"}</code>. <code>{"{file}"}</code> is the local copy; without it the file
        is added at the end.
      </p>
    </Modal>
  );
}
