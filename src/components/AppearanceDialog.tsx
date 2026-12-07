import { useState } from "react";
import type { ITheme } from "@xterm/xterm";
import { builtinSchemes } from "../lib/builtinSchemes";
import { fontSuggestions, fontStack, factoryDefaults, type TerminalDefaults } from "../lib/terminalDefaults";
import { parseTerminalSchemes, type TerminalScheme } from "../lib/terminalSchemes";
import { useApp, type Theme } from "../store/app";
import { Modal } from "./Dialogs";
import { terminalTheme } from "./TerminalView";

const ansi = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"] as const;
const bright = (c: (typeof ansi)[number]) => `bright${c[0].toUpperCase()}${c.slice(1)}` as keyof ITheme;

/** A few lines of a typical session in the scheme's colours and the chosen font. */
function Preview({ theme, d }: { theme: ITheme; d: TerminalDefaults }) {
  const c = (k: keyof ITheme) => theme[k] as string | undefined;
  return (
    <div className="terminal-scheme-sample mono" data-testid="scheme-preview"
      style={{ background: c("background"), color: c("foreground"), fontFamily: d.fontFamily, fontSize: d.fontSize }}>
      <div><span style={{ color: c("green") }}>deploy@web01</span>:<span style={{ color: c("blue") }}>~/app</span>$ ls -l</div>
      <div><span style={{ color: c("blue") }}>config/</span>  <span style={{ color: c("green") }}>run.sh</span>  README.md  <span style={{ color: c("red") }}>core.dump</span></div>
      <div><span style={{ color: c("yellow") }}>warning:</span> disk 91% full  <span style={{ color: c("cyan") }}>info:</span> 3 jobs</div>
      <div>$ <span className="preview-cursor" style={{ background: c("cursor") ?? c("foreground") }}>&nbsp;</span></div>
      <div className="scheme-swatches">
        {ansi.map((k) => <span key={k} title={k} style={{ background: c(k) }} />)}
        {ansi.map((k) => <span key={`b${k}`} title={bright(k)} style={{ background: c(bright(k)) }} />)}
      </div>
    </div>
  );
}

