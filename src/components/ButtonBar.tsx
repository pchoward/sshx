// Button bar above the terminal (snippets for all sessions + the active
// session's own), the snippet editor, and the highlighting rules dialog.

import { useState } from "react";
import type { HighlightRule, Snippet, Uuid } from "../api/types";
import { DEFAULT_HIGHLIGHTS, HIGHLIGHT_COLORS, compileRules, findMatches, patternProblem, snippetData } from "../lib/highlight";
import { findNode, uuid } from "../lib/tree";
import { useApp } from "../store/app";
import { Modal } from "./Dialogs";

function sessionSnippets(sessionId: Uuid | undefined): Snippet[] {
  if (!sessionId) return [];
  const n = findNode(useApp.getState().tree.nodes, sessionId);
  return n?.type === "session" ? (n.snippets ?? []) : [];
}

type Editing = { scope: "global" | Uuid; snippet: Snippet; isNew: boolean };

export function ButtonBar() {
  const tree = useApp((s) => s.tree);
  const active = useApp((s) => s.tabs.find((t) => t.id === s.activeTabId));
  const broadcast = useApp((s) => s.broadcast);
  const [editing, setEditing] = useState<Editing | null>(null);
  const [showHl, setShowHl] = useState(false);
  if (!active || active.kind !== "terminal") return null;
  const global = tree.snippets ?? [];
  const own = sessionSnippets(active.sessionId);
  const canSend = active.state === "connected" || broadcast;

  const button = (s: Snippet, scope: "global" | Uuid) => (
    <button
      key={s.id}
      className={`snippet${scope === "global" ? "" : " own"}`}
      disabled={!canSend}
      title={`${s.text}${s.enter ? " ⏎" : ""}\nRight-click to edit`}
      onClick={() => {
        useApp.getState().typeInto(active.id, snippetData(s));
        document.querySelector<HTMLElement>(".terminal-wrap[style*=flex] .xterm-helper-textarea")?.focus();
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        setEditing({ scope, snippet: s, isNew: false });
      }}
    >
      {s.name || s.text.split(/\r?\n/)[0].slice(0, 24)}
    </button>
  );

  return (
    <div className="buttonbar" data-testid="buttonbar">
      {global.map((s) => button(s, "global"))}
      {own.length > 0 && global.length > 0 && <span className="sep" />}
      {own.map((s) => button(s, active.sessionId!))}
      {!global.length && !own.length && <span className="muted small">Buttons type text into the terminal.</span>}
      <button className="link small" data-testid="add-snippet" onClick={() => setEditing({ scope: "global", snippet: { id: uuid(), name: "", text: "", enter: true }, isNew: true })}>
        + Button
      </button>
      <span className="spacer" />
      <button className="link small" onClick={() => setShowHl(true)}>Highlighting…</button>
      {editing && <SnippetDialog editing={editing} sessionId={active.sessionId} onClose={() => setEditing(null)} />}
      {showHl && <HighlightDialog onClose={() => setShowHl(false)} />}
    </div>
  );
}

function SnippetDialog({ editing, sessionId, onClose }: { editing: Editing; sessionId?: Uuid; onClose: () => void }) {
  const [s, setS] = useState(editing.snippet);
  const [scope, setScope] = useState(editing.scope);
  const a = useApp.getState();

  const write = (target: "global" | Uuid, f: (list: Snippet[]) => Snippet[]) => {
    if (target === "global") a.saveTreeExtras({ snippets: f(a.tree.snippets ?? []) });
    else a.setSessionSnippets(target, f(sessionSnippets(target)));
  };
  const save = () => {
    if (!s.text) return;
    // Moving between scopes: remove from the old list.
    if (!editing.isNew && scope !== editing.scope) write(editing.scope, (l) => l.filter((x) => x.id !== s.id));
    write(scope, (l) => (l.some((x) => x.id === s.id) ? l.map((x) => (x.id === s.id ? s : x)) : [...l, s]));
    onClose();
  };
  const remove = () => {
    write(editing.scope, (l) => l.filter((x) => x.id !== s.id));
    onClose();
  };
  const move = (d: -1 | 1) => {
    write(editing.scope, (l) => {
      const i = l.findIndex((x) => x.id === s.id);
      const j = i + d;
      if (i < 0 || j < 0 || j >= l.length) return l;
      const c = [...l];
      [c[i], c[j]] = [c[j], c[i]];
      return c;
    });
  };

  return (
    <Modal
      title={editing.isNew ? "New button" : "Edit button"}
      onClose={onClose}
      footer={
        <>
          {!editing.isNew && (
            <>
              <button onClick={() => move(-1)} title="Move left">←</button>
              <button onClick={() => move(1)} title="Move right">→</button>
              <button className="danger" onClick={remove}>Delete</button>
            </>
          )}
          <span className="spacer" />
          <button onClick={onClose}>Cancel</button>
          <button className="primary" disabled={!s.text} onClick={save}>Save</button>
        </>
      }
    >
      <label className="field">
        <span>Label</span>
        <div className="field-ctl"><input autoFocus value={s.name} placeholder="e.g. Disk usage" onChange={(e) => setS({ ...s, name: e.target.value })} /></div>
      </label>
      <label className="field">
        <span>Text to type</span>
        <div className="field-ctl">
          <textarea rows={4} value={s.text} placeholder="df -h" spellCheck={false} onChange={(e) => setS({ ...s, text: e.target.value })} />
        </div>
      </label>
      <label className="check">
        <input type="checkbox" checked={s.enter} onChange={(e) => setS({ ...s, enter: e.target.checked })} />
        Press Enter after the text
      </label>
      <p className="muted small">Each line break is sent as Enter. Nothing is stored as a secret: don't put passwords in buttons.</p>
      <label className="field">
        <span>Show for</span>
        <div className="field-ctl">
          <select value={scope} onChange={(e) => setScope(e.target.value as "global" | Uuid)}>
            <option value="global">All sessions</option>
            {sessionId && <option value={sessionId}>This session only</option>}
          </select>
        </div>
      </label>
    </Modal>
  );
}

