# Phase 0 – Research

Snapshot: shallow clones taken 2026-12-06 into `./research/` (git-ignored).
File references below are relative to `research/`.

**Rule for this project:** ideas only from GPL code. Nothing is copied from any of these
repos; the MIT/Apache ones are also used as reference, not as paste sources.

## Licenses

| Project | License (verified in repo) | How we may use it |
|---|---|---|
| electerm/electerm | MIT (`electerm/LICENSE`) | Reference; ideas |
| Eugeny/tabby | MIT (`tabby/LICENSE`) | Reference; ideas |
| binaricat/Netcatty | **GPL-3.0-or-later** (`Netcatty/LICENSE`, `package.json`) | **Ideas only** |
| devlinx9/muon-ssh | **GPL-3.0** (`muon-ssh/LICENSE`) | **Ideas only** |
| kingToolbox/WindTerm | Partial: published parts are Apache-2.0 (`WindTerm/src/LICENSE`). The SFTP/terminal app code is **not** published; only `Pty/`, `Protocols/Telnet`, `Utility/`, `Widgets/`, a vendored `libssh`, and a benchmark script | README/benchmarks only |
| Termix-SSH/Termix | Apache-2.0 | Reference; ideas |
| warp-tech/russh (+ `pageant` crate) | Apache-2.0 | **Dependency** |
| AspectUnk/russh-sftp | Apache-2.0 | **Dependency** |

Two of the "closest match" projects (Netcatty, muon) are GPL, so their *code* is off-limits. Their designs are
summarized below in our own words.

---

## Q1. Sharing one SSH connection between the shell channel and SFTP

All of them use the same SSH-protocol mechanism: one authenticated transport, several
`session` channels, one with `pty-req`+`shell`, another with `subsystem sftp`.
The differences are in lifecycle management.

| Project | How | Where |
|---|---|---|
| electerm | The SFTP session is given the `terminalId`, looks the terminal up in a global registry and calls `conn.sftp()` on the terminal's `ssh2` `Client`. If the SFTP subsystem fails, it falls back to an SCP-over-exec filesystem (`ssh2-scp`'s `SshFs`) bound onto the same object. Transfers may open their own extra SFTP channel on the same conn. | `electerm/src/app/server/session-sftp.js:55-64` (reuse), `:42-52` (`initSshFsFallback`), `transfer.js:76` |
| tabby | `SSHSession` owns a `russh` (`AuthenticatedSSHClient`) handle. `openSFTP()` lazily opens a session channel and activates the SFTP subsystem **once**, then caches it; every SFTP panel shares that one channel. The SFTP panel opens in the shell's reported cwd. | `tabby/tabby-ssh/src/session/ssh.ts:373-381`, `components/sshTab.component.ts:232` |
| Netcatty (GPL) | Connection objects are ref-counted ("connRef"). A new tab can ask to *reuse* a source session's connection. Channel opens are serialized through a per-connection promise queue. If reuse fails, it falls back to a fresh connection and tells the UI. Uploads prefer an **isolated** SFTP channel so interactive typing isn't starved by bulk writes. | `Netcatty/electron/bridges/sshBridge/startSession.cjs:1276-1406`, `transferLimits.cjs` header comments |
| Termix | A connection pool keyed by host: up to 3 connections per host and up to **4 channels per connection**. The cap is there because sshd's default `MaxSessions` is 10, and one caller can take exec + sftp. Idle connections are reaped after 10 min. | `Termix/src/backend/hosts/ssh-connection-pool.ts:1-60` |
| muon (GPL) | One `SSHHandler` (sshj) per session window. The file system, terminal, and every exec tool (log viewer, process list, disk usage) open short-lived session channels on it, guarded by a `synchronized` block. | `muon-ssh/.../ssh/RemoteSessionInstance.java` |