export function AppearanceDialog({ onClose }: { onClose: () => void }) {
  const appearance = useApp((s) => s.theme);
  const active = useApp((s) => s.terminalScheme);
  const defaults = useApp((s) => s.terminalDefaults);
  const sessionCount = useApp((s) => {
    let n = 0;
    const walk = (list: typeof s.tree.nodes) => list.forEach((x) => (x.type === "session" ? n++ : walk(x.children)));
    walk(s.tree.nodes);
    return n;
  });
  const { setTheme, setTerminalScheme, setTerminalDefaults, applyTerminalDefaultsToAll } = useApp.getState();
  const [imported, setImported] = useState<TerminalScheme[]>([]);
  const [error, setError] = useState("");
  const [applied, setApplied] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);
  const dark = document.documentElement.dataset.theme === "dark";

  // The active scheme is either a built-in one (by name and colours) or an imported one.
  const isBuiltin = (s: TerminalScheme | null) =>
    !!s && builtinSchemes.some((b) => b.name === s.name && b.theme.background === s.theme.background);
  const extra = [...(active && !isBuiltin(active) && !imported.some((i) => i.name === active.name) ? [active] : []), ...imported];
  const value = !active ? "default" : isBuiltin(active) ? `b:${active.name}` : `i:${extra.findIndex((s) => s.name === active.name)}`;
  const choose = (v: string) => {
    if (v === "default") setTerminalScheme(null);
    else if (v.startsWith("b:")) setTerminalScheme(builtinSchemes.find((b) => b.name === v.slice(2)) ?? null);
    else setTerminalScheme(extra[Number(v.slice(2))] ?? null);
  };

  async function load(file: File) {
    setError("");
    try {
      if (file.size > 1024 * 1024) throw new Error("Choose a scheme file smaller than 1 MiB");
      const found = parseTerminalSchemes(await file.text(), file.name);
      setImported(found);
      setTerminalScheme(found[0]);
    } catch (issue) {
      setError(issue instanceof Error ? issue.message : String(issue));
    }
  }

  const upd = (patch: Partial<TerminalDefaults>) => {
    setApplied(null);
    setTerminalDefaults({ ...defaults, ...patch });
  };
  const theme = { ...terminalTheme(dark), ...active?.theme };

  return <Modal title="Appearance" wide onClose={onClose} footer={<button onClick={onClose}>Done</button>}>
    <label className="import-field">App theme
      <select autoFocus value={appearance} onChange={(event) => setTheme(event.target.value as Theme)}>
        <option value="system">System</option>
        <option value="light">Light</option>
        <option value="dark">Dark</option>
      </select>
    </label>

    <h4 className="appearance-heading">Terminal colours</h4>
    <div className="appearance-row">
      <select value={value} onChange={(e) => choose(e.target.value)} data-testid="scheme-select" aria-label="Terminal colour scheme">
        <option value="default">Default (follows the app theme)</option>
        <optgroup label="Built-in">
          {builtinSchemes.map((s) => <option key={s.name} value={`b:${s.name}`}>{s.name}</option>)}
        </optgroup>
        {extra.length > 0 && <optgroup label="Imported">
          {extra.map((s, i) => <option key={`${s.name}-${i}`} value={`i:${i}`}>{s.name}</option>)}
        </optgroup>}
      </select>
      <label className="button-like" title="iTerm2 .itermcolors, or a Windows Terminal settings.json / scheme .json">
        Import…
        <input type="file" hidden accept=".itermcolors,.json,.jsonc,application/json,application/xml" onChange={(event) => {
          const file = event.currentTarget.files?.[0];
          event.currentTarget.value = "";
          if (file) void load(file);
        }} />
      </label>
    </div>
    {error && <p role="alert" className="danger-text">{error}</p>}
    <Preview theme={theme} d={defaults} />
    <p className="muted small">Applies to all terminals right away. Import reads an iTerm2 <code>.itermcolors</code> file or a Windows Terminal <code>settings.json</code> (all its schemes).</p>

    <h4 className="appearance-heading">Terminal defaults</h4>
    <p className="muted small">Used by new sessions and Quick connect. Saved sessions keep their own settings (Edit session → Terminal) unless you apply these to them.</p>
    <div className="field"><span>Font</span>
      <input list="sshx-fonts" value={defaults.fontFamily} data-testid="default-font"
        onChange={(e) => upd({ fontFamily: e.target.value })}
        onBlur={(e) => upd({ fontFamily: fontStack(e.target.value) })} />
      <datalist id="sshx-fonts">{fontSuggestions.map((f) => <option key={f} value={f} />)}</datalist>
    </div>
    <div className="field"><span>Font size</span>
      <input type="number" min={6} max={48} value={defaults.fontSize} onChange={(e) => upd({ fontSize: Number(e.target.value) })} />
    </div>
    <div className="field"><span>Cursor</span>
      <span className="appearance-row">
        <select value={defaults.cursorStyle} onChange={(e) => upd({ cursorStyle: e.target.value as TerminalDefaults["cursorStyle"] })}>
          <option value="block">Block</option><option value="underline">Underline</option><option value="bar">Bar</option>
        </select>
        <label className="check"><input type="checkbox" checked={defaults.cursorBlink} onChange={(e) => upd({ cursorBlink: e.target.checked })} /> Blink</label>
      </span>
    </div>
    <div className="field"><span>Scrollback lines</span>
      <input type="number" min={0} max={1000000} step={1000} value={defaults.scrollback} onChange={(e) => upd({ scrollback: Number(e.target.value) })} />
    </div>
    <div className="field"><span>Bell</span>
      <select value={defaults.bell} onChange={(e) => upd({ bell: e.target.value as TerminalDefaults["bell"] })}>
        <option value="visual">Visual flash</option><option value="sound">Sound</option><option value="none">None</option>
      </select>
    </div>
    <div className="field"><span>Mouse</span>
      <span className="appearance-row">
        <label className="check"><input type="checkbox" checked={defaults.copyOnSelect} onChange={(e) => upd({ copyOnSelect: e.target.checked })} /> Copy on select</label>
        <label className="check"><input type="checkbox" checked={defaults.rightClickPaste} onChange={(e) => upd({ rightClickPaste: e.target.checked })} /> Right-click pastes</label>
      </span>
    </div>
    <div className="appearance-row">
      <button onClick={() => upd(factoryDefaults)}>Reset defaults</button>
      <button disabled={!sessionCount || confirming} data-testid="apply-defaults-all" onClick={() => setConfirming(true)}>
        Apply to all {sessionCount} saved sessions…
      </button>
      {applied && <span className="muted small" role="status">{applied}</span>}
    </div>
    {confirming && <div className="warn-box appearance-row" role="alertdialog">
      <span>Replace the font, cursor, scrollback, bell and mouse settings of all {sessionCount} saved sessions with these defaults?</span>
      <button className="primary" data-testid="apply-defaults-confirm" onClick={() => {
        const n = applyTerminalDefaultsToAll();
        setConfirming(false);
        setApplied(`Applied to ${n} saved ${n === 1 ? "session" : "sessions"}. Open terminals change when they reconnect.`);
      }}>Replace</button>
      <button onClick={() => setConfirming(false)}>Cancel</button>
    </div>}
  </Modal>;
}
