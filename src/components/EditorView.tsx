// Built-in editor for a remote file (Monaco). Saves over SFTP; refuses to
// overwrite changes made on the server meanwhile unless asked; when the
// file isn't writable, offers to save with sudo through a terminal on the
// same connection (the user types the sudo password there).

import { useCallback, useEffect, useRef, useState } from "react";
import { backend } from "../api/backend";
import type { CmdError, EditFile, Stamp } from "../api/types";
import { useApp, type Tab } from "../store/app";
import { externalCommand } from "../store/watches";

type Monaco = typeof import("../lib/monaco");
type Editor = ReturnType<Monaco["monaco"]["editor"]["create"]>;

type Banner =
  | { kind: "changed" }
  | { kind: "denied" }
  | { kind: "sudo"; tmp: string; terminal: string; before: Stamp | null }
  | { kind: "error"; message: string }
  | { kind: "info"; message: string };

const errOf = (e: unknown): CmdError =>
  typeof e === "object" && e && "message" in e ? (e as CmdError) : { message: String(e), detail: "" };

/** A connected terminal tab on this connection (the linked one first). */
function terminalFor(tab: Tab): string | null {
  const tabs = useApp.getState().tabs;
  const ok = (t?: Tab) => t && t.kind === "terminal" && t.state === "connected" && t.info?.connId === tab.edit!.connId;
  const linked = tabs.find((t) => t.id === tab.linkedTo);
  if (ok(linked)) return linked!.id;
  return tabs.find((t) => ok(t))?.id ?? null;
}

/** Open a terminal on the editor's connection and wait until it's connected. */
function openTerminal(tab: Tab, dir: string): Promise<string> {
  const before = new Set(useApp.getState().tabs.map((t) => t.id));
  useApp.getState().openTerminalHere(tab.id, dir);
  return new Promise((resolve, reject) => {
    const check = () => {
      const t = useApp.getState().tabs.find((x) => !before.has(x.id) && x.kind === "terminal");
      if (t?.state === "connected") return done(() => resolve(t.id));
      if (!t || t.state === "failed" || t.state === "disconnected") return done(() => reject(new Error("Could not open a terminal")));
    };
    const unsub = useApp.subscribe(check);
    const timer = setTimeout(() => done(() => reject(new Error("The terminal did not connect"))), 20000);
    const done = (f: () => void) => {
      unsub();
      clearTimeout(timer);
      f();
    };
  });
}