**Take for us:**
- A Rust `Connection` actor owns the `russh::client::Handle`. Tabs hold `Arc`-counted leases, and channels open through it.
- SFTP is opened lazily and cached (Tabby). Bulk transfers get their own extra SFTP channel (Netcatty), up to a per-connection channel budget well under `MaxSessions` (Termix: 4 is a sane default; make it configurable).
- If reuse fails because the server refuses more channels, ask before opening a second login. Never silently re-authenticate, because it may trigger MFA.
- SFTP-subsystem failure → SCP fallback on the same connection (electerm's pattern).

## Q2. Tracking the terminal's working directory

| Project | Mechanism | Where |
|---|---|---|
| tabby | Parses **OSC 1337 `CurrentDir=`** (iTerm2) in a byte-level OSC middleware. No probing; if the shell doesn't emit it, there's no cwd. | `tabby/tabby-terminal/src/middleware/oscProcessing.ts:17,245`, `session.ts:36` |
| electerm | **Shell integration (VS Code's OSC 633)**: on connect it *types* a one-line bash/zsh/fish/PowerShell hook into the shell, which then emits `633;P;Cwd=…` plus prompt/command markers. | `electerm/src/client/components/terminal/shell.js`, `command-tracker-addon.js:1-30` |
| Netcatty (GPL) | Layered: (1) **OSC 7** from the shell. It offers to append an OSC 7 hook to `~/.bashrc`/`.zshrc`/`config.fish`, with a special path for `su`/`sudo su` where the exec channel runs as the wrong user. (2) A **post-command probe** over an exec channel reading the live shell's cwd from `/proc`, raced against a timeout. (3) The last known cwd. (4) Home. Probing is disabled for network devices. | `Netcatty/components/terminal/osc7Setup.ts`, `components/terminal/sftpCwd.ts`, `application/state/inheritedCwd.ts:16-63` |
| muon (GPL) | Doesn't track the shell's cwd. Goes the other way: "open terminal here" sends `cd '<path>'` into a new shell. | `muon-ssh/.../files/` menu handlers |
| Termix | No OSC cwd parsing found (`grep` for OSC 7/633 returned nothing in `src/`). | – |

**Take for us (resolution order):**
1. Passive escape-sequence parsing in the Rust read loop: **OSC 7** (`file://host/path`), **OSC 633;P;Cwd=**, **OSC 1337;CurrentDir=**. This is zero-cost and works with any shell that already emits them.
2. Exec-channel probe, **Linux hosts only** and never on "network device" sessions: find the PTY shell's PID (match our channel's `$SSH_TTY`) and `readlink /proc/<pid>/cwd`.
3. Last known cwd for the session, then `realpath .` via SFTP (home).
4. Optional, opt-in **per session** "install cwd reporting": send a hidden OSC 7 `PROMPT_COMMAND` one-liner to the current shell (electerm style). Never edit rc files without an explicit button and a preview (Netcatty edits rc files; we make it opt-in).
- "Follow terminal" = subscribe the SFTP pane to the cwd stream from step 1 (and step 2 on prompt return).

## Q3. Transfer-queue models

| Project | Concurrency | Pipelining | Resume | Conflicts | Where |
|---|---|---|---|---|---|
| electerm | Global cap `maxTransport` on concurrent file jobs. Overflow waits in the queue store. | ssh2 `fastGet`/`fastPut` | pause/resume of an active stream | Dialog with Overwrite/Merge (dir) / Rename / Skip, plus "…All" variants applied to the whole batch | `electerm/src/client/components/file-transfer/transports-action-store.jsx:72-106`, `conflict-resolve.jsx:58-204` |
| Netcatty (GPL) | Renderer worker pool for folder fan-out (setting) + host scheduler + per-session channel caps | **32 KiB requests × 64 outstanding** (~2 MiB in flight) for both directions. They tried bigger requests and some servers **corrupted/truncated** files. Per-server quirk table: `TERM-SSHD` gateways forced to 1 outstanding request. | Checkpointed. Falls through several "pipelined strategies". | – | `Netcatty/electron/bridges/transferLimits.cjs:1-40`, `transferBridge.cjs:2116,2603-2732` |
| tabby | One file at a time per panel | sequential `read()`/`writeAll()` loop. No explicit pipelining, though russh-sftp now pipelines internally. | – | – | `tabby/tabby-ssh/src/session/sftp.ts:140-185` |
| muon (GPL) | Background transfer panel, one worker thread per job | sshj streams | – | enum `OVERWRITE / AUTORENAME / SKIP / PROMPT / CANCEL` | `muon-ssh/.../util/enums/ConflictAction.java`, `files/transfer/` |
| WindTerm | README claims SFTP congestion control. The source isn't published. | – | – | – | `WindTerm/README.md:61` |

**Take for us:**
- Two-level design: a **job** (user action, e.g. "upload these 3 folders") expands into **file tasks** *before* starting (accurate totals), and a scheduler runs N file tasks (default 3) globally plus a per-connection cap.
- Per file: russh-sftp 4.0 already supports `max_concurrent_reads` / `max_concurrent_writes` with an ack queue (`russh-sftp/src/client/fs/file.rs:121-192,374`). Default 32 KiB × 64 outstanding, tunable per session, plus a **compatibility mode** (1 outstanding) for broken servers.
- WinSCP-style `.filepart` + rename, resume = stat the partial file and seek. Persist the queue to disk (JSON lines) so it survives a restart.
- Conflict policy is a per-job value (`Ask | Overwrite | OverwriteIfNewer | Resume | Rename | Skip`). The first "apply to all" answer sets it for the rest of the job. Directories get a "Merge" option (electerm).
- Use a separate SFTP channel for bulk transfers so directory browsing and the shell stay responsive.

## Q4. Credential storage (and criticism)

| Project | Storage | Notes / criticism |
|---|---|---|
| electerm | Electron `safeStorage` (DPAPI / Keychain / libsecret), prefixed `v2:safe:`. Older data used **AES-192-CBC with a static zero IV and fixed salt** (`electerm/src/app/lib/enc.js` "Legacy constants"), still decrypted for compatibility. | The legacy scheme was effectively obfuscation. On Linux without a keyring, `safeStorage` falls back to a hard-coded key ("falls back to an internal key", `safe-storage.js` header). |
| tabby | OS keychain via `keytar`. Optional **vault** encrypted with AES-256-CBC + PBKDF2 under a master passphrase. | `tabby/tabby-ssh/src/services/passwordStorage.service.ts:1-45`, `tabby-core/src/services/vault.service.ts:16-76`. CBC without a MAC, and `keytar` is archived/unmaintained. |
| Netcatty (GPL) | Electron `safeStorage`, plus a special Linux password-store handler for when Secret Service is missing | `Netcatty/electron/linuxPasswordStore.cjs`, `bridges/credentialBridge.cjs` |
| muon (GPL) | Java PKCS12 keystore (`passwords.pfx`, PBEWithHmacSHA256AndAES_256). **Master password is off by default** (`Settings.java:29`), so the store is unlocked with an empty/default password. | Effectively plaintext-equivalent by default. This is the classic criticism of Snowflake/Muon. |
| Termix | Server-side DB, per-field AES-256-GCM (`backend/utils/field-crypto.ts`) with per-user keys. Admins can disable secret saving. | Web/server model; keys live on the server. |

**Take for us:** use the Rust `keyring` crate (Windows Credential Manager / macOS Keychain / Secret Service).
- **If no keyring is available, don't fall back to a hard-coded key** (electerm's Linux fallback). Instead, require the master password (Argon2id → XChaCha20-Poly1305) or don't save.
- Config JSON stores only `secret_ref` IDs. Add a test that saves a session and greps the config dir for the secret.
- Secrets in memory use `zeroize`/`secrecy` types. Log redaction runs at the `tracing` layer.

