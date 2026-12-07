// In-browser stand-in for the Rust backend: a fake shell that echoes input,
// a host-key prompt on first connect, and a sample session tree.

import type { Backend } from "./backend";
import type {
  ForwardSpec,
  TunnelView,
  WatchView,
  Uuid,
  SyncAction,
  Direction,
  ConflictChoice,
  FileEntry,
  Prompt,
  PromptAnswer,
  PromptKind,
  QueueItem,
  QueueLogLine,
  QueueProgress,
  QueueSettings,
  SessionTree,
  TabEvent,
} from "./types";
import { newFolder, newSession } from "../lib/tree";

const enc = (s: string) => btoa(unescape(encodeURIComponent(s)));

function sampleTree(): SessionTree {
  const prod = newFolder("Production");
  prod.expanded = true;
  prod.children = [
    { ...newSession(), name: "web01", host: "10.0.10.11", username: "deploy" },
    { ...newSession(), name: "web02", host: "10.0.10.12", username: "deploy" },
    { ...newSession(), name: "db-primary", host: "10.0.20.5", username: "postgres" },
  ];
  const net = newFolder("Network");
  net.expanded = true;
  net.children = [
    { ...newSession(), name: "fw-core", host: "192.0.2.1", username: "admin", legacyAlgorithms: true },
    { ...newSession(), name: "sw-access-3", host: "192.0.2.33", username: "admin" },
  ];
  return { version: 1, nodes: [prod, net, { ...newSession(), name: "lab-box", host: "lab.local", username: "me" }] };
}

// ---- a tiny in-memory file system (POSIX paths) for the file panes.

interface MNode {
  dir: boolean;
  size: number;
  mtime: number;
  mode: number;
  link?: string;
  owner?: string;
  group?: string;
}

class MemFs {
  nodes = new Map<string, MNode>();
  constructor(
    public home: string,
    public owner: string,
    files: Record<string, number | null>,
  ) {
    this.nodes.set("/", { dir: true, size: 0, mtime: 1.7e9, mode: 0o755 });
    for (const [p, size] of Object.entries(files)) this.put(p, size);
  }
  put(path: string, size: number | null, link?: string) {
    const parts = path.split("/").filter(Boolean);
    let acc = "";
    for (const [i, part] of parts.entries()) {
      acc += "/" + part;
      const last = i === parts.length - 1;
      if (!last && !this.nodes.has(acc)) this.nodes.set(acc, { dir: true, size: 0, mtime: 1.7e9, mode: 0o755 });
      if (last) {
        this.nodes.set(acc, {
          dir: size === null,
          size: size ?? 0,
          mtime: Math.floor(Date.now() / 1000) - Math.floor(Math.random() * 9e6),
          mode: size === null ? 0o755 : part.endsWith(".sh") ? 0o755 : 0o644,
          link,
        });
      }
    }
  }
  fail(reason: string, path: string): never {
    throw { message: `${reason}: ${path}`, detail: "mock" };
  }
  norm(path: string) {
    if (!path || path === "~") return this.home;
    if (path.startsWith("~/")) path = this.home + path.slice(1);
    if (!path.startsWith("/")) path = this.home + "/" + path;
    const out: string[] = [];
    for (const p of path.split("/")) {
      if (!p || p === ".") continue;
      if (p === "..") out.pop();
      else out.push(p);
    }
    return "/" + out.join("/");
  }
  children(dir: string) {
    const pre = dir === "/" ? "/" : dir + "/";
    return [...this.nodes.keys()].filter((k) => k !== dir && k.startsWith(pre) && !k.slice(pre.length).includes("/"));
  }
  entry(path: string): FileEntry {
    const n = this.nodes.get(path)!;
    const name = path.split("/").pop()!;
    const target = n.link ? this.nodes.get(n.link) : undefined;
    return {
      name,
      path,
      kind: n.link ? "symlink" : n.dir ? "dir" : "file",
      size: n.size,
      mtime: n.mtime,
      permissions: n.mode,
      owner: n.owner ?? this.owner,
      group: n.group ?? this.owner,
      linkTarget: n.link ?? null,
      targetIsDir: !!target?.dir,
      hidden: name.startsWith("."),
    };
  }
  async list(path: string) {
    await new Promise((r) => setTimeout(r, 60));
    const p = this.norm(path);
    const n = this.nodes.get(p);
    if (!n) this.fail("No such file or folder", p);
    if (!n.dir) this.fail("Not a folder", p);
    if (p === "/root") this.fail("Permission denied", p);
    return {
      path: p,
      parent: p === "/" ? null : p.slice(0, p.lastIndexOf("/")) || "/",
      entries: this.children(p).map((c) => this.entry(c)),
      scpFallback: false,
    };
  }
  mkdir(path: string) {
    if (this.nodes.has(path)) this.fail("Already exists", path);
    this.put(path, null);
  }
  rename(from: string, to: string) {
    if (this.nodes.has(to)) this.fail("Already exists", to);
    for (const k of [...this.nodes.keys()]) {
      if (k === from || k.startsWith(from + "/")) {
        this.nodes.set(to + k.slice(from.length), this.nodes.get(k)!);
        this.nodes.delete(k);
      }
    }
  }
  remove(path: string) {
    for (const k of [...this.nodes.keys()]) if (k === path || k.startsWith(path + "/")) this.nodes.delete(k);
  }
  /** Files under `path` (or `path` itself), relative names. */
  walk(path: string): [string, MNode][] {
    const n = this.nodes.get(path);
    if (!n) return [];
    if (!n.dir) return [[path.split("/").pop()!, n]];
    const base = path.slice(0, path.lastIndexOf("/") + 1);
    return [...this.nodes.entries()]
      .filter(([k]) => k === path || k.startsWith(path + "/"))
      .map(([k, v]) => [k.slice(base.length), v]);
  }
}

