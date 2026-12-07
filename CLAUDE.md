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
  - `tunnel.rs` – port forwards (local / remote / dynamic SOCKS5) on a `Connection` (`start_forward`).
  - `proxy.rs` – SOCKS5 / HTTP CONNECT client handshake. `Connection::connect_via` tunnels through a jump connection (`via`); `SessionTree::route` resolves jump chains.
  - `known_hosts.rs`, `sessions.rs` (sessions.json), `secrets.rs` (keyring only), `logger.rs` (filename tokens).
  - `remote_fs.rs` (`RemoteFs` on a raw SFTP channel: list/stat/mkdir/rename/remove/dir_size, chmod/chown, whole-file read/write for the editor; `StopToken`), `sync.rs` (folder compare: walk both sides, diff), `text.rs` (is it editable text), `local_fs.rs`, `fs.rs` (`FileEntry`, POSIX path helpers), `transfer.rs` (plan: expand folders, find conflicts), `copy.rs` (pipelined file copy, `.filepart` resume, `RateLimiter`, `XferChannel`), `queue.rs` (queue model: states, limits, conflicts, persistence; no I/O), `cwd.rs` (OSC cwd parser + `/proc` probe via `LC_SSHX_TAB`).
- `src-tauri/` – Tauri app: `commands.rs` (narrow command API), `files.rs` (file commands + transfer planning), `queue.rs` (`QueueManager`: runs the core queue on live connections, queue commands/events), `tab.rs` (one task per tab: terminal or file browser), `tunnels.rs` (running tunnels per connection, session autostart, tunnel commands), `sync.rs` (compare/sync commands), `edit.rs` (editor open/save, sudo staging, external-editor watches, connection holds), `state.rs` (connection leases, ops, plans), `prompts.rs` (prompt broker), `events.rs` (IPC types; mirrored in `src/api/types.ts`).
- `src/` – React + Zustand UI. `api/backend.ts` picks Tauri or `api/mock.ts` (browser mock for `npm run dev`, incl. an in-memory file system). `components/FilePane.tsx` + `SftpView.tsx` are the file browser; `components/QueuePanel.tsx` + `store/queue.ts` the transfer queue; `lib/files.ts` holds its pure logic; `lib/drag.ts` is pointer-based drag (HTML5 drag is off in the webview on Windows). `components/TunnelsPanel.tsx` (+ `store/tunnels.ts`) is the Tunnels tab; `components/ButtonBar.tsx` the button bar and highlighting dialog; `components/EditorView.tsx` the editor tab (`lib/monaco.ts` loads Monaco lazily; heavy language services are stubbed out in `vite.config.ts`), `components/WatchesView.tsx` + `store/watches.ts` the Editing tab; `components/PermissionsDialog.tsx`, `components/SyncDialog.tsx`; `lib/highlight.ts` + `lib/termHighlight.ts` the terminal highlighting.
- `tests/e2e/` – desktop E2E (Linux): `tests/e2e/run.sh` drives the real app via tauri-driver against the Docker server.
- `bench/run.sh` – throughput vs OpenSSH sftp (`crates/core/examples/bench.rs`).
- `tests/docker/` – integration test server (ports 2221 modern, 2222 legacy-only, 2223 no-SFTP, 1080 SOCKS5 and 8888 HTTP proxies into the container) + TEST-ONLY keys.
- `research/` – git-ignored clones of reference projects. Netcatty and muon-ssh are GPL: ideas only, never copy code.

Session imports are parsed by `crates/core/src/import/`. The Tauri adapter in
`src-tauri/src/importing.rs` keeps passwords in memory between preview and
confirmation. Only session metadata crosses IPC. Native JSON exports contain
session nodes and no keychain data.

## Commands
```bash
# test server (CI does this too)
docker compose -f tests/docker/compose.yml up -d --build
# behind the sandbox proxy instead: put CA in tests/docker/ca/extra.crt, then
docker build --network host --build-arg http_proxy=$HTTPS_PROXY --build-arg https_proxy=$HTTPS_PROXY -t sshx-test-sshd tests/docker
docker run -d --name sshx-sshd -p 127.0.0.1:2221:22 -p 127.0.0.1:2222:2222 -p 127.0.0.1:2223:2223 -p 127.0.0.1:1080:1080 -p 127.0.0.1:8888:8888 sshx-test-sshd

npm ci && npm run lint && npm test && npm run build   # frontend; src-tauri embeds dist/
npm run dev                                           # UI in a browser with the mock backend
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
SSHX_REQUIRE_IT=1 cargo test --workspace     # integration tests fail instead of skip if the server is down
npx tauri build --debug --no-bundle && tests/e2e/run.sh   # E2E; needs xvfb, gnome-keyring, WebKitWebDriver, tauri-driver
cargo clippy -p sshx-core --tests --target x86_64-pc-windows-gnu -- -D warnings   # type-check Windows-only code
# release: push tag vX.Y.Z, wait for CI, add docs/releases/vX.Y.Z.md on main, then Actions → Release → Run workflow (tag)
```

## Conventions
- When work is ready: push the branch and open a pull request yourself (the owner reviews and merges on GitHub).
- Never log or persist secrets. Use `secrecy::SecretString` for passwords/passphrases.
- `Error` `Display` = short plain-language message; detail via `source()`/`Debug`.
- All network I/O async (tokio) and time-bounded; nothing may block other connections.
- Each phase: tests green, CHANGELOG entry, report to the owner, commit.
- In-app drag and drop: use `beginPointerDrag` (lib/drag.ts), never HTML5 `draggable`.
- Transfers always go through the queue (`queue_add` after `transfer_plan`); never copy files from a command directly.
- E2E: `SSHX_E2E_SHOTS=<dir>` saves screenshots, `SSHX_E2E_LOG=<file>` keeps the driver/app output.
