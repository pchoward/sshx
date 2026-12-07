# SSHX handoff (v1.0.0, 2026-12-07)

Read first: `SPEC.md` (requirements), `CLAUDE.md` (layout, commands, conventions), `docs/decisions.md` (D1–D22),
`docs/plan.md` (phase table), `CHANGELOG.md`.

## State
- All phases (0–7) are done and merged to `main`; `v1.0.0` is tagged. Releases are published with the
  Release workflow (Actions → Release → Run workflow, tag) from the tag's CI installers; notes in `docs/releases/`.
- Phase 6 added desktop session import and export, Windows registry sources, and SCP fallback on servers that reject SFTP.
- Phase 7 added terminal schemes, split panes, tear-off windows, optional session-file encryption,
  the app menu and remote executable action, and cross-platform installers.

## Open items for the owner
- Auto-update (D22) needs the update signing key: `npx tauri signer generate -w ~/.tauri/sshx.key`, keep a backup,
  add the private key (file contents) as the repository secret `TAURI_SIGNING_PRIVATE_KEY` and its password as
  `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, and put the public key (`sshx.key.pub` contents) in `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`.
- Code signing: deferred by the owner (personal use); nice-to-have for later (D21).
- Earlier review items: in-place saves, sudo-save approach, editor without TS/CSS/HTML IntelliSense (D17).

## Hard rules from the owner (do not break)
- No GPL code copied (research/ has Netcatty and muon-ssh: ideas only).
- Secrets only in the OS keychain; never in config files, logs or crash reports. The E2E test
  "no secret written to the config dir" must keep passing; importers must not write passwords anywhere else.
- Never auto-accept a host key silently. No telemetry, no account.
- Stop and ask the owner before changing the stack or dropping a requirement.
- Each phase: tests green, CHANGELOG entry, short report (works / doesn't / decisions to review), commit.
- Continue autonomously and submit focused PRs as directed in `AGENTS.md`.

## Candidate verification

- Check Linux Rust formatting, Clippy, Docker integration and desktop E2E. The desktop suite covers keychain consent,
  session encryption, split and detached tabs, and the SCP queue path on port 2223.
- Check Windows OpenSSH agent and Pageant tests, macOS agent tests, and release package jobs. Inspect the MSI and
  portable EXE, Intel and Apple Silicon DMGs, AppImage and DEB artifacts.
- The candidate branch and version tags run a 1 GiB comparison with OpenSSH over the Docker bridge and upload the
  result. Use `bench/run.sh 1024 <test-host> <port>` to reproduce the comparison on a dedicated LAN SSH test server.
- Source-protected passwords that cannot be decoded are reported in the import preview. Users can enter them at
  connection time. SSH authentication passwords remain only in the OS keychain, even when session encryption is on.
- Windows Explorer drag-out remains the optional item recorded in D9. Downloads and drag-and-drop into the app are available.

## Environment gotchas
- Test server: `tests/docker` (ports 2221 modern, 2222 legacy, 2223 no-SFTP, 1080 SOCKS5, 8888 HTTP proxy).
  User `tester`/`testpass` (sudo with password). Before E2E: `docker exec sshx-sshd sh -c 'rm -rf /home/tester/e2e-* /tmp/e2e-*'`.
- E2E: build first (`npm run build && npx tauri build --debug --no-bundle`). WebDriver typing sends `\n`, not `\r`.
  Terminal text is drawn with WebGL, so tests check results through the file browser, not terminal text.
  `SSHX_E2E_ONLY=<regex>` runs a subset; `SSHX_E2E_SHOTS=<dir>` saves screenshots.
- `npm run dev` runs the UI in a browser with a mock backend (`src/api/mock.ts`); keep it in step with new commands.
- Commit messages and code must not contain model names; the owner's personal details stay private.
