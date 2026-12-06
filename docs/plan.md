# Implementation plan (for review before any code)

Working name: **`sshx`** (placeholder, see open questions). License MIT.
This plan follows the phases in `SPEC.md`; findings it relies on are in `docs/research.md`.

## 1. Architecture

```
┌──────────────── Tauri 2 window(s) ───────────────────────────────────────┐
│ React + TS + Vite (Zustand)                                               │
│  SessionTree · Tabs/SplitPanes · TerminalView(xterm.js+WebGL)             │
│  SftpView(Commander|Explorer) · TransferQueue · Dialogs · Settings        │
│        │  invoke(cmd) / listen(event)  — typed via ts-rs generated types  │
├────────┴──────────────────────────────────────────────────────────────────┤
│ Rust (tokio)                                                              │
│  api/        narrow Tauri commands + event emitters (only entry point)    │
│  conn/       ConnectionManager → Connection actor per live login          │
│              (russh Handle, channel budget, keepalive, reconnect, jump)   │
│  auth/       password · key (OpenSSH/PEM/PPK) · agent (pipe/Pageant/sock) │
│              · keyboard-interactive (round-trips prompts to UI)           │
│  hostkeys/   known_hosts read/write, SHA256 fp, changed-key block         │
│  shell/      PTY channel ↔ event stream, OSC 7/633/1337 cwd sniffer,      │
│              logging (tokens + timestamps), keyword highlight is UI-side  │
│  fs/         RemoteFs trait: SftpFs (russh-sftp) | ScpFs (exec scp -t/-f) │
│              LocalFs                                                      │
│  transfer/   Job → FileTask expansion, scheduler, .filepart resume,      │
│              conflict policy, persistent queue (JSONL), rate limiter      │
│  tunnels/    local / remote / dynamic SOCKS5                              │
│  store/      sessions.json (no secrets) · keyring · master-pw vault       │
│  import/     ssh_config · PuTTY(reg) · WinSCP(ini/reg) · FileZilla xml ·  │
│              SecureCRT ini/xml                                            │
└───────────────────────────────────────────────────────────────────────────┘
```

Key rules:
- The frontend never sees sockets or secrets. Every network operation is a tokio task with a `CancellationToken`, and every command returns quickly with a job/channel ID. Progress arrives as events. **One hung server can't block other tabs** because each `Connection` is its own actor.
- `Protocol` trait boundary (`conn/` + `fs/` + `shell/`) so telnet/serial/S3 can plug in later (non-goals for v1).
- Errors: `AppError { user_message, detail, code }` is serialized to the UI, which shows the plain message with an expandable detail section and also writes it to the Log tab.
- Secrets use `secrecy::SecretString`. A `tracing` redaction layer scrubs them, and a test greps the config dir and logs after a save.

## 2. Repo layout

```
src-tauri/            Rust crate (app) + workspace members:
  crates/core/        conn, auth, fs, transfer, hostkeys (no Tauri dependency → unit/integration testable headless)
  crates/importers/   pure parsers + fixtures
src/                  React app
tests/docker/         compose: openssh-server (all auth), sftp-less server (SCP-only), legacy-algo server, toxiproxy (drop conn)
tests/e2e/            WebDriver/Playwright smoke test against tauri-driver
bench/                throughput script vs OpenSSH `sftp`
docs/                 research.md, decisions.md, plan.md
CLAUDE.md, CHANGELOG.md, .github/workflows/
```

## 3. Phase-by-phase

