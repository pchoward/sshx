#!/usr/bin/env bash
# Throughput: sshx copy engine vs OpenSSH sftp, upload and download of one
# file (default 1 GiB) to the Docker test server.
#   bench/run.sh [size_mib] [host] [port]
# Uses the TEST-ONLY key in tests/docker/keys for OpenSSH. The spec's target
# is >= 80% of OpenSSH on a 1 GB LAN transfer.
set -euo pipefail
cd "$(dirname "$0")/.."
SIZE=${1:-1024}; HOST=${2:-127.0.0.1}; PORT=${3:-2221}
DIR=$(mktemp -d); trap 'rm -rf "$DIR"' EXIT
F="$DIR/bench.bin"
head -c "$((SIZE * 1024 * 1024))" /dev/urandom > "$F"
KEY="$DIR/key"; cp tests/docker/keys/id_ed25519 "$KEY"; chmod 600 "$KEY"
SSH_OPTS=(-q -i "$KEY" -P "$PORT" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o BatchMode=yes)

ossh() { # direction, batch command
  local t0 t1; t0=$(date +%s.%N)
  echo "$2" | sftp "${SSH_OPTS[@]}" -b - "tester@$HOST" >/dev/null
  t1=$(date +%s.%N)
  awk -v s="$SIZE" -v a="$t0" -v b="$t1" -v d="$1" 'BEGIN{ printf "openssh %s: %.1f MB/s (%.2f s)\n", d, s*1.048576/(b-a), b-a }'
}
ossh Upload "put $F /tmp/openssh-bench.bin"
ossh Download "get /tmp/openssh-bench.bin $DIR/openssh.back"
echo "rm /tmp/openssh-bench.bin" | sftp "${SSH_OPTS[@]}" -b - "tester@$HOST" >/dev/null
cargo run -q --release -p sshx-core --example bench -- "$F" "$HOST" "$PORT" "${SSHX_CHUNK_KIB:-0}" "${SSHX_DEPTH:-64}"
