#!/usr/bin/env bash
# Run the desktop E2E test on Linux: Xvfb + D-Bus session + unlocked
# gnome-keyring + tauri-driver. Needs: xvfb, dbus-x11, gnome-keyring,
# WebKitWebDriver (webkit2gtk-driver or webkitgtk-webdriver), `cargo install tauri-driver`, a built app
# (npx tauri build --debug --no-bundle) and the Docker test server.
set -euo pipefail
cd "$(dirname "$0")/../.."

if [ -z "${SSHX_E2E_INNER:-}" ]; then
  export SSHX_E2E_INNER=1
  exec dbus-run-session -- "$0" "$@"
fi

export DISPLAY=:${SSHX_E2E_DISPLAY:-99}
Xvfb "$DISPLAY" -screen 0 1280x800x24 >/dev/null 2>&1 &
XVFB=$!
# A home and keyring of its own: secrets saved by earlier runs and the user's
# ~/.ssh/known_hosts (which the app also trusts, like OpenSSH) must not leak in.
export HOME="$(mktemp -d)"
export XDG_DATA_HOME="$HOME/.local/share"
mkdir -p "$XDG_DATA_HOME"
# Empty password unlocks the login keyring without a prompt.
eval "$(printf '\n' | gnome-keyring-daemon --unlock --components=secrets)"
export GNOME_KEYRING_CONTROL
# The app inherits its environment from tauri-driver.
export SSHX_DATA_DIR="${SSHX_DATA_DIR:-$(mktemp -d)}"
tauri-driver --port 4444 >"${SSHX_E2E_LOG:-/dev/null}" 2>&1 &
DRIVER=$!
trap 'kill $DRIVER $XVFB 2>/dev/null || true' EXIT
for _ in $(seq 50); do curl -sf http://127.0.0.1:4444/status >/dev/null && break; sleep 0.2; done
node tests/e2e/run.mjs
