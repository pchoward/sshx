# Decisions

## D1 – Backend: Tauri 2 + Rust + russh 0.66 / russh-sftp 4.0 (Phase 1, 2026-12-06)

**Decision:** keep the default stack. No switch to Electron.

**Evidence** (`crates/core/tests/spike.rs`, Docker server in `tests/docker/`):

| Gate item | Result | Test |
|---|---|---|
| PTY shell + SFTP on the **same** connection | Pass. The shell and an exec channel report the same `$SSH_CONNECTION` (same TCP source port); a file written over SFTP is read back in the still-open shell; a second SFTP channel coexists. | `shell_and_sftp_share_one_connection` |
| Password | Pass (wrong password → `AuthFailed`) | `password_auth_and_wrong_password` |
| Public key: OpenSSH ed25519/RSA/ECDSA, PEM RSA, encrypted OpenSSH, **PuTTY .ppk v2 + v3, plain and encrypted** | Pass | `private_key_formats`, `encrypted_key_asks_prompter` |
| Agent: `SSH_AUTH_SOCK` | Pass (Docker server and in-process server) | `agent_auth_unix_socket`, `agent_inproc::unix_ssh_agent` |
| Agent: Windows OpenSSH agent, Pageant | Pass on GitHub `windows-latest` (CI run 47644768680): real Windows OpenSSH agent service and PuTTY Pageant, logging in to an in-process russh server | `agent_inproc::{windows_openssh_agent, pageant}` |
| Keyboard-interactive, incl. 2-prompt MFA (PAM password + TOTP) | Pass | `keyboard_interactive_*`, `mfa_two_prompts_password_and_totp` |
| Legacy-only server (`diffie-hellman-group14-sha1`, `ssh-rsa`, `aes128-cbc`, `hmac-sha1`) | Pass with the opt-in Legacy profile (password + RSA key, shell + SFTP). The Modern profile is refused by that server (no silent downgrade). Confirmed in the server's own log. | `legacy_only_server` |
| No SFTP subsystem | Reported as `Error::NoSftp`, and the connection stays usable (basis for the SCP fallback in Phase 6) | `server_without_sftp_reports_no_sftp` |
| Host key rejection | `Error::HostKeyRejected`, and the connection is not established | `host_key_rejection_blocks_connection` |

**Notes / consequences**
- `.ppk` support comes from `ssh-key` via `russh::keys::decode_secret_key`. The Phase 0 research said otherwise; that was corrected. No custom PPK parser is needed.
- russh's *default* host-key list already accepts `ssh-rsa` (SHA-1) host keys. The Legacy profile adds SHA-1 KEX, CBC ciphers (incl. 3DES) and `hmac-sha1`, appended *after* the modern ones.
- Crypto backend: russh default `aws-lc-rs`. It builds on Linux and Windows-gnu here; MSVC/macOS builds are confirmed by CI. Fallback if it causes trouble: `ring` feature.
- Keyboard-interactive auto-answers a single non-echo "Password" prompt with the saved password, once. Anything else goes to the user.

## D2 – Test infrastructure

- One Ubuntu 24.04 container runs three sshd instances: 2221 modern (password/keys/kbd-int/MFA), 2222 legacy-only, 2223 no-SFTP. The users and the TOTP secret are fixed **test-only** values.
- Integration tests skip when the server is down; `SSHX_REQUIRE_IT=1` (CI) makes that a failure.
- Windows agent tests use an in-process russh server because hosted Windows runners can't run the Linux container.
- Local builds behind a TLS-intercepting proxy: put the CA in `tests/docker/ca/extra.crt` (git-ignored) and build with `--network host` and proxy build args. CI needs none of this.
