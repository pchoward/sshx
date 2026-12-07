# SSHX

SSHX is a desktop SSH terminal and graphical file manager for Windows, macOS, and Linux. Open a terminal and browse files through the same authenticated connection. SSHX is licensed under MIT and runs without an account or telemetry.

![SSHX Commander file browser with an upload in the transfer queue](docs/screenshots/commander-queue.png)

## Install

Download a package from [GitHub Releases](https://github.com/pchoward/sshx/releases) or the artifacts from a successful [CI run](https://github.com/pchoward/sshx/actions/workflows/ci.yml).

| Platform | Package |
| --- | --- |
| Windows 11 | `.msi` installer or `sshx-portable.exe` with the system WebView2 runtime |
| macOS | `.dmg` for your Mac’s architecture |
| Linux | `.AppImage` or `.deb` |

Each release includes `SHA256SUMS.txt` for verification.

**Updates:** from v1.1, sshx checks for a new version at startup and installs it when you agree (Menu → Check for updates; you can turn the startup check off there). Updates are signed and verified before installing. The portable `.exe` can't update itself: download the new one.

**The packages are not code-signed yet.** On Windows, SmartScreen may say "Windows protected your PC": choose **More info → Run anyway**. On macOS, the first start is blocked: right-click the app in Applications, choose **Open**, then **Open** again (or allow it in System Settings → Privacy & Security). After that it starts normally.

## Get started

1. Enter `user@host:port` in Quick connect, or create a saved session in the sidebar.
2. Verify the server’s host-key fingerprint before accepting it. SSHX blocks connections when a previously trusted key changes.
3. Press **Ctrl+Alt+S** to open a file browser in the current terminal directory. Use Commander for local and remote panes, or Explorer for the server alone.
4. Drag files between panes or press **F5** to queue a copy. The queue supports conflicts, pause, resume, retries, and a shared speed limit.

The file browser displays an SCP banner when the server rejects SFTP. SSHX also supports SSH jump hosts, SOCKS and HTTP proxies, port forwarding, and opt-in legacy algorithms for older servers.

Use **Import** in the session sidebar to preview OpenSSH, PuTTY, WinSCP, FileZilla, SecureCRT, and SSHX sessions. Supported passwords enter the OS keychain only after you opt in. The SSHX JSON export contains session configuration and no keychain data.

Right-click a tab to split the workspace or move a live tab to a new window. **Appearance** imports terminal colors from iTerm2 and Windows Terminal.

![SSHX editor open on a remote file](docs/screenshots/remote-editor.png)

## Develop and test

The desktop app uses Tauri 2, Rust, React, and xterm.js. Install the [Tauri system prerequisites](https://v2.tauri.app/start/prerequisites/), Rust stable, Node.js, and Docker.

```bash
npm ci
npm run lint
npm test
npm run build
docker compose -f tests/docker/compose.yml up -d --build
SSHX_REQUIRE_IT=1 cargo test --workspace
```

Use `npm run dev` for the frontend with its browser mock, or `npm run tauri dev` for the desktop app. See [CLAUDE.md](CLAUDE.md) for the complete test commands and [CHANGELOG.md](CHANGELOG.md) for the feature history.
