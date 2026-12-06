import { useMemo, useState } from "react";
import { useApp } from "../store/app";
import type { TreeNode, Uuid } from "../api/types";
import { searchSessions, visibleRows, type DropPosition } from "../lib/tree";
import { beginPointerDrag, consumeDragClick } from "../lib/drag";
import { IconChevron, IconFolder, IconFolderPlus, IconPlay, IconPlus, IconServer } from "./Icons";
import { ImportDialog } from "./ImportDialog";
import { SessionProtectionDialog } from "./SessionProtection";

interface Menu {
  x: number;
  y: number;
  node: TreeNode | null;
}

export function SessionTree() {
  const tree = useApp((s) => s.tree);
  const selected = useApp((s) => s.selected);
  const search = useApp((s) => s.search);
  const renaming = useApp((s) => s.renaming);
  const a = useApp.getState();
  const [drop, setDrop] = useState<{ id: Uuid; pos: DropPosition } | null>(null);
  const [menu, setMenu] = useState<Menu | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [protectionOpen, setProtectionOpen] = useState(false);

  const rows = useMemo(() => {
    if (search.trim()) {
      return searchSessions(tree.nodes, search).map((r) => ({ node: r.session as TreeNode, depth: 0, path: r.path }));
    }
    return visibleRows(tree.nodes).map((r) => ({ ...r, path: [] as string[] }));
  }, [tree, search]);
  const ids = rows.map((r) => r.node.id);

  const onClick = (e: React.MouseEvent, n: TreeNode) => {
    if (consumeDragClick()) return;
    if (e.shiftKey) a.select(n.id, "range", ids);
    else if (e.ctrlKey || e.metaKey) a.select(n.id, "toggle");
    else a.select(n.id, "single");
  };

  const activate = (n: TreeNode) => (n.type === "folder" ? a.toggleFolder(n.id) : a.openSession(n.id));

  const onKey = (e: React.KeyboardEvent) => {
    if (renaming) return;
    const cur = [...selected].pop();
    const i = cur ? ids.indexOf(cur) : -1;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const j = Math.max(0, Math.min(ids.length - 1, i + (e.key === "ArrowDown" ? 1 : -1)));
      if (ids[j]) a.select(ids[j], e.shiftKey ? "range" : "single", ids);
    } else if (e.key === "Enter") {
      a.connectSelected();
    } else if (e.key === "F2" && cur) {
      a.setRenaming(cur);
    } else if (e.key === "Delete") {
      a.deleteSelected();
    } else if ((e.key === "ArrowRight" || e.key === "ArrowLeft") && cur) {
      const n = rows[i]?.node;
      if (n?.type === "folder" && n.expanded === (e.key === "ArrowLeft")) a.toggleFolder(n.id);
    }
  };

  // Pointer-based drag (HTML5 drag is off in the webview, see lib/drag.ts).
  const dropAt = (el: Element | null, clientY: number): { id: Uuid; pos: DropPosition } | null => {
    const row = el?.closest<HTMLElement>(".tree [data-node-id]");
    if (!row) return null;
    const n = rows.find((r) => r.node.id === row.dataset.nodeId)?.node;
    if (!n) return null;
    const r = row.getBoundingClientRect();
    const y = (clientY - r.top) / r.height;
    const pos: DropPosition =
      n.type === "folder" ? (y < 0.25 ? "before" : y > 0.75 ? "after" : "inside") : y < 0.5 ? "before" : "after";
    return { id: n.id, pos };
  };
  const startDrag = (e: React.PointerEvent, n: TreeNode) => {
    if (search || renaming === n.id) return;
    beginPointerDrag(e, {
      onStart: () => {
        const count = selected.has(n.id) ? selected.size : 1;
        return { kind: "session", label: count > 1 ? `${count} items` : n.name || "(unnamed)", data: n.id };
      },
      onMove: (_x, y, el) => {
        const d = dropAt(el, y);
        setDrop((cur) => (cur?.id === d?.id && cur?.pos === d?.pos ? cur : d));
      },
      onDrop: (_x, y, el) => {
        const d = dropAt(el, y);
        if (d && d.id !== n.id) a.move(n.id, d.id, d.pos);
      },
      onEnd: () => setDrop(null),
    });
  };

  return (
    <div className="sidebar" onClick={() => setMenu(null)}>
      <div className="sidebar-head">
        <input
          className="search"
          placeholder="Search sessions…"
          value={search}
          onChange={(e) => a.setSearch(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") a.setSearch("");
            if (e.key === "Enter" && rows[0]) a.openSession(rows[0].node.id);
          }}
        />
        <button className="icon" title="New session" onClick={() => a.newSessionDialog()}><IconPlus /></button>
        <button className="icon" title="New folder" onClick={() => a.addFolder(null)}><IconFolderPlus /></button>
        <button className="icon" title="Connect selected (Enter)" disabled={!selected.size} onClick={() => a.connectSelected()}><IconPlay /></button>
      </div>
      <div className="session-file-actions">
        <button className="link" onClick={() => setImportOpen(true)}>Import…</button>
        <button className="link" disabled={!tree.nodes.length} onClick={() => {
          void a.exportSessions().catch((error) => a.setError(String(error)));
        }}>Export…</button>
        <button className="link" onClick={() => setProtectionOpen(true)}>Protection…</button>
      </div>
      {importOpen && <ImportDialog onClose={() => setImportOpen(false)} />}
      {protectionOpen && <SessionProtectionDialog onClose={() => setProtectionOpen(false)} />}
      <div
        className="tree"
        tabIndex={0}
        onKeyDown={onKey}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY, node: null });
        }}
      >
        {rows.length === 0 && (
          <div className="tree-empty">
            {search ? "No matching sessions." : <>No saved sessions yet.<br /><button className="link" onClick={() => a.newSessionDialog()}>Create one</button></>}
          </div>
        )}
        {rows.map(({ node: n, depth, path }) => {
          const isSel = selected.has(n.id);
          const d = drop?.id === n.id ? drop.pos : null;
          return (
            <div
              key={n.id}
              className={`row${isSel ? " selected" : ""}${d ? " drop-" + d : ""}`}
              style={{ paddingLeft: 6 + depth * 14 }}
              data-node-id={n.id}
              onPointerDown={(e) => startDrag(e, n)}
              onClick={(e) => onClick(e, n)}
              onDoubleClick={() => activate(n)}
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                if (!isSel) a.select(n.id, "single");
                setMenu({ x: e.clientX, y: e.clientY, node: n });
              }}
              title={n.type === "session" ? `${n.username ? n.username + "@" : ""}${n.host}:${n.port}` : undefined}
            >
              {n.type === "folder" ? (
                <span className="twisty" onClick={(e) => { e.stopPropagation(); a.toggleFolder(n.id); }}>
                  <IconChevron open={n.expanded} />
                </span>
              ) : (
                <span className="twisty" />
              )}
              {n.type === "folder" ? <IconFolder open={n.expanded} /> : <IconServer />}
              {renaming === n.id ? (
                <input
                  className="rename"
                  autoFocus
                  defaultValue={n.name}
                  onFocus={(e) => e.target.select()}
                  onClick={(e) => e.stopPropagation()}
                  onKeyDown={(e) => {
                    e.stopPropagation();
                    if (e.key === "Enter") a.rename(n.id, e.currentTarget.value);
                    if (e.key === "Escape") a.setRenaming(null);
                  }}
                  onBlur={(e) => a.rename(n.id, e.currentTarget.value)}
                />
              ) : (
                <span className="label">
                  {n.name || (n.type === "session" ? n.host : "(unnamed)")}
                  {path.length > 0 && <span className="path"> — {path.join(" / ")}</span>}
                  {n.type === "session" && n.legacyAlgorithms && <span className="badge warn" title="Legacy algorithms enabled">legacy</span>}
                </span>
              )}
            </div>
          );
        })}
      </div>
      {menu && <ContextMenu menu={menu} close={() => setMenu(null)} />}
    </div>
  );
}

