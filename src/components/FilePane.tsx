// One file list (local or remote): path bar, sortable columns, virtualized
// rows, multi-select, keyboard, context menu, rename/new folder/delete and
// pointer-based drag. Transfers are the parent's business (onSend/onDrop).

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { DirSize, FileEntry, Listing } from "../api/types";
import { backend } from "../api/backend";
import { errInfo, useApp } from "../store/app";
import { beginPointerDrag, consumeDragClick, useDrag } from "../lib/drag";
import {
  breadcrumbs,
  filterEntries,
  formatDate,
  formatSize,
  isDirLike,
  joinPath,
  modeString,
  nameProblem,
  octal,
  rangeSelect,
  sortEntries,
  uniqueName,
  type Sort,
  type SortKey,
} from "../lib/files";
import { uuid } from "../lib/tree";
import { IconChevron, IconFile, IconFolder, IconLink, IconRefresh } from "./Icons";

export type Side = "local" | "remote";

/** The file system a pane shows. */
export interface FsSource {
  side: Side;
  sep: string;
  windows: boolean;
  list(path: string): Promise<Listing>;
  mkdir(path: string): Promise<void>;
  rename(from: string, to: string): Promise<void>;
  remove(paths: string[], opId: string): Promise<void>;
  dirSize(path: string, opId: string): Promise<DirSize>;
  /** Places for the drop-down (home, drives). */
  places?: { label: string; path: string }[];
  /** Bookmarks key: null = this computer, "user@host:port" = a server. */
  bookmarkKey: string | null;
}

/** Files dragged from a pane. */
export interface FilesDrag {
  side: Side;
  paneId: string;
  paths: string[];
}

export interface PaneAction {
  label: string;
  run: (paths: string[], entries: FileEntry[]) => void;
  /** Shown for an empty selection too (acts on the current folder). */
  folderLevel?: boolean;
  visible?: (entries: FileEntry[]) => boolean;
}

interface Props {
  paneId: string;
  source: FsSource;
  initialPath: string;
  focused: boolean;
  onFocus: () => void;
  /** Tab key: move focus to the other pane. */
  onSwitchPane?: () => void;
  /** F5 / double-click a file: copy to the other side. */
  send?: PaneAction;
  /** Extra context-menu entries (e.g. "Download to…", "Open terminal here"). */
  actions?: PaneAction[];
  /** F4: edit the selected files. */
  edit?: PaneAction;
  onDropFiles: (drag: FilesDrag, targetSide: Side, dir: string) => void;
  onPathChange?: (path: string) => void;
  /** External navigation (follow terminal, Ctrl+Alt+S); seq makes repeats count. */
  nav?: { path: string; seq: number };
  title?: string;
}

const ROW = 22;

interface Busy {
  label: string;
  opId: string;
}

interface Menu {
  x: number;
  y: number;
  onRow: boolean;
}

