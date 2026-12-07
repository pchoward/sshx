// End-to-end test of the real desktop app (Linux): drives the Tauri window via
// tauri-driver/WebKitWebDriver against the Docker test server.
// Usage: tests/e2e/run.sh (sets up Xvfb, D-Bus, an unlocked keyring and the driver).

import { createHmac } from "node:crypto";
import net from "node:net";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const APP = process.env.SSHX_APP ?? new URL("../../target/debug/sshx-app", import.meta.url).pathname;
const DRIVER = process.env.WEBDRIVER_URL ?? "http://127.0.0.1:4444";
const SHOTS = process.env.SSHX_E2E_SHOTS; // optional directory for screenshots
const HOST = "127.0.0.1";

const dataDir = process.env.SSHX_DATA_DIR ?? mkdtempSync(join(tmpdir(), "sshx-e2e-"));
const sid = (n) => `00000000-0000-4000-8000-00000000000${n}`;
const session = (n, name, extra) => ({ type: "session", id: sid(n), name, host: HOST, port: 2221, username: "tester", ...extra });
writeFileSync(
  join(dataDir, "sessions.json"),
  JSON.stringify({
    version: 1,
    nodes: [
      { type: "folder", id: sid(9), name: "E2E", expanded: true, children: [
        session(1, "kc-save", {}), // default auth: agent → keyboard-interactive → password
        session(2, "mfa", { username: "mfauser", auth: { agent: false, password: false, keyboardInteractive: true } }),
        session(3, "legacy", { port: 2222, legacyAlgorithms: true, auth: { agent: false, password: true, keyboardInteractive: false } }),
        session(4, "changed", { auth: { agent: false, password: true, keyboardInteractive: false } }),
        // Reaches the server's own sshd (127.0.0.1:22 inside the container) through kc-save.
        session(6, "tunnel", {
          auth: { agent: false, password: true, keyboardInteractive: false },
          forwards: [{ id: sid(7), name: "ssh-inside", autoStart: true, kind: "local", bindHost: "127.0.0.1", bindPort: 25432, targetHost: "127.0.0.1", targetPort: 22 }],
        }),
        session(5, "via-jump", { host: "127.0.0.1", port: 22, jumpSession: sid(1), auth: { agent: false, password: true, keyboardInteractive: false } }),
        session(8, "scp-only", { port: 2223 }),
      ] },
    ],
  }),
);

// ---- minimal W3C WebDriver client ----
let base;
async function wd(method, path, body) {
  const r = await fetch(base + path, { method, headers: { "content-type": "application/json" }, body: body && JSON.stringify(body) });
  const j = await r.json();
  if (!r.ok) throw new Error(`${method} ${path}: ${JSON.stringify(j.value)}`);
  return j.value;
}
const $ = async (css) => (await wd("POST", "/elements", { using: "css selector", value: css })).map((e) => Object.values(e)[0]);
const js = (script, ...args) => wd("POST", "/execute/sync", { script, args });
async function invoke(command, options) {
  const reply = await wd("POST", "/execute/async", {
    script: `const done = arguments[2]; window.__TAURI_INTERNALS__.invoke(arguments[0], arguments[1])
      .then(value => done({ value }), error => done({ error: String(error) }));`,
    args: [command, options],
  });
  if (reply.error) throw new Error(reply.error);
  return reply.value;
}
const click = (id) => wd("POST", `/element/${id}/click`, {});
const type = (id, text) => wd("POST", `/element/${id}/value`, { text });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function waitFor(what, fn, ms = 15000) {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn().catch(() => null);
    if (v) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(150);
  }
}
const one = (css) => waitFor(css, async () => (await $(css))[0]);
const textOf = (css) => js(`const e=document.querySelector(arguments[0]);return e?e.innerText:null`, css);
async function clickText(css, text) {
  const ok = await js(
    `for (const e of document.querySelectorAll(arguments[0])) if (e.innerText.trim()===arguments[1]) { e.click(); return true } return false`,
    css,
    text,
  );
  if (!ok) throw new Error(`no ${css} with text ${text}`);
}
async function shot(name) {
  if (!SHOTS) return;
  writeFileSync(join(SHOTS, name + ".png"), Buffer.from(await wd("GET", "/screenshot"), "base64"));
}
const statusText = () => textOf(".statusbar");
const waitConnected = () => waitFor("Connected in status bar", async () => /Connected/.test(await statusText()));
const modalTitle = () => textOf(".modal .modal-title");
const openSession = async (name) => {
  await js(
    `for (const e of document.querySelectorAll('.row')) if (e.innerText.trim().startsWith(arguments[0])) { e.dispatchEvent(new MouseEvent('dblclick',{bubbles:true})); return }`,
    name,
  );
};
async function answerPassword(pw, save = false) {
  await waitFor("password prompt", async () => /Password/.test(await modalTitle()));
  if (save) await js(`document.querySelector('.modal label.check input').click()`);
  await type(await one(".modal input[type=password]"), pw);
  await clickText(".modal button", "OK");
}
async function acceptHostKey() {
  await waitFor("host key prompt", async () => /host key/i.test((await modalTitle()) ?? ""));
  await clickText(".modal button", "Accept & save");
}
async function typeInTerminal(s) {
  await type(await one(".terminal-wrap[style*=flex] .xterm-helper-textarea"), s);
}
async function closeActiveTab() {
  await js(`document.querySelector('.tab.active .tab-close').click()`);
  await sleep(300);
}

function totp(secretB32) {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  let bits = "";
  for (const c of secretB32) bits += alphabet.indexOf(c).toString(2).padStart(5, "0");
  const key = Buffer.from(bits.match(/.{8}/g).map((b) => parseInt(b, 2)));
  const ctr = Buffer.alloc(8);
  ctr.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000)));
  const h = createHmac("sha1", key).update(ctr).digest();
  const o = h[h.length - 1] & 0xf;
  return String((h.readUInt32BE(o) & 0x7fffffff) % 1_000_000).padStart(6, "0");
}

