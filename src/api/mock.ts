// In-browser stand-in for the Rust backend: a fake shell that echoes input,
// a host-key prompt on first connect, and a sample session tree.

import type { Backend } from "./backend";
import type { Prompt, PromptAnswer, PromptKind, SessionTree, TabEvent } from "./types";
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

export function mockBackend(): Backend {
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
      if (!trusted.has(host)) {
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
      emit({
        type: "connected",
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
          else if (cmd === "exit") {
            t.emit({ type: "data", data: enc("\r\nlogout\r\n") });
            t.emit({ type: "exit", code: 0 });
            t.emit({ type: "state", state: "disconnected" });
            tabs.delete(tabId);
            return;
          } else if (cmd) out += `${cmd}: mock shell only knows 'ls' and 'exit'\r\n`;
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
  };
}