| Phase | Work | Verification |
|---|---|---|
| **1 Spike** | Headless Rust binary in `crates/core`: connect, PTY shell + SFTP on the **same** handle, list a directory while the shell is live. Auth: password, key (OpenSSH, PEM, encrypted), agent via `SSH_AUTH_SOCK`, keyboard-interactive with 2 prompts. A legacy server forced to `diffie-hellman-group14-sha1`/`ssh-rsa`/`aes128-cbc` only. Windows agent pipe + Pageant compiled and run on a CI `windows-latest` job (OpenSSH agent service). Write `docs/decisions.md`. | Integration tests against Docker sshd containers (if the Docker daemon can run here, otherwise a locally launched `sshd` with per-test configs). Windows job in GitHub Actions. |
| **2 Terminal MVP** | Tauri shell, session tree (folders, search, DnD), quick-connect bar, tabs with state dot, xterm.js + WebGL/fit/search/links/unicode11, host-key dialog, keychain secrets, session logging with filename tokens, status bar (kex/cipher). | Rust tests; Vitest for stores; config-grep secret test. |
| **3 SFTP MVP** | Commander + Explorer layouts, columns/sort/filter/dotfiles, path bar + breadcrumbs, back/fwd/up, browse/upload/download/rename/delete/mkdir, OS drag-drop (Tauri file-drop in; drag-out via temp download + native drag), **Ctrl+Alt+S linked SFTP tab in shell cwd**, "follow terminal", "Open terminal here". | Integration tests for fs ops; manual check of OS drag-drop on Windows. |
| **4 Transfer engine** | Job expansion, scheduler (3 global, per-connection cap), separate SFTP channel for bulk, 32 KiB × 64 pipelining + compat mode, `.filepart` resume, conflict dialog + apply-to-all, pause/resume/cancel/retry, speed limit, preserve mtime/perms, persistent queue. | Resume-after-drop test via toxiproxy; `bench/` 1 GB LAN target ≥80% of OpenSSH `sftp`. |
| **5 Power features** | Monaco editor + external editor with watch → auto-upload (+ sudo save through the linked shell), chmod/chown dialog (recursive), sync/compare (mirror / update-only, preview diff), bookmarks, button bar & snippets, send-to-all, regex highlighting, tunnels panel (L/R/D), ProxyJump chains, SOCKS/HTTP proxy, auto-reconnect with backoff. | Tests per feature; sync diff logic unit-tested. |
| **6 Importers + SCP** | Five importers with fixture files (registry imports read from `.reg` exports in tests, live registry on Windows). Passwords are never imported silently. SCP-only mode with banner. | Fixture tests; SCP-only container test. |
| **7 Polish/release** | Themes (light/dark; iTerm2/Windows Terminal scheme import), split panes, tear-off windows, nice-to-have: drag files out to Explorer on Windows (D9), CI installers (MSI + portable exe, dmg, AppImage + deb), README with screenshots. | CI artifacts built; e2e smoke test. |

Each phase ends with: tests run, a short report (works / doesn't / decisions to review), a CHANGELOG entry, and a commit.

## 4. Known risks

| Risk | Mitigation |
|---|---|
| ~~PuTTY `.ppk` isn't supported~~ | Resolved in Phase 1: russh/ssh-key already parse v2/v3 (tested with fixtures). No `crates/ppk` needed. |
| Windows-only things (Pageant, Credential Manager, registry importers, MSI, native look) **can't be exercised in this Linux container** | GitHub Actions `windows-latest` jobs for build and tests. Pageant and real-appliance interop need a manual check on your Windows machine; I'll provide a checklist per phase. |
| Drag *out* of a webview to Explorer isn't natively supported in Tauri | Use the `tauri-plugin-drag` approach (native drag session with a temp file promise). Fallback: "Download to…" dialog. Validate in Phase 3. **Phase 3:** blocked, see decisions D9. |
| Throughput target vs OpenSSH | russh-sftp pipelining + bench in Phase 4. If short, tune window/packet size and outstanding requests before anything else. |
| Docker daemon isn't running in this cloud container | Try starting `dockerd` in Phase 1. Fallback: spawn `sshd` processes with temp configs from tests; CI uses service containers. |

## 5. Decisions I need from you before Phase 1

1. **Netcatty is GPL-3.0** (the spec said "check license"). I'm treating it like muon: ideas only, no code. OK?
2. **App name** for binaries/installers/bundle ID (`sshx` is a placeholder and collides with existing projects).
3. **Where the code lives:** there's no GitHub remote yet. Should I push to a new repo (name/owner?) so CI can run? Windows/macOS builds and the Pageant test depend on that.
4. Is it acceptable that Windows-specific verification (Pageant, Credential Manager, native feel) is done by CI + your manual checklist rather than by me interactively?
