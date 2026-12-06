import { useEffect, useRef, useState } from "react";
import { Terminal, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { SerializeAddon } from "@xterm/addon-serialize";
import "@xterm/xterm/css/xterm.css";
import { backend } from "../api/backend";
import { useApp, type Tab } from "../store/app";
import { compileRules, DEFAULT_HIGHLIGHTS } from "../lib/highlight";
import { Highlighter } from "../lib/termHighlight";
import { subscribeFrames, type TerminalFrame } from "../lib/detachedProtocol";

const MAX_SCROLLBACK = 1_000_000;

// The live xterm instance per tab, and which connect attempt was started.
// Module-level so React StrictMode's double-run of effects can't open a
// second connection or lose output written to a disposed terminal.
const terminals = new Map<string, Terminal>();
const serializers = new Map<string, SerializeAddon>();
const detachedSinks = new Map<string, (data: string) => void>();
const startedSeq = new Map<string, number>();

export function watchDetachedTerminal(id: string, send: (frame: TerminalFrame) => void) {
  const terminal = terminals.get(id);
  const serializer = serializers.get(id);
  if (!terminal || !serializer) return () => {};
  let ready = false;
  const pending: string[] = [];
  const sink = (data: string) => {
    if (ready) send({ kind: "data", data });
    else pending.push(data);
  };
  detachedSinks.set(id, sink);
  terminal.write("", () => {
    if (detachedSinks.get(id) !== sink) return;
    send({ kind: "snapshot", content: serializer.serialize({ scrollback: 1000 }), cols: terminal.cols, rows: terminal.rows });
    ready = true;
    for (const data of pending.splice(0)) send({ kind: "data", data });
  });
  return () => { if (detachedSinks.get(id) === sink) detachedSinks.delete(id); };
}

function decode(b64: string): Uint8Array {
  const s = atob(b64);
  const out = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
}

export function terminalTheme(dark: boolean): ITheme {
  return dark
    ? { background: "#1b1f24", foreground: "#d8dee6", cursor: "#e6edf3", selectionBackground: "#3b5070" }
    : { background: "#ffffff", foreground: "#1f2328", cursor: "#1f2328", selectionBackground: "#b6d3f2",
        black: "#24292f", red: "#cf222e", green: "#116329", yellow: "#7d4e00", blue: "#0550ae",
        magenta: "#8250df", cyan: "#1b7c83", white: "#6e7781", brightBlack: "#57606a",
        brightRed: "#a40e26", brightGreen: "#1a7f37", brightYellow: "#633c01", brightBlue: "#218bff",
        brightMagenta: "#a475f9", brightCyan: "#3192aa", brightWhite: "#8c959f" };
}

interface Props {
  tab: Tab;
  active: boolean;
  visible?: boolean;
  detached?: boolean;
  dark: boolean;
}

export function TerminalView({ tab, active, visible = active, detached = false, dark }: Props) {
  const host = useRef<HTMLDivElement>(null);
  const term = useRef<Terminal | null>(null);
  const fit = useRef<FitAddon | null>(null);
  const search = useRef<SearchAddon | null>(null);
  const remoteResize = useRef(!detached);
  const highlighter = useRef<Highlighter | null>(null);
  const highlights = useApp((s) => s.tree.highlights);
  const broadcast = useApp((s) => s.broadcast);
  const scheme = useApp((s) => s.terminalScheme);
  const [bellFlash, setBellFlash] = useState(false);
  const findOpen = useApp((s) => s.findOpen && active);
  const settings = tab.terminal;

  // Create the terminal once per tab.
  useEffect(() => {
    const t = new Terminal({
      fontFamily: settings.fontFamily,
      fontSize: settings.fontSize,
      scrollback: Math.min(Math.max(settings.scrollback, 0), MAX_SCROLLBACK),
      cursorStyle: settings.cursorStyle,
      cursorBlink: settings.cursorBlink,
      allowProposedApi: true,
      theme: { ...terminalTheme(dark), ...scheme?.theme },
      rightClickSelectsWord: !settings.rightClickPaste,
    });
    const f = new FitAddon();
    const s = new SearchAddon();
    t.loadAddon(f);
    t.loadAddon(s);
    t.loadAddon(new Unicode11Addon());
    const serializer = new SerializeAddon();
    t.loadAddon(serializer);
    if (!detached) serializers.set(tab.id, serializer);
    t.unicode.activeVersion = "11";
    t.loadAddon(new WebLinksAddon((_e, uri) => window.open(uri, "_blank", "noopener")));
    t.open(host.current!);
    import("@xterm/addon-webgl")
      .then(({ WebglAddon }) => {
        const gl = new WebglAddon();
        gl.onContextLoss(() => gl.dispose());
        t.loadAddon(gl);
      })
      .catch(() => {}); // canvas/DOM renderer fallback
    term.current = t;
    terminals.set(tab.id, t);
    fit.current = f;
    search.current = s;

    // Typing goes through the store so "send to all" reaches every terminal.
    const send = (data: string, binary = false) =>
      binary ? backend().then((b) => b.termInput(tab.id, data, true)) : useApp.getState().typeInto(tab.id, data);
    const hl = new Highlighter(t);
    hl.setRules(compileRules(useApp.getState().tree.highlights ?? DEFAULT_HIGHLIGHTS));
    highlighter.current = hl;
    const unframe = detached ? subscribeFrames((frame) => {
      if (frame.kind === "snapshot") {
        t.reset();
        t.resize(frame.cols, frame.rows);
        t.write(frame.content, () => {
          remoteResize.current = true;
          f.fit();
          void backend().then((b) => b.termResize(tab.id, t.cols, t.rows));
        });
      } else {
        t.write(decode(frame.data));
      }
    }) : undefined;
    const d1 = t.onData((d) => send(d));
    const d2 = t.onBinary((d) => send(d, true));
    const d3 = t.onResize(({ cols, rows }) => {
      if (remoteResize.current) void backend().then((b) => b.termResize(tab.id, cols, rows));
    });
    const d4 = t.onBell(() => {
      if (settings.bell === "visual") {
        setBellFlash(true);
        setTimeout(() => setBellFlash(false), 150);
      } else if (settings.bell === "sound") {
        try {
          const ctx = new AudioContext();
          const o = ctx.createOscillator();
          o.connect(ctx.destination);
          o.start();
          o.stop(ctx.currentTime + 0.08);
        } catch {
          /* no audio */
        }
      }
    });
    const d5 = t.onSelectionChange(() => {
      if (settings.copyOnSelect && t.hasSelection()) navigator.clipboard?.writeText(t.getSelection()).catch(() => {});
    });

    t.attachCustomKeyEventHandler((e) => {
      if (e.type !== "keydown") return true;
      // Backspace mapping for network gear that wants ^H.
      if (e.key === "Backspace" && !e.ctrlKey && !e.altKey && settings.backspace === "bs") {
        send("\x08");
        return false;
      }
      const mod = e.ctrlKey && e.shiftKey;
      if (mod && e.code === "KeyC") {
        if (t.hasSelection()) navigator.clipboard?.writeText(t.getSelection());
        return false;
      }
      if (mod && e.code === "KeyV") {
        navigator.clipboard?.readText().then((txt) => pasteGuarded(t, txt));
        return false;
      }
      if (mod && e.code === "KeyF") {
        useApp.getState().setFindOpen(true);
        return false;
      }
      return true;
    });

    // Multi-line paste needs confirmation (Ctrl+V / middle click / menu paste).
    const onPaste = (e: ClipboardEvent) => {
      const txt = e.clipboardData?.getData("text") ?? "";
      if (/\r|\n/.test(txt.replace(/\r?\n$/, ""))) {
        e.preventDefault();
        e.stopImmediatePropagation();
        pasteGuarded(t, txt);
      }
    };
    const onContext = (e: MouseEvent) => {
      if (!settings.rightClickPaste) return;
      e.preventDefault();
      navigator.clipboard?.readText().then((txt) => pasteGuarded(t, txt));
    };
    const el = host.current!;
    el.addEventListener("paste", onPaste, true);
    el.addEventListener("contextmenu", onContext);

    return () => {
      el.removeEventListener("paste", onPaste, true);
      el.removeEventListener("contextmenu", onContext);
      [d1, d2, d3, d4, d5].forEach((d) => d.dispose());
      hl.dispose();
      unframe?.();
      highlighter.current = null;
      t.dispose();
      if (terminals.get(tab.id) === t) terminals.delete(tab.id);
      if (serializers.get(tab.id) === serializer) serializers.delete(tab.id);
      term.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab.id]);

  // (Re)connect whenever connectSeq changes; exactly once per attempt.
  useEffect(() => {
    const t = term.current;
    if (detached || !t || startedSeq.get(tab.id) === tab.connectSeq) return;
    startedSeq.set(tab.id, tab.connectSeq);
    const seq = tab.connectSeq;
    fit.current?.fit();
    if (seq > 1) t.write("\r\n\x1b[2m--- reconnecting ---\x1b[0m\r\n");
    backend().then((b) =>
      b
        .connect(
          {
            tabId: tab.id,
            kind: "terminal",
            sessionId: tab.sessionId,
            quick: tab.quick,
            connId: tab.reuseConnId,
            startDir: tab.startDir,
            runPath: seq === 1 ? tab.runPath : undefined,
            cols: t.cols,
            rows: t.rows,
          },
          (ev) => {
          if (startedSeq.get(tab.id) !== seq) return; // superseded by a reconnect
          if (ev.type === "data") {
            terminals.get(tab.id)?.write(decode(ev.data));
            detachedSinks.get(tab.id)?.(ev.data);
          }
          else useApp.getState().onTabEvent(tab.id, ev);
          },
        )
        .catch((e) => useApp.getState().onTabEvent(tab.id, { type: "error", message: String(e), detail: "" })),
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab.id, tab.connectSeq]);

  // Fit on container resize and when the tab becomes visible.
  useEffect(() => {
    const el = host.current!;
    const ro = new ResizeObserver(() => {
      if (el.offsetParent !== null) fit.current?.fit();
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    if (visible) {
      requestAnimationFrame(() => {
        fit.current?.fit();
        if (active && !useApp.getState().prompts.length) term.current?.focus();
      });
    }
  }, [active, visible]);

  useEffect(() => {
    if (term.current) term.current.options.theme = { ...terminalTheme(dark), ...scheme?.theme };
  }, [dark, scheme]);

  useEffect(() => {
    highlighter.current?.setRules(compileRules(highlights ?? DEFAULT_HIGHLIGHTS));
  }, [highlights]);

  return (
    <div className={`terminal-wrap${bellFlash ? " bell" : ""}`} style={{ display: visible ? "flex" : "none" }}>
      {broadcast && (
        <div className="broadcast-banner" data-testid="broadcast-banner">
          Typing goes to all connected terminals.{" "}
          <button className="link small" onClick={() => useApp.getState().setBroadcast(false)}>Stop</button>
        </div>
      )}
      {findOpen && <FindBar search={search.current} onClose={() => { useApp.getState().setFindOpen(false); term.current?.focus(); }} />}
      <div className="terminal-host" ref={host} />
    </div>
  );
}

function pasteGuarded(t: Terminal, txt: string) {
  if (!txt) return;
  const lines = txt.replace(/\r?\n$/, "").split(/\r\n|\r|\n/);
  if (lines.length <= 1) return t.paste(txt);
  useApp.getState().askConfirm({
    title: "Paste multiple lines?",
    message: `You are about to paste ${lines.length} lines. Each line may run as a command.`,
    detail: lines.slice(0, 8).join("\n") + (lines.length > 8 ? `\n… ${lines.length - 8} more` : ""),
    confirmLabel: "Paste",
    onConfirm: () => {
      t.paste(txt);
      t.focus();
    },
  });
}

function FindBar({ search, onClose }: { search: SearchAddon | null; onClose: () => void }) {
  const [q, setQ] = useState("");
  const [cs, setCs] = useState(false);
  const [re, setRe] = useState(false);
  const opts = { caseSensitive: cs, regex: re, decorations: { matchOverviewRuler: "#888", activeMatchColorOverviewRuler: "#f80", matchBackground: "#665500", activeMatchBackground: "#aa6600" } };
  const next = (back = false) => {
    if (!q || !search) return;
    if (back) search.findPrevious(q, opts);
    else search.findNext(q, opts);
  };
  return (
    <div className="findbar" onKeyDown={(e) => e.key === "Escape" && onClose()}>
      <input
        autoFocus
        placeholder="Find in scrollback"
        value={q}
        onChange={(e) => setQ(e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && next(e.shiftKey)}
      />
      <label title="Match case"><input type="checkbox" checked={cs} onChange={(e) => setCs(e.target.checked)} />Aa</label>
      <label title="Regular expression"><input type="checkbox" checked={re} onChange={(e) => setRe(e.target.checked)} />.*</label>
      <button onClick={() => next(true)} title="Previous (Shift+Enter)">↑</button>
      <button onClick={() => next()} title="Next (Enter)">↓</button>
      <button onClick={() => { search?.clearDecorations(); onClose(); }} title="Close (Esc)">✕</button>
    </div>
  );
}
