# Decisions

## D18 – SCP fallback (Phase 6)

- Switch to SCP on an explicit SFTP subsystem rejection. A stalled or broken SFTP channel still reports its own error. SCP uses separate exec channels on the same authenticated connection.
- File browsing uses remote shell utilities. Names and metadata travel in NUL-delimited records. The legacy SCP protocol cannot transfer names containing line breaks.
- SCP upload progress advances after the server acknowledges a segment and the segment is committed to the destination's partial file. SCP downloads keep the local partial file and read past its saved prefix on resume. SFTP still uses its pipelined copy engine.

## D1 – Backend: Tauri 2 + Rust + russh 0.66 / russh-sftp 4.0 (Phase 1, 2026-12-06)

**Decision:** keep the default stack. No switch to Electron.

**Evidence** (`crates/core/tests/spike.rs`, Docker server in `tests/docker/`):

| Gate item | Result | Test |
|---|---|---|
| PTY shell + SFTP on the **same** connection | Pass. The shell and an exec channel report the same `$SSH_CONNECTION` (same TCP source port); a file written over SFTP is read back in the still-open shell; a second SFTP channel coexists. | `shell_and_sftp_share_one_connection` |
| Password | Pass (wrong password → `AuthFailed`) | `password_auth_and_wrong_password` |
| Public key: OpenSSH ed25519/RSA/ECDSA, PEM RSA, encrypted OpenSSH, **PuTTY .ppk v2 + v3, plain and encrypted** | Pass | `private_key_formats`, `encrypted_key_asks_prompter` |
| Agent: `SSH_AUTH_SOCK` | Pass (Docker server and in-process server) | `agent_auth_unix_socket`, `agent_inproc::unix_ssh_agent` |
| Agent: Windows OpenSSH agent, Pageant | Pass on GitHub `windows-latest` (CI run 47644768680): real Windows OpenSSH agent service and PuTTY Pageant, logging in to an in-process russh server | `agent_inproc::{windows_openssh_agent, pageant}` |
| Keyboard-interactive, incl. 2-prompt MFA (PAM password + TOTP) | Pass | `keyboard_interactive_*`, `mfa_two_prompts_password_and_totp` |
| Legacy-only server (`diffie-hellman-group14-sha1`, `ssh-rsa`, `aes128-cbc`, `hmac-sha1`) | Pass with the opt-in Legacy profile (password + RSA key, shell + SFTP). The Modern profile is refused by that server (no silent downgrade). Confirmed in the server's own log. | `legacy_only_server` |
| No SFTP subsystem | Reported as `Error::NoSftp`, and the connection stays usable (basis for the SCP fallback in Phase 6) | `server_without_sftp_reports_no_sftp` |
| Host key rejection | `Error::HostKeyRejected`, and the connection is not established | `host_key_rejection_blocks_connection` |

**Notes / consequences**
- `.ppk` support comes from `ssh-key` via `russh::keys::decode_secret_key`. The Phase 0 research said otherwise; that was corrected. No custom PPK parser is needed.
- russh's *default* host-key list already accepts `ssh-rsa` (SHA-1) host keys. The Legacy profile adds SHA-1 KEX, CBC ciphers (incl. 3DES) and `hmac-sha1`, appended *after* the modern ones.
- Crypto backend: russh default `aws-lc-rs`. It builds on Linux and Windows-gnu here; MSVC/macOS builds are confirmed by CI. Fallback if it causes trouble: `ring` feature.
- Keyboard-interactive auto-answers a single non-echo "Password" prompt with the saved password, once. Anything else goes to the user.

## D2 – Test infrastructure

- One Ubuntu 24.04 container runs three sshd instances: 2221 modern (password/keys/kbd-int/MFA), 2222 legacy-only, 2223 no-SFTP. The users and the TOTP secret are fixed **test-only** values.
- Integration tests skip when the server is down; `SSHX_REQUIRE_IT=1` (CI) makes that a failure.
- Windows agent tests use an in-process russh server because hosted Windows runners can't run the Linux container.
- Local builds behind a TLS-intercepting proxy: put the CA in `tests/docker/ca/extra.crt` (git-ignored) and build with `--network host` and proxy build args. CI needs none of this.