// ---- tests ----
const results = [];
async function test(name, fn) {
  const only = process.env.SSHX_E2E_ONLY;
  if (only && !new RegExp(only).test(name)) return;
  try {
    await fn();
    results.push([name, "PASS"]);
    console.log(`PASS  ${name}`);
  } catch (e) {
    results.push([name, "FAIL", e.message]);
    console.log(`FAIL  ${name}: ${e.message}`);
    await shot("fail-" + name.replace(/\W+/g, "-")).catch(() => {});
    await js(`document.querySelectorAll('.modal button').forEach(b=>/Cancel|Close/.test(b.innerText)&&b.click())`).catch(() => {});
    await js(`document.querySelectorAll('.tab-close').forEach(b=>b.click())`).catch(() => {});
    await sleep(500);
  }
}

const caps = { capabilities: { alwaysMatch: { "tauri:options": { application: APP } } } };
const sess = await (await fetch(DRIVER + "/session", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(caps) })).json();
if (!sess.value?.sessionId) throw new Error("could not start app: " + JSON.stringify(sess));
base = `${DRIVER}/session/${sess.value.sessionId}`;

try {
  await one(".row");

  await test("quick connect: unknown host key prompt, password, shell, logging", async () => {
    await type(await one(".q-host"), `tester@${HOST}:2221`);
    await click(await one(".quick button[type=submit]"));
    await acceptHostKey();
    await answerPassword("testpass");
    await waitConnected();
    if (!/ssh-ed25519 SHA256:/.test(await statusText())) throw new Error("status bar lacks host key info: " + (await statusText()));
    if (!/(curve25519|mlkem)\S* · \S+/.test(await statusText())) throw new Error("status bar lacks kex/cipher: " + (await statusText()));
    await js(`document.querySelector('button[title="Start logging"]').click()`);
    await one(".tab.active .rec");
    await typeInTerminal("echo E2E-$((6*7))\n");
    await sleep(800);
    await shot("1-quick-connect");
    await js(`document.querySelector('button[title^="Stop logging"]').click()`);
    await sleep(300);
    const logs = readdirSync(join(dataDir, "logs"));
    const content = logs.map((f) => readFileSync(join(dataDir, "logs", f), "utf8")).join("\n");
    if (!content.includes("E2E-42")) throw new Error("log file lacks command output: " + JSON.stringify(logs));
    const kh = readFileSync(join(dataDir, "known_hosts"), "utf8");
    if (!kh.includes(`[${HOST}]:2221`)) throw new Error("host key not saved: " + kh);
    await typeInTerminal("exit\n");
    await waitFor("disconnected overlay", async () => /closed|Disconnected/.test((await textOf(".overlay.card")) ?? (await statusText())));
    await closeActiveTab();
  });

  await test("saved session: password saved to keychain, second connect needs no prompt", async () => {
    await openSession("kc-save");
    await answerPassword("testpass", true);
    await waitConnected();
    await closeActiveTab();
    await openSession("kc-save");
    await waitConnected();
    if (await modalTitle()) throw new Error("unexpected prompt: " + (await modalTitle()));
    await closeActiveTab();
  });

  await test("no secret written to the config dir", async () => {
    const walk = (d) => readdirSync(d, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? walk(join(d, e.name)) : [join(d, e.name)]));
    for (const f of walk(dataDir)) if (readFileSync(f, "utf8").includes("testpass")) throw new Error(`secret found in ${f}`);
  });

  await test("import preview keeps passwords private and keychain import requires consent", async () => {
    const dir = mkdtempSync(join(tmpdir(), "sshx-import-e2e-"));
    const path = join(dir, "sitemanager.xml");
    const credential = "import-fixture-password";
    const encoded = Buffer.from(credential).toString("base64");
    writeFileSync(path, `<FileZilla3><Servers><Folder>Nested<Server>
      <Host>test.invalid</Host><Protocol>1</Protocol><Name>Imported E2E</Name>
      <Pass encoding="base64">${encoded}</Pass></Server></Folder></Servers></FileZilla3>`);
    for (const includePasswords of [false, true]) {
      const preview = await invoke("import_preview", { source: "fileZilla", path });
      if (preview.passwordIds.length !== 1) throw new Error("expected one available password");
      if (JSON.stringify(preview).includes(credential) || JSON.stringify(preview).includes(encoded)) {
        throw new Error("the preview contained password material");
      }
      const [sessionId] = preview.passwordIds;
      await invoke("import_apply", {
        id: preview.id, selected: [sessionId], folder: "E2E Import", includePasswords,
      });
      const status = await invoke("secret_status", { sessionId });
      if (status.password !== includePasswords) throw new Error("keychain import did not follow consent");
    }
    const out = join(dir, "export.json");
    await invoke("export_sessions", { path: out });
    for (const file of [out, join(dataDir, "sessions.json")]) {
      const body = readFileSync(file, "utf8");
      if (!body.includes("Imported E2E")) throw new Error("imported session is missing");
      if (body.includes(credential) || body.includes(encoded)) throw new Error("password material was written to session data");
    }
  });

  await test("optional master password encrypts and restores saved sessions", async () => {
    const password = "fixture-only master password";
    await clickText(".session-file-actions button", "Protection…");
    const fields = await $(".modal input[type=password]");
    await type(fields[0], password);
    await type(fields[1], password);
    // Required acknowledgement: forgotten master passwords can't be recovered.
    const encrypt = () => js(`return [...document.querySelectorAll('.modal button')].find(b=>b.innerText.trim()==='Encrypt saved sessions').disabled`);
    if (!(await encrypt())) throw new Error("encrypt allowed before the no-recovery warning was acknowledged");
    await click(await one("[data-testid=protect-understood]"));
    await clickText(".modal button", "Encrypt saved sessions");
    await waitFor("session protection dialog closes", async () => !(await modalTitle()), 30000);
    const sessionFile = join(dataDir, "sessions.json");
    const sealed = readFileSync(sessionFile);
    if (sealed.subarray(0, 7).toString() !== "SSHXENC") throw new Error("session encryption header was missing");
    if (sealed.includes("kc-save") || sealed.includes(password)) throw new Error("encrypted session file contained plaintext");
    await clickText(".session-file-actions button", "Protection…");
    await type(await one(".modal input[type=password]"), password);
    await click(await one(".modal input[type=checkbox]"));
    await clickText(".modal button", "Turn off protection");
    await waitFor("protection is disabled", async () => !(await modalTitle()), 30000);
    if (!readFileSync(sessionFile, "utf8").includes("kc-save")) throw new Error("session settings were not restored");
  });

  await test("keyboard-interactive MFA (password + TOTP)", async () => {
    await openSession("mfa");
    for (let round = 0; round < 3; round++) {
      const t = await waitFor("kbd-interactive prompt or connection", async () => ((await modalTitle()) ?? (/Connected/.test(await statusText()) ? "ok" : null)));
      if (t === "ok") break;
      const labels = await js(`return [...document.querySelectorAll('.modal label.field > span')].map(s=>s.innerText)`);
      const inputs = await $(".modal label.field input");
      for (let i = 0; i < inputs.length; i++) await type(inputs[i], /code/i.test(labels[i]) ? totp("JBSWY3DPEHPK3PXP") : "mfapass");
      await shot("2-mfa-prompt");
      await clickText(".modal button", "OK");
      await sleep(500);
    }
    await waitConnected();
    await closeActiveTab();
  });

  await test("legacy-only server with legacy algorithms enabled", async () => {
    await openSession("legacy");
    await acceptHostKey();
    await answerPassword("testpass");
    await waitConnected();
    if (!/legacy algorithms allowed/.test(await statusText())) throw new Error("no legacy warning in status bar");
    if (!/diffie-hellman-group14-sha1 · aes\d+-cbc · hmac-sha1/.test(await statusText())) throw new Error("negotiated algorithms missing: " + (await statusText()));
    await shot("4-legacy");
    await closeActiveTab();
  });

  await test("changed host key: red blocking dialog, connection refused", async () => {
    const path = join(dataDir, "known_hosts");
    const fake = readFileSync(new URL("../docker/keys/id_ed25519.pub", import.meta.url), "utf8").trim().split(/\s+/).slice(0, 2).join(" ");
    const original = readFileSync(path, "utf8");
    const kh = original
      .split("\n")
      .map((l) => (l.startsWith(`[${HOST}]:2221 `) ? `[${HOST}]:2221 ${fake}` : l))
      .join("\n");
    writeFileSync(path, kh);
    try {
      await changedKeyChecks(path, kh);
    } finally {
      writeFileSync(path, original); // later tests use this server again
    }
  });

  async function changedKeyChecks(path, kh) {
    await openSession("changed");
    await one(".modal.danger");
    await shot("3-changed-key");
    const buttons = await js(`return [...document.querySelectorAll('.modal.danger button')].map(b=>b.innerText)`);
    if (buttons.some((b) => /accept/i.test(b))) throw new Error("changed-key dialog offers accept: " + buttons);
    await js(`document.querySelector('.modal.danger button').click()`);
    await waitFor("failed state", async () => /Failed/.test(await statusText()));
    if (readFileSync(path, "utf8") !== kh) throw new Error("known_hosts was modified");
    await closeActiveTab();
  }

  // ---- Phase 3: file browser (session kc-save has its password in the keychain by now)

  const pane = (side) => `[data-testid=pane-${side}]`;
  const panePath = (side) => js(`const e=document.querySelector(arguments[0]);return e?e.dataset.dropDir:null`, pane(side));
  const rowNames = (side) => js(`return [...document.querySelectorAll(arguments[0]+' .file-row')].map(r=>r.dataset.name)`, pane(side));
  const waitRows = (side, what, pred) => waitFor(what, async () => pred(await rowNames(side)));
  async function goPath(side, path) {
    await js(`document.querySelector(arguments[0]+' .crumbs').click()`, pane(side));
    await type(await one(`${pane(side)} .path-input`), path + "\uE007");
    await waitFor(`${side} pane at ${path}`, async () => (await panePath(side)) === path);
  }
  const selectRow = (side, name, ctrl = false) =>
    js(
      `const r=[...document.querySelectorAll(arguments[0]+' .file-row')].find(r=>r.dataset.name===arguments[1]);
       if(!r) throw new Error('no row '+arguments[1]);
       r.dispatchEvent(new MouseEvent('click',{bubbles:true,ctrlKey:arguments[2]}))`,
      pane(side), name, ctrl,
    );
  const key = (side, k) =>
    js(`document.querySelector(arguments[0]+' .filelist').dispatchEvent(new KeyboardEvent('keydown',{key:arguments[1],bubbles:true}))`, pane(side), k);
  const ctrlAltS = () =>
    js(`window.dispatchEvent(new KeyboardEvent('keydown',{key:'s',code:'KeyS',ctrlKey:true,altKey:true,bubbles:true}))`);
  const activeKind = () => js(`return document.querySelector('[data-testid=sftp-view][style*=flex]') ? 'sftp' : 'terminal'`);
  // Inline name editors are uncontrolled inputs that commit on Enter (and on blur,
  // so WebDriver's clear, which blurs, can't be used): set the value and press Enter.
  const commitInline = (css, value) =>
    js(
      `const i=document.querySelector(arguments[0]); i.value=arguments[1];
       i.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true}))`,
      css, value,
    );
  async function ensureSftp() {
    if (await js(`return !!document.querySelector('.sftp-view[style*=flex] [data-testid=pane-remote]')`)) return;
    await openSession("kc-save");
    await waitConnected();
    await sleep(300);
    await ctrlAltS();
    await waitFor("file browser", async () => !!(await panePath("remote")));
  }
  // Counts from the queue tabs: "Successful (n)", "Failed (n)".
  const queueCount = async (tab) =>
    Number((await textOf(`[data-testid=queue-tab-${tab}]`)).match(/\((\d+)\)/)?.[1] ?? -1);
  const queueTab = (tab) => js(`document.querySelector('[data-testid=queue-tab-${tab}]').click()`);
  const queueLog = async () => {
    await queueTab("log");
    const t = await textOf("[data-testid=queue-log]");
    await queueTab("queued");
    return t;
  };
  const waitTransfersDone = (n) =>
    waitFor(`${n} finished transfer(s)`, async () => {
      if ((await queueCount("failed")) > 0) throw new Error("transfer failed: " + (await queueLog()));
      return (await queueCount("done")) >= n;
    }, 30000);
  const answerConflict = async (choice, all = false) => {
    await waitFor("conflict dialog", async () => /already exists/.test((await modalTitle()) ?? ""));
    await js(`document.querySelector('[data-testid=conflict-${choice}]').click()`);
    if (all) await js(`document.querySelector('[data-testid=conflict-all]').click()`);
    await js(`document.querySelector('[data-testid=conflict-ok]').click()`);
  };

  await test("split panes show a terminal and its linked file browser in both directions", async () => {
    await openSession("kc-save");
    await waitConnected();
    await ctrlAltS();
    await waitFor("linked file browser", async () => !!(await panePath("remote")));
    const splitMenu = () => js(`[...document.querySelectorAll('.tab')].find(t => !t.classList.contains('active'))
      .dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 100, clientY: 100 }));`);
    await splitMenu();
    await clickText(".tabbar .menu button", "Split side by side");
    await one(".pane-divider.vertical");
    await waitFor("two visible panes", async () => (await $(".pane[style*=flex]")).length === 2);
    await splitMenu();
    await clickText(".tabbar .menu button", "Split top and bottom");
    await one(".pane-divider.horizontal");
    await splitMenu();
    await clickText(".tabbar .menu button", "Close split");
    await waitFor("one visible pane", async () => (await $(".pane[style*=flex]")).length === 1);
    await closeActiveTab();
    await closeActiveTab();
  });

  await test("a detached terminal keeps its connection and returns to the main window", async () => {
    await openSession("kc-save");
    await waitConnected();
    const main = await wd("GET", "/window");
    await js(`document.querySelector('.tab.active').dispatchEvent(
      new MouseEvent('contextmenu', { bubbles: true, clientX: 100, clientY: 100 })
    );`);
    await clickText(".tabbar .menu button", "Move to new window");
    const child = await waitFor("detached tab window", async () =>
      (await wd("GET", "/window/handles")).find((handle) => handle !== main));
    await wd("POST", "/window", { handle: child });
    try {
      await waitConnected();
      const name = `e2e-tearoff-${process.pid}.txt`;
      await typeInTerminal(`touch /home/tester/${name}\n`);
      await clickText(".toolbar button", "Return tab");
      await waitFor("detached window returns", async () => !(await wd("GET", "/window/handles")).includes(child));
      await wd("POST", "/window", { handle: main });
      await waitConnected();
      await ctrlAltS();
      await one(`${pane("remote")} .crumbs`);
      await goPath("remote", "/home/tester");
      await waitRows("remote", name, (names) => names.includes(name));
      await closeActiveTab();
      await closeActiveTab();
    } finally {
      await wd("POST", "/window", { handle: main }).catch(() => {});
    }
  });

  await test("SCP fallback shows a banner and uploads and downloads through the queue", async () => {
    await openSession("scp-only");
    await acceptHostKey();
    await answerPassword("testpass");
    await waitConnected();
    await ctrlAltS();
    await one(".sftp-view[style*=flex] .scp-banner");
    const dir = mkdtempSync(join(tmpdir(), "sshx-e2e-scp-"));
    const source = join(dir, "src");
    const destination = join(dir, "dst");
    mkdirSync(source);
    mkdirSync(destination);
    const name = `e2e-scp-${process.pid}.txt`;
    const body = "SCP fallback queue round trip";
    writeFileSync(join(source, name), body);
    await goPath("local", source);
    await waitRows("local", name, (names) => names.includes(name));
    await selectRow("local", name);
    const before = await queueCount("done");
    await key("local", "F5");
    await waitTransfersDone(before + 1);
    await waitRows("remote", name, (names) => names.includes(name));
    await goPath("local", destination);
    await selectRow("remote", name);
    await key("remote", "F5");
    await waitTransfersDone(before + 2);
    if (readFileSync(join(destination, name), "utf8") !== body) throw new Error("SCP round trip changed the contents");
    await closeActiveTab();
    await closeActiveTab();
  });

  await test("Run in terminal launches a confirmed remote executable", async () => {
    await openSession("kc-save");
    await waitConnected();
    const script = `e2e-run-${process.pid}.sh`;
    const marker = `e2e-ran-${process.pid}.txt`;
    await typeInTerminal(`cd /tmp && printf '#!/bin/sh\\ntouch /tmp/${marker}\\n' > ${script} && chmod 700 ${script}\n`);
    await ctrlAltS();
    await one(`${pane("remote")} .crumbs`);
    await goPath("remote", "/tmp");
    await waitRows("remote", script, (names) => names.includes(script));
    await js(`[...document.querySelectorAll(arguments[0]+' .file-row')].find(r => r.dataset.name === arguments[1])
      .dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 900, clientY: 240 }));`, pane("remote"), script);
    await clickText(".menu button", "Run in terminal…");
    await clickText(".modal button", "Run");
    await waitConnected();
    await ctrlAltS();
    const activeRemote = `.sftp-view[style*=flex] ${pane("remote")}`;
    await one(`${activeRemote} .crumbs`);
    await js(`document.querySelector(arguments[0]+' .crumbs').click()`, activeRemote);
    await type(await one(`${activeRemote} .path-input`), "/tmp\uE007");
    await waitFor("remote executable created its marker", async () => js(
      `return [...document.querySelectorAll(arguments[0]+' .file-row')].some(r => r.dataset.name === arguments[1])`,
      activeRemote, marker,
    ));
    for (let i = 0; i < 4; i++) await closeActiveTab();
  });

  await test("Ctrl+Alt+S opens the file browser in the shell's folder; follow terminal", async () => {
    await openSession("kc-save");
    await waitConnected();
    await typeInTerminal("cd /srv/fixtures\n");
    await sleep(500);
    await ctrlAltS();
    await waitFor("remote pane in /srv/fixtures", async () => (await panePath("remote")) === "/srv/fixtures");
    const names = await waitRows("remote", "fixture rows", (n) => n.includes("hello.txt") && n);
    for (const want of ["sub", "with space.txt", "link-to-hello", "link-to-sub", "owned.txt"]) {
      if (!names.includes(want)) throw new Error(`missing ${want} in ${names}`);
    }
    if (names.includes(".hidden")) throw new Error("hidden file shown by default");
    const owned = await js(`return [...document.querySelectorAll('.file-row')].find(r=>r.dataset.name==='owned.txt').innerText`);
    if (!/rw-r-----/.test(owned) || !/tester/.test(owned)) throw new Error("owned.txt row lacks mode/owner: " + owned);
    const link = await js(`return [...document.querySelectorAll('.file-row')].find(r=>r.dataset.name==='link-to-hello').innerText`);
    if (!/→ hello\.txt/.test(link)) throw new Error("symlink target not shown: " + link);
    await shot("5-sftp-commander");

    // Follow: cd in the terminal moves the file browser.
    await js(`[...document.querySelectorAll('.sftp-view[style*=flex] label.check')].find(l=>/Follow/.test(l.innerText)).querySelector('input').click()`);
    await ctrlAltS(); // from the file browser: back to its terminal
    await waitFor("terminal active", async () => (await activeKind()) === "terminal");
    await typeInTerminal("cd sub\n");
    await sleep(800);
    await ctrlAltS();
    await waitFor("file browser shown", async () => (await activeKind()) === "sftp");
    await waitFor("remote pane follows to /srv/fixtures/sub", async () => (await panePath("remote")) === "/srv/fixtures/sub", 8000);
  });

  await test("file operations: new folder, rename, upload, download, overwrite, delete", async () => {
    const doneBefore = await queueCount("done");
    const up = mkdtempSync(join(tmpdir(), "sshx-up-"));
    const down = mkdtempSync(join(tmpdir(), "sshx-down-"));
    const payload = "sshx e2e " + "x".repeat(300000) + "\n";
    writeFileSync(join(up, "e2e-upload.txt"), payload);
    await ensureSftp();
    await js(`document.querySelector(arguments[0]+' button[title="Home folder"]').click()`, pane("remote"));
    await waitFor("remote home", async () => (await panePath("remote")) === "/home/tester");
    // leftovers from an earlier run
    for (const n of ["e2e-dir", "e2e-renamed", "e2e-upload.txt"]) {
      if ((await rowNames("remote")).includes(n)) throw new Error(`leftover ${n} in /home/tester`);
    }

    await key("remote", "F7");
    await one(`${pane("remote")} .file-row.creating input`);
    await commitInline(`${pane("remote")} .file-row.creating input`, "e2e-dir");
    await waitRows("remote", "new folder", (n) => n.includes("e2e-dir"));

    await selectRow("remote", "e2e-dir");
    await key("remote", "F2");
    await one(`${pane("remote")} .file-row input.rename`);
    await commitInline(`${pane("remote")} .file-row input.rename`, "e2e-renamed");
    await waitRows("remote", "renamed folder", (n) => n.includes("e2e-renamed") && !n.includes("e2e-dir"));

    await goPath("local", up);
    await waitRows("local", "local file", (n) => n.includes("e2e-upload.txt"));
    await selectRow("local", "e2e-upload.txt");
    await key("local", "F5");
    await waitTransfersDone(doneBefore + 1);
    await waitRows("remote", "uploaded file", (n) => n.includes("e2e-upload.txt"));

    await goPath("local", down);
    await selectRow("remote", "e2e-upload.txt");
    await key("remote", "F5");
    await waitTransfersDone(doneBefore + 2);
    if (readFileSync(join(down, "e2e-upload.txt"), "utf8") !== payload) throw new Error("downloaded content differs");

    // Same download again: the file exists, so ask; overwrite.
    writeFileSync(join(down, "e2e-upload.txt"), "old");
    await key("remote", "F5");
    await waitFor("conflict dialog", async () => /already exists/.test((await modalTitle()) ?? ""));
    await shot("6-conflict");
    await answerConflict("overwrite");
    await waitTransfersDone(doneBefore + 3);
    if (readFileSync(join(down, "e2e-upload.txt"), "utf8") !== payload) throw new Error("overwrite did not replace the file");
    await shot("7-transfers");

    await selectRow("remote", "e2e-renamed");
    await selectRow("remote", "e2e-upload.txt", true);
    await key("remote", "Delete");
    await waitFor("delete confirmation", async () => /Delete/.test((await modalTitle()) ?? ""));
    await clickText(".modal button", "Delete");
    await waitRows("remote", "deleted rows gone", (n) => !n.includes("e2e-renamed") && !n.includes("e2e-upload.txt"));
  });

  await test("queue: speed limit, pause and resume from the partial file, rename on conflict", async () => {
    const up = mkdtempSync(join(tmpdir(), "sshx-q-"));
    const big = `e2e-big-${Date.now().toString(36)}`; // unique: the server outlives runs
    const body = Buffer.alloc(3 * 1024 * 1024);
    for (let i = 0; i < body.length; i++) body[i] = (i * 2654435761) >>> 24;
    writeFileSync(join(up, `${big}.bin`), body);
    await ensureSftp();
    await js(`document.querySelector(arguments[0]+' button[title="Home folder"]').click()`, pane("remote"));
    await waitFor("remote home", async () => (await panePath("remote")) === "/home/tester");
    await js(`[...document.querySelectorAll('[data-testid=queue] button')].find(b=>/Settings/.test(b.innerText)).click()`);
    await one("[data-testid=queue-speed-limit]");
    await js(
      `const i=document.querySelector('[data-testid=queue-speed-limit]');
       Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(i,'400');
       i.dispatchEvent(new Event('input',{bubbles:true}))`,
    );
    await js(`document.querySelector('[data-testid=queue-settings-save]').click()`);
    const doneBefore = await queueCount("done");

    await goPath("local", up);
    await waitRows("local", "big file", (n) => n.includes(`${big}.bin`));
    await selectRow("local", `${big}.bin`);
    await key("local", "F5");
    await queueTab("queued");
    await waitFor("upload running with progress", async () =>
      /KB of|MB of/.test(await textOf("[data-testid=queue-row][data-state=running]").catch(() => "")), 15000)
      .catch(async (e) => {
        throw new Error(`${e.message}\n${await textOf("[data-testid=queue]")}`);
      });
    await shot("8-queue");
    await js(`[...document.querySelectorAll('[data-testid=queue-row][data-state=running] button')].find(b=>b.innerText==='Pause').click()`);
    await waitFor("paused", async () => !!(await js(`return document.querySelector('[data-testid=queue-row][data-state=paused]')`)));
    // The real name doesn't exist yet: only the partial file.
    await js(`document.querySelector(arguments[0]+' button[title^="Refresh"]').click()`, pane("remote"));
    await waitRows("remote", "partial file", (n) => n.includes(`${big}.bin.filepart`) && !n.includes(`${big}.bin`));
    await js(`[...document.querySelectorAll('[data-testid=queue-row][data-state=paused] button')].find(b=>b.innerText==='Resume').click()`);
    await waitTransfersDone(doneBefore + 1);
    const log = await queueLog();
    if (!log.includes(`Uploaded /home/tester/${big}.bin (3.1 MB, resumed at`)) throw new Error("no resume in log:\n" + log);

    // Again: it exists; Rename keeps both.
    await selectRow("local", `${big}.bin`);
    await key("local", "F5");
    await answerConflict("rename");
    await waitTransfersDone(doneBefore + 2);
    await waitRows("remote", "renamed copy", (n) => n.includes(`${big} (1).bin`) && n.includes(`${big}.bin`) && !n.includes(`${big}.bin.filepart`));

    // Speed limit off again; clean up.
    await js(`[...document.querySelectorAll('[data-testid=queue] button')].find(b=>/Settings/.test(b.innerText)).click()`);
    await one("[data-testid=queue-speed-limit]");
    await js(
      `const i=document.querySelector('[data-testid=queue-speed-limit]');
       Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(i,'0');
       i.dispatchEvent(new Event('input',{bubbles:true}))`,
    );
    await js(`document.querySelector('[data-testid=queue-settings-save]').click()`);
    await selectRow("remote", `${big}.bin`);
    await selectRow("remote", `${big} (1).bin`, true);
    await key("remote", "Delete");
    await waitFor("delete confirmation", async () => /Delete/.test((await modalTitle()) ?? ""));
    await clickText(".modal button", "Delete");
    await waitRows("remote", "deleted", (n) => !n.includes(`${big}.bin`) && !n.includes(`${big} (1).bin`));
  });

  await test("Terminal here opens a shell in the browsed folder", async () => {
    await ensureSftp();
    await goPath("remote", "/srv/fixtures/sub");
    await js(`[...document.querySelectorAll('.sftp-view[style*=flex] .sftp-bar button')].find(b=>/Terminal here/.test(b.innerText)).click()`);
    await waitFor("new terminal tab", async () => (await activeKind()) === "terminal");
    await waitConnected();
    await sleep(800);
    // Its own file browser (via the cwd probe) must open in the same folder.
    await ctrlAltS();
    await waitFor("browser of the new terminal", async () => (await panePath("remote")) === "/srv/fixtures/sub", 8000);
    await js(`document.querySelectorAll('.tab-close').forEach(b=>b.click())`);
    await sleep(500);
  });

  await test("dropped connection: auto-reconnect returns to the shell's folder", async () => {
    await openSession("kc-save");
    await waitConnected();
    await typeInTerminal("cd /srv/fixtures\n");
    // Kill the server side of this session without an exit status, well after the last Enter.
    await typeInTerminal("(sleep 3; kill -9 $PPID) >/dev/null 2>&1 &\n");
    await waitFor("reconnect countdown", async () => /Reconnecting/.test((await textOf("[data-testid=reconnecting]")) ?? ""), 12000);
    await shot("8-reconnecting");
    await waitConnected();
    await sleep(800);
    await shot("8b-reconnected");
    await ctrlAltS();
    await waitFor("browser back in /srv/fixtures", async () => (await panePath("remote")) === "/srv/fixtures", 8000);
    await js(`document.querySelectorAll('.tab-close').forEach(b=>b.click())`);
    await sleep(500);
  });

  await test("jump host: own host key check per hop, route in the status bar", async () => {
    await openSession("via-jump");
    await acceptHostKey(); // 127.0.0.1:22 is new; kc-save's key is already trusted
    await answerPassword("testpass");
    await waitConnected();
    const st = await statusText();
    if (!/via kc-save/.test(st)) throw new Error("route missing: " + st);
    await typeInTerminal("cd /srv/fixtures\n");
    await sleep(800);
    await ctrlAltS(); // the file browser shares the chained connection
    await waitFor("browser through the jump host", async () => (await panePath("remote")) === "/srv/fixtures", 8000);
    await shot("9-jump");
    await js(`document.querySelectorAll('.tab-close').forEach(b=>b.click())`);
    await sleep(500);
  });

  await test("tunnels: saved forward starts on connect, carries traffic, port-in-use error, stop", async () => {
    const banner = () =>
      new Promise((resolve, reject) => {
        const sock = net.connect(25432, "127.0.0.1");
        sock.setTimeout(8000, () => reject(new Error("no banner")));
        sock.once("data", (d) => (resolve(d.toString()), sock.destroy()));
        sock.once("error", reject);
      });
    await openSession("tunnel");
    await answerPassword("testpass");
    await waitConnected();
    await js(`document.querySelector('[data-testid=queue-tab-tunnels]').click()`);
    await waitFor("running tunnel row", async () => /ssh-inside[\s\S]*127\.0\.0\.1:25432/.test((await textOf("[data-testid=tunnels]")) ?? ""));
    if (!/^SSH-2\.0-/.test(await banner())) throw new Error("no SSH banner through the tunnel");
    await waitFor("traffic counted", async () => /1 total/.test((await textOf("[data-testid=tunnel-row]")) ?? ""));

    // The same port again from the Add dialog: plain-language error.
    await js(`document.querySelector('[data-testid=add-tunnel]').click()`);
    await type(await one("[aria-label='Listen port']"), "25432");
    await type(await one("[aria-label='Target port']"), "22");
    await clickText(".modal button", "Start");
    await waitFor("in-use error", async () => /already in use/.test((await textOf(".modal")) ?? ""));
    await shot("10-tunnels");
    await clickText(".modal button", "Cancel");

    // Stop: the port is closed.
    await js(`[...document.querySelectorAll('[data-testid=tunnel-row]')].find(r=>/ssh-inside/.test(r.innerText)).querySelector('.qactions button:last-child').click()`);
    await waitFor("port closed", async () => banner().then(() => false, () => true));
    await js(`document.querySelectorAll('[data-testid=tunnel-row] .qactions button').forEach(b=>b.click())`);
    await js(`document.querySelector('[data-testid=queue-tab-queued]').click()`);
    await closeActiveTab();
  });

  await test("button bar snippet sent to all terminals", async () => {
    const stamp = Date.now().toString(36);
    await openSession("kc-save");
    await waitConnected();
    await openSession("kc-save");
    await waitConnected();
    await sleep(500);
    if (!(await js(`return !!document.querySelector('[data-testid=buttonbar]')`))) await js(`document.querySelector('[data-testid=toggle-buttonbar]').click()`);
    await js(`document.querySelector('[data-testid=add-snippet]').click()`);
    await type(await one(".modal input[placeholder='e.g. Disk usage']"), "mark");
    await type(await one(".modal textarea"), `touch /tmp/e2e-bc-${stamp}-$$`);
    await clickText(".modal button", "Save");
    await js(`document.querySelector('[data-testid=toggle-broadcast]').click()`);
    await one("[data-testid=broadcast-banner]");
    await clickText(".buttonbar .snippet", "mark");
    await sleep(800);
    await shot("11-broadcast");
    await js(`document.querySelector('[data-testid=toggle-broadcast]').click()`);
    await ctrlAltS();
    await waitFor("file browser", async () => !!(await panePath("remote")));
    await goPath("remote", "/tmp");
    await waitRows("remote", "one file per terminal", (n) => n.filter((x) => x.startsWith(`e2e-bc-${stamp}-`)).length === 2);
    await js(`document.querySelectorAll('.tab-close').forEach(b=>b.click())`);
    await sleep(500);
  });

  await test("files: compare and sync, permissions, bookmark", async () => {
    const stamp = Date.now().toString(36);
    const dir = `e2e-sync-${stamp}`;
    const local = mkdtempSync(join(tmpdir(), "sshx-sync-"));
    mkdirSync(join(local, "sub"));
    writeFileSync(join(local, "a.txt"), "alpha\n");
    writeFileSync(join(local, "sub", "b.txt"), "beta\n");
    await ensureSftp();
    await goPath("remote", "/tmp");
    await key("remote", "F7");
    await one(`${pane("remote")} .file-row.creating input`);
    await commitInline(`${pane("remote")} .file-row.creating input`, dir);
    await waitRows("remote", "sync folder", (n) => n.includes(dir));
    await goPath("remote", `/tmp/${dir}`);
    await goPath("local", local);

    // Compare: 3 differences (a.txt, sub, sub/b.txt); sync uploads through the queue.
    const before = await queueCount("done");
    await js(`document.querySelector('[data-testid=open-sync]').click()`);
    await js(`document.querySelector('[data-testid=sync-compare]').click()`);
    await one("[data-testid=sync-list]");
    const rows = await js(`return document.querySelectorAll('[data-testid=sync-list] .sync-row:not(.head)').length`);
    if (rows !== 3) throw new Error(`expected 3 differences, got ${rows}`);
    await shot("12-sync-preview");
    await js(`document.querySelector('[data-testid=sync-run]').click()`);
    await waitTransfersDone(before + 2);
    await waitRows("remote", "synced files", (n) => n.includes("a.txt") && n.includes("sub"));

    // Second compare: nothing left to do.
    await js(`document.querySelector('[data-testid=open-sync]').click()`);
    await js(`document.querySelector('[data-testid=sync-compare]').click()`);
    await waitFor("in sync", async () => /already in sync/.test((await textOf(".modal")) ?? ""));
    await clickText(".modal button", "Cancel");

    // Permissions: a.txt → 600.
    await selectRow("remote", "a.txt");
    await js(
      `const r=[...document.querySelectorAll(arguments[0]+' .file-row')].find(r=>r.dataset.name==='a.txt');
       r.dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,clientX:200,clientY:200}))`,
      pane("remote"),
    );
    await clickText(".menu button", "Permissions…");
    await one("[data-testid=perm-grid]");
    await js(
      `const i=document.querySelector('.modal input[aria-label=Octal]');
       const set=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set;
       set.call(i,'600'); i.dispatchEvent(new Event('input',{bubbles:true}))`,
    );
    await shot("13-permissions");
    await js(`document.querySelector('[data-testid=perm-apply]').click()`);
    await waitFor("mode rw-------", async () =>
      /rw-------/.test(await js(`return [...document.querySelectorAll(arguments[0]+' .file-row')].find(r=>r.dataset.name==='a.txt').innerText`, pane("remote"))),
    );

    // Bookmark this folder, leave, come back through the menu.
    await js(`document.querySelector(arguments[0]+' .filelist').dispatchEvent(new KeyboardEvent('keydown',{key:'d',code:'KeyD',ctrlKey:true,bubbles:true}))`, pane("remote"));
    await waitFor("bookmark on", async () => !!(await $(`${pane("remote")} [data-testid=bookmarks].on`)).length);
    await goPath("remote", "/tmp");
    await js(`document.querySelector(arguments[0]+' [data-testid=bookmarks]').click()`, pane("remote"));
    await js(`[...document.querySelectorAll('.menu button')].find(b=>b.innerText.endsWith(arguments[0])).click()`, `— /tmp/${dir}`);
    await waitFor("back at the bookmark", async () => (await panePath("remote")) === `/tmp/${dir}`);
    await js(`document.querySelector(arguments[0]+' .filelist').dispatchEvent(new KeyboardEvent('keydown',{key:'d',code:'KeyD',ctrlKey:true,bubbles:true}))`, pane("remote"));
    await js(`document.querySelectorAll('.tab-close').forEach(b=>b.click())`);
    await sleep(500);
  });

  await test("editor: save, conflict on a server change, sudo save, external editor uploads", async () => {
    const stamp = Date.now().toString(36);
    const name = `e2e-edit-${stamp}.txt`;
    const file = `/tmp/${name}`;
    const ed = ".pane[style*=flex] [data-testid=editor]";
    const editorText = () => js(`const e=document.querySelector(arguments[0]);return e&&e.sshxEditor?e.sshxEditor.getValue():null`, ed);
    const setEditorText = (t) => js(`document.querySelector(arguments[0]).sshxEditor.setValue(arguments[1])`, ed, t);
    const banner = () => js(`const b=document.querySelector('.pane[style*=flex] [data-testid=editor-banner]');return b?b.dataset.kind:null`);
    const typeVisible = async (s) => type(await one(".pane[style*=flex] .xterm-helper-textarea"), s);
    const activate = (title) =>
      js(
        `const t=[...document.querySelectorAll('.tab')].find(t=>t.querySelector('.tab-title').innerText===arguments[0]);
         t.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true,button:0}));
         window.dispatchEvent(new PointerEvent('pointerup',{bubbles:true,button:0}))`,
        title,
      );

    await openSession("kc-save");
    await waitConnected();
    await sleep(300);
    const termTitle = await textOf(".tab.active .tab-title");
    await typeVisible(`printf 'one\\ntwo\\n' > ${file}\n`);
    await sleep(500);
    await ctrlAltS();
    await waitFor("file browser", async () => !!(await panePath("remote")));
    await goPath("remote", "/tmp");
    await waitRows("remote", "test file", (n) => n.includes(name));
    await selectRow("remote", name);
    await key("remote", "F4");
    await waitFor("editor shows the file", async () => (await editorText()) === "one\ntwo\n", 20000);

    // Edit and save.
    await setEditorText("one\ntwo\nthree\n");
    await waitFor("unsaved mark", async () => !!(await $(".tab.active .tab-dirty")).length);
    await shot("14-editor");
    await js(`document.querySelector('.pane[style*=flex] [data-testid=editor-save]').click()`);
    await waitFor("saved", async () => !(await $(".tab.active .tab-dirty")).length);

    // Someone changes the file on the server: saving asks first; Overwrite wins.
    await activate(termTitle);
    await sleep(300);
    await typeVisible(`sleep 1; echo server >> ${file}\n`);
    await sleep(1800);
    await activate(name);
    await setEditorText("mine\n");
    await js(`document.querySelector('.pane[style*=flex] [data-testid=editor-save]').click()`);
    await waitFor("conflict banner", async () => (await banner()) === "changed");
    await clickText(".pane[style*=flex] [data-testid=editor-banner] button", "Overwrite");
    await waitFor("saved over it", async () => !(await $(".tab.active .tab-dirty")).length);
    await clickText(".pane[style*=flex] .editor-bar button", "Reload");
    await waitFor("server has my text", async () => (await editorText()) === "mine\n");

    // A root-owned file: permission denied → sudo through the terminal.
    // Back to the file browser (it has the terminal's title, so pick it by its icon).
    await js(`[...document.querySelectorAll('.tab')].find(t=>t.querySelector('[aria-label="File browser"]')).dispatchEvent(new PointerEvent('pointerdown',{bubbles:true,button:0}));window.dispatchEvent(new PointerEvent('pointerup',{bubbles:true}))`);
    await goPath("remote", "/srv/rootedit");
    await waitRows("remote", "root-owned file", (n) => n.includes("app.conf"));
    await selectRow("remote", "app.conf");
    await key("remote", "F4");
    await waitFor("root file in editor", async () => /^setting=/.test((await editorText()) ?? ""), 20000);
    await setEditorText(`setting=${stamp}\n`);
    await js(`document.querySelector('.pane[style*=flex] [data-testid=editor-save]').click()`);
    await waitFor("denied banner", async () => (await banner()) === "denied");
    await shot("15-editor-denied");
    await js(`document.querySelector('.pane[style*=flex] [data-testid=editor-sudo]').click()`);
    await waitFor("terminal shown for sudo", async () => (await textOf(".tab.active .tab-title")) === termTitle);
    await sleep(1500);
    await typeVisible("testpass\n"); // sudo's password prompt (harmless if sudo didn't ask)
    await activate("app.conf");
    await waitFor("saved with sudo", async () => /Saved with sudo/.test((await textOf(".pane[style*=flex] [data-testid=editor-banner]")) ?? ""), 20000);
    await clickText(".pane[style*=flex] .editor-bar button", "Reload");
    await waitFor("root file changed", async () => (await editorText()) === `setting=${stamp}\n`);
    const mode = await js(`return [...document.querySelectorAll('.file-row')].find(r=>r.dataset.name==='app.conf')?.innerText ?? ''`);
    if (mode && !/root/.test(mode)) throw new Error("owner changed: " + mode);

    // External editor: a fake editor appends a line; the change is uploaded.
    await js(`localStorage.setItem('sshx.externalEditor', arguments[0])`, `sh -c 'sleep 1; printf external >> "$0"' {file}`);
    await activate(name);
    await clickText(".pane[style*=flex] .editor-bar button", "Open in external editor");
    await js(`document.querySelector('[data-testid=queue-tab-editing]').click()`);
    await waitFor("uploaded once", async () => (await js(`const r=document.querySelector('[data-testid=watch-row]');return r?Number(r.dataset.uploads):0`)) >= 1, 20000);
    await shot("16-external-editing");
    await clickText(".pane[style*=flex] .editor-bar button", "Reload");
    await waitFor("server has the external edit", async () => (await editorText()) === "mine\nexternal");
    await clickText("[data-testid=watch-row] button", "Stop");
    await waitFor("watch stopped", async () => !(await $("[data-testid=watch-row]")).length);
    await js(`localStorage.removeItem('sshx.externalEditor')`);
    await js(`document.querySelectorAll('.tab-close').forEach(b=>b.click())`);
    await sleep(500);
  });
} finally {
  await wd("DELETE", "", undefined).catch(() => {});
}

const failed = results.filter((r) => r[1] !== "PASS");
console.log(`\n${results.length - failed.length}/${results.length} passed`);
if (!existsSync(dataDir)) console.log("(data dir vanished?)");
process.exit(failed.length ? 1 : 0);
