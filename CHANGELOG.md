# Changelog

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
