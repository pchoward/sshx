# CLAUDE.md – sshx

Free cross-platform SSH terminal + SFTP/SCP file manager (SecureCRT+SecureFX alternative).
Spec: `SPEC.md`. Plan: `docs/plan.md`. Decisions: `docs/decisions.md`. Research: `docs/research.md`.

## Layout
- `crates/core` – SSH engine (russh + russh-sftp). No UI types. Public API re-exported from `lib.rs`.
  - `connection.rs` – `Connection`: one russh handle; `open_shell`, `sftp()` (lazy, shared), `open_sftp_session()` (extra channel), `exec`.
  - `auth.rs` – `AuthMethod`, `AgentSource`, `Prompter` trait (UI answers kbd-interactive / passphrases).
  - `hostkey.rs` – `HostKeyVerifier` trait; the engine never accepts a key by itself.
  - `algorithms.rs` – `AlgorithmProfile::{Modern, Legacy}` (legacy is opt-in and appended after modern).
  - `negotiated.rs` – reads the server KEXINIT off the socket to report kex/cipher/MAC (russh doesn't expose them).
  - `known_hosts.rs`, `sessions.rs` (sessions.json), `secrets.rs` (keyring only), `logger.rs` (filename tokens).
- `src-tauri/` – Tauri app: `commands.rs` (narrow command API), `tab.rs` (one task per tab), `prompts.rs` (prompt broker), `events.rs` (IPC types; mirrored in `src/api/types.ts`).
- `src/` – React + Zustand UI. `api/backend.ts` picks Tauri or `api/mock.ts` (browser mock for `npm run dev`).
- `tests/e2e/` – desktop E2E (Linux): `tests/e2e/run.sh` drives the real app via tauri-driver against the Docker server.
- `tests/docker/` – integration test server (ports 2221 modern, 2222 legacy-only, 2223 no-SFTP) + TEST-ONLY keys.
- `research/` – git-ignored clones of reference projects. Netcatty and muon-ssh are GPL: ideas only, never copy code.

## Commands
```bash
# test server (CI does this too)
docker compose -f tests/docker/compose.yml up -d --build
# behind the sandbox proxy instead: put CA in tests/docker/ca/extra.crt, then
docker build --network host --build-arg http_proxy=$HTTPS_PROXY --build-arg https_proxy=$HTTPS_PROXY -t sshx-test-sshd tests/docker
docker run -d --name sshx-sshd -p 127.0.0.1:2221:22 -p 127.0.0.1:2222:2222 -p 127.0.0.1:2223:2223 sshx-test-sshd

npm ci && npm run lint && npm test && npm run build   # frontend; src-tauri embeds dist/
npm run dev                                           # UI in a browser with the mock backend
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
SSHX_REQUIRE_IT=1 cargo test --workspace     # integration tests fail instead of skip if the server is down
npx tauri build --debug --no-bundle && tests/e2e/run.sh   # E2E; needs xvfb, gnome-keyring, webkit2gtk-driver, tauri-driver
cargo clippy -p sshx-core --tests --target x86_64-pc-windows-gnu -- -D warnings   # type-check Windows-only code
```

## Conventions
- Never log or persist secrets. Use `secrecy::SecretString` for passwords/passphrases.
- `Error` `Display` = short plain-language message; detail via `source()`/`Debug`.
- All network I/O async (tokio) and time-bounded; nothing may block other connections.
- Each phase: tests green, CHANGELOG entry, report to the owner, commit.