## D3 – Secrets and host keys (Phase 2)

- Secrets use the `keyring` crate (Windows Credential Manager, macOS Keychain, Secret Service on Linux) under service `sshx`, key `session:<id>:password|key-passphrase`. A password is saved only after the login it was typed for succeeds.
- **No file fallback.** If the keychain is unavailable (e.g. Linux without a Secret Service), the app says so and asks for the password each time. The optional master password encrypts session settings and does not change where SSH credentials are stored.
- Host keys go to the app's own `known_hosts` (OpenSSH format, in the app data dir). `~/.ssh/known_hosts` is read so keys you already trust are recognized, but it is never written.
- **Review:** a changed host key has no "accept the new key" button, only Close. The user has to delete the line named in the dialog. This is the strictest reading of "loud red block"; a guarded "Replace key…" (type the host name to confirm) could be added if you want it.

## D4 – Authentication order and prompts (Phase 2)

- Order per session: agent → key file → keyboard-interactive → password. An unreachable agent is skipped (logged at info) unless it is the only method.
- A keyboard-interactive round with a single hidden "Password" prompt is answered with the saved password once; otherwise, when password auth is enabled, it is shown as the normal password dialog so it can be saved. Any other prompts (MFA codes etc.) use the generic dialog and are never saved.

## D5 – Negotiated algorithms in the status bar (Phase 2)