function sizeOf(fs: MemFs, path: string) {
  const all = fs.walk(path);
  return {
    bytes: all.reduce((a, [, n]) => a + (n.dir ? 0 : n.size), 0),
    files: all.filter(([, n]) => !n.dir).length,
    dirs: all.filter(([, n]) => n.dir).length - 1,
    errors: 0,
  };
}

export function mockBackend(): Backend {
  const remote = new MemFs("/home/user", "user", {
    "/home/user/projects/api/main.go": 4200,
    "/home/user/projects/api/README.md": 1830,
    "/home/user/projects/web": null,
    "/home/user/notes.txt": 912,
    "/home/user/deploy.sh": 2048,
    "/home/user/.bashrc": 3771,
    "/home/user/backup-2024.tar.gz": 734003200,
    "/var/log/syslog": 1203400,
    "/var/log/auth.log": 88012,
    "/etc/hostname": 6,
    "/root": null,
    "/srv": null,
  });
  remote.put("/home/user/logs", null, "/var/log");
  const local = new MemFs("/home/me", "me", {
    "/home/me/Documents/report.pdf": 2300000,
    "/home/me/Documents/budget.xlsx": 45000,
    "/home/me/Downloads/image.iso": 4.2e9,
    "/home/me/Pictures/cat.jpg": 340000,
    "/home/me/todo.txt": 120,
  });
  const cwd = new Map<string, string>();
  const plans = new Map<string, { dir: "upload" | "download"; items: [string, MNode][]; dest: string }>();
  const stops = new Set<string>();

  // ---- a simulated transfer queue (same states and rules as the real one)
  let qItems: QueueItem[] = [];
  let qSettings: QueueSettings = {
    maxRunning: 3,
    perConnection: 2,
    speedLimitKib: 0,
    preserveMtime: true,
    preservePerms: false,
    compatMode: false,
    autoRetries: 2,
  };
  const qLog: QueueLogLine[] = [];
  const batchChoice = new Map<string, ConflictChoice>();
  const changedCbs = new Set<() => void>();
  const progressCbs = new Set<(p: QueueProgress) => void>();
  let nextId = 0;
  const qChanged = () => changedCbs.forEach((cb) => cb());
  const qLogLine = (text: string, error = false) => {
    qLog.push({ time: Date.now(), error, text });
    if (qLog.length > 1000) qLog.shift();
  };
  const fsOf = (it: QueueItem) => (it.direction === "upload" ? remote : local);
  const finished = (st: QueueItem["state"]) => st === "done" || st === "skipped";
  setInterval(() => {
    let changed = false;
    // Start what limits allow.
    for (const it of qItems) {
      if (qItems.filter((i) => i.state === "running").length >= qSettings.maxRunning) break;
      if (it.state !== "queued") continue;
      const parent = it.parent === null ? undefined : qItems.find((i) => i.id === it.parent);
      if (parent && !finished(parent.state)) continue;
      const to = fsOf(it);
      const exists = to.nodes.get(it.dst);
      const choice = it.choice ?? batchChoice.get(it.batch);
      changed = true;
      if (it.isDir) {
        if (!exists) to.put(it.dst, null);
        it.state = "done";
        continue;
      }
      if (exists && !choice) {
        it.state = "conflict";
        it.existing = { size: exists.size, mtime: exists.mtime };
        continue;
      }
      if (exists && (choice === "skip" || (choice === "overwriteIfNewer" && (it.mtime ?? 0) <= exists.mtime))) {
        it.state = "skipped";
        qLogLine(`Skipped ${it.dst} (exists)`);
        continue;
      }
      if (exists && choice === "rename") {
        let n = 1;
        const name = (k: number) => it.dst.replace(/(\.[^./]*)?$/, (ext) => ` (${k})${ext}`);
        while (to.nodes.has(name(n))) n++;
        it.writtenTo = name(n);
      }
      if (exists && choice === "resume" && exists.size < it.size) it.doneBytes = exists.size;
      it.state = "running";
      it.attempts++;
    }
    // Move running ones along (~1.5 s per file, or 5 MB/s with a limit).
    const items: QueueProgress["items"] = [];
    for (const it of qItems.filter((i) => i.state === "running")) {
      const step = qSettings.speedLimitKib ? (qSettings.speedLimitKib * 1024) / 10 : Math.max(it.size / 15, 1);
      it.doneBytes = Math.min(it.size, it.doneBytes + step);
      it.started = true;
      items.push({ id: it.id, doneBytes: it.doneBytes, bps: step * 10 });
      if (it.doneBytes >= it.size) {
        fsOf(it).put(it.writtenTo ?? it.dst, it.size);
        it.state = "done";
        it.started = false;
        qLogLine(`${it.direction === "upload" ? "Uploaded" : "Downloaded"} ${it.writtenTo ?? it.dst}`);
        changed = true;
      }
    }
    if (items.length) progressCbs.forEach((cb) => cb({ items, totalBps: items.reduce((a, i) => a + i.bps, 0) }));
    if (changed) qChanged();
  }, 100);

  let tree = sampleTree();
  let masterPassword: string | null = null;
  let importId: string | null = null;
  let imported = sampleTree();
  const secrets = new Map<string, string>();
  const tabs = new Map<string, { emit: (e: TabEvent) => void; line: string; user: string; host: string }>();
  const promptCbs = new Set<(p: Prompt) => void>();
  const pending = new Map<number, (a: PromptAnswer) => void>();
  const trusted = new Set<string>();
  let nextPrompt = 1;

  const ask = (p: { tabId: string } & PromptKind) =>
    new Promise<PromptAnswer>((resolve) => {
      const id = nextPrompt++;
      pending.set(id, resolve);
      promptCbs.forEach((cb) => cb({ ...p, id } as Prompt));
    });

  const promptStr = (t: { user: string; host: string }) => `\x1b[1;32m${t.user}@${t.host}\x1b[0m:\x1b[1;34m~\x1b[0m$ `;

  return {
    appInfo: async () => ({
      version: "1.0.0-mock",
      dataDir: "(browser mock)",
      logDir: "(browser mock)/logs",
      keychainAvailable: true,
      keychainError: null,
    }),
    // `?mockUpdate` in the URL pretends a newer version exists.
    updateCheck: async () =>
      new URLSearchParams(location.search).has("mockUpdate")
        ? { version: "1.1.0", currentVersion: "1.0.0-mock", notes: "- Auto-update\n- Fixes", date: "2026-12-07T00:00:00Z", manualReason: null }
        : null,
    updateInstall: async (onProgress) => {
      const total = 8_000_000;
      onProgress({ kind: "started", total });
      for (let d = 0; d < total; d += 1_000_000) {
        await new Promise((r) => setTimeout(r, 150));
        onProgress({ kind: "chunk", downloaded: d + 1_000_000 });
      }
      onProgress({ kind: "installing" });
      await new Promise((r) => setTimeout(r, 500));
      location.reload();
    },
    updateOpenPage: async () => {},
    sessionsLoad: async () => structuredClone(tree),
    sessionsSave: async (t) => {
      tree = structuredClone(t);
    },
    sessionsProtection: async () => masterPassword ? "unlocked" : "off",
    sessionsUnlock: async (password) => {
      if (password !== masterPassword) throw new Error("Incorrect master password");
      return structuredClone(tree);
    },
    sessionsSetProtection: async (current, password) => {
      if (current !== masterPassword) throw new Error("Incorrect master password");
      masterPassword = password;
      return password ? "unlocked" : "off";
    },
    pickImportFile: async () => "/home/me/example-sessions",
    importPreview: async () => {
      importId = crypto.randomUUID();
      imported = sampleTree();
      return { id: importId, nodes: imported.nodes, passwordIds: [], unavailablePasswords: 0 };
    },
    importApply: async (id, selected, name) => {
      if (id !== importId) throw new Error("Load the import preview again");
      const filter = (nodes: SessionTree["nodes"]): SessionTree["nodes"] => nodes.flatMap<SessionTree["nodes"][number]>((node) => {
        if (node.type === "session") return selected.includes(node.id) ? [node] : [];
        const children = filter(node.children);
        return children.length ? [{ ...node, children }] : [];
      });
      tree.nodes.push({ ...newFolder(name), children: filter(imported.nodes) });
      importId = null;
      return structuredClone(tree);
    },
    importDiscard: (id) => {
      if (id === importId) importId = null;
    },
    exportSessions: async () => {
      const url = URL.createObjectURL(new Blob([JSON.stringify({ version: 1, nodes: tree.nodes }, null, 2)], { type: "application/json" }));
      const link = document.createElement("a");
      link.href = url;
      link.download = "sshx-sessions.json";
      link.click();
      URL.revokeObjectURL(url);
    },
    secretStatus: async (id) => ({
      password: secrets.has(id + ":password"),
      passphrase: secrets.has(id + ":passphrase"),
      proxyPassword: secrets.has(id + ":proxyPassword"),
    }),
    secretSet: async (id, kind, value) => {
      if (value === null) secrets.delete(`${id}:${kind}`);
      else secrets.set(`${id}:${kind}`, value);
    },
    connect: async (req, emit) => {
      const find = (nodes: SessionTree["nodes"]): any =>
        nodes.flatMap((n) => (n.type === "folder" ? [find(n.children)] : n.id === req.sessionId ? [n] : [])).find(Boolean);
      const s = req.sessionId ? find(tree.nodes) : null;
      const host = s?.host ?? req.quick?.host ?? "mock";
      const user = s?.username ?? req.quick?.username ?? "user";
      const port = s?.port ?? req.quick?.port ?? 22;
      emit({ type: "state", state: "connecting" });
      await new Promise((r) => setTimeout(r, 250));
      const fp = "SHA256:" + btoa(host).replace(/=/g, "").padEnd(43, "x").slice(0, 43);
      if (!trusted.has(host) && !req.connId) {
        const a = await ask({ tabId: req.tabId, kind: "hostKeyUnknown", host, port, algorithm: "ssh-ed25519", fingerprint: fp });
        if (a.kind !== "hostKey") {
          emit({ type: "error", message: "The server's host key was not accepted", detail: "HostKeyRejected" });
          emit({ type: "state", state: "failed" });
          return;
        }
        if (a.decision === "save") trusted.add(host);
      }
      emit({ type: "state", state: "authenticating" });
      if (host.startsWith("bad")) {
        emit({ type: "error", message: `Could not reach ${host}:${port}`, detail: "Connect { source: Os { code: 111, kind: ConnectionRefused } }" });
        emit({ type: "state", state: "failed" });
        return;
      }
      if (req.startDir) cwd.set(req.tabId, req.startDir);
      emit({
        type: "connected",
        connId: req.connId ?? "mock-" + req.tabId,
        sessionId: req.sessionId ?? null,
        host,
        port,
        username: user,
        hostKeyAlgorithm: "ssh-ed25519",
        hostKeyFingerprint: fp,
        legacyAlgorithms: !!s?.legacyAlgorithms,
        kex: s?.legacyAlgorithms ? "diffie-hellman-group14-sha1" : "curve25519-sha256",
        cipher: s?.legacyAlgorithms ? "aes128-cbc" : "chacha20-poly1305@openssh.com",
        mac: s?.legacyAlgorithms ? "hmac-sha1" : null,
        keepaliveSecs: s?.keepaliveSecs ?? 0,
        route: s?.jumpSession ? "via jump host" : s?.proxy ? `via ${s.proxy.kind.toUpperCase()} proxy ${s.proxy.host}:${s.proxy.port}` : null,
        autoReconnect: s?.autoReconnect ?? true,
      });
      emit({ type: "state", state: "connected" });
      connLabels.set(req.connId ?? "mock-" + req.tabId, `${user}@${host}`);
      for (const f of s?.forwards ?? [])
        if (f.autoStart && !req.connId) mockTunnelStart("mock-" + req.tabId, f.name, f, f.id, `${user}@${host}`).catch(() => {});
      // "flaky*" hosts drop after a few seconds, to try auto-reconnect.
      if (host.startsWith("flaky")) setTimeout(() => emit({ type: "state", state: "lost" }), 4000);
      if (req.kind === "sftp") return;
      const t = { emit, line: "", user, host };
      tabs.set(req.tabId, t);
      emit({
        type: "data",
        data: enc(`Welcome to the sshx mock shell (no real connection).\r\nLast login: ${new Date().toUTCString()}\r\n\r\n` + promptStr(t)),
      });
    },
    termInput: (tabId, data) => {
      const t = tabs.get(tabId);
      if (!t) return;
      for (const ch of data) {
        if (ch === "\r") {
          const cmd = t.line.trim();
          t.line = "";
          let out = "\r\n";
          if (cmd === "ls") out += "\x1b[1;34mprojects\x1b[0m  notes.txt  \x1b[1;32mdeploy.sh\x1b[0m\r\n";
          else if (cmd === "pwd") out += (cwd.get(tabId) ?? remote.home) + "\r\n";
          else if (cmd === "cd" || cmd.startsWith("cd ")) {
            const here = cwd.get(tabId) ?? remote.home;
            const arg = cmd.slice(2).trim();
            const to = arg.startsWith("/") || arg.startsWith("~") || !arg ? remote.norm(arg) : remote.norm(here + "/" + arg);
            if (remote.nodes.get(to)?.dir) {
              cwd.set(tabId, to);
              t.emit({ type: "cwd", path: to });
            } else out += `cd: ${arg}: No such file or directory\r\n`;
          }
          else if (cmd.startsWith("echo ")) out += cmd.slice(5) + "\r\n";
          else if (cmd === "dmesg") out += "[  1.02] eth0: link up\r\n[  2.10] sda: I/O error, dev sda, sector 2048\r\n[  2.11] EXT4-fs warning: mounting fs with errors\r\n[  3.00] sshd: Accepted publickey for tester from 10.0.0.7\r\n";
          else if (cmd === "exit") {
            t.emit({ type: "data", data: enc("\r\nlogout\r\n") });
            t.emit({ type: "exit", code: 0 });
            t.emit({ type: "state", state: "disconnected" });
            tabs.delete(tabId);
            return;
          } else if (cmd) out += `${cmd}: mock shell only knows ls, cd, pwd, echo, dmesg and exit\r\n`;
          t.emit({ type: "data", data: enc(out + promptStr(t)) });
        } else if (ch === "\x7f" || ch === "\b") {
          if (t.line) {
            t.line = t.line.slice(0, -1);
            t.emit({ type: "data", data: enc("\b \b") });
          }
        } else {
          t.line += ch;
          t.emit({ type: "data", data: enc(ch) });
        }
      }
    },
    termResize: () => {},
    termClose: (tabId) => {
      const t = tabs.get(tabId);
      t?.emit({ type: "state", state: "disconnected" });
      tabs.delete(tabId);
    },
    logToggle: async () => null,
    promptAnswer: (id, answer) => {
      pending.get(id)?.(answer);
      pending.delete(id);
    },
    onPrompt: (cb) => {
      promptCbs.add(cb);
      return () => promptCbs.delete(cb);
    },
    onPromptClosed: () => () => {},
    pickKeyFile: async () => "~/.ssh/id_ed25519",
    pickFolder: async () => "/home/me/Downloads",
    pickFiles: async () => ["/home/me/todo.txt"],

    fsList: (_c, path) => remote.list(path),
    fsMkdir: async (_c, path) => remote.mkdir(path),
    fsRename: async (_c, from, to) => remote.rename(from, to),
    fsRemove: async (_c, paths) => paths.forEach((p) => remote.remove(p)),
    fsChangeAttrs: async (_c, paths, c) => {
      if (c.owner === "root") return { changed: 0, skipped: 0, failed: paths.length, errors: paths.map((p) => [p, "Permission denied"] as [string, string]) };
      let changed = 0;
      let skipped = 0;
      for (const [k, n] of remote.nodes)
        for (const p of paths) {
          const inside = k.startsWith(p + "/") && c.recurse !== "none";
          if (k !== p && !inside) continue;
          if (n.link || (c.recurse === "filesOnly" && n.dir) || (c.recurse === "dirsOnly" && !n.dir)) {
            skipped++;
            continue;
          }
          if (c.mode) n.mode = ((n.mode & ~c.mode.clear) | c.mode.set) & 0o7777;
          if (c.owner) n.owner = c.owner;
          if (c.group) n.group = c.group;
          changed++;
        }
      return { changed, skipped, failed: 0, errors: [] };
    },
    fsDirSize: async (_c, path) => sizeOf(remote, path),
    termCwd: async (tabId) => cwd.get(tabId) ?? remote.home,
    termFollow: () => {},

    localPlaces: async () => ({ home: local.home, roots: ["/"], temp: "/tmp", separator: "/" }),
    localList: (path) => local.list(path),
    localMkdir: async (path) => local.mkdir(path),
    localRename: async (from, to) => local.rename(from, to),
    localRemove: async (paths) => paths.forEach((p) => local.remove(p)),
    localDirSize: async (path) => sizeOf(local, path),

    transferPlan: async (_c, dir, sources, dest, planId) => {
      const [from, to] = dir === "upload" ? [local, remote] : [remote, local];
      const items = sources.flatMap((s) => from.walk(s));
      const files = items.filter(([, n]) => !n.dir);
      const conflicts = files.filter(([rel]) => to.nodes.has(dest + "/" + rel)).map(([rel]) => dest + "/" + rel);
      plans.set(planId, { dir, items, dest });
      return {
        planId,
        files: files.length,
        totalBytes: files.reduce((a, [, n]) => a + n.size, 0),
        conflicts: conflicts.length,
        conflictExamples: conflicts.slice(0, 5),
        skipped: [],
      };
    },
    transferDiscard: (planId) => plans.delete(planId),
    syncPlan: async (_c, localDir, remoteDir, dir, o, syncId) => {
      const under = (fs: MemFs, root: string) =>
        new Map([...fs.nodes].filter(([k]) => k.startsWith(root.replace(/\/$/, "") + "/") && !fs.nodes.get(k)!.link).map(([k, n]) => [k.slice(root.replace(/\/$/, "").length + 1), n]));
      const [src, dst] = dir === "upload" ? [under(local, localDir), under(remote, remoteDir)] : [under(remote, remoteDir), under(local, localDir)];
      const meta = (n: MNode) => ({ isDir: n.dir, size: n.size, mtime: n.mtime, perms: n.mode });
      const actions: SyncAction[] = [];
      let same = 0;
      for (const [rel, n] of src) {
        const d = dst.get(rel);
        if (!d) actions.push({ path: rel, kind: "create", isDir: n.dir, src: meta(n), dst: null, reason: "Not at the destination" });
        else if (!n.dir && (n.size !== d.size || Math.abs(n.mtime - d.mtime) > o.toleranceSecs)) {
          const newerDst = d.mtime > n.mtime + o.toleranceSecs;
          const copy = o.mode === "mirror" || !newerDst;
          actions.push({ path: rel, kind: copy ? "update" : "keep", isDir: false, src: meta(n), dst: meta(d), reason: newerDst ? "Newer at the destination" : n.mtime > d.mtime ? "Newer in the source" : "Different size" });
        } else if (!n.dir) same++;
      }
      if (o.mode === "mirror")
        for (const [rel, n] of dst) if (!src.has(rel) && !actions.some((x) => x.kind === "delete" && rel.startsWith(x.path + "/")))
          actions.push({ path: rel, kind: "delete", isDir: n.dir, src: null, dst: meta(n), reason: "Not in the source" });
      actions.sort((x, y) => x.path.localeCompare(y.path));
      syncs.set(syncId, { dir, localDir, remoteDir, actions, srcMap: src });
      return { syncId, actions, same, skipped: [] };
    },
    syncApply: async (syncId, chosen, planId) => {
      const sy = syncs.get(syncId);
      syncs.delete(syncId);
      if (!sy) throw { message: "This comparison is no longer available; compare again", detail: "" };
      const picked = sy.actions.filter((_, i) => chosen.includes(i));
      const dstFs = sy.dir === "upload" ? remote : local;
      const dstRoot = sy.dir === "upload" ? sy.remoteDir : sy.localDir;
      let deleted = 0;
      for (const x of picked.filter((x) => x.kind === "delete")) {
        dstFs.remove(dstRoot.replace(/\/$/, "") + "/" + x.path);
        deleted++;
      }
      const items: [string, MNode][] = picked.filter((x) => x.kind === "create" || x.kind === "update").map((x) => [x.path, sy.srcMap.get(x.path)!]);
      if (!items.length) return { deleted, deleteErrors: [], plan: null };
      plans.set(planId, { dir: sy.dir, items, dest: dstRoot });
      const files = items.filter(([, n]) => !n.dir);
      return { deleted, deleteErrors: [], plan: { planId, files: files.length, totalBytes: files.reduce((t, [, n]) => t + n.size, 0), conflicts: 0, conflictExamples: [], skipped: [] } };
    },
    syncDiscard: (syncId) => syncs.delete(syncId),
    queueAdd: async (planId, choice) => {
      const plan = plans.get(planId);
      plans.delete(planId);
      if (!plan) throw { message: "This transfer is no longer available", detail: "" };
      if (choice) batchChoice.set(planId, choice);
      const target = { sessionId: null, host: "mock", port: 22, username: "me" };
      const dirs = new Map<string, number>();
      for (const [rel, n] of plan.items) {
        const dst = plan.dest.replace(/\/$/, "") + "/" + rel;
        const parentDst = dst.slice(0, dst.lastIndexOf("/"));
        const id = ++nextId;
        if (n.dir) dirs.set(dst, id);
        const from = plan.dir === "upload" ? local : remote;
        const src = [...from.nodes.entries()].find(([, v]) => v === n)?.[0] ?? rel;
        qItems.push({
          id,
          batch: planId,
          target,
          direction: plan.dir,
          src,
          dst,
          isDir: n.dir,
          size: n.dir ? 0 : n.size,
          mtime: n.mtime,
          perms: n.mode,
          state: n.dir && (plan.dir === "upload" ? remote : local).nodes.has(dst) ? "done" : "queued",
          doneBytes: 0,
          error: null,
          attempts: 0,
          started: false,
          choice: null,
          parent: dirs.get(parentDst) ?? null,
          writtenTo: null,
          existing: null,
        });
      }
      qLogLine(`Queued ${plan.dir} of ${plan.items.filter(([, n]) => !n.dir).length} files with me@mock`);
      qChanged();
      return plan.items.length;
    },
    queueSnapshot: async () => ({
      items: qItems.map((i) => ({ ...i })),
      settings: { ...qSettings },
      log: [...qLog],
    }),
    queuePause: (ids) => {
      for (const i of qItems) if (ids.includes(i.id) && (i.state === "queued" || i.state === "running")) i.state = "paused";
      qChanged();
    },
    queueResume: (ids) => {
      for (const i of qItems)
        if (ids.includes(i.id) && (i.state === "paused" || i.state === "failed")) {
          i.state = "queued";
          i.attempts = 0;
          i.error = null;
        }
      qChanged();
    },
    queueCancel: (ids) => {
      qItems = qItems.filter((i) => !ids.includes(i.id) && !(i.parent !== null && ids.includes(i.parent) && !finished(i.state)));
      qChanged();
    },
    queueClear: (states) => {
      qItems = qItems.filter((i) => !states.includes(i.state));
      qChanged();
    },
    queueAnswer: (id, choice, all) => {
      const it = qItems.find((i) => i.id === id);
      if (!it) return;
      if (all) batchChoice.set(it.batch, choice);
      for (const i of qItems)
        if ((i.id === id || (all && i.batch === it.batch)) && i.state === "conflict") {
          i.choice = choice;
          i.state = "queued";
          i.existing = null;
        }
      qChanged();
    },
    queueSettings: (s) => {
      qSettings = { ...s };
      qChanged();
    },
    onQueueChanged: (cb) => {
      changedCbs.add(cb);
      return () => changedCbs.delete(cb);
    },
    onQueueProgress: (cb) => {
      progressCbs.add(cb);
      return () => progressCbs.delete(cb);
    },
    opCancel: (opId) => stops.add(opId),
    onFileDrop: () => () => {},
    tunnelList: async () => tunnels.map((t) => ({ ...t })),
    tunnelStart: (connId, name, spec, savedId) => mockTunnelStart(connId, name, spec, savedId),
    tunnelStop: async (id) => {
      tunnels = tunnels.filter((t) => t.id !== id);
      tChanged();
    },
    onTunnelsChanged: (cb) => {
      tunnelCbs.add(cb);
      return () => tunnelCbs.delete(cb);
    },

    // Editing: text lives in `texts` (sample text otherwise); /etc and /root are root's.
    editOpen: async (_c, path) => {
      const n = remote.nodes.get(path);
      if (!n || n.dir) throw { message: `No such file or directory: ${path}`, detail: "" };
      if (/\.(gz|iso|jpg|pdf|xlsx)$/.test(path)) throw { message: "This looks like a binary file, not text", detail: "" };
      if (!texts.has(path)) texts.set(path, sampleText(path, n.size));
      return { path, text: texts.get(path)!, bom: false, stamp: { size: n.size, mtime: n.mtime } };
    },
    editSave: async (_c, path, text, _bom, expect) => {
      await sleep(150);
      const n = remote.nodes.get(path);
      if (n && expect && (n.size !== expect.size || n.mtime !== expect.mtime))
        throw { message: "The file was changed on the server after you opened it", detail: "", code: "changed" };
      if (/^\/(etc|root)\//.test(path)) throw { message: `Permission denied: ${path}`, detail: "", code: "denied" };
      return mockWrite(path, text);
    },
    editStat: async (_c, path) => {
      const n = remote.nodes.get(path);
      return n ? { size: n.size, mtime: n.mtime } : null;
    },
    editStageSudo: async (_c, path, text) => {
      const tmp = `/tmp/sshx-edit-${Math.random().toString(16).slice(2, 10)}`;
      remote.put(tmp, text.length);
      // The "terminal" finishes the copy a moment later.
      setTimeout(() => {
        mockWrite(path, text);
        remote.remove(tmp);
      }, 2500);
      return { tmp, command: ` sudo cp -- '${tmp}' '${path}'; rm -f -- '${tmp}'\n` };
    },
    editStageDiscard: async (_c, tmp) => remote.remove(tmp),
    editExternal: async (connId, path) => {
      const w: WatchView = {
        id: `w${++watchSeq}`,
        connId,
        server: connLabels.get(connId) ?? "user@server",
        remote: path,
        local: `/home/me/.local/share/sshx/edit/w${watchSeq}/${path.split("/").pop()}`,
        state: "watching",
        message: null,
        uploads: 0,
        lastUpload: null,
      };
      watches.push(w);
      wChanged();
      // Pretend the user saves in their editor twice.
      for (const ms of [3000, 8000])
        setTimeout(() => {
          if (!watches.includes(w)) return;
          w.uploads += 1;
          w.lastUpload = Math.floor(Date.now() / 1000);
          wChanged();
        }, ms);
      return w;
    },
    editWatchList: async () => watches.map((w) => ({ ...w })),
    editWatchStop: async (id) => {
      watches = watches.filter((w) => w.id !== id);
      wChanged();
    },
    editWatchResolve: async (id) => {
      const w = watches.find((x) => x.id === id);
      if (w) Object.assign(w, { state: "watching", message: null });
      wChanged();
    },
    onWatchesChanged: (cb) => {
      watchCbs.add(cb);
      return () => watchCbs.delete(cb);
    },
    editHold: async () => true,
    editRelease: () => {},
  };

  function mockWrite(path: string, text: string) {
    texts.set(path, text);
    const size = new TextEncoder().encode(text).length;
    if (!remote.nodes.has(path)) remote.put(path, size);
    const n = remote.nodes.get(path)!;
    n.size = size;
    n.mtime = Math.floor(Date.now() / 1000);
    return { size: n.size, mtime: n.mtime };
  }
}

const texts = new Map<string, string>();
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
let watches: WatchView[] = [];
let watchSeq = 0;
const watchCbs = new Set<() => void>();
const wChanged = () => watchCbs.forEach((cb) => cb());

function sampleText(path: string, size: number): string {
  if (path.endsWith(".go")) return 'package main\n\nimport "fmt"\n\nfunc main() {\n\tfmt.Println("hello from sshx")\n}\n';
  if (path.endsWith(".md")) return "# API\n\nRun `go run .` and open http://localhost:8080.\n";
  if (path.endsWith(".sh")) return '#!/bin/sh\nset -eu\necho "deploying $(git rev-parse --short HEAD)"\nrsync -a dist/ web01:/srv/www/\n';
  if (path === "/etc/hostname") return "demo\n";
  const lines = [];
  for (let i = 0; lines.join("\n").length < Math.min(size, 20000); i++) lines.push(`${new Date(1.7e12 + i * 6e4).toISOString()} demo sshd[${1000 + i}]: line ${i}`);
  return lines.join("\n") + "\n";
}

// ---- mock tunnels: ports below 1024 on this computer fail like a real bind would ----
let tunnels: TunnelView[] = [];
const syncs = new Map<string, { dir: Direction; localDir: string; remoteDir: string; actions: SyncAction[]; srcMap: Map<string, MNode> }>();
let tunnelSeq = 0;
const connLabels = new Map<string, string>();
const tunnelCbs = new Set<() => void>();
const tChanged = () => tunnelCbs.forEach((cb) => cb());
const describe = (s: ForwardSpec) =>
  s.kind === "local"
    ? `L ${s.bindHost}:${s.bindPort} → ${s.targetHost}:${s.targetPort}`
    : s.kind === "remote"
      ? `R ${s.bindHost}:${s.bindPort} (server) → ${s.targetHost}:${s.targetPort}`
      : `D ${s.bindHost}:${s.bindPort} (SOCKS5)`;
async function mockTunnelStart(connId: string, name: string, spec: ForwardSpec, savedId: Uuid | null, server = connLabels.get(connId) ?? connId) {
  const bad = spec.kind !== "remote" && spec.bindPort > 0 && spec.bindPort < 1024;
  const t: TunnelView = {
    id: "t" + ++tunnelSeq,
    connId,
    server,
    sessionId: null,
    savedId,
    name,
    spec,
    description: describe(spec),
    boundPort: spec.bindPort || 40000 + tunnelSeq,
    running: !bad,
    error: bad ? `Not allowed to listen on ${spec.bindHost}:${spec.bindPort} (ports below 1024 need admin rights)` : null,
    active: 0,
    total: 0,
    failed: 0,
    sent: 0,
    received: 0,
    lastError: null,
  };
  tunnels = [...tunnels.filter((x) => !(x.error && x.savedId && x.savedId === savedId && x.connId === connId)), t];
  tChanged();
  if (bad) throw { message: t.error, detail: "" };
  return t;
}
// Some traffic on running tunnels, so the panel has numbers to show.
setInterval(() => {
  for (const t of tunnels)
    if (t.running && Math.random() < 0.5) {
      t.total += Math.random() < 0.2 ? 1 : 0;
      t.active = Math.min(3, Math.max(0, t.active + (Math.random() < 0.5 ? 1 : -1)));
      t.sent += Math.floor(Math.random() * 4000);
      t.received += Math.floor(Math.random() * 40000);
    }
}, 1000);