function ContextMenu({ menu, close }: { menu: Menu; close: () => void }) {
  const a = useApp.getState();
  const n = menu.node;
  const item = (label: string, fn: () => void, disabled = false) => (
    <button disabled={disabled} onClick={(e) => { e.stopPropagation(); close(); fn(); }}>{label}</button>
  );
  const folderId = n?.type === "folder" ? n.id : null;
  return (
    <>
      <div className="menu-backdrop" onClick={close} onContextMenu={(e) => { e.preventDefault(); close(); }} />
      <div className="menu" style={{ left: menu.x, top: menu.y }}>
        {n && item(n.type === "folder" ? "Connect all in folder" : "Connect", () => a.connectSelected())}
        {n?.type === "session" && item("Open file browser", () => a.openSession(n.id, "sftp"))}
        {n?.type === "session" && item("Edit…", () => a.editSession(n.id))}
        {n && item("Rename (F2)", () => a.setRenaming(n.id))}
        {n && item("Duplicate", () => a.duplicate(n.id))}
        {n && <hr />}
        {item("New session…", () => a.newSessionDialog(folderId))}
        {item("New folder", () => a.addFolder(folderId))}
        {n && <hr />}
        {n && item("Delete (Del)", () => a.deleteSelected())}
      </div>
    </>
  );
}
