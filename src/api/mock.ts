// In-browser stand-in for the Rust backend: a fake shell that echoes input,
// a host-key prompt on first connect, and a sample session tree.

import type { Backend } from "./backend";
import type { FileEntry, Prompt, PromptAnswer, PromptKind, SessionTree, TabEvent } from "./types";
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
      owner: this.owner,
      group: this.owner,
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

  let tree = sampleTree();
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
      version: "0.1.0-mock",
      dataDir: "(browser mock)",
      logDir: "(browser mock)/logs",
      keychainAvailable: true,
      keychainError: null,
    }),
    sessionsLoad: async () => structuredClone(tree),
    sessionsSave: async (t) => {
      tree = structuredClone(t);
    },
    secretStatus: async (id) => ({ password: secrets.has(id + ":password"), passphrase: secrets.has(id + ":passphrase") }),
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
      });
      emit({ type: "state", state: "connected" });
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
          else if (cmd === "exit") {
            t.emit({ type: "data", data: enc("\r\nlogout\r\n") });
            t.emit({ type: "exit", code: 0 });
            t.emit({ type: "state", state: "disconnected" });
            tabs.delete(tabId);
            return;
          } else if (cmd) out += `${cmd}: mock shell only knows ls, cd, pwd and exit\r\n`;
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
    transferStart: async (planId, overwrite, onEvent) => {
      const plan = plans.get(planId);
      plans.delete(planId);
      if (!plan) throw { message: "This transfer is no longer available", detail: "" };
      const to = plan.dir === "upload" ? remote : local;
      const files = plan.items.filter(([, n]) => !n.dir);
      const total = files.reduce((a, [, n]) => a + n.size, 0);
      let done = 0;
      let doneFiles = 0;
      for (const [rel, n] of plan.items) {
        const dst = plan.dest + "/" + rel;
        if (n.dir) {
          if (!to.nodes.has(dst)) to.put(dst, null);
          continue;
        }
        if (to.nodes.has(dst) && !overwrite) {
          doneFiles++;
          continue;
        }
        // ~1.5 s per file at most, so progress is visible.
        for (let step = 1; step <= 10; step++) {
          if (stops.delete(planId)) return onEvent({ type: "done", error: null, detail: null, stopped: true });
          await new Promise((r) => setTimeout(r, Math.min(150, 20 + n.size / 1e7)));
          onEvent({ type: "progress", doneBytes: done + (n.size * step) / 10, totalBytes: total, doneFiles, files: files.length, current: dst });
        }
        to.put(dst, n.size);
        done += n.size;
        doneFiles++;
      }
      onEvent({ type: "progress", doneBytes: total, totalBytes: total, doneFiles, files: files.length, current: "" });
      onEvent({ type: "done", error: null, detail: null, stopped: false });
    },
    opCancel: (opId) => stops.add(opId),
    onFileDrop: () => () => {},
  };
}