## Q5. Gaps vs SecureCRT + SecureFX (what this app fills)

Rough feature scan (`grep` counts across non-test sources; spot-checked manually). `?` = not verifiable from this clone (Termix's file-manager UI is not in the cloned tree).

| Capability | electerm | tabby | Netcatty | Termix | muon |
|---|---|---|---|---|---|
| Native-feeling, small binary | ✗ Electron | ✗ Electron | ✗ Electron | ✗ web/Electron | ✗ Java/Swing |
| WinSCP-style Commander dual-pane | partial | ✗ (side panel) | ✓ | ? | ✓ |
| Directory **synchronize/compare** (preview → apply) | ✗ | ✗ | ✗ not found | ✗ | ✗ not found |
| `.filepart` resume + conflict dialog with "if newer" | partial | ✗ | partial | ✗ | partial |
| Edit remote file → auto-upload | ✓ (`app/lib/watch-file.js`) | ✗ | ✓ (`fileWatcherBridge.cjs`) | ? | ? |
| SCP fallback when no SFTP subsystem | ✓ (ssh2-scp) | ✗ | partial | ✗ | ✗ |
| Shell cwd → SFTP pane, linked by hotkey | ✓ | ✓ (OSC 1337 only) | ✓ | ✗ | ✗ (one-way) |
| Importers: PuTTY / WinSCP / FileZilla / SecureCRT / ssh_config | ssh_config, partial | ssh_config + static file only (`tabby-electron/src/sshImporters.ts`) | PuTTY, MobaXterm, SecureCRT, CSV | – | PuTTY, WinSCP |
| Button bar, send-to-all, keyword highlighting | partial | partial | ✓ broadcast | ✗ | ✗ |
| Per-session legacy algorithms with warning | ✓ | ✓ (`tabby-ssh/src/algorithms.ts`) | ✓ | ✓ | partial |
| Network-appliance key mapping (BS/DEL, answerback) | partial | partial | partial | ✗ | ✗ |

The main gaps, and what this app adds:
1. **Lean native app** (Tauri, ~10–20 MB, low RAM) instead of a 150 MB+ Electron/Java app.
2. **WinSCP "Synchronize"** with preview/diff, mirror and update-only modes. No candidate has it.
3. **Full migration path:** all five importers, including **FileZilla** and **WinSCP**. Most candidates support one or two.
4. **SecureCRT-grade terminal ergonomics for network gear:** per-session backspace/delete mapping, answerback, button bar, regex highlighting, send-to-all.
5. **Robust transfer engine:** resume via `.filepart`, a full conflict matrix, a persistent queue, and a throughput target vs OpenSSH.
6. **No-telemetry, no-account, keychain-only secrets with no weak fallback.**

## Library check for the Phase 1 gate (russh 0.66.1 / russh-sftp 4.0.0)

These are static findings from the source; Phase 1 must prove them at runtime.

| Requirement | Finding |
|---|---|
| Shell + SFTP on one connection | ✓ `client::Handle::channel_open_session()` can be called repeatedly (`russh/russh/src/client/mod.rs:870`); Tabby already does exactly this with russh. |
| Password, public key, keyboard-interactive | ✓ (`russh/src/auth.rs`) |
| Windows OpenSSH agent | ✓ `AgentClient::connect_named_pipe` (`russh/src/keys/agent/client.rs:102-106`) |
| Pageant | ✓ separate `pageant` crate, both named-pipe and WM_COPYDATA transports (`russh/pageant/src/`) |
| `diffie-hellman-group14-sha1` | ✓ `DH_G14_SHA1` (`russh/src/kex/mod.rs:306`), feature `kex-dh` |
| `aes128-cbc` | ✓ feature `cipher-aes-cbc` (`russh/src/cipher/mod.rs:101`) |
| `ssh-rsa` (SHA-1) host key / user key | ✓ feature `hash-sha1`, `key-rsa` |
| PuTTY `.ppk` v2/v3 | ✓ **Correction (Phase 1):** `russh::keys::decode_secret_key` detects `PuTTY-User-Key-File-` and calls `ssh_key::PrivateKey::from_ppk` (`russh/src/keys/format/mod.rs:51-54`, feature `key-encryption`). Verified with plain and encrypted v2/v3 fixtures. The first draft of this doc wrongly said it was missing. |
| Pipelined SFTP | ✓ `max_concurrent_reads/writes` in russh-sftp `File` |
| SCP | ✗ no crate needed. SCP is a simple protocol over `exec "scp -t/-f"`, which we implement ourselves. |

**Conclusion:** russh passed the gate in Phase 1 (see `docs/decisions.md` D1). The remaining risks are runtime interop with real old appliances and Pageant on real Windows.
