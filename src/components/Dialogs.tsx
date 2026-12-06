import { useEffect, useState, type ReactNode } from "react";
import { backend } from "../api/backend";
import type { Prompt, SessionConfig, TreeNode, Uuid } from "../api/types";
import { useApp } from "../store/app";
import { SessionForwards } from "./TunnelsPanel";

export function Modal({
  title,
  children,
  footer,
  onClose,
  tone,
  wide,
}: {
  title: string;
  children: ReactNode;
  footer: ReactNode;
  onClose?: () => void;
  tone?: "danger";
  wide?: boolean;
}) {
  return (
    <div className="modal-backdrop" onKeyDown={(e) => e.key === "Escape" && onClose?.()}>
      <div className={`modal${tone ? " " + tone : ""}${wide ? " wide" : ""}`} role="dialog" aria-modal="true" aria-label={title}>
        <div className="modal-title">{title}</div>
        <div className="modal-body">{children}</div>
        <div className="modal-footer">{footer}</div>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- prompts

export function PromptDialog({ prompt }: { prompt: Prompt }) {
  const answer = useApp((s) => s.answerPrompt);
  const cancel = () => answer(prompt.id, { kind: "cancel" });
  const [value, setValue] = useState("");
  const [save, setSave] = useState(false);
  const [responses, setResponses] = useState<string[]>(
    prompt.kind === "keyboardInteractive" ? prompt.prompts.map(() => "") : [],
  );

  switch (prompt.kind) {
    case "hostKeyUnknown":
      return (
        <Modal
          title="Unknown host key"
          onClose={cancel}
          footer={
            <>
              <button onClick={cancel}>Cancel</button>
              <button onClick={() => answer(prompt.id, { kind: "hostKey", decision: "once" })}>Accept once</button>
              <button className="primary" autoFocus onClick={() => answer(prompt.id, { kind: "hostKey", decision: "save" })}>
                Accept &amp; save
              </button>
            </>
          }
        >
          <p>
            This is the first connection to <b>{hostPort(prompt.host, prompt.port)}</b>. Check that the fingerprint matches
            the server before you continue.
          </p>
          <dl className="kv">
            <dt>Key type</dt>
            <dd>{prompt.algorithm}</dd>
            <dt>Fingerprint</dt>
            <dd className="mono selectable">{prompt.fingerprint}</dd>
          </dl>
        </Modal>
      );
    case "hostKeyChanged":
      return (
        <Modal
          title="WARNING: HOST KEY HAS CHANGED"
          tone="danger"
          onClose={() => answer(prompt.id, { kind: "ack" })}
          footer={<button className="danger" autoFocus onClick={() => answer(prompt.id, { kind: "ack" })}>Close (connection blocked)</button>}
        >
          <p className="danger-text">
            The host key of <b>{hostPort(prompt.host, prompt.port)}</b> does not match the saved key. Someone could be
            intercepting this connection (man-in-the-middle), or the server was reinstalled.
          </p>
          <p><b>The connection has been blocked.</b></p>
          <dl className="kv">
            <dt>Key type</dt>
            <dd>{prompt.algorithm}</dd>
            <dt>New fingerprint</dt>
            <dd className="mono selectable">{prompt.fingerprint}</dd>
            <dt>Saved fingerprint</dt>
            <dd className="mono selectable">{prompt.oldFingerprint}</dd>
            <dt>Saved in</dt>
            <dd className="mono selectable">{prompt.knownHostsFile}, line {prompt.line}</dd>
          </dl>
          <p className="muted">
            If you have verified the new key with the server's administrator, remove the old line from that file and
            connect again.
          </p>
        </Modal>
      );
    case "password":
    case "passphrase": {
      const isPw = prompt.kind === "password";
      const submit = () => answer(prompt.id, { kind: "secret", value, save });
      return (
        <Modal
          title={isPw ? "Password" : "Key passphrase"}
          onClose={cancel}
          footer={
            <>
              <button onClick={cancel}>Cancel</button>
              <button className="primary" onClick={submit}>OK</button>
            </>
          }
        >
          <form onSubmit={(e) => { e.preventDefault(); submit(); }}>
            <p>
              {isPw ? <>Password for <b>{prompt.userAtHost}</b></> : <>Passphrase for <span className="mono">{prompt.keyPath}</span></>}
              {prompt.attempt > 1 && <span className="danger-text"> — the previous attempt was rejected</span>}
            </p>
            <input type="password" autoFocus value={value} onChange={(e) => setValue(e.target.value)} />
            {prompt.canSave && (
              <label className="check">
                <input type="checkbox" checked={save} onChange={(e) => setSave(e.target.checked)} />
                Save in the system keychain
              </label>
            )}
          </form>
        </Modal>
      );
    }
    case "keyboardInteractive": {
      const submit = () => answer(prompt.id, { kind: "responses", values: responses });
      return (
        <Modal
          title={prompt.name || "Authentication"}
          onClose={cancel}
          footer={
            <>
              <button onClick={cancel}>Cancel</button>
              <button className="primary" onClick={submit}>OK</button>
            </>
          }
        >
          <form onSubmit={(e) => { e.preventDefault(); submit(); }}>
            {prompt.instructions && <p className="pre">{prompt.instructions}</p>}
            {prompt.prompts.map((p, i) => (
              <label key={i} className="field">
                <span>{p.text.trim()}</span>
                <input
                  type={p.echo ? "text" : "password"}
                  autoFocus={i === 0}
                  autoComplete="one-time-code"
                  value={responses[i]}
                  onChange={(e) => setResponses((r) => r.map((x, j) => (j === i ? e.target.value : x)))}
                />
              </label>
            ))}
            <button type="submit" hidden />
          </form>
        </Modal>
      );
    }
  }
}

function hostPort(h: string, p: number) {
  return p === 22 ? h : `${h}:${p}`;
}

export function ConfirmDialog() {
  const c = useApp((s) => s.confirm);
  const close = () => useApp.getState().askConfirm(null);
  if (!c) return null;
  return (
    <Modal
      title={c.title}
      onClose={close}
      footer={
        <>
          <button onClick={close}>Cancel</button>
          <button className={c.danger ? "danger" : "primary"} autoFocus onClick={() => { close(); c.onConfirm(); }}>
            {c.confirmLabel}
          </button>
        </>
      }
    >
      <p>{c.message}</p>
      {c.detail && <pre className="detail">{c.detail}</pre>}
    </Modal>
  );
}

// ---------------------------------------------------------------- session editor

type Section = "general" | "auth" | "terminal" | "logging" | "forwards" | "advanced";

export function SessionEditor() {
  const editing = useApp((s) => s.editing);
  const info = useApp((s) => s.info);
  const [s, setS] = useState<SessionConfig | null>(null);
  const [section, setSection] = useState<Section>("general");
  const [secret, setSecret] = useState({ password: false, passphrase: false, proxyPassword: false });
  const [newPw, setNewPw] = useState<string | null>(null);
  const [newProxyPw, setNewProxyPw] = useState<string | null>(null);
  const tree = useApp((st) => st.tree);

  useEffect(() => {
    setS(editing ? structuredClone(editing.session) : null);
    setSection("general");
    setNewPw(null);
    setNewProxyPw(null);
    if (editing && !editing.isNew) backend().then((b) => b.secretStatus(editing.session.id)).then(setSecret);
    else setSecret({ password: false, passphrase: false, proxyPassword: false });
  }, [editing]);

  if (!editing || !s) return null;
  const up = (patch: Partial<SessionConfig>) => setS({ ...s, ...patch });
  const upAuth = (patch: Partial<SessionConfig["auth"]>) => setS({ ...s, auth: { ...s.auth, ...patch } });
  const upTerm = (patch: Partial<SessionConfig["terminal"]>) => setS({ ...s, terminal: { ...s.terminal, ...patch } });
  const upLog = (patch: Partial<SessionConfig["logging"]>) => setS({ ...s, logging: { ...s.logging, ...patch } });
  const valid = s.host.trim() !== "" && s.port > 0 && s.port < 65536;
  const close = () => useApp.getState().closeEditor();

  const save = async (connect: boolean) => {
    if (!valid) return;
    const b = await backend();
    if (newPw !== null) {
      try {
        await b.secretSet(s.id, "password", newPw === "" ? null : newPw);
      } catch (e) {
        useApp.getState().setError(`Could not save the password: ${e}`);
      }
    }
    if (newProxyPw !== null) {
      try {
        await b.secretSet(s.id, "proxyPassword", newProxyPw === "" ? null : newProxyPw);
      } catch (e) {
        useApp.getState().setError(`Could not save the proxy password: ${e}`);
      }
    }
    useApp.getState().saveEditing(s);
    if (connect) useApp.getState().openSession(s.id);
  };

  const sections: [Section, string][] = [
    ["general", "Connection"],
    ["auth", "Authentication"],
    ["terminal", "Terminal"],
    ["logging", "Logging"],
    ["forwards", "Port forwarding"],
    ["advanced", "Advanced"],
  ];

  return (
    <Modal
      wide
      title={editing.isNew ? "New session" : `Session: ${editing.session.name || editing.session.host}`}
      onClose={close}
      footer={
        <>
          <button onClick={close}>Cancel</button>
          <button disabled={!valid} onClick={() => save(false)}>Save</button>
          <button className="primary" disabled={!valid} onClick={() => save(true)}>Save &amp; connect</button>
        </>
      }
    >
      <div className="editor">
        <nav>
          {sections.map(([id, label]) => (
            <button key={id} className={section === id ? "active" : ""} onClick={() => setSection(id)}>{label}</button>
          ))}
        </nav>
        <div className="editor-body">
          {section === "forwards" && <SessionForwards forwards={s.forwards ?? []} onChange={(forwards) => up({ forwards })} />}
          {section === "general" && (
            <>
              <Field label="Name"><input value={s.name} placeholder={s.host || "web01"} onChange={(e) => up({ name: e.target.value })} /></Field>
              <Field label="Host"><input autoFocus value={s.host} placeholder="hostname or IP" onChange={(e) => up({ host: e.target.value.trim() })} /></Field>
              <Field label="Port"><input type="number" min={1} max={65535} value={s.port} onChange={(e) => up({ port: Number(e.target.value) })} /></Field>
              <Field label="Username"><input value={s.username} onChange={(e) => up({ username: e.target.value.trim() })} /></Field>
              <Field label="Jump host">
                <select
                  value={s.jumpSession ?? ""}
                  data-testid="jump-session"
                  onChange={(e) => up({ jumpSession: e.target.value || null })}
                  title="Connect through another saved session (like ProxyJump). That session can have its own jump host."
                >
                  <option value="">None (connect directly)</option>
                  {jumpChoices(tree.nodes, s.id).map((j) => (
                    <option key={j.id} value={j.id}>{j.label}</option>
                  ))}
                </select>
              </Field>
              <Field label="Proxy">
                <select
                  value={s.proxy?.kind ?? ""}
                  onChange={(e) =>
                    up({ proxy: e.target.value ? { kind: e.target.value as "socks5" | "http", host: s.proxy?.host ?? "", port: s.proxy?.port ?? (e.target.value === "http" ? 8080 : 1080), username: s.proxy?.username ?? "" } : null })
                  }
                >
                  <option value="">None</option>
                  <option value="socks5">SOCKS5</option>
                  <option value="http">HTTP (CONNECT)</option>
                </select>
              </Field>
              {s.proxy && (
                <>
                  <Field label="Proxy host / port">
                    <div className="row-input">
                      <input value={s.proxy.host} placeholder="proxy.example.com" onChange={(e) => up({ proxy: { ...s.proxy!, host: e.target.value.trim() } })} />
                      <input type="number" min={1} max={65535} style={{ width: 90 }} value={s.proxy.port} onChange={(e) => up({ proxy: { ...s.proxy!, port: Number(e.target.value) } })} />
                    </div>
                  </Field>
                  <Field label="Proxy user"><input value={s.proxy.username} placeholder="empty = no login" onChange={(e) => up({ proxy: { ...s.proxy!, username: e.target.value.trim() } })} /></Field>
                  {s.proxy.username && (
                    <Field label="Proxy password">
                      {newProxyPw !== null ? (
                        <div className="row-input">
                          <input type="password" autoFocus placeholder="leave empty to forget" value={newProxyPw} onChange={(e) => setNewProxyPw(e.target.value)} />
                          <button onClick={() => setNewProxyPw(null)}>Undo</button>
                        </div>
                      ) : (
                        <div className="row-input">
                          <span className="muted">{secret.proxyPassword ? "Saved in the system keychain" : "Not saved"}</span>
                          <button onClick={() => setNewProxyPw("")}>{secret.proxyPassword ? "Change / forget…" : "Set…"}</button>
                        </div>
                      )}
                    </Field>
                  )}
                  {s.jumpSession && <p className="muted small">With a jump host, the proxy of the first jump host is used, not this one.</p>}
                </>
              )}
              <Check label="Reconnect automatically when the connection drops" checked={s.autoReconnect} onChange={(v) => up({ autoReconnect: v })} />
            </>
          )}
          {section === "auth" && (
            <>
              <p className="muted">Methods are tried in this order: agent, key file, keyboard-interactive, password.</p>
              <Check label="SSH agent (OpenSSH agent / Pageant / SSH_AUTH_SOCK)" checked={s.auth.agent} onChange={(v) => upAuth({ agent: v })} />
              <Field label="Private key">
                <div className="row-input">
                  <input value={s.auth.keyPath ?? ""} placeholder="OpenSSH, PEM or PuTTY .ppk" onChange={(e) => upAuth({ keyPath: e.target.value || null })} />
                  <button onClick={async () => { const p = await (await backend()).pickKeyFile(); if (p) upAuth({ keyPath: p }); }}>Browse…</button>
                </div>
              </Field>
              <Check label="Keyboard-interactive (MFA prompts)" checked={s.auth.keyboardInteractive} onChange={(v) => upAuth({ keyboardInteractive: v })} />
              <Check label="Password" checked={s.auth.password} onChange={(v) => upAuth({ password: v })} />
              {s.auth.password && (
                <Field label="Saved password">
                  {info && !info.keychainAvailable ? (
                    <span className="muted">The system keychain is not available, so passwords can't be saved ({info.keychainError}).</span>
                  ) : newPw !== null ? (
                    <div className="row-input">
                      <input type="password" autoFocus placeholder="leave empty to forget" value={newPw} onChange={(e) => setNewPw(e.target.value)} />
                      <button onClick={() => setNewPw(null)}>Undo</button>
                    </div>
                  ) : (
                    <div className="row-input">
                      <span className="muted">{secret.password ? "Saved in the system keychain" : "Not saved (you'll be asked)"}</span>
                      <button onClick={() => setNewPw("")}>{secret.password ? "Change / forget…" : "Set…"}</button>
                    </div>
                  )}
                </Field>
              )}
            </>
          )}
          {section === "terminal" && (
            <>
              <Field label="Font"><input value={s.terminal.fontFamily} onChange={(e) => upTerm({ fontFamily: e.target.value })} /></Field>
              <Field label="Font size"><input type="number" min={6} max={48} value={s.terminal.fontSize} onChange={(e) => upTerm({ fontSize: Number(e.target.value) })} /></Field>
              <Field label="Scrollback lines"><input type="number" min={0} max={1000000} step={1000} value={s.terminal.scrollback} onChange={(e) => upTerm({ scrollback: Math.min(1_000_000, Number(e.target.value)) })} /></Field>
              <Field label="Cursor">
                <select value={s.terminal.cursorStyle} onChange={(e) => upTerm({ cursorStyle: e.target.value as SessionConfig["terminal"]["cursorStyle"] })}>
                  <option value="block">Block</option><option value="underline">Underline</option><option value="bar">Bar</option>
                </select>
                <Check label="Blink" checked={s.terminal.cursorBlink} onChange={(v) => upTerm({ cursorBlink: v })} />
              </Field>
              <Field label="Backspace sends">
                <select value={s.terminal.backspace} onChange={(e) => upTerm({ backspace: e.target.value as "del" | "bs" })}>
                  <option value="del">DEL (^?) — Linux default</option><option value="bs">BS (^H) — some network devices</option>
                </select>
              </Field>
              <Field label="Bell">
                <select value={s.terminal.bell} onChange={(e) => upTerm({ bell: e.target.value as SessionConfig["terminal"]["bell"] })}>
                  <option value="visual">Visual flash</option><option value="sound">Sound</option><option value="none">None</option>
                </select>
              </Field>
              <Field label="Answerback"><input value={s.terminal.answerback} placeholder="sent when the host sends ENQ (^E)" onChange={(e) => upTerm({ answerback: e.target.value })} /></Field>
              <Check label="Copy on select" checked={s.terminal.copyOnSelect} onChange={(v) => upTerm({ copyOnSelect: v })} />
              <Check label="Right-click pastes" checked={s.terminal.rightClickPaste} onChange={(v) => upTerm({ rightClickPaste: v })} />
            </>
          )}
          {section === "logging" && (
            <>
              <Check label="Log this session to a file when it connects" checked={s.logging.enabled} onChange={(v) => upLog({ enabled: v })} />
              <Field label="File name">
                <input className="mono" value={s.logging.pathTemplate} onChange={(e) => upLog({ pathTemplate: e.target.value })} />
              </Field>
              <p className="muted small">
                Tokens: %S session, %H host, %U user, %P port, %Y %M %D date, %h %m %s time, %% percent.
                Relative names go to {info?.logDir ?? "the app's logs folder"}.
              </p>
              <Check label="Timestamp every line" checked={s.logging.timestamps} onChange={(v) => upLog({ timestamps: v })} />
            </>
          )}
          {section === "advanced" && (
            <>
              <Check label="Allow legacy algorithms (SHA-1 key exchange, ssh-rsa, CBC ciphers, hmac-sha1)" checked={s.legacyAlgorithms} onChange={(v) => up({ legacyAlgorithms: v })} />
              {s.legacyAlgorithms && (
                <p className="warn-box">
                  Legacy algorithms are weak. Enable only for old devices that need them. Modern algorithms are still
                  preferred when the server supports them.
                </p>
              )}
              <Field label="Keepalive (seconds, 0 = off)"><input type="number" min={0} max={3600} value={s.keepaliveSecs} onChange={(e) => up({ keepaliveSecs: Number(e.target.value) })} /></Field>
            </>
          )}
        </div>
      </div>
    </Modal>
  );
}

/** Saved sessions that can be this session's jump host (not itself). */
function jumpChoices(nodes: TreeNode[], self: Uuid) {
  const out: { id: Uuid; label: string }[] = [];
  const walk = (list: TreeNode[], path: string) => {
    for (const n of list) {
      if (n.type === "folder") walk(n.children, path + n.name + " / ");
      else if (n.id !== self) out.push({ id: n.id, label: `${path}${n.name || n.host} (${n.username ? n.username + "@" : ""}${n.host})` });
    }
  };
  walk(nodes, "");
  return out;
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <label className="field">
      <span>{label}</span>
      <div className="field-ctl">{children}</div>
    </label>
  );
}

function Check({ label, checked, onChange }: { label: string; checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <label className="check">
      <input type="checkbox" checked={checked} onChange={(e) => onChange(e.target.checked)} />
      {label}
    </label>
  );
}