export function HighlightDialog({ onClose }: { onClose: () => void }) {
  const saved = useApp((s) => s.tree.highlights);
  const [rules, setRules] = useState<HighlightRule[]>(() => structuredClone(saved ?? DEFAULT_HIGHLIGHTS));
  const [sample, setSample] = useState("ERROR: connection refused (warning: 3 retries) from 10.0.0.5 - OK");
  const up = (i: number, p: Partial<HighlightRule>) => setRules(rules.map((r, j) => (j === i ? { ...r, ...p } : r)));
  const bad = rules.some((r) => r.enabled && patternProblem(r.pattern));

  // Preview of the sample text with the current rules.
  const matches = findMatches(sample, compileRules(rules));
  const parts: { text: string; color?: string }[] = [];
  let at = 0;
  for (const m of matches) {
    if (m.start > at) parts.push({ text: sample.slice(at, m.start) });
    parts.push({ text: sample.slice(m.start, m.end), color: m.color });
    at = m.end;
  }
  parts.push({ text: sample.slice(at) });

  return (
    <Modal
      wide
      title="Highlighting"
      onClose={onClose}
      footer={
        <>
          <button onClick={() => setRules(structuredClone(DEFAULT_HIGHLIGHTS))}>Restore defaults</button>
          <span className="spacer" />
          <button onClick={onClose}>Cancel</button>
          <button
            className="primary"
            disabled={bad}
            onClick={() => {
              useApp.getState().saveTreeExtras({ highlights: rules });
              onClose();
            }}
          >
            Save
          </button>
        </>
      }
    >
      <p className="muted small">Text matching a pattern (a regular expression) is shown in colour in all terminals. Only the display changes. Full-screen programs (vim, top) are not coloured.</p>
      <div className="hl-rules" data-testid="hl-rules">
        {rules.map((r, i) => {
          const problem = r.enabled ? patternProblem(r.pattern) : null;
          return (
            <div key={r.id} className="hl-rule">
              <input type="checkbox" title="On" checked={r.enabled} onChange={(e) => up(i, { enabled: e.target.checked })} />
              <input className="hl-pattern" spellCheck={false} value={r.pattern} aria-label="Pattern" onChange={(e) => up(i, { pattern: e.target.value })} />
              <select value={r.color} aria-label="Colour" style={{ color: r.color }} onChange={(e) => up(i, { color: e.target.value })}>
                {HIGHLIGHT_COLORS.map(([c, name]) => (
                  <option key={c} value={c} style={{ color: c }}>{name}</option>
                ))}
              </select>
              <label className="check" title="Match upper/lower case exactly">
                <input type="checkbox" checked={r.caseSensitive} onChange={(e) => up(i, { caseSensitive: e.target.checked })} />
                Aa
              </label>
              <button className="link small" onClick={() => setRules(rules.filter((_, j) => j !== i))}>Remove</button>
              {problem && <span className="tdanger small hl-problem">{problem}</span>}
            </div>
          );
        })}
        <button onClick={() => setRules([...rules, { id: uuid(), pattern: "", color: HIGHLIGHT_COLORS[3][0], caseSensitive: false, enabled: true }])}>Add rule</button>
      </div>
      <label className="field">
        <span>Try it</span>
        <div className="field-ctl"><input value={sample} onChange={(e) => setSample(e.target.value)} /></div>
      </label>
      <pre className="hl-preview">
        {parts.map((p, i) => (
          <span key={i} style={p.color ? { color: p.color } : undefined}>{p.text}</span>
        ))}
      </pre>
    </Modal>
  );
}
