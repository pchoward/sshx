// A file-browser tab: Commander (this computer | server) or Explorer (server
// only), linked-terminal follow, OS file drops and the transfers strip.

import { useEffect, useMemo, useRef, useState } from "react";
import { backend } from "../api/backend";
import type { FileEntry, LocalPlaces } from "../api/types";
import { useApp, type Tab, type Transfer } from "../store/app";
import { useDrag } from "../lib/drag";
import { baseName, formatEta, formatSize, isDirLike, joinPath } from "../lib/files";
import { FilePane, type FilesDrag, type FsSource, type Side } from "./FilePane";
import { IconColumns, IconList, IconTerminal, IconUpload } from "./Icons";

type Layout = "commander" | "explorer";

// Connect attempts already started, per tab (StrictMode runs effects twice).
const startedSeq = new Map<string, number>();

let placesCache: Promise<LocalPlaces> | null = null;
const localPlaces = () => (placesCache ??= backend().then((b) => b.localPlaces()));

export function SftpView({ tab, active }: { tab: Tab; active: boolean }) {
  const [layout, setLayout] = useState<Layout>(() => (localStorage.getItem("sshx.layout") as Layout) || "commander");
  const [places, setPlaces] = useState<LocalPlaces | null>(null);
  const [focus, setFocus] = useState<Side>("remote");
  const [remotePath, setRemotePath] = useState("");
  const [localPath, setLocalPath] = useState("");
  const [nav, setNav] = useState<{ path: string; seq: number } | undefined>();
  const [osOver, setOsOver] = useState(false);
  const connId = tab.info?.connId;
  const a = useApp.getState();
  const linkedCwd = useApp((s) => (tab.linkedTo ? s.tabs.find((t) => t.id === tab.linkedTo)?.cwd : undefined));
  const linkedTitle = useApp((s) => (tab.linkedTo ? s.tabs.find((t) => t.id === tab.linkedTo)?.title : undefined));

  // Connect (or attach to the terminal's connection) once per attempt.
  useEffect(() => {
    if (startedSeq.get(tab.id) === tab.connectSeq) return;
    startedSeq.set(tab.id, tab.connectSeq);
    const seq = tab.connectSeq;
    backend().then((b) =>
      b
        .connect(
          {
            tabId: tab.id,
            kind: "sftp",
            sessionId: tab.sessionId,
            quick: tab.quick,
            connId: tab.reuseConnId,
            cols: 80,
            rows: 24,
          },
          (ev) => {
            if (startedSeq.get(tab.id) !== seq || ev.type === "data") return;
            useApp.getState().onTabEvent(tab.id, ev);
          },
        )
        .catch((e) => useApp.getState().onTabEvent(tab.id, { type: "error", message: String(e), detail: "" })),
    );
  }, [tab.id, tab.connectSeq, tab.sessionId, tab.quick, tab.reuseConnId]);

  useEffect(() => {
    localPlaces().then(setPlaces).catch(() => {});
  }, []);

  const remoteSrc = useMemo<FsSource | null>(() => {
    if (!connId) return null;
    const b = backend();
    return {
      side: "remote",
      sep: "/",
      windows: false,
      list: async (p) => (await b).fsList(connId, p),
      mkdir: async (p) => (await b).fsMkdir(connId, p),
      rename: async (f, t) => (await b).fsRename(connId, f, t),
      remove: async (ps, op) => (await b).fsRemove(connId, ps, op),
      dirSize: async (p, op) => (await b).fsDirSize(connId, p, op),
    };
  }, [connId]);

  const localSrc = useMemo<FsSource | null>(() => {
    if (!places) return null;
    const b = backend();
    const windows = places.separator === "\\";
    return {
      side: "local",
      sep: places.separator,
      windows,
      list: async (p) => (await b).localList(p),
      mkdir: async (p) => (await b).localMkdir(p),
      rename: async (f, t) => (await b).localRename(f, t),
      remove: async (ps, op) => (await b).localRemove(ps, op),
      dirSize: async (p, op) => (await b).localDirSize(p, op),
      places: [
        { label: "Home", path: places.home },
        ...places.roots.map((r) => ({ label: r, path: r })),
      ],
    };
  }, [places]);

  // ---- follow the linked terminal

  useEffect(() => {
    if (tab.follow && linkedCwd && linkedCwd !== remotePath) setNav((n) => ({ path: linkedCwd, seq: (n?.seq ?? 0) + 1 }));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab.follow, linkedCwd]);

  useEffect(() => {
    const f = (e: Event) => {
      const d = (e as CustomEvent<{ tabId: string; path: string }>).detail;
      if (d.tabId === tab.id) setNav((n) => ({ path: d.path, seq: (n?.seq ?? 0) + 1 }));
    };
    window.addEventListener("sshx:navigate", f);
    return () => window.removeEventListener("sshx:navigate", f);
  }, [tab.id]);

  const toggleFollow = async (on: boolean) => {
    a.setFollow(tab.id, on);
    if (on && tab.linkedTo) {
      const cwd = await (await backend()).termCwd(tab.linkedTo).catch(() => null);
      if (cwd) setNav((n) => ({ path: cwd, seq: (n?.seq ?? 0) + 1 }));
    }
  };

  // ---- transfers and drops

  const remember = (p: string) => {
    setLocalPath(p);
    localStorage.setItem("sshx.localPath", p);
  };

  const upload = (paths: string[], dir = remotePath) => a.transfer(tab.id, "upload", paths, dir);
  const download = (paths: string[], dir = localPath) => a.transfer(tab.id, "download", paths, dir);
  const downloadTo = async (paths: string[]) => {
    const dir = await (await backend()).pickFolder("Download to");
    if (dir) download(paths, dir);
  };
  const uploadPicked = async () => {
    const files = await (await backend()).pickFiles("Upload to " + remotePath);
    if (files.length) upload(files);
  };

  const onDropFiles = async (drag: FilesDrag, side: Side, dir: string) => {
    if (drag.side !== side) {
      if (side === "remote") upload(drag.paths, dir);
      else download(drag.paths, dir);
      return;
    }
    // Same side: move into the folder it was dropped on.
    const src = side === "remote" ? remoteSrc : localSrc;
    if (!src) return;
    const moves = drag.paths.filter((p) => p !== dir && !dir.startsWith(p + src.sep) && parentOf(p) !== dir);
    if (!moves.length) return;
    try {
      for (const p of moves) await src.rename(p, joinPath(dir, baseName(p), src.sep));
    } catch (e) {
      const msg = typeof e === "object" && e && "message" in e ? String((e as { message: string }).message) : String(e);
      a.setError(`Could not move: ${msg}`);
    }
    a.bumpFs();
  };

  // Files dragged in from the OS: drop on the server side (or a server folder) to upload.
  useEffect(() => {
    if (!active || !connId) return;
    let un: (() => void) | null = null;
    let dead = false;
    backend().then((b) => {
      if (dead) return;
      un = b.onFileDrop((ev) => {
        if (ev.type === "leave") {
          setOsOver(false);
          useDrag.setState({ over: null });
          return;
        }
        const t = document.elementFromPoint(ev.x, ev.y)?.closest<HTMLElement>("[data-drop-dir]");
        const onRemote = t?.dataset.dropSide === "remote";
        if (ev.type === "over") {
          setOsOver(true);
          useDrag.setState({ over: onRemote ? `${t!.dataset.dropPane}|${t!.dataset.dropDir}` : null });
          return;
        }
        setOsOver(false);
        useDrag.setState({ over: null });
        if (onRemote) upload(ev.paths, t!.dataset.dropDir!);
        else if (ev.paths.length) a.setError("Drop files on the server side to upload them.");
      });
    });
    return () => {
      dead = true;
      un?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, connId, remotePath]);

  const setLayoutSaved = (l: Layout) => {
    setLayout(l);
    localStorage.setItem("sshx.layout", l);
    if (l === "explorer") setFocus("remote");
  };

  const initialLocal = useMemo(() => localStorage.getItem("sshx.localPath") || places?.home || "", [places]);
  const commander = layout === "commander";
  const linked = tab.linkedTo && linkedTitle !== undefined;

  return (
    <div className={`sftp-view${osOver ? " os-drag" : ""}`} style={{ display: active ? "flex" : "none" }} data-testid="sftp-view">
      <div className="sftp-bar">
        <div className="seg" role="group" aria-label="Layout">
          <button className={commander ? "on" : ""} title="Commander: this computer and the server side by side" onClick={() => setLayoutSaved("commander")}>
            <IconColumns /> Commander
          </button>
          <button className={!commander ? "on" : ""} title="Explorer: the server only" onClick={() => setLayoutSaved("explorer")}>
            <IconList /> Explorer
          </button>
        </div>
        {linked && (
          <label className="check" title={`Show the folder the shell in "${linkedTitle}" is in, as you cd around`}>
            <input type="checkbox" checked={!!tab.follow} onChange={(e) => toggleFollow(e.target.checked)} />
            Follow terminal
          </label>
        )}
        <span className="spacer" />
        {!commander && (
          <button disabled={!connId || !remotePath} onClick={uploadPicked} title="Choose files to upload to this folder">
            <IconUpload /> Upload…
          </button>
        )}
        <button disabled={!connId || !remotePath} onClick={() => a.openTerminalHere(tab.id, remotePath)} title="Open a terminal in this server folder">
          <IconTerminal /> Terminal here
        </button>
      </div>

      <div className={`sftp-panes ${layout}`}>
        {commander && localSrc && (
          <FilePane
            paneId={`${tab.id}:local`}
            title="This computer"
            source={localSrc}
            initialPath={initialLocal}
            focused={focus === "local"}
            onFocus={() => setFocus("local")}
            onSwitchPane={() => setFocus("remote")}
            send={connId ? { label: "Upload", run: (ps) => upload(ps) } : undefined}
            onDropFiles={onDropFiles}
            onPathChange={remember}
          />
        )}
        {remoteSrc ? (
          <FilePane
            key={connId}
            paneId={`${tab.id}:remote`}
            title={commander ? `${tab.info!.username}@${tab.info!.host}` : undefined}
            source={remoteSrc}
            initialPath={tab.startDir ?? ""}
            focused={focus === "remote"}
            onFocus={() => setFocus("remote")}
            onSwitchPane={commander ? () => setFocus("local") : undefined}
            send={commander ? { label: "Download", run: (ps) => download(ps) } : { label: "Download to…", run: downloadTo }}
            actions={[
              ...(commander ? [{ label: "Download to…", run: downloadTo }] : []),
              {
                label: "Open terminal here",
                folderLevel: true,
                run: (_ps: string[], es: FileEntry[]) =>
                  a.openTerminalHere(tab.id, es.length === 1 && isDirLike(es[0]) ? es[0].path : remotePath),
              },
            ]}
            onDropFiles={onDropFiles}
            onPathChange={setRemotePath}
            nav={nav}
          />
        ) : (
          <div className="filepane placeholder">{tab.state === "connected" ? "Opening the file browser…" : ""}</div>
        )}
      </div>

      <Transfers tabId={tab.id} />
    </div>
  );
}

const parentOf = (p: string) => p.replace(/[\\/][^\\/]*$/, "") || "/";

function Transfers({ tabId }: { tabId: string }) {
  const all = useApp((s) => s.transfers);
  const transfers = all.filter((t) => t.tabId === tabId);
  if (!transfers.length) return null;
  const finished = transfers.some((t) => t.state !== "running" && t.state !== "planning");
  return (
    <div className="transfers" data-testid="transfers">
      <div className="transfers-head">
        <span>Transfers</span>
        <span className="spacer" />
        {finished && (
          <button className="link small" onClick={() => useApp.getState().clearTransfers(tabId)}>Clear finished</button>
        )}
      </div>
      {transfers.map((t) => (
        <TransferRow key={t.id} t={t} />
      ))}
    </div>
  );
}

function TransferRow({ t }: { t: Transfer }) {
  const [open, setOpen] = useState(false);
  const speed = useRef({ at: 0, bytes: 0, rate: 0 });
  const p = t.progress;
  if (p && t.state === "running") {
    // Smoothed rate from progress updates (~10/s).
    const now = Date.now();
    const s = speed.current;
    if (s.at && now - s.at >= 500) {
      const inst = ((p.doneBytes - s.bytes) * 1000) / (now - s.at);
      s.rate = s.rate ? s.rate * 0.7 + inst * 0.3 : inst;
      s.at = now;
      s.bytes = p.doneBytes;
    } else if (!s.at) {
      s.at = now;
      s.bytes = p.doneBytes;
    }
  }
  const total = p?.totalBytes ?? t.summary?.totalBytes ?? 0;
  const done = p?.doneBytes ?? 0;
  const pct = total ? Math.min(100, (done / total) * 100) : t.state === "done" ? 100 : 0;
  const files = p?.files ?? t.summary?.files ?? 0;
  const status =
    t.state === "planning" ? "Preparing…"
    : t.state === "running" ? `${formatSize(done)} of ${formatSize(total)} · file ${Math.min((p?.doneFiles ?? 0) + 1, files)} of ${files}` +
        (speed.current.rate > 0 ? ` · ${formatSize(speed.current.rate)}/s · ${formatEta(total - done, speed.current.rate)} left` : "")
    : t.state === "done" ? `Done · ${files} file${files === 1 ? "" : "s"}, ${formatSize(total)}`
    : t.state === "stopped" ? "Stopped"
    : t.error?.message ?? "Failed";
  return (
    <div className={`transfer ${t.state}`} data-state={t.state}>
      <span className="transfer-label" title={t.label}>{t.label}</span>
      <div className="bar"><div style={{ width: `${pct}%` }} /></div>
      <span className="transfer-status" title={p?.current ?? ""}>{status}</span>
      {(t.state === "running" || t.state === "planning") && (
        <button className="link small" onClick={() => useApp.getState().stopTransfer(t.id)}>Stop</button>
      )}
      {t.state === "failed" && t.error?.detail && (
        <button className="link small" onClick={() => setOpen((v) => !v)}>{open ? "Hide details" : "Details"}</button>
      )}
      {t.summary && t.summary.skipped.length > 0 && t.state === "done" && (
        <span className="muted small" title={t.summary.skipped.join("\n")}>{t.summary.skipped.length} skipped</span>
      )}
      {open && <pre className="detail selectable">{t.error?.detail}</pre>}
    </div>
  );
}