export function EditorView({ tab, active, dark }: { tab: Tab; active: boolean; dark: boolean }) {
  const { connId, path } = tab.edit!;
  const hostRef = useRef<HTMLDivElement>(null);
  const editorRef = useRef<Editor | null>(null);
  const monacoRef = useRef<Monaco | null>(null);
  const fileRef = useRef<EditFile | null>(null);
  const savedVersion = useRef(0);
  const [file, setFile] = useState<EditFile | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [banner, setBanner] = useState<Banner | null>(null);
  const [busy, setBusy] = useState(false);
  const [pos, setPos] = useState({ line: 1, col: 1 });
  const [lang, setLang] = useState("plaintext");
  const saveRef = useRef<(force?: boolean) => void>(() => {});

  const markSaved = useCallback(
    (stamp: Stamp) => {
      fileRef.current = { ...fileRef.current!, stamp };
      savedVersion.current = editorRef.current?.getModel()?.getAlternativeVersionId() ?? 0;
      useApp.getState().setDirty(tab.id, false);
    },
    [tab.id],
  );

  // Load the file and create the editor.
  useEffect(() => {
    let disposed = false;
    let ed: Editor | null = null;
    (async () => {
      const b = await backend();
      await b.editHold(tab.id, connId);
      try {
        const [f, m] = await Promise.all([b.editOpen(connId, path), import("../lib/monaco")]);
        if (disposed || !hostRef.current) return;
        monacoRef.current = m;
        fileRef.current = f;
        setFile(f);
        const language = m.languageFor(f.path, f.text.slice(0, 200).split("\n")[0]);
        setLang(language);
        ed = m.monaco.editor.create(hostRef.current, {
          value: f.text,
          language,
          theme: dark ? "vs-dark" : "vs",
          automaticLayout: true,
          fontSize: tab.terminal.fontSize ?? 14,
          minimap: { enabled: f.text.length > 20000 },
          scrollBeyondLastLine: false,
          renderWhitespace: "selection",
          unicodeHighlight: { ambiguousCharacters: false },
        });
        editorRef.current = ed;
        (hostRef.current as HTMLDivElement & { sshxEditor?: Editor }).sshxEditor = ed; // E2E hook
        savedVersion.current = ed.getModel()!.getAlternativeVersionId();
        ed.onDidChangeModelContent(() => {
          useApp.getState().setDirty(tab.id, ed!.getModel()!.getAlternativeVersionId() !== savedVersion.current);
        });
        ed.onDidChangeCursorPosition((e) => setPos({ line: e.position.lineNumber, col: e.position.column }));
        ed.addCommand(m.monaco.KeyMod.CtrlCmd | m.monaco.KeyCode.KeyS, () => saveRef.current());
        ed.focus();
      } catch (e) {
        if (!disposed) setLoadError(errOf(e).message);
      }
    })();
    return () => {
      disposed = true;
      ed?.getModel()?.dispose();
      ed?.dispose();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connId, path]);

  useEffect(() => {
    monacoRef.current?.monaco.editor.setTheme(dark ? "vs-dark" : "vs");
  }, [dark]);
  useEffect(() => {
    if (active) editorRef.current?.focus();
  }, [active]);

  const text = () => editorRef.current?.getValue() ?? "";

  const save = async (force = false) => {
    const f = fileRef.current;
    if (!f || busy) return;
    setBusy(true);
    setBanner(null);
    try {
      const b = await backend();
      const stamp = await b.editSave(connId, f.path, text(), f.bom, force ? null : f.stamp);
      markSaved(stamp);
    } catch (e) {
      const err = errOf(e);
      if (err.code === "changed") setBanner({ kind: "changed" });
      else if (err.code === "denied") setBanner({ kind: "denied" });
      else setBanner({ kind: "error", message: err.message });
    } finally {
      setBusy(false);
    }
  };
  saveRef.current = save;

  const reload = async () => {
    const f = fileRef.current;
    if (!f) return;
    setBusy(true);
    try {
      const fresh = await (await backend()).editOpen(connId, f.path);
      fileRef.current = fresh;
      setFile(fresh);
      editorRef.current?.setValue(fresh.text);
      markSaved(fresh.stamp);
      setBanner({ kind: "info", message: "Reloaded from the server." });
    } catch (e) {
      setBanner({ kind: "error", message: errOf(e).message });
    } finally {
      setBusy(false);
    }
  };

  // Save with sudo: private copy in /tmp, then `sudo cp` typed into a terminal.
  const saveWithSudo = async () => {
    const f = fileRef.current;
    if (!f) return;
    setBusy(true);
    try {
      const b = await backend();
      const before = await b.editStat(connId, f.path);
      const dir = f.path.slice(0, f.path.lastIndexOf("/")) || "/";
      const terminal = terminalFor(tab) ?? (await openTerminal(tab, dir));
      const stage = await b.editStageSudo(connId, f.path, text(), f.bom);
      b.termInput(terminal, stage.command, false);
      useApp.getState().activateTab(terminal);
      setBanner({ kind: "sudo", tmp: stage.tmp, terminal, before });
    } catch (e) {
      setBanner({ kind: "error", message: errOf(e).message });
    } finally {
      setBusy(false);
    }
  };

  // While sudo runs: the staging file disappears when the command finished.
  useEffect(() => {
    if (banner?.kind !== "sudo") return;
    const f = fileRef.current!;
    const timer = setInterval(async () => {
      const b = await backend();
      if (await b.editStat(connId, banner.tmp).catch(() => undefined)) return; // still there (or no answer)
      clearInterval(timer);
      const after = await b.editStat(connId, f.path).catch(() => null);
      const changed = !!after && (after.size !== banner.before?.size || after.mtime !== banner.before?.mtime);
      if (changed && after) {
        markSaved(after);
        setBanner({ kind: "info", message: "Saved with sudo." });
      } else {
        setBanner({ kind: "error", message: "The file did not change. sudo may have failed: check the terminal." });
      }
    }, 1000);
    return () => clearInterval(timer);
  }, [banner, connId, markSaved]);

  const cancelSudo = async () => {
    if (banner?.kind !== "sudo") return;
    await (await backend()).editStageDiscard(connId, banner.tmp).catch(() => {});
    setBanner(null);
  };

  const openExternal = async () => {
    try {
      await (await backend()).editExternal(connId, fileRef.current?.path ?? path, externalCommand());
      setBanner({ kind: "info", message: "Opened in your editor. Saved changes are uploaded (see Editing in the bottom panel)." });
    } catch (e) {
      setBanner({ kind: "error", message: errOf(e).message });
    }
  };

  const shown = file?.path ?? path;
  return (
    <div className="editor-view" data-testid="editor-view">
      <div className="editor-bar">
        <span className="mono editor-path" title={shown}>
          {tab.info ? `${tab.info.username}@${tab.info.host}:` : ""}
          {shown}
        </span>
        {tab.dirty && <span className="editor-dirty" title="Unsaved changes">●</span>}
        <span className="spacer" />
        <button onClick={reload} disabled={!file || busy} title="Load the server's copy again">Reload</button>
        <button onClick={openExternal} disabled={!!loadError} title="Edit in another app; saves are uploaded">Open in external editor</button>
        <button className="primary" onClick={() => save()} disabled={!file || busy || !tab.dirty} data-testid="editor-save" title="Save (Ctrl+S)">
          {busy ? "Saving…" : "Save"}
        </button>
      </div>
      {banner && (
        <div className={`editor-banner ${banner.kind}`} role="status" data-testid="editor-banner" data-kind={banner.kind}>
          {banner.kind === "changed" && (
            <>
              <span>The file was changed on the server after you opened it.</span>
              <button className="danger" onClick={() => save(true)}>Overwrite</button>
              <button onClick={reload}>Reload (lose my changes)</button>
              <button onClick={() => setBanner(null)}>Cancel</button>
            </>
          )}
          {banner.kind === "denied" && (
            <>
              <span>You don't have permission to write this file.</span>
              <button className="primary" onClick={saveWithSudo} data-testid="editor-sudo">Save with sudo…</button>
              <button onClick={() => setBanner(null)}>Cancel</button>
            </>
          )}
          {banner.kind === "sudo" && (
            <>
              <span className="spinner" />
              <span>Saving with sudo in the terminal: enter your password there if asked.</span>
              <button onClick={() => useApp.getState().activateTab(banner.terminal)}>Show terminal</button>
              <button onClick={cancelSudo}>Cancel</button>
            </>
          )}
          {(banner.kind === "error" || banner.kind === "info") && (
            <>
              <span>{banner.message}</span>
              <button className="link" onClick={() => setBanner(null)}>Dismiss</button>
            </>
          )}
        </div>
      )}
      {loadError ? (
        <div className="editor-error">
          <p>{loadError}</p>
          <p className="muted small">You can still download the file, or open it in an external editor.</p>
          <button onClick={openExternal}>Open in external editor</button>
        </div>
      ) : (
        <div className="editor-host" ref={hostRef} data-testid="editor" />
      )}
      {!file && !loadError && <div className="overlay subtle"><div className="spinner" /> Opening…</div>}
      <div className="editor-status muted small">
        <span>Ln {pos.line}, Col {pos.col}</span>
        <span>{lang}</span>
        <span>UTF-8{file?.bom ? " with BOM" : ""}</span>
        <span>{file && /\r\n/.test(file.text) ? "CRLF" : "LF"}</span>
      </div>
    </div>
  );
}
