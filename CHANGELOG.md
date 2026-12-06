# Changelog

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
