import { useState } from "react";
import { parseTerminalSchemes, type TerminalScheme } from "../lib/terminalSchemes";
import { useApp, type Theme } from "../store/app";
import { Modal } from "./Dialogs";

export function AppearanceDialog({ onClose }: { onClose: () => void }) {
  const appearance = useApp((s) => s.theme);
  const active = useApp((s) => s.terminalScheme);
  const { setTheme, setTerminalScheme } = useApp.getState();
  const [schemes, setSchemes] = useState<TerminalScheme[]>([]);
  const [index, setIndex] = useState(0);
  const [error, setError] = useState("");
  const selected = schemes[index];

  async function load(file: File) {
    setError("");
    setSchemes([]);
    try {
      if (file.size > 1024 * 1024) throw new Error("Choose a scheme file smaller than 1 MiB");
      setSchemes(parseTerminalSchemes(await file.text(), file.name));
      setIndex(0);
    } catch (issue) {
      setError(issue instanceof Error ? issue.message : String(issue));
    }
  }

  return <Modal title="Appearance" onClose={onClose} footer={<button onClick={onClose}>Done</button>}>
    <label className="import-field">App theme
      <select autoFocus value={appearance} onChange={(event) => setTheme(event.target.value as Theme)}>
        <option value="system">System</option>
        <option value="light">Light</option>
        <option value="dark">Dark</option>
      </select>
    </label>
    <div className="import-actions">
      <span>Terminal scheme: {active?.name ?? "Default"}</span>
      {active && <button onClick={() => setTerminalScheme(null)}>Restore default</button>}
    </div>
    <label className="import-field">Import iTerm2 or Windows Terminal scheme
      <input type="file" accept=".itermcolors,.json,.jsonc,application/json,application/xml" onChange={(event) => {
        const file = event.currentTarget.files?.[0];
        event.currentTarget.value = "";
        if (file) void load(file);
      }} />
    </label>
    {error && <p role="alert" className="danger-text">{error}</p>}
    {selected && <>
      <label className="import-field">Imported scheme
        <select value={index} onChange={(event) => setIndex(Number(event.target.value))}>
          {schemes.map((scheme, i) => <option value={i} key={i}>{scheme.name}</option>)}
        </select>
      </label>
      <div className="terminal-scheme-sample mono" style={{
        background: selected.theme.background,
        color: selected.theme.foreground,
      }}>
        <span style={{ color: selected.theme.green }}>deploy@server</span>
        <span style={{ color: selected.theme.blue }}> ~/app</span>
        <span> $ ls</span>
        <br />
        <span style={{ color: selected.theme.cyan }}>config/</span>
        <span>  README.md</span>
      </div>
      <button className="primary" onClick={() => setTerminalScheme(selected)}>Apply terminal scheme</button>
    </>}
  </Modal>;
}
