#!/usr/bin/env bash
# Live meshtasticd UDP MeshPacket interop. Requires Docker. Not part of verify.sh.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

# Goldens in core/ were captured from this tag; digest sha256:23e92b1331a3a471eaef0c63cbca4365ca40b3111a9781cfdbe5a5114e5773d4
IMAGE="${MESHTASTICD_IMAGE:-meshtastic/meshtasticd:beta}"
HOST_BIN="${MESH_HOST:-target/debug/mesh-host}"
WORKDIR="${INTEROP_WORKDIR:-$(mktemp -d /tmp/mesh-interop-XXXXXX)}"
MSG_HOST="${INTEROP_HOST_MSG:-from-host}"
MSG_D="${INTEROP_D_MSG:-from-d}"
TIMEOUT_SECS="${INTEROP_TIMEOUT:-90}"
CAPTURE="${WORKDIR}/udp-capture.hex"

mkdir -p "$WORKDIR"
CFG="$WORKDIR/config.yaml"
FS="$WORKDIR/fs"
mkdir -p "$FS"

cat >"$CFG" <<'EOF'
Lora:
  Module: sim
Config:
  EnableUDP: true
Logging:
  LogLevel: debug
General:
  MACAddress: 02:00:00:00:00:63
  MaxNodes: 200
  MaxMessageQueue: 100
EOF

cleanup() {
  local ec=$?
  if [[ -n "${HOST_PID:-}" ]]; then
    kill "$HOST_PID" 2>/dev/null || true
    wait "$HOST_PID" 2>/dev/null || true
  fi
  if [[ -n "${CHECK_PID:-}" ]]; then
    kill "$CHECK_PID" 2>/dev/null || true
    wait "$CHECK_PID" 2>/dev/null || true
  fi
  if [[ -n "${CID:-}" ]]; then
    docker logs "$CID" >"$WORKDIR/meshtasticd.log" 2>&1 || true
    docker rm -f "$CID" >/dev/null 2>&1 || true
  fi
  if [[ -f "$CAPTURE" ]]; then
    mkdir -p target
    cp "$CAPTURE" target/interop-udp-capture.hex || true
  fi
  if [[ "$ec" -ne 0 ]]; then
    echo "interop: failed, logs in $WORKDIR" >&2
    echo "interop: meshtasticd.log head" >&2
    head -n 80 "$WORKDIR/meshtasticd.log" 2>/dev/null || true
    echo "interop: meshtasticd.log tail" >&2
    tail -n 80 "$WORKDIR/meshtasticd.log" 2>/dev/null || true
    echo "interop: host.stdout" >&2
    cat "$WORKDIR/host.stdout" 2>/dev/null || true
    echo "interop: host.stderr" >&2
    cat "$WORKDIR/host.stderr" 2>/dev/null || true
    echo "interop: check.log" >&2
    cat "$WORKDIR/check.log" 2>/dev/null || true
  fi
  exit "$ec"
}
trap cleanup EXIT

if [[ ! -x "$HOST_BIN" ]]; then
  cargo build -p mesh-host --locked
  HOST_BIN=target/debug/mesh-host
fi

echo "interop: pulling $IMAGE"
docker pull "$IMAGE"

echo "interop: starting meshtasticd"
CID=$(docker run -d --network host \
  -v "$CFG:/etc/meshtasticd/config.yaml:ro" \
  -v "$FS:/var/lib/meshtasticd" \
  "$IMAGE" \
  meshtasticd --fsdir=/var/lib/meshtasticd --sim)
echo "interop: container $CID"

wait_tcp() {
  local tries="${1:-60}"
  local i
  for i in $(seq 1 "$tries"); do
    if python3 -c 'import socket;s=socket.create_connection(("127.0.0.1",4403),2);s.close()' 2>/dev/null; then
      return 0
    fi
    sleep 1
  done
  python3 -c 'import socket;s=socket.create_connection(("127.0.0.1",4403),2);s.close()'
}

echo "interop: waiting for TCP 4403"
wait_tcp 60

echo "interop: set lora.region US and UDP_BROADCAST"
python3 -m pip install --quiet --disable-pip-version-check --break-system-packages 'meshtastic>=2.5'
python3 -m meshtastic --host 127.0.0.1 --set lora.region US --set network.enabled_protocols 1 >/dev/null || true
# Region change asks portduino to execv itself; that fails in this image, so
# restart the same container with the prefs already committed to --fsdir.
sleep 2
echo "interop: restarting meshtasticd after region commit"
docker restart "$CID" >/dev/null
echo "interop: waiting for TCP after restart"
wait_tcp 60

python3 scripts/interop_check.py \
  --msg-host "$MSG_HOST" \
  --msg-d "$MSG_D" \
  --capture "$CAPTURE" \
  --timeout "$TIMEOUT_SECS" \
  >"$WORKDIR/check.log" 2>&1 &
CHECK_PID=$!

echo "interop: waiting for checker READY"
for _ in $(seq 1 40); do
  if grep -q '^READY$' "$WORKDIR/check.log" 2>/dev/null; then
    break
  fi
  if ! kill -0 "$CHECK_PID" 2>/dev/null; then
    echo "interop: checker exited before READY" >&2
    cat "$WORKDIR/check.log" >&2 || true
    exit 1
  fi
  sleep 0.5
done
grep -q '^READY$' "$WORKDIR/check.log"

echo "interop: starting mesh-host"
"$HOST_BIN" \
  --node-num 10 \
  --multicast \
  --channel LongFast \
  --psk AQ== \
  --send "$MSG_HOST" \
  --listen \
  >"$WORKDIR/host.stdout" 2>"$WORKDIR/host.stderr" &
HOST_PID=$!

echo "interop: waiting for checker (host -> meshtasticd)"
if ! wait "$CHECK_PID"; then
  echo "interop: checker failed" >&2
  cat "$WORKDIR/check.log" >&2 || true
  exit 1
fi
CHECK_PID=

echo "interop: waiting for mesh-host rx of $MSG_D"
deadline=$((SECONDS + TIMEOUT_SECS))
while (( SECONDS < deadline )); do
  if grep -q "\"text\":\"${MSG_D}\"" "$WORKDIR/host.stdout" 2>/dev/null; then
    break
  fi
  if ! kill -0 "$HOST_PID" 2>/dev/null; then
    echo "interop: mesh-host exited early" >&2
    cat "$WORKDIR/host.stdout" >&2 || true
    cat "$WORKDIR/host.stderr" >&2 || true
    exit 1
  fi
  sleep 0.2
done
if ! grep -q "\"text\":\"${MSG_D}\"" "$WORKDIR/host.stdout"; then
  echo "interop: mesh-host never decrypted meshtasticd text" >&2
  cat "$WORKDIR/host.stdout" >&2 || true
  cat "$WORKDIR/host.stderr" >&2 || true
  cat "$WORKDIR/check.log" >&2 || true
  exit 1
fi
if ! grep -q '"from":10' "$WORKDIR/check.log"; then
  echo "interop: meshtasticd rx missing from=10" >&2
  cat "$WORKDIR/check.log" >&2 || true
  exit 1
fi

echo "interop: capture $CAPTURE"
if [[ -f "$CAPTURE" ]]; then
  mkdir -p target
  cp "$CAPTURE" target/interop-udp-capture.hex
  cat "$CAPTURE"
fi
echo "interop: ok"
