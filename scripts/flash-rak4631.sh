#!/usr/bin/env bash
# Build release images and flash RAK4631 via UF2 copy or Adafruit serial DFU.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RAK="$ROOT/shells/rak4631"
TARGET="$RAK/target/thumbv7em-none-eabihf/release"
OUT="${FLASH_OUT:-$ROOT/target/rak4631}"
PORT="${RAK4631_PORT:-/dev/cu.usbmodem2401}"
VOLUME="${RAK4631_VOLUME:-/Volumes/RAK4631}"
NRFUTIL="${ADAFRUIT_NRFUTIL:-}"

mkdir -p "$OUT"
cd "$RAK"
cargo build --release --locked --target thumbv7em-none-eabihf -p mesh-rak4631
cargo build --release --locked --target thumbv7em-none-eabihf -p mesh-rak4631-boot

BOOT="$TARGET/mesh-rak4631-boot"
APP="$TARGET/mesh-rak4631"
python3 "$ROOT/scripts/rak4631_uf2.py" "$BOOT" "$APP" -o "$OUT/firmware.uf2"
python3 "$ROOT/scripts/rak4631_uf2.py" "$BOOT" "$APP" --format hex -o "$OUT/firmware.hex"
python3 "$ROOT/scripts/rak4631_uf2.py" "$APP" --format bin -o "$OUT/active.bin"

echo "images in $OUT"

copy_uf2() {
  local dest="$VOLUME/firmware.uf2"
  perl -e 'alarm 8; exec @ARGV' test -d "$VOLUME" || return 1
  perl -e 'alarm 20; exec @ARGV' cp "$OUT/firmware.uf2" "$dest"
}

if copy_uf2; then
  echo "copied UF2 to $VOLUME"
  exit 0
fi

echo "UF2 volume copy failed or timed out; trying Adafruit serial DFU on $PORT" >&2
if [[ -z "$NRFUTIL" ]]; then
  if command -v adafruit-nrfutil >/dev/null 2>&1; then
    NRFUTIL=$(command -v adafruit-nrfutil)
  elif [[ -x /tmp/nrfutil-venv/bin/adafruit-nrfutil ]]; then
    NRFUTIL=/tmp/nrfutil-venv/bin/adafruit-nrfutil
  else
    echo "adafruit-nrfutil not found" >&2
    exit 1
  fi
fi

"$NRFUTIL" dfu genpkg --application "$OUT/firmware.hex" --sd-req 0xFFFE "$OUT/firmware.zip"
"$NRFUTIL" dfu serial -pkg "$OUT/firmware.zip" -p "$PORT" -b 115200 -sb
echo "serial DFU finished"
