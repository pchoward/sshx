# Changelog

## Unreleased
- Appearance: 15 built-in terminal colour schemes (Campbell, Catppuccin Latte/Mocha, Dracula, Gruvbox Dark/Light, Nord, One Half Dark/Light, Solarized Dark/Light, Tango Dark/Light, Tokyo Night, Ubuntu) with a live preview; picking one recolours open terminals at once. Import from iTerm2/Windows Terminal stays.
- Appearance: terminal defaults (font, size, cursor, scrollback, bell, mouse) used by new sessions and Quick connect, with an option to apply them to all saved sessions.
- Auto-update: sshx checks GitHub Releases at startup (can be turned off) and from Menu → Check for updates. Updates are signed with sshx's own update key and verified before installing, then sshx restarts. Works for the MSI, the DMG app, the AppImage and the DEB; the portable .exe links to the download page instead.
- The master password dialog now warns that a forgotten master password can't be recovered, and requires you to confirm that before encrypting or changing it.

## v1.0.0 release candidate · Phase 7

- Added an Appearance dialog with system, light, and dark themes, plus terminal color scheme import from iTerm2 and Windows Terminal.
- Added resizable side-by-side and stacked panes for existing terminal, browser, and editor tabs.
- Added tear-off windows for live tabs. A detached terminal keeps its existing SSH connection and brings its recent scrollback into the new window.
- Added CI builds for Windows MSI and portable EXE, macOS DMG, and Linux AppImage and DEB, with package checks and SHA-256 files. Added a README with desktop screenshots.
- Updated Monaco’s HTML sanitizer dependency to a patched release.
- Added optional master-password protection for saved sessions using Argon2id and XChaCha20-Poly1305. SSH credentials remain in the OS keychain.
- Added an app menu, current-directory status, and a confirmed Run in terminal action for remote executable files.
- Fixed a Clippy warning in the WinSCP saved-password decoder. No behavior change.

## Phase 6 – Session import and SCP fallback

- Added the core OpenSSH config importer for literal host aliases, including identity paths and saved-session jump chains. Fixture tests cover parsing, route resolution, and invalid jump routes.
- Added core PuTTY and WinSCP importers for Windows registry exports and live registry entries, plus WinSCP INI backups with nested folders.
- Added core FileZilla and SecureCRT parsers, plus portable sshx session JSON with remapped IDs and jump routes.
- Added session-tree Import and Export controls. Imports preview selectable sessions, preserve folders, include required jump hosts, and offer explicit keychain consent for supported saved passwords.
- Added automatic SCP fallback when the server rejects the SFTP subsystem. The file browser shows a banner and uses the shared transfer queue for upload and download on the existing SSH connection.
- Added keychain opt-in for WinSCP saved passwords that can be read from registry or INI records. Passwords protected by a source application are reported as unavailable when the importer cannot read them.

## Phase 5 – Power features (2026-12-06)
### Connections
- **Jump hosts (ProxyJump):** a session can reach its server through another saved session, which can itself use a jump host (chains up to 8; loops are refused). Every hop checks its own host key and logs in with its own saved settings and keychain secrets. The status bar shows the route (e.g. "via bastion").
- **SOCKS5 and HTTP CONNECT proxies** with optional user name and password (the password is kept in the keychain). The proxy is used for the first hop.
- **Auto-reconnect** when a connection drops (not after `exit`): retries after 2, 4, 8, 16, then every 30 s, up to 10 times, with a countdown and Reconnect now / Stop / Close tab. It stops at once on errors another try can't fix (wrong password, changed host key). The terminal returns to the shell's last folder and the file browser to its last folder. On by default; per session in the session editor.
### Tunnels
- **Port forwarding**: local (`-L`), remote (`-R`) and dynamic (`-D`, a SOCKS5 proxy on this computer). A **Tunnels** tab in the bottom dock lists running tunnels with open/total connections and traffic, plus Stop, "Copy address" for SOCKS, and **Add tunnel…** for any open connection.
- Forwards can be saved in a session (session editor → Port forwarding, or "Save in the session" in Add tunnel) and start each time it connects, including after an auto-reconnect. Saved forwards that aren't running can be started from the panel.
- Plain-language errors: port already in use, ports below 1024, the server refusing to listen, the target refusing connections (counted per tunnel; the tunnel keeps running).
- Tests: integration tests for all three kinds against the test server (banner through a local forward, SOCKS5 through a dynamic forward, a remote forward back to an echo server on this computer, port-in-use and refused targets), Vitest for the forward checks, and an E2E test (saved forward starts on connect and carries traffic, port-in-use error, Stop closes the port).

### Terminal
- **Button bar** (toolbar toggle) above the terminal: buttons that type text, for all sessions or only one session (dashed). Line breaks are sent as Enter; optional Enter at the end. Right-click a button to edit, move or delete it.
- **Send to all**: a toolbar toggle sends typing, pastes and buttons to every connected terminal, with a red banner on each terminal while it's on.
- **Highlighting**: regular-expression rules colour matching text in all terminals (display only). Defaults colour errors red and warnings amber; success words and IP addresses are ready to switch on. A dialog edits the rules with a live preview. Full-screen programs (vim, top) are left alone.
- Tests: Vitest for matching, overlaps and bad patterns and for button text, and an E2E test (a button clicked with send-to-all runs in both terminals).

