// End-to-end test of the real desktop app (Linux): drives the Tauri window via
// tauri-driver/WebKitWebDriver against the Docker test server.
// Usage: tests/e2e/run.sh (sets up Xvfb, D-Bus, an unlocked keyring and the driver).

import { createHmac } from "node:crypto";
import { mkdtempSync, readFileSync, readdirSync, writeFileSync, existsSync } from "node:fs";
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
    const kh = readFileSync(path, "utf8")
      .split("\n")
      .map((l) => (l.startsWith(`[${HOST}]:2221 `) ? `[${HOST}]:2221 ${fake}` : l))
      .join("\n");
    writeFileSync(path, kh);
    await openSession("changed");
    await one(".modal.danger");
    await shot("3-changed-key");
    const buttons = await js(`return [...document.querySelectorAll('.modal.danger button')].map(b=>b.innerText)`);
    if (buttons.some((b) => /accept/i.test(b))) throw new Error("changed-key dialog offers accept: " + buttons);
    await js(`document.querySelector('.modal.danger button').click()`);
    await waitFor("failed state", async () => /Failed/.test(await statusText()));
    if (readFileSync(path, "utf8") !== kh) throw new Error("known_hosts was modified");
    await closeActiveTab();
  });
} finally {
  await wd("DELETE", "", undefined).catch(() => {});
}

const failed = results.filter((r) => r[1] !== "PASS");
console.log(`\n${results.length - failed.length}/${results.length} passed`);
if (!existsSync(dataDir)) console.log("(data dir vanished?)");
process.exit(failed.length ? 1 : 0);
