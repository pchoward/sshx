# Changelog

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