### Files
- **Permissions dialog** (file browser → Permissions…): read/write/execute for owner, group and others, set-user-ID / set-group-ID / sticky, octal field, owner and group by name or number. With several items, boxes that differ stay "mixed" and are left as they are on each item. **Recursive** for folders: files and folders, files only, or folders only. Symbolic links are skipped. Failures are listed per file.
- **Bookmarks**: ☆ in the path bar (or Ctrl+D) bookmarks the folder; the ★ menu lists the bookmarks of that side (this computer, or that user@server). Stored in sessions.json.
- **Compare and sync** (Compare… in the Commander layout): compares this computer's folder with the server's in either direction. **Update** copies new and newer files; **Mirror** also deletes files that are only on the destination. Files count as the same by size and modification time (±2 s) or by size only. A preview lists every difference with sizes, dates and the reason, each with a checkbox; nothing changes until you press Sync. Deletes run first, copies go through the transfer queue.
- **Edit remote files** (file browser → Edit, or F4): a built-in editor (Monaco: syntax colouring for ~80 languages, find/replace, multi-cursor) in its own tab. Ctrl+S saves over SFTP, keeping the file's owner and permissions. If the file changed on the server since you opened it, you choose Overwrite or Reload. Unsaved tabs show a dot and ask before closing. Binary files, non-UTF-8 text and files over 5 MB are refused with an explanation.
- **Save with sudo**: when you may not write the file, "Save with sudo…" puts your text in a private temporary file and types the `sudo cp` command into a terminal on the same connection; you enter your sudo password there. The editor confirms when the file has changed.
- **External editor**: "Edit in external editor" (or the button in the editor) opens a local copy in your default app or a command you choose; each time you save there, sshx uploads it. The **Editing** tab in the bottom panel lists these files with their upload count, conflicts (Upload mine / Take the server's) and Stop.
- Tests: core unit tests for mode changes, the compare rules and text decoding, integration tests (recursive chmod/chgrp on the test server, comparing real trees with links skipped), read/write in place and the private staging file; app unit tests for the sudo command line and external editor commands; Vitest for the permission bits and editor tabs; E2E tests (compare → sync → compare again finds nothing; chmod 600; bookmark and jump back; edit and save, conflict after a server change, sudo save of a root-owned file with the password typed in the terminal, external editor upload).

### Tests (connections)
- Proxy protocol unit tests, integration tests (two-hop jump chain with per-hop host key checks and SFTP through it, unreachable jump target, SOCKS5 and HTTP proxies with passwords against microsocks and tinyproxy in the test container), reconnect store tests, and E2E tests for reconnect after a killed connection and for a jump host session.

## Phase 4 – Transfer queue (2026-12-06)
- One transfer queue for the whole app, docked at the bottom like FileZilla: **Queued | Failed | Successful | Log**. One row per file with progress, speed and time left; a summary line with files and bytes left, total speed and ETA.
- Runs 3 transfers at once by default, at most 2 per server (both settable). Each running file has its own SFTP channel; idle channels are reused for the next file on the same connection.
- Pause / Resume / Cancel per file and for everything; Retry and Retry all for failed files; Clear successful. Cancel deletes the partial file.
- Network errors are retried automatically (2 times by default) and the item waits while its server is not connected ("Waiting for a connection", with a Connect button), then continues when you connect again. The queue is saved (`queue.json` in the data folder, no secrets) and survives a restart; files that were running continue from their partial file.
- Files are written as `name.filepart` and renamed when complete, so an interrupted copy never leaves a short file under the real name. Resuming continues from the bytes the server confirmed.
- Per-file "File already exists" dialog showing both sizes and dates, with **Overwrite / Overwrite if newer / Resume / Rename (`name (1).ext`) / Skip** and "Do this for all files in this transfer"; "Later" leaves it waiting while other files go on.
- Settings: transfers at once, per server, speed limit (shared by all transfers), automatic retries, keep modification times (on by default), copy permissions, compatibility mode (one request at a time).
- Faster copy engine: up to 64 pipelined requests per file, request size from the server's `limits@openssh.com` (up to 255 KiB, 32 KiB otherwise). On loopback with a 1 GiB file it matches OpenSSH `sftp` (≈100% up and down; spec target ≥ 80%). `bench/run.sh` repeats the measurement.
- Closing a tab no longer stops its transfers: a running transfer keeps the connection open until it finishes.
- Tests: core copy tests (round trip with mtime/permissions, compatibility mode and Resume of a foreign partial file, resume after a dropped connection both ways via an in-test TCP proxy that cuts the link, resume from acknowledged bytes, speed limit with progress during the limit), 6 queue model unit tests, 3 Vitest for the queue views, and a desktop E2E test (speed limit, pause, `.filepart` on the server, resume, Rename on conflict).

## Phase 3 – SFTP browser (2026-12-06)
- File browser tabs on the same SSH connection as the terminal (no second login). A connection stays open while any tab uses it.
- Commander layout (this computer | server) and Explorer layout (server only, with Upload… and Download to…). The choice is remembered.
- File panes: path bar with clickable breadcrumbs (click or Ctrl+L to type a path), back / forward / up / home, places (home, drives), filter with `*` and `?`, hidden files toggle, sortable columns (name, size, modified, permissions as `rwxr-xr-x` + octal, owner, group), symlink targets, virtualized rows for large folders, multi-select (Ctrl/Shift, Ctrl+A), type-to-jump.
- Keys: Enter open, Backspace / Alt+Up up, Alt+Left/Right back/forward, F2 rename (inline), F5 copy to the other side, F7 new folder, Del delete (with confirmation), Ctrl+R refresh, Tab switches panes. Context menu with the same actions, plus Copy path, Folder size and Open terminal here.
- Transfers: upload and download of files and folders (recursive), conflict dialog when files already exist (Overwrite / Skip existing / Cancel), progress with speed and time left, Stop. Links to folders are skipped, links to files are copied as the file. A failed file is removed rather than left half-written.
- Drag and drop: between panes (upload / download), onto a folder row, within a pane (move into a folder), and files from Explorer / Finder / the desktop onto the server side (upload).
- Ctrl+Alt+S (or the toolbar button) opens a file browser in the terminal's current folder; pressed again in that browser it goes back to the terminal. "Follow terminal" keeps the browser in the shell's folder as you `cd`. "Terminal here" opens a shell in the browsed folder.
- Session tree: "Open file browser" in the context menu. In-app drag (session tree, tabs, files) now uses pointer events (see D9).
- Core: `RemoteFs` (list with owner/group names, stat, mkdir, rename, recursive delete that never follows links, folder size), `local_fs`, `transfer` (plan + run), shell cwd tracking (`cwd.rs`), plain-language file errors.
- Tests: 22 core unit, 5 new file integration tests (listing, operations, round trip, cwd probe + OSC 7, no-SFTP server), 17 Vitest, and 3 new desktop E2E tests (Ctrl+Alt+S + follow, file operations incl. conflict, Terminal here). The E2E run now uses its own HOME and keyring.

## Phase 2 – Terminal MVP (2026-12-06)
- Desktop app (Tauri 2 + React + xterm.js): session tree (folders, search, multi-select, drag-and-drop, rename, duplicate, delete, connect all), quick connect bar, tabs with state dot (reorder, middle-click close), status bar (user@host, host key, negotiated kex · cipher · MAC, keepalive, legacy warning), light/dark/system theme.
- Terminal: WebGL renderer with fallback, fit, find (case / regex), clickable links, Unicode 11, scrollback 10k default up to 1M, copy-on-select and right-click paste options, multi-line paste confirmation, per-session font, cursor, bell, answerback and Backspace (DEL/^H) mapping.
- Host keys: app-owned `known_hosts` (OpenSSH format) plus read-only `~/.ssh/known_hosts`; SHA256 prompt with Accept once / Accept & save / Cancel; a changed key shows a red blocking dialog and the connection is refused.
- Secrets: passwords and key passphrases go to the OS keychain only, and only after a successful login; removing a session deletes its secrets.
- Session logging with filename tokens and optional per-line timestamps; toggle per tab.
- Auth: a missing or broken SSH agent no longer stops the other methods; a PAM "Password:" prompt is shown as the normal password dialog (retry hint, save to keychain).
- Core: `Connection::negotiated()` (see D5), session/secret/known_hosts/logger modules.
- Tests: 14 core unit, 15 integration, 7 Vitest, and a desktop E2E test (`tests/e2e`) that drives the real app with WebDriver against the Docker server: host-key prompt, password, shell, logging, keychain save, MFA, legacy server, changed key, no secret in the config dir.
- CI: frontend lint/test, desktop E2E on Linux, app build on macOS, Windows NSIS installer uploaded as an artifact.

## Phase 1 – Stack spike (2026-12-06)
- `crates/core`: russh-based engine with connection, shell (PTY), shared and extra SFTP channels, exec, host-key verifier trait, and Modern/Legacy algorithm profiles.
- Auth: password, OpenSSH/PEM/PuTTY v2+v3 keys (incl. encrypted, passphrase prompt), agent (SSH_AUTH_SOCK, Windows OpenSSH pipe, Pageant), keyboard-interactive incl. 2-step MFA.
- Docker test server (modern / legacy-only / no-SFTP) and 13 integration tests; in-process server for agent tests on Windows/macOS.
- CI: Linux lint + integration, Windows OpenSSH agent + Pageant, macOS.
- `docs/decisions.md` D1 (keep Tauri + russh) and D2 (test infra); corrected the PPK finding in research.

## Phase 0 – Research (2026-12-06)
- Cloned and surveyed electerm, tabby, Netcatty, muon-ssh, WindTerm, Termix, russh, russh-sftp.
- `docs/research.md`: licenses, connection sharing, cwd tracking, transfer queues, credential storage, gap analysis, russh gate check.
- `docs/plan.md`: architecture, repo layout, per-phase plan, risks, open decisions.
