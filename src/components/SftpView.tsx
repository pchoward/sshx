// A file-browser tab: Commander (this computer | server) or Explorer (server
// only), linked-terminal follow and OS file drops. Copies go to the queue.

import { useEffect, useMemo, useState } from "react";
import { backend } from "../api/backend";
import type { FileEntry, LocalPlaces } from "../api/types";
import { PermissionsDialog } from "./PermissionsDialog";
import { SyncDialog } from "./SyncDialog";
import { useQueue } from "../store/queue";
import { useWatches } from "../store/watches";
import { rememberRemotePath, useApp, type Tab } from "../store/app";
import { useDrag } from "../lib/drag";
import { baseName, isDirLike, joinPath } from "../lib/files";
import { FilePane, type FilesDrag, type FsSource, type Side } from "./FilePane";
import { IconColumns, IconList, IconTerminal, IconUpload } from "./Icons";

type Layout = "commander" | "explorer";

// Connect attempts already started, per tab (StrictMode runs effects twice).
const startedSeq = new Map<string, number>();

let placesCache: Promise<LocalPlaces> | null = null;
const localPlaces = () => (placesCache ??= backend().then((b) => b.localPlaces()));

export function SftpView({ tab, active, detached = false, onRemotePath }: {
  tab: Tab;
  active: boolean;
  detached?: boolean;
  onRemotePath?: (path: string) => void;
}) {
  const [layout, setLayout] = useState<Layout>(() => (localStorage.getItem("sshx.layout") as Layout) || "commander");
  const [places, setPlaces] = useState<LocalPlaces | null>(null);
  const [focus, setFocus] = useState<Side>("remote");
  const [remotePath, setRemotePath] = useState("");
  const [perms, setPerms] = useState<FileEntry[] | null>(null);
  const [syncOpen, setSyncOpen] = useState(false);
  const [localPath, setLocalPath] = useState("");
  const [nav, setNav] = useState<{ path: string; seq: number } | undefined>();
  const [osOver, setOsOver] = useState(false);
  const [scpConnId, setScpConnId] = useState<string>();
  const connId = tab.info?.connId;
  const a = useApp.getState();
  const linkedCwd = useApp((s) => (tab.linkedTo ? s.tabs.find((t) => t.id === tab.linkedTo)?.cwd : undefined));
  const linkedTitle = useApp((s) => (tab.linkedTo ? s.tabs.find((t) => t.id === tab.linkedTo)?.title : undefined));

  // Connect (or attach to the terminal's connection) once per attempt.
  useEffect(() => {
    if (detached || startedSeq.get(tab.id) === tab.connectSeq) return;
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
  }, [tab.id, tab.connectSeq, tab.sessionId, tab.quick, tab.reuseConnId, detached]);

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
      list: async (p) => {
        const listing = await (await b).fsList(connId, p);
        if (listing.scpFallback && useApp.getState().tabs.find((t) => t.id === tab.id)?.info?.connId === connId) {
          setScpConnId(connId);
        }
        return listing;
      },
      mkdir: async (p) => (await b).fsMkdir(connId, p),
      rename: async (f, t) => (await b).fsRename(connId, f, t),
      remove: async (ps, op) => (await b).fsRemove(connId, ps, op),
      dirSize: async (p, op) => (await b).fsDirSize(connId, p, op),
      bookmarkKey: tab.info ? `${tab.info.username}@${tab.info.host}:${tab.info.port}` : "remote",
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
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
      bookmarkKey: null,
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
  const edit = {
    label: "Edit (F4)",
    run: (_ps: string[], es: FileEntry[]) => es.filter((e) => !isDirLike(e)).forEach((e) => a.openEditor(tab.id, e.path)),
  };
  const openExternal = async (path: string) => {
    const err = await useWatches.getState().open(connId!, path);
    if (err) a.setError(err);
    else {
      useQueue.getState().setTab("editing");
      useQueue.getState().setOpen(true);
    }
  };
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
        const onRemote = t?.dataset.dropPane === `${tab.id}:remote`;
        if (ev.type === "over") {
          setOsOver(true);
          useDrag.setState({ over: onRemote ? `${t!.dataset.dropPane}|${t!.dataset.dropDir}` : null });
          return;
        }
        setOsOver(false);
        useDrag.setState({ over: null });
        if (onRemote) upload(ev.paths, t!.dataset.dropDir!);
        else if (t?.dataset.dropSide !== "remote" && ev.paths.length && useApp.getState().activeTabId === tab.id) {
          a.setError("Drop files on the server side to upload them.");
        }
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
        {commander && (
          <button disabled={!connId || !remotePath || !localPath} onClick={() => setSyncOpen(true)} title="Compare this computer's folder with the server's, then sync" data-testid="open-sync">
            Compare…
          </button>
        )}
        <button disabled={!connId || !remotePath} onClick={() => a.openTerminalHere(tab.id, remotePath)} title="Open a terminal in this server folder">
          <IconTerminal /> Terminal here
        </button>
      </div>
      {connId && scpConnId === connId && <div className="scp-banner" role="status">
        SCP fallback active. This server does not provide SFTP.
      </div>}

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
            edit={edit}
            actions={[
              edit,
              {
                label: "Edit in external editor",
                run: (_ps: string[], es: FileEntry[]) => es.filter((e) => !isDirLike(e)).forEach((e) => openExternal(e.path)),
              },
              ...(commander ? [{ label: "Download to…", run: downloadTo }] : []),
              { label: "Permissions…", run: (_ps: string[], es: FileEntry[]) => es.length && setPerms(es) },
              {
                label: "Run in terminal…",
                visible: (entries) => entries.length === 1 && entries[0].kind === "file" && ((entries[0].permissions ?? 0) & 0o111) !== 0,
                run: (_paths, entries) => a.runRemoteFile(tab.id, entries[0].path),
              },
              {
                label: "Open terminal here",
                folderLevel: true,
                run: (_ps: string[], es: FileEntry[]) =>
                  a.openTerminalHere(tab.id, es.length === 1 && isDirLike(es[0]) ? es[0].path : remotePath),
              },
            ]}
            onDropFiles={onDropFiles}
            onPathChange={(p) => {
              setRemotePath(p);
              rememberRemotePath(tab.id, p);
              onRemotePath?.(p);
            }}
            nav={nav}
          />
        ) : (
          <div className="filepane placeholder">{tab.state === "connected" ? "Opening the file browser…" : ""}</div>
        )}
      </div>
      {perms && connId && <PermissionsDialog connId={connId} entries={perms} onClose={() => setPerms(null)} />}
      {syncOpen && connId && (
        <SyncDialog connId={connId} localDir={localPath} remoteDir={remotePath} server={tab.info ? `${tab.info.username}@${tab.info.host}` : "server"} onClose={() => setSyncOpen(false)} />
      )}
    </div>
  );
}

const parentOf = (p: string) => p.replace(/[\\/][^\\/]*$/, "") || "/";
