# Handoff (Phase 7 in review, 2026-12-06)

Read first: `SPEC.md` (requirements), `CLAUDE.md` (layout, commands, conventions), `docs/decisions.md` (D1–D17),
`docs/plan.md` (phase table), `CHANGELOG.md`.

## State
- Phases 0–5 done, merged up to Phase 4 on `main`; Phase 5 is on branch `claude/phase-5-power` (CI green, no PR yet).
  Start Phase 6 from that branch (or from `main` once it's merged).
- Tests: Rust unit + Docker integration (`SSHX_REQUIRE_IT=1 cargo test --workspace`), Vitest (`npm test`),
  desktop E2E (`tests/e2e/run.sh`, 16 tests). CI: Linux (lint, integration, E2E), Windows, macOS, app builds.

## Hard rules from the owner (do not break)
- No GPL code copied (research/ has Netcatty and muon-ssh: ideas only).
- Secrets only in the OS keychain; never in config files, logs or crash reports. The E2E test
  "no secret written to the config dir" must keep passing; importers must not write passwords anywhere else.
- Never auto-accept a host key silently. No telemetry, no account.
- Stop and ask the owner before changing the stack or dropping a requirement.
- Each phase: tests green, CHANGELOG entry, short report (works / doesn't / decisions to review), commit.
- No pull request unless the owner asks.

## Phase 6 – Importers + SCP fallback (next)
- Importers (core crate, pure parsers + fixture files under `crates/core/tests/fixtures/`):
  `~/.ssh/config` (Host blocks, HostName, Port, User, IdentityFile, ProxyJump → our jump sessions, wildcards skipped),
  PuTTY (registry `HKCU\Software\SimonTatham\PuTTY\Sessions`; tests read `.reg` exports, live registry on Windows only),
  WinSCP (`WinSCP.ini` and registry), FileZilla (`sitemanager.xml`, folders), SecureCRT (exported XML/INI).
  Keep folder structure. Passwords: never imported silently; ask, and only into the keychain.
  Own JSON export/import of the session tree without secrets.
- UI: an Import dialog (pick source/file → preview tree with checkboxes → import into a folder), plus Export.
- SCP fallback: when the server has no SFTP subsystem (test port 2223), browse/transfer over SCP + `exec ls`
  with a visible banner. Today `Error::NoSftp` is shown instead (see `browse_without_sftp_subsystem` test).
  The queue/copy engine (`copy.rs`, `XferChannel`) would need an SCP implementation of the same operations.

## Phase 7 – Polish and release
Themes (light/dark exist; add iTerm2 `.itermcolors` and Windows Terminal scheme import), split panes, tear-off
windows, nice-to-have Windows drag-out to Explorer (D9), CI installers (MSI + portable exe, dmg, AppImage + deb),
README with screenshots.

## Environment gotchas
- Test server: `tests/docker` (ports 2221 modern, 2222 legacy, 2223 no-SFTP, 1080 SOCKS5, 8888 HTTP proxy).
  User `tester`/`testpass` (sudo with password). Before E2E: `docker exec sshx-sshd sh -c 'rm -rf /home/tester/e2e-* /tmp/e2e-*'`.
- E2E: build first (`npm run build && npx tauri build --debug --no-bundle`). WebDriver typing sends `\n`, not `\r`.
  Terminal text is drawn with WebGL, so tests check results through the file browser, not terminal text.
  `SSHX_E2E_ONLY=<regex>` runs a subset; `SSHX_E2E_SHOTS=<dir>` saves screenshots.
- `npm run dev` runs the UI in a browser with a mock backend (`src/api/mock.ts`); keep it in step with new commands.
- Commit messages and code must not contain model names; the owner's personal details stay private.
