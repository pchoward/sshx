# Build Prompt: Combined SSH Terminal and SFTP/SCP File Manager

(Condensed copy of the spec the project owner provided on 2026-12-06. It keeps every requirement but drops
the Phase 0 research table and layout sketch. If anything here conflicts with the owner's original, the original wins.)

## Goal
Free, cross-platform (Windows 11 primary; macOS, Linux) desktop app combining a tabbed SSH terminal with a
graphical SFTP/SCP file browser over one authenticated connection. Free alternative to SecureCRT + SecureFX, with
WinSCP Commander dual-pane UX and FileZilla site manager + transfer queue. MIT license. Users: sysadmins and
network engineers managing hundreds of servers and appliances.

## Stack (default; Phase 1 confirms)
Tauri 2; Rust + tokio + russh + russh-sftp + keyring + ssh-key; React + TS + Vite; xterm.js (WebGL, fit, search,
web-links, unicode11); dense native-feeling UI (Fluent-like on Windows); Zustand/RTK; JSON config in app-data dir.
Phase 1 gate: shell + SFTP on the same connection; password, key, agent (Windows OpenSSH agent and Pageant),
keyboard-interactive/MFA; legacy-only server (dh-group14-sha1, ssh-rsa, aes128-cbc). If it fails → Electron + ssh2 +
node-pty, recorded in docs/decisions.md, same frontend.

## UI
Menu, toolbar with Quick Connect + button bar; left Session Manager (folders, search, multi-select connect all, DnD
reorder, collapsible); tabs (state dot, split H/V, tear-off); terminal or SFTP view (Commander local⇄remote, path
bar, bookmarks, filter, columns); FileZilla-style queue (Queued | Failed | Successful | Log); status bar (host,
cipher/kex, cwd, state, keepalive). Ctrl+Alt+S opens a linked SFTP tab on the same connection in the shell cwd;
optional "follow terminal". Browser: "Open terminal here", "Run in terminal". Light/dark; import iTerm2/Windows
Terminal schemes.

## Features
- Connections/auth: SSH-2; password, pubkey (OpenSSH, PEM, PuTTY ppk v2/v3), agent (Windows OpenSSH, Pageant,
  SSH_AUTH_SOCK), keyboard-interactive dialog; ProxyJump chains; SOCKS/HTTP proxy; keepalive; auto-reconnect with
  backoff (SFTP returns to last path); local/remote/dynamic forwards with Tunnels panel; per-session algorithm prefs
  incl. opt-in legacy with warning; known_hosts-compatible store, SHA256 prompt (once/save/cancel), changed key =
  loud red block, never silent accept.
- Security: secrets only in OS keychain; optional master password encrypting session file (Argon2id +
  XChaCha20-Poly1305); never write secrets to config/logs/crash reports (test greps config dir); no telemetry/account.
- Terminal: xterm-256color/VT100/VT220, truecolor, Unicode, scrollback default 10k up to 1M, find; copy-on-select /
  right-click paste option; multi-line paste confirm; logging with timestamps and filename tokens
  (%H_%Y%M%D_%h%m.log); button bar/snippets (global + per session); send to all tabs; regex highlighting; per-session
  font, cursor, bell, answerback, BS/DEL mapping.
- File browser: Commander and Explorer layouts (remote↔remote stretch); columns name/size/mtime/perms (octal+rwx)/
  owner/group/link target; sort, filter, dotfiles; editable path bar + breadcrumbs, bookmarks, back/fwd/up; upload,
  download, rename (F2), delete, mkdir, chmod/chown dialog (recursive), copy path, symlinks, folder size; DnD with
  OS and between panes; edit remote file (Monaco or external) with watch → auto-upload, optional sudo save;
  synchronize/compare with preview, mirror/update-only; automatic SCP fallback with banner.
- Transfers: persistent queue, concurrency default 3, progress/speed/ETA, pause/resume/cancel/retry, speed limit;
  .filepart resume; preserve timestamps / set perms options; conflict dialog Overwrite / if newer / Resume / Rename /
  Skip + apply to all; recursive list built before start; pipelined SFTP; ≥80% of OpenSSH sftp on 1 GB LAN + bench.
- Import/export: ~/.ssh/config, PuTTY (registry), WinSCP (ini/registry), FileZilla (sitemanager.xml), SecureCRT
  (exported XML/INI); keep folders; ask before importing passwords; own JSON export without secrets.

## Engineering rules
CLAUDE.md kept current; narrow Tauri command/event API; async cancellable I/O, UI never blocks, hung server can't
freeze other tabs; plain-language errors with expandable detail + Log tab; unit tests (parsers, importers, queue),
Docker integration tests (each auth method, large transfers, resume after drop, SCP-only), one e2e UI smoke test; CI
(lint, test, installers: Windows MSI + portable exe, macOS dmg, Linux AppImage + deb); commit per phase with changelog.

## Phases
0 research.md · 1 stack spike + decisions.md · 2 terminal MVP · 3 SFTP MVP · 4 transfer engine · 5 power features ·
6 importers + SCP fallback · 7 polish and release. After each: run tests, report what works/doesn't and decisions to
review. Stop and ask before changing the stack or dropping a requirement.

## Non-goals v1
RDP/VNC, serial/telnet, cloud sync, AI, mobile, S3/WebDAV (protocol layer designed for later plugins).