export function FilePane(p: Props) {
  const { source: src } = p;
  const remote = src.side === "remote";
  const fsSeq = useApp((s) => s.fsSeq);
  const dropKey = useDrag((s) => s.over);

  const [listing, setListing] = useState<Listing | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<{ message: string; detail: string } | null>(null);
  const [showDetail, setShowDetail] = useState(false);
  const [hist, setHist] = useState<{ back: string[]; fwd: string[] }>({ back: [], fwd: [] });
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [anchor, setAnchor] = useState<string | null>(null);
  const [cursor, setCursor] = useState<string | null>(null);
  const [sort, setSort] = useState<Sort>({ key: "name", asc: true });
  const [filter, setFilter] = useState("");
  const [showHidden, setShowHidden] = useState(() => localStorage.getItem("sshx.hidden") === "1");
  const [editingPath, setEditingPath] = useState(false);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [busy, setBusy] = useState<Busy | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [menu, setMenu] = useState<Menu | null>(null);
  const [bmMenu, setBmMenu] = useState<Menu | null>(null);
  const allBookmarks = useApp((s) => s.tree.bookmarks);
  const bookmarks = (allBookmarks ?? []).filter((b) => b.target === src.bookmarkKey);
  const [scroll, setScroll] = useState({ top: 0, height: 400 });
  const listRef = useRef<HTMLDivElement>(null);
  const typeahead = useRef({ text: "", at: 0 });
  const loadSeq = useRef(0);

  const path = listing?.path ?? "";
  const marked = bookmarks.some((b) => b.path === path);

  const load = useCallback(
    async (to: string, opts: { push?: boolean; keepSelection?: boolean; select?: string } = {}) => {
      const seq = ++loadSeq.current;
      setLoading(true);
      let failed = false;
      try {
        const l = await src.list(to);
        if (seq !== loadSeq.current) return true; // superseded: not a failure
        setListing((prev) => {
          if (opts.push && prev && prev.path !== l.path) setHist((h) => ({ back: [...h.back, prev.path], fwd: [] }));
          return l;
        });
        setError(null);
        if (opts.select) {
          setSelected(new Set([opts.select]));
          setAnchor(opts.select);
          setCursor(opts.select);
        } else if (opts.keepSelection) {
          const names = new Set(l.entries.map((e) => e.path));
          setSelected((s) => new Set([...s].filter((x) => names.has(x))));
        } else {
          setSelected(new Set());
          setAnchor(null);
          setCursor(null);
          setFilter("");
          listRef.current?.scrollTo({ top: 0 });
        }
      } catch (e) {
        if (seq === loadSeq.current) {
          failed = true;
          setError(errInfo(e));
          setShowDetail(false);
        }
      } finally {
        if (seq === loadSeq.current) setLoading(false);
      }
      return !failed;
    },
    [src],
  );

  const go = (to: string) => load(to, { push: true });

  useEffect(() => {
    // A start folder that is gone (or not allowed) falls back to home.
    load(p.initialPath).then((ok) => {
      if (!ok && p.initialPath) load("");
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [src]);

  useEffect(() => {
    if (p.nav) go(p.nav.path);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [p.nav?.seq]);

  // Something changed files (transfer, other pane): list again quietly.
  useEffect(() => {
    if (fsSeq && path) load(path, { keepSelection: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fsSeq]);

  useEffect(() => {
    if (path) p.onPathChange?.(path);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [path]);

  useEffect(() => {
    if (p.focused && !renaming && !creating && !editingPath) listRef.current?.focus({ preventScroll: true });
  }, [p.focused, renaming, creating, editingPath]);

  useLayoutEffect(() => {
    const el = listRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setScroll({ top: el.scrollTop, height: el.clientHeight }));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const rows = useMemo(
    () => sortEntries(filterEntries(listing?.entries ?? [], filter, showHidden), sort),
    [listing, filter, showHidden, sort],
  );
  const order = useMemo(() => rows.map((r) => r.path), [rows]);
  const byPath = useMemo(() => new Map(rows.map((r) => [r.path, r])), [rows]);
  const selEntries = rows.filter((r) => selected.has(r.path));
  const selPaths = selEntries.map((e) => e.path);

  // ---- actions

  const open = (e: FileEntry) => {
    if (isDirLike(e)) go(e.path);
    else if (p.send) p.send.run([e.path], [e]);
  };

  const up = () => listing?.parent && load(listing.parent, { push: true, select: listing.path });
  const back = () => {
    const to = hist.back[hist.back.length - 1];
    if (to === undefined) return;
    setHist((h) => ({ back: h.back.slice(0, -1), fwd: [path, ...h.fwd] }));
    load(to);
  };
  const fwd = () => {
    const to = hist.fwd[0];
    if (to === undefined) return;
    setHist((h) => ({ back: [...h.back, path], fwd: h.fwd.slice(1) }));
    load(to);
  };
  const refresh = () => path && load(path, { keepSelection: true });

  const run = async (label: string, fn: (opId: string) => Promise<unknown>) => {
    const opId = uuid();
    setBusy({ label, opId });
    setMessage(null);
    try {
      return await fn(opId);
    } catch (e) {
      const err = errInfo(e);
      if (err.message !== "Stopped") {
        setError(err);
        setShowDetail(false);
      }
    } finally {
      setBusy(null);
    }
  };

  const doRename = async (from: FileEntry, name: string) => {
    setRenaming(null);
    if (name === from.name) return;
    const problem = nameProblem(name, src.windows);
    if (problem) return setError({ message: problem, detail: "" });
    const to = joinPath(path, name.trim(), src.sep);
    await run("Renaming…", () => src.rename(from.path, to));
    await load(path, { select: to });
    useApp.getState().bumpFs();
  };

  const doMkdir = async (name: string) => {
    setCreating(false);
    if (!name.trim()) return;
    const problem = nameProblem(name, src.windows);
    if (problem) return setError({ message: problem, detail: "" });
    const to = joinPath(path, name.trim(), src.sep);
    await run("Creating folder…", () => src.mkdir(to));
    await load(path, { select: to });
  };

  const askDelete = () => {
    if (!selEntries.length) return;
    const n = selEntries.length;
    const dirs = selEntries.filter((e) => e.kind === "dir").length;
    const what = n === 1 ? `"${selEntries[0].name}"` : `${n} items`;
    useApp.getState().askConfirm({
      title: "Delete",
      message: `Delete ${what} ${remote ? "from the server" : "from this computer"}?`,
      detail:
        (dirs ? "Folders are deleted with everything in them. " : "") +
        (remote || !src.windows ? "This can't be undone." : "Files are deleted, not moved to the Recycle Bin."),
      confirmLabel: "Delete",
      danger: true,
      onConfirm: async () => {
        const paths = selPaths;
        await run(n === 1 ? `Deleting ${selEntries[0].name}…` : `Deleting ${n} items…`, (op) => src.remove(paths, op));
        await load(path, { keepSelection: true });
        useApp.getState().bumpFs();
      },
    });
  };

  const folderSize = async (e: FileEntry) => {
    const r = (await run(`Measuring ${e.name}…`, (op) => src.dirSize(e.path, op))) as DirSize | undefined;
    if (r) {
      setMessage(
        `${e.name}: ${formatSize(r.bytes)} in ${r.files} file${r.files === 1 ? "" : "s"}, ${r.dirs} folder${r.dirs === 1 ? "" : "s"}` +
          (r.errors ? ` (${r.errors} could not be read)` : ""),
      );
    }
  };

  const copyPaths = (paths: string[]) => navigator.clipboard?.writeText(paths.join("\n")).catch(() => {});

  // ---- selection

  const clickRow = (ev: React.MouseEvent, e: FileEntry) => {
    if (consumeDragClick()) return;
    p.onFocus();
    if (ev.shiftKey) setSelected(rangeSelect(order, anchor, e.path));
    else if (ev.ctrlKey || ev.metaKey) {
      const next = new Set(selected);
      if (next.has(e.path)) next.delete(e.path);
      else next.add(e.path);
      setSelected(next);
      setAnchor(e.path);
    } else {
      setSelected(new Set([e.path]));
      setAnchor(e.path);
    }
    setCursor(e.path);
  };

  const moveCursor = (to: number, extend: boolean) => {
    if (!order.length) return;
    const i = Math.max(0, Math.min(order.length - 1, to));
    const target = order[i];
    setCursor(target);
    if (extend) setSelected(rangeSelect(order, anchor ?? target, target));
    else {
      setSelected(new Set([target]));
      setAnchor(target);
    }
    // Keep the cursor row in view.
    const el = listRef.current;
    if (el) {
      const y = i * ROW;
      const head = ROW;
      if (y < el.scrollTop) el.scrollTop = y;
      else if (y + ROW + head > el.scrollTop + el.clientHeight) el.scrollTop = y + ROW + head - el.clientHeight;
    }
  };

  const onKey = (e: React.KeyboardEvent) => {
    if (renaming || creating) return;
    const ci = cursor ? order.indexOf(cursor) : -1;
    const page = Math.max(1, Math.floor((listRef.current?.clientHeight ?? 400) / ROW) - 2);
    const cur = cursor ? byPath.get(cursor) : undefined;
    const k = e.key;
    const handled = () => {
      e.preventDefault();
      e.stopPropagation();
    };
    if (k === "ArrowDown") return handled(), moveCursor(ci + 1, e.shiftKey);
    if (k === "ArrowUp" && !e.altKey) return handled(), moveCursor(ci - 1, e.shiftKey);
    if (k === "PageDown") return handled(), moveCursor(ci + page, e.shiftKey);
    if (k === "PageUp") return handled(), moveCursor(ci - page, e.shiftKey);
    if (k === "Home") return handled(), moveCursor(0, e.shiftKey);
    if (k === "End") return handled(), moveCursor(order.length - 1, e.shiftKey);
    if (k === "Enter" && cur) return handled(), open(cur);
    if (k === "Backspace" || (k === "ArrowUp" && e.altKey)) return handled(), up();
    if (k === "ArrowLeft" && e.altKey) return handled(), back();
    if (k === "ArrowRight" && e.altKey) return handled(), fwd();
    if (k === "F2" && cur) return handled(), setRenaming(cur.path);
    if (k === "Delete") return handled(), askDelete();
    if (k === "F5" && p.send && selPaths.length) return handled(), p.send.run(selPaths, selEntries);
    if (k === "F7") return handled(), setCreating(true);
    if (k === "F4" && p.edit) {
      const files = selEntries.filter((x) => !isDirLike(x));
      return handled(), files.length && p.edit.run(files.map((x) => x.path), files);
    }
    if (k === "Tab" && p.onSwitchPane && !e.ctrlKey) return handled(), p.onSwitchPane();
    if ((e.ctrlKey || e.metaKey) && e.code === "KeyA") return handled(), setSelected(new Set(order));
    if ((e.ctrlKey || e.metaKey) && e.code === "KeyR") return handled(), refresh();
    if ((e.ctrlKey || e.metaKey) && e.code === "KeyD") return handled(), path && useApp.getState().toggleBookmark(src.bookmarkKey, path);
    if ((e.ctrlKey || e.metaKey) && e.code === "KeyL") return handled(), setEditingPath(true);
    if (k === "Escape") return handled(), setSelected(new Set());
    // Type to jump to a name.
    if (k.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
      const now = Date.now();
      const t = typeahead.current;
      t.text = now - t.at > 700 ? k.toLowerCase() : t.text + k.toLowerCase();
      t.at = now;
      const i = rows.findIndex((r) => r.name.toLowerCase().startsWith(t.text));
      if (i >= 0) {
        handled();
        moveCursor(i, false);
      }
    }
  };

  // ---- drag

  const dragKey = (dir: string) => `${p.paneId}|${dir}`;
  const startDrag = (ev: React.PointerEvent, e: FileEntry) => {
    if (renaming) return;
    beginPointerDrag(ev, {
      onStart: () => {
        const paths = selected.has(e.path) ? selPaths : [e.path];
        if (!selected.has(e.path)) {
          setSelected(new Set([e.path]));
          setAnchor(e.path);
        }
        const drag: FilesDrag = { side: src.side, paneId: p.paneId, paths };
        return { kind: "files", label: paths.length === 1 ? e.name : `${paths.length} items`, data: drag };
      },
      onMove: (_x, _y, el) => {
        const t = el?.closest<HTMLElement>("[data-drop-dir]");
        const k = t ? `${t.dataset.dropPane}|${t.dataset.dropDir}` : null;
        if (useDrag.getState().over !== k) useDrag.setState({ over: k });
      },
      onDrop: (_x, _y, el) => {
        const t = el?.closest<HTMLElement>("[data-drop-dir]");
        if (!t) return;
        const drag = { side: src.side, paneId: p.paneId, paths: selected.has(e.path) ? selPaths : [e.path] };
        p.onDropFiles(drag, t.dataset.dropSide as Side, t.dataset.dropDir!);
      },
    });
  };

  // ---- render

  // Every row uses the same fixed tracks, so columns line up whatever the content.
  const cols = remote
    ? "minmax(150px, 1fr) 72px 136px 112px 72px 72px"
    : "minmax(150px, 1fr) 72px 136px";
  const minWidth = remote ? 614 : 358;
  const headers: [SortKey, string][] = remote
    ? [["name", "Name"], ["size", "Size"], ["mtime", "Modified"], ["permissions", "Permissions"], ["owner", "Owner"], ["group", "Group"]]
    : [["name", "Name"], ["size", "Size"], ["mtime", "Modified"]];

  const first = Math.max(0, Math.floor(scroll.top / ROW) - 10);
  const last = Math.min(rows.length, Math.ceil((scroll.top + scroll.height) / ROW) + 10);
  const totalSel = selEntries.reduce((a, e) => a + (isDirLike(e) ? 0 : e.size), 0);
  const now = new Date();

  return (
    <div
      className={`filepane${p.focused ? " focused" : ""}${dropKey === dragKey(path) ? " drop-target" : ""}`}
      data-drop-pane={p.paneId}
      data-drop-side={src.side}
      data-drop-dir={path}
      data-testid={`pane-${src.side}`}
      onPointerDown={p.onFocus}
    >
      <div className="pane-nav">
        {p.title && <span className="pane-title">{p.title}</span>}
        <button className="icon" title="Back (Alt+Left)" disabled={!hist.back.length} onClick={back}>
          <IconChevron open={false} flip />
        </button>
        <button className="icon" title="Forward (Alt+Right)" disabled={!hist.fwd.length} onClick={fwd}>
          <IconChevron open={false} />
        </button>
        <button className="icon" title="Up (Backspace)" disabled={!listing?.parent} onClick={up}>
          <IconChevron open={false} up />
        </button>
        {src.places && src.places.length > 0 && (
          <select
            className="places"
            title="Places"
            value=""
            onChange={(e) => e.target.value && go(e.target.value)}
          >
            <option value="">Places</option>
            {src.places.map((pl) => (
              <option key={pl.path} value={pl.path}>{pl.label}</option>
            ))}
          </select>
        )}
        {!src.places && (
          <button className="icon" title="Home folder" onClick={() => go("~")}>⌂</button>
        )}
        {editingPath ? (
          <input
            className="path-input mono"
            autoFocus
            defaultValue={path}
            onFocus={(e) => e.target.select()}
            onKeyDown={(e) => {
              e.stopPropagation();
              if (e.key === "Enter") {
                setEditingPath(false);
                go(e.currentTarget.value.trim());
              }
              if (e.key === "Escape") setEditingPath(false);
            }}
            onBlur={() => setEditingPath(false)}
          />
        ) : (
          <div className="crumbs" title={`${path}\n(click empty space or Ctrl+L to type a path)`} onClick={() => setEditingPath(true)}>
            {breadcrumbs(path, src.sep).map((c, i) => (
              <span key={c.path} className="crumb-wrap">
                {i >= (src.sep === "/" ? 2 : 1) && <span className="crumb-sep">{src.sep === "/" ? "/" : "\\"}</span>}
                <button
                  className="crumb"
                  onClick={(e) => {
                    e.stopPropagation();
                    if (c.path !== path) go(c.path);
                  }}
                >
                  {c.label === "/" ? "/" : c.label}
                </button>
              </span>
            ))}
          </div>
        )}
        <button className="icon" title="Refresh (Ctrl+R)" onClick={refresh}>
          {loading ? <span className="spinner" /> : <IconRefresh />}
        </button>
        <button
          className={`icon bookmark${marked ? " on" : ""}`}
          title="Bookmarks (Ctrl+D bookmarks this folder)"
          data-testid="bookmarks"
          onClick={(e) => {
            const r = e.currentTarget.getBoundingClientRect();
            setBmMenu({ x: r.left, y: r.bottom + 2, onRow: false });
          }}
        >
          {marked ? "★" : "☆"}
        </button>
      </div>
      <div className="pane-tools">
        <input
          className="filter"
          placeholder="Filter (* and ? work)"
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              setFilter("");
              listRef.current?.focus();
            }
            if (e.key === "ArrowDown") listRef.current?.focus();
          }}
        />
        <label className="check small" title="Show files whose names start with a dot">
          <input
            type="checkbox"
            checked={showHidden}
            onChange={(e) => {
              setShowHidden(e.target.checked);
              localStorage.setItem("sshx.hidden", e.target.checked ? "1" : "0");
            }}
          />
          Hidden files
        </label>
        <button className="small" title="New folder (F7)" onClick={() => setCreating(true)} disabled={!listing}>New folder</button>
      </div>

      {error && (
        <div className="pane-error" role="alert">
          <span className="grow">{error.message}</span>
          {error.detail && (
            <button className="link small" onClick={() => setShowDetail((v) => !v)}>{showDetail ? "Hide details" : "Details"}</button>
          )}
          <button className="link" title="Dismiss" onClick={() => setError(null)}>×</button>
          {showDetail && <pre className="detail selectable">{error.detail}</pre>}
        </div>
      )}

      <div
        className="filelist"
        ref={listRef}
        tabIndex={0}
        role="grid"
        aria-label={`${remote ? "Server" : "Local"} files`}
        onKeyDown={onKey}
        onScroll={(e) => setScroll({ top: e.currentTarget.scrollTop, height: e.currentTarget.clientHeight })}
        onContextMenu={(e) => {
          e.preventDefault();
          p.onFocus();
          setMenu({ x: e.clientX, y: e.clientY, onRow: false });
        }}
        onClick={(e) => {
          if (e.target === e.currentTarget && !consumeDragClick()) setSelected(new Set());
        }}
      >
        <div className="file-head" style={{ gridTemplateColumns: cols, minWidth }}>
          {headers.map(([k, label]) => (
            <button
              key={k}
              className={`col-${k}${sort.key === k ? " sorted" : ""}`}
              onClick={() => setSort((s) => ({ key: k, asc: s.key === k ? !s.asc : true }))}
            >
              {label}
              {sort.key === k && <span className="sort-arrow">{sort.asc ? "▲" : "▼"}</span>}
            </button>
          ))}
        </div>
        <div style={{ height: (rows.length + (creating ? 1 : 0)) * ROW, position: "relative", minWidth }}>
          {creating && (
            <div className="file-row creating" style={{ gridTemplateColumns: cols, top: 0 }}>
              <span className="cell-name">
                <IconFolder />
                <input
                  className="rename"
                  autoFocus
                  defaultValue={uniqueName("New folder", rows.map((r) => r.name))}
                  onFocus={(e) => e.target.select()}
                  onKeyDown={(e) => {
                    e.stopPropagation();
                    if (e.key === "Enter") doMkdir(e.currentTarget.value);
                    if (e.key === "Escape") setCreating(false);
                  }}
                  onBlur={(e) => doMkdir(e.currentTarget.value)}
                />
              </span>
            </div>
          )}
          {rows.slice(first, last).map((e, i) => {
            const idx = first + i;
            const sel = selected.has(e.path);
            const dirLike = isDirLike(e);
            const isDrop = dirLike && dropKey === dragKey(e.path);
            return (
              <div
                key={e.path}
                className={`file-row${sel ? " selected" : ""}${cursor === e.path ? " cursor" : ""}${isDrop ? " drop-inside" : ""}${e.hidden ? " dim" : ""}`}
                style={{ gridTemplateColumns: cols, top: (idx + (creating ? 1 : 0)) * ROW }}
                role="row"
                aria-selected={sel}
                data-name={e.name}
                {...(dirLike ? { "data-drop-pane": p.paneId, "data-drop-side": src.side, "data-drop-dir": e.path } : {})}
                onClick={(ev) => clickRow(ev, e)}
                onDoubleClick={() => open(e)}
                onPointerDown={(ev) => startDrag(ev, e)}
                onContextMenu={(ev) => {
                  ev.preventDefault();
                  ev.stopPropagation();
                  p.onFocus();
                  if (!sel) {
                    setSelected(new Set([e.path]));
                    setAnchor(e.path);
                  }
                  setCursor(e.path);
                  setMenu({ x: ev.clientX, y: ev.clientY, onRow: true });
                }}
                title={e.linkTarget ? `${e.name} → ${e.linkTarget}` : e.name}
              >
                <span className="cell-name">
                  {e.kind === "symlink" ? <IconLink dir={e.targetIsDir} /> : dirLike ? <IconFolder /> : <IconFile />}
                  {renaming === e.path ? (
                    <input
                      className="rename"
                      autoFocus
                      defaultValue={e.name}
                      onFocus={(ev) => {
                        // Select the name without its extension, like Explorer.
                        const dot = dirLike ? -1 : e.name.lastIndexOf(".");
                        ev.target.setSelectionRange(0, dot > 0 ? dot : e.name.length);
                      }}
                      onClick={(ev) => ev.stopPropagation()}
                      onPointerDown={(ev) => ev.stopPropagation()}
                      onKeyDown={(ev) => {
                        ev.stopPropagation();
                        if (ev.key === "Enter") doRename(e, ev.currentTarget.value);
                        if (ev.key === "Escape") setRenaming(null);
                      }}
                      onBlur={(ev) => doRename(e, ev.currentTarget.value)}
                    />
                  ) : (
                    <span className="fname">
                      {e.name}
                      {e.linkTarget && <span className="muted"> → {e.linkTarget}</span>}
                    </span>
                  )}
                </span>
                <span className="cell-size">{dirLike ? "" : formatSize(e.size)}</span>
                <span className="cell-date" title={e.mtime ? new Date(e.mtime * 1000).toString() : ""}>{formatDate(e.mtime, now)}</span>
                {remote && (
                  <span className="cell-perm mono" title={e.permissions !== null ? octal(e.permissions) : ""}>
                    {e.permissions !== null ? (
                      <>
                        {modeString(e.permissions)} <span className="muted">{octal(e.permissions).slice(1)}</span>
                      </>
                    ) : ""}
                  </span>
                )}
                {remote && <span className="cell-owner">{e.owner ?? ""}</span>}
                {remote && <span className="cell-group">{e.group ?? ""}</span>}
              </div>
            );
          })}
        </div>
        {listing && rows.length === 0 && !creating && (
          <div className="pane-empty">{filter ? "Nothing matches the filter." : "This folder is empty."}</div>
        )}
      </div>

      <div className="pane-status">
        {busy ? (
          <>
            <span className="spinner" />
            <span>{busy.label}</span>
            <button className="link small" onClick={() => backend().then((b) => b.opCancel(busy.opId))}>
              Stop
            </button>
          </>
        ) : message ? (
          <>
            <span className="grow">{message}</span>
            <button className="link" onClick={() => setMessage(null)}>×</button>
          </>
        ) : (
          <span>
            {rows.length} item{rows.length === 1 ? "" : "s"}
            {listing && rows.length !== listing.entries.length && <span className="muted"> ({listing.entries.length - rows.length} hidden)</span>}
            {selected.size > 0 && ` · ${selected.size} selected${totalSel ? ` (${formatSize(totalSel)})` : ""}`}
          </span>
        )}
      </div>

      {bmMenu && (
        <FileMenu
          menu={bmMenu}
          close={() => setBmMenu(null)}
          items={[
            { label: marked ? "Remove bookmark for this folder" : "Bookmark this folder (Ctrl+D)", run: () => path && useApp.getState().toggleBookmark(src.bookmarkKey, path) },
            null,
            ...bookmarks.map((b) => ({ label: `${b.name} — ${b.path}`, run: () => go(b.path) })),
          ]}
        />
      )}
      {menu && (
        <FileMenu
          menu={menu}
          close={() => setMenu(null)}
          items={[
            ...(menu.onRow && selEntries.length === 1 && isDirLike(selEntries[0]) ? [{ label: "Open", run: () => open(selEntries[0]) }] : []),
            ...(menu.onRow && p.send ? [{ label: `${p.send.label} (F5)`, run: () => p.send!.run(selPaths, selEntries) }] : []),
            ...(p.actions ?? [])
              .filter((a) => (menu.onRow || a.folderLevel) && (!a.visible || a.visible(menu.onRow ? selEntries : [])))
              .map((a) => ({ label: a.label, run: () => (menu.onRow ? a.run(selPaths, selEntries) : a.run([], [])) })),
            null,
            ...(menu.onRow && selEntries.length === 1 ? [{ label: "Rename (F2)", run: () => setRenaming(selEntries[0].path) }] : []),
            ...(menu.onRow ? [{ label: "Delete (Del)", run: askDelete, danger: true }] : []),
            ...(menu.onRow && selEntries.length === 1 && selEntries[0].kind === "dir" ? [{ label: "Folder size", run: () => folderSize(selEntries[0]) }] : []),
            ...(menu.onRow ? [{ label: "Copy path", run: () => copyPaths(selPaths) }] : [{ label: "Copy folder path", run: () => copyPaths([path]) }]),
            null,
            { label: "New folder (F7)", run: () => setCreating(true) },
            { label: "Refresh (Ctrl+R)", run: refresh },
          ]}
        />
      )}
    </div>
  );
}

type MenuItem = { label: string; run: () => void; danger?: boolean } | null;

function FileMenu({ menu, close, items }: { menu: Menu; close: () => void; items: MenuItem[] }) {
  // Drop leading/trailing/double separators.
  const clean = items.filter((it, i, a) => it || (i > 0 && a[i - 1] && a.slice(i + 1).some(Boolean)));
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ left: menu.x, top: menu.y });
  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        close();
      }
    };
    window.addEventListener("keydown", k, true);
    return () => window.removeEventListener("keydown", k, true);
  }, [close]);
  useLayoutEffect(() => {
    const r = ref.current?.getBoundingClientRect();
    if (!r) return;
    setPos({
      left: Math.min(menu.x, window.innerWidth - r.width - 4),
      top: Math.min(menu.y, window.innerHeight - r.height - 4),
    });
  }, [menu]);
  return (
    <>
      <div className="menu-backdrop" onPointerDown={close} onContextMenu={(e) => { e.preventDefault(); close(); }} />
      <div className="menu" ref={ref} style={pos} role="menu">
        {clean.map((it, i) =>
          it ? (
            <button
              key={i}
              role="menuitem"
              className={it.danger ? "danger-text" : undefined}
              onClick={() => {
                close();
                it.run();
              }}
            >
              {it.label}
            </button>
          ) : (
            <hr key={i} />
          ),
        )}
      </div>
    </>
  );
}