- russh 0.66.1 doesn't expose the negotiated algorithms (`Handler::kex_done` takes a type from a private module). Instead of forking russh, `KexinitTap` wraps the TCP stream, reads the server's cleartext KEXINIT, and `negotiate()` applies the RFC 4253 rule (client's first choice the server supports) to our own preference list. Covered by unit tests and an integration test against the modern and legacy-only servers. If russh exposes this later, switch to it.

## D6 – Frontend and tests (Phase 2)

- Terminal output crosses IPC as base64 over a per-tab `tauri::ipc::Channel` (ordered, no global event fan-out). Prompts (host key, password, MFA) are global events answered by id; only one is shown at a time and its tab is brought to front.
- `src/api/mock.ts` is an in-browser backend so the UI can be developed and screenshotted with `npm run dev` without Rust.
- Desktop E2E uses tauri-driver + WebKitWebDriver, which exist only on Linux. Windows (Edge WebDriver) could be added later; macOS has no WebDriver for WKWebView. Windows is covered by CI builds plus the manual checklist.

## D7 – One connection, many tabs (Phase 3)

- A connection is shared by every tab opened on it (terminal, file browser, "Terminal here", Ctrl+Alt+S). The app counts leases; the last tab to close disconnects. **Reconnect** in a tab always logs in again rather than reusing a connection that may be gone.
- Browsing uses one long-lived SFTP channel per connection (`RawSftpSession`, because its directory listing carries the `ls -l` line, the only source of owner and group *names*). Each transfer opens its own SFTP channel, so a big copy doesn't block browsing.
- A second "Open file browser" for a saved session reuses that session's live connection if one exists.

## D8 – Following the shell's folder (Phase 3)

- Shells that report their folder (OSC 7, VS Code's OSC 633 `Cwd=`, iTerm2's OSC 1337 `CurrentDir=`) are used directly.
- Otherwise a probe runs on a separate exec channel: the terminal's shell is started with `LC_SSHX_TAB=<tab id>` in its environment, and the probe finds the newest process with that tag in `/proc/*/environ` and reads its `cwd`. No command is typed into the user's shell.
- **Limits, for review:** the probe needs Linux `/proc` and an sshd that accepts `LC_*` variables (`AcceptEnv LANG LC_*`, the Debian/Ubuntu/RHEL default). On other servers Ctrl+Alt+S opens the browser in the last folder the shell reported, or in the home folder. With "Follow terminal" on, the probe runs once after each Enter, when output has been quiet for 300 ms.
- Ctrl+Alt+S is ignored while AltGr is held, because on Windows AltGr is Ctrl+Alt and AltGr+S types a letter on some keyboard layouts (e.g. Polish ś).

## D9 – Drag and drop (Phase 3)

- To receive files dragged in from Explorer/Finder, Tauri's native drop handler stays on. On Windows that handler disables HTML5 drag and drop inside the webview, so every in-app drag (session tree, tabs, file rows) is done with pointer events (`src/lib/drag.ts`).
- **Drag *out* to Explorer is not done.** The plan was `tauri-plugin-drag` (MIT/Apache). Its current release depends on gtk 0.18 while Tauri 2.13 uses gtk 0.19, so adding it forces Cargo to an older Tauri that doesn't build. Options: (a) wait for an upstream release; (b) write a small Windows-only OLE drag source ourselves (a native drag that hands Explorer the files after downloading them to a temp folder), about a day of work; (c) keep "Download to…" only. **Decided (option c):** "Download to…" and dragging into the "This computer" pane cover it; no native drag-out in v1.

## D10 – Transfers before the Phase 4 queue (Phase 3)

- Phase 3 has a deliberately small transfer engine: plan (expand folders, count bytes, find existing files), then run one file at a time with 256 KiB chunks. The FileZilla-style queue (parallel, retry, resume, pause, speed limit, persistence) is Phase 4 and will replace the runner, not the plan.
- Existing files: the whole transfer asks once (Overwrite / Skip existing / Cancel). Per-file choices, "newer only" and resume come with the queue.
- Delete on the local side deletes; it does not use the Recycle Bin / Trash. The confirmation says so. **Review:** moving to the Recycle Bin can be added (the `trash` crate is MIT) if you prefer.

## D11 – Copy engine (Phase 4)

- Requests per file: up to 64 in flight. Request size comes from the server's `limits@openssh.com` reply (OpenSSH says 255 KiB), else 32 KiB, the size every server must accept. **Compatibility mode** sends one request at a time for servers that misbehave with many in flight.
- Writes are acknowledged in order, so everything below the last acknowledged offset is on the server. A resumed upload starts there (the queue keeps it per file). With no record of it (e.g. an older partial file) it starts 8 MiB before the end of the `.filepart`, which is more than can be unacknowledged at once, so a hole can't survive. Downloads write sequentially and resume at the partial file's size.
- Partial files are named `<name>.filepart` next to the target and renamed over it when complete (`posix-rename@openssh.com` where available, otherwise remove + rename).
- The speed limit is one token bucket shared by all transfers. It starts empty, so a limited transfer never bursts above the limit at the start.
- **Benchmark caveat:** measured on loopback to the Docker server (no network latency), 1 GiB: sshx ≈ 370 MB/s up / 397 MB/s down vs OpenSSH 357 / 393. With 32 KiB requests it drops to ~72%, so the gain is from the request size. A real LAN adds latency, which pipelining is meant to hide; that is untested here. `bench/run.sh <MiB> <host> <port>` runs it against any server.
- The dropped-connection tests use a small TCP proxy inside the test that cuts the link at 20 MiB, instead of toxiproxy (one less service to run in CI).

## D12 – The queue (Phase 4)

- One item per file or folder, grouped by the drag/F5 that created them. A folder must be created before anything in it starts. Limits: 3 at once in total, 2 per server.
- Items belong to a **server** (session, host, port, user), not a tab. They run on any open connection to that server and hold it open while running. With no connection, items wait. **They do not connect on their own**: a saved queue continues once you open a session to that server. A waiting row says "Waiting for a connection to user@host" and has a **Connect** button (opens the saved session's file browser, or a quick connection). Auto-connecting was left out because it could raise password prompts nobody asked for.
- Conflicts are asked per file, when the file's turn comes (other files keep going). The answer can apply to the rest of the same transfer. Folders that already exist are merged, never asked about.
- Automatic retries only for network-type errors (timeouts, closed channel). Permission and disk errors fail right away so you see them.
- The UI gets a "changed" event and fetches a snapshot of the whole queue (at most ~5 a second), plus progress events 4 times a second. The list shows the first 500 rows. That is fine for thousands of files; a queue of 100k files would need paging (not done).
- Cancel deletes the partial file. Pause keeps it.

## D13 – Jump hosts, proxies and reconnect (Phase 5)

- A jump host is **another saved session**, not a free-text `ProxyJump` string, so every hop has its own login settings and keychain secrets. Each hop is its own SSH connection tunnelled through the previous one (`direct-tcpip`). Hops are not shared between tabs: two tabs through the same bastion log in to it twice. Closing the last tab on a route closes the whole chain.
- Every hop's host key is checked like a direct connection (prompt for unknown keys, red dialog for changed keys); a jump host's key is never trusted because the target's is.
- The proxy applies to the **first hop only** (later hops go through the SSH tunnel). The proxy resolves the host name (SOCKS5 with a domain name). HTTP proxies: Basic authentication only (no NTLM/Kerberos).
- "Lost" vs "closed": a connection counts as **dropped** only if it closed without an exit status, more than 2 s after the last Enter, and not because you closed the tab. So `exit`/`logout`, and network gear that drops the connection when you type `exit`, don't trigger a reconnect. **Review:** a command that kills the connection on purpose more than 2 s after Enter (e.g. `sleep 5; reboot`) will auto-reconnect, which is usually what you want after a reboot.
- To return to the shell's folder after a reconnect, the folder is probed (one short `exec` on the same connection, Linux `/proc` only) after each command when auto-reconnect is on, not only when a file browser follows the terminal. Servers without `/proc` simply reconnect into the home folder.
- No automatic retry for authentication errors, host key problems or proxy login failures.
- Windows drag-out of files from the app to Explorer stays a nice-to-have for Phase 7 (see D9).

## D14 – Tunnels (Phase 5)

- A tunnel belongs to a **connection**: it stops when the connection's last tab closes (a tunnel doesn't keep a connection open by itself). Forwards saved in a session restart whenever it connects, so they come back after an auto-reconnect; tunnels added ad hoc in the panel don't (tick "Save in the session" for that). **Review:** if you want tunnels that keep a connection open with no tab, that's a small change (a tunnel would hold a connection lease).
- Listening defaults to 127.0.0.1 (this computer only). Listening on 0.0.0.0 is allowed but you must type it.
- The SOCKS proxy for dynamic forwards accepts SOCKS5 without authentication, CONNECT only (no SOCKS4, no UDP). Host names are resolved by the server, as with `ssh -D`.
- Remote forwards need an explicit port (asking the server for "any port" works in SSH but you couldn't tell which one you got). Whether others can reach it depends on the server's `GatewayPorts`.
- A forwarded connection that fails (target refused) is counted and its reason shown; the tunnel keeps listening.

## D15 – Button bar, send to all, highlighting (Phase 5)

- Buttons and highlight rules are saved in `sessions.json` (global ones at the top level, session buttons in the session), so they travel with the sessions file. They are plain text: the dialog says not to put passwords in buttons.
- Send to all reaches **connected terminal tabs** only (not file browsers, not tabs still connecting). It is off at start and not remembered, so it can't surprise you after a restart.
- Highlighting uses xterm decorations: it never changes the received bytes, logs, or copy/paste. Each line is scanned once (when the cursor leaves it; the cursor line is rescanned on each write). Limits: the last 4000 coloured matches and 50 per line; a match that wraps onto the next line isn't coloured; changing the rules recolours the last 1000 lines. The alternate screen (vim, top, less) is not coloured.


## D16 – Permissions, bookmarks, compare and sync (Phase 5)

- chmod/chown **skips symbolic links** (SFTP `setstat` would change the link's target) and never follows them when recursing. With several items, a box that differs between them stays "mixed" and is left as it is on each item.
- Owner and group are sent to the server as **numbers** (SFTP has no names). Names are turned into numbers with `id -u` and `getent group` on the server (one `exec`); a number is used as is.
- Bookmarks are per side: this computer's are shared by all servers; a server's are kept for that `user@host:port`. They are stored in `sessions.json`.
- Compare/sync: files are "the same" when size and modification time match (±2 s, for FAT and servers that round), or by size only. No checksums (they'd mean reading every file on both sides). **Update** never deletes; **Mirror** deletes files that exist only on the destination, and shows each one in the preview first. Deletes run when you press Sync; copies go through the transfer queue (so they can be paused, retried, and survive a restart). Links and special files are skipped and counted.

## D17 – Editing remote files (Phase 5)

- **Monaco** is bundled with the app (no CDN, works offline) and loaded only when an editor tab opens. To keep the app small, the TypeScript, CSS and HTML language services and the LSP client are left out (vite.config.ts): those languages still get syntax colouring; JSON keeps validation. The frontend is 6.5 MB instead of 16 MB (about 1 MB of it gzip-compressed in the main Monaco chunk).
- The built-in editor opens UTF-8 text up to 5 MB. Binary files (NUL bytes) and other encodings are refused with a plain message and the option to use an external editor. A UTF-8 BOM is kept. Line endings are kept as they are.
- Saving writes the file **in place** (open with truncate), so its owner, group and permissions stay the same. Before saving, sshx checks the file's size and modification time against what it opened; if someone changed it on the server, you choose Overwrite or Reload. **Review:** in-place writes mean a dropped connection in the middle of a save can leave a short file (WinSCP's default is the same; writing a temporary file and renaming it would change the file's owner and break hard links).
- **Save with sudo**: when the server says "permission denied", the text goes to a new file in `/tmp` that only you can read (mode 600, created with "fail if it exists"), and sshx types ` sudo cp -- /tmp/sshx-edit-… /path; rm -f -- /tmp/sshx-edit-…` into a terminal on the same connection (the linked one, else any, else it opens one) and shows it. **You type the sudo password in the terminal**; sshx never sees or stores it. The leading space keeps the line out of most shells' history. `cp` onto the existing file keeps its owner and permissions. sshx watches for the staging file to disappear and then checks that the file changed.
- **External editor**: the file is downloaded to `<data folder>/edit/<id>/<name>` and opened with the system's default app, or a command you set (Editing tab → External editor…, `{file}` = the local copy). sshx checks the copy every second and uploads it once it has stopped changing for a second, with the same "changed on the server" check (then: Upload mine / Take the server's). Uploads continue until you press Stop, which deletes the local copy; copies left from an earlier run are deleted at start. Editor tabs and watched files keep their connection open, like a file browser tab.

> D18–D21 were written after Phases 6–7 were merged, from the code and tests, to record what was built.

## D18 – Session import and export (Phase 6)

- Sources: `~/.ssh/config`, PuTTY (registry or `.reg` export), WinSCP (registry or `WinSCP.ini`), FileZilla (`sitemanager.xml`), SecureCRT (exported XML/INI or its session folder), and sshx's own JSON. Folders are kept. The live Windows registry is read only on Windows; tests use `.reg` files.
- `~/.ssh/config`: only literal `Host` aliases become sessions. Pattern blocks (`*`, `?`, `!`), `Match` and `Include` are not followed and don't supply settings. `ProxyJump` becomes a jump route to other imported sessions; jump hosts a selected session needs are imported with it.
- Passwords: the preview shows only how many saved passwords were found. Passwords stay in the app process (never sent to the UI) and go into the OS keychain only if you tick the box. Readable: FileZilla (plain or base64) and WinSCP without a WinSCP master password. Not readable: WinSCP with a master password, SecureCRT (encrypted), PuTTY (doesn't store passwords); these are counted as "unavailable".
- Host keys are **not** imported from PuTTY/WinSCP: each imported server asks on first connect, as usual.
- Export writes sshx JSON with session settings and folders only, never keychain data. Import of that JSON gets new ids.

## D19 – SCP fallback (Phase 6)

- When the server refuses the SFTP subsystem, the file browser switches to SCP on the same connection and shows a banner. Detection is automatic; there is no setting.
- Listing, stat, mkdir, rename, delete, chmod/chown, symlinks and the editor work by running POSIX shell commands over `exec` (`LC_ALL=C`, `stat`, `ls`, `mktemp`, `dd`; names passed with NUL separators). Transfers use `scp -t`/`-f` through the same queue as SFTP. So SCP mode needs a POSIX shell and the usual tools on the server; network devices with a restricted shell may not work.
- Resume: uploads send segments to a staging folder next to the target and append them; downloads keep the local prefix. The sudo-save staging file is created with `umask 077` and no-clobber.
- **Review:** SCP mode is slower than SFTP (no pipelining) and every browse runs a remote command, which some servers log.

## D20 – Master password (Phase 7, not in the original spec)

- Optional. It encrypts `sessions.json` (session settings, folders, buttons, highlight rules, bookmarks) with XChaCha20-Poly1305 and a key from Argon2id (64 MiB, 3 passes). A fresh nonce is used for every save. SSH passwords and passphrases stay in the OS keychain as before, so they don't depend on the master password.
- The master password is never stored; you type it at each start. Not encrypted: `known_hosts`, `queue.json` (server names and paths of pending transfers), session logs, and UI preferences.
- **Review:** there is no recovery. If the master password is forgotten, the saved session settings are lost (the keychain entries remain but can't be matched up without the settings). The dialog says so and requires a tick to confirm before setting or changing it.

## D21 – Windows, panes and appearance (Phase 7)

- Split panes show two existing tabs side by side or stacked; they share the tabs' connections.
- Tear-off windows: the main window keeps owning the tab and its connection; the detached window shows it and sends input back. Closing the detached window returns the tab to the main window. An editor with unsaved changes can't be detached.
- Colour schemes: 15 built-in ones (values from each theme's MIT/permissive palette; `src/lib/builtinSchemes.ts`), or imported from iTerm2 (`.itermcolors`) and Windows Terminal (JSON) and stored in the UI's local preferences, not in `sessions.json`.
- "Run in terminal" for remote executable files asks for confirmation before typing the command.
- Installers are built by CI on version tags (MSI and portable EXE, DMG for Intel and Apple Silicon, AppImage and DEB) with SHA-256 checksums. **They are not code-signed**: Windows SmartScreen warns, and macOS blocks the first start until you right-click → Open. Signing needs an Apple Developer account and a Windows code-signing certificate. **Owner's decision (2026-12-07): not needed for now (personal use); a nice-to-have for later.**

## D22 – Auto-update (v1.1)

- Tauri's updater plugin. The app fetches `latest.json` from the latest GitHub Release (`releases/latest/download/latest.json`): a plain GET with no ID or user data, at startup (5 s in, silent on errors) unless the user turns it off in the Updates dialog, and from Menu → Check for updates.
- Every package is signed in CI with a minisign key that is **separate from OS code signing** and free: the private key is the `TAURI_SIGNING_PRIVATE_KEY` repository secret, the public key is built into the app (`plugins.updater.pubkey` in `src-tauri/tauri.conf.json`). The app installs only packages whose signature matches. Without the secret, CI still builds unsigned packages and the release gets no `latest.json`.
- The Release workflow writes `latest.json` from the `.sig` files (`.github/scripts/update-manifest.py`). macOS updates use `sshx_<version>_<arch>.app.tar.gz` (both architectures' archives are otherwise named `sshx.app.tar.gz`).
- Install: MSI (the installer closes and reopens sshx), macOS app bundle, AppImage (replaced in place), DEB (`pkexec dpkg -i`, asks for the admin password). The **portable .exe** can't update itself (installing the MSI would make a second copy): it shows the new version and opens the download page.
- The user is told how many open connections a restart will close. "Skip this version" hides the banner for that version only.
- **Review:** the check is on by default. It reveals your IP address and that you use sshx to GitHub, like opening the releases page would; nothing else is sent. Lose the private key and existing installs can't auto-update any more (you'd ship a new key and everyone reinstalls once), so keep a backup of it.
- v1.0.0 has no updater: moving to the first release with it is a manual install, once.

## D23 – Terminal defaults (v1.1)

- Appearance holds defaults for font, size, cursor, scrollback, bell and mouse behaviour (UI preferences, not `sessions.json`). New sessions and Quick connect copy them; saved sessions keep their own values, since a router session may deliberately differ. "Apply to all saved sessions" overwrites those fields in every session after an inline confirmation; backspace and answerback (device-specific) are never touched.
- **Review:** this is copy-on-create, not live inheritance: changing a default later doesn't change existing sessions unless you apply it.
