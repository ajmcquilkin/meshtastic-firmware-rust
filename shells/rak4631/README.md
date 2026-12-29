# shells/rak4631

nRF52840 Embassy firmware for RAK4631 + RAK13800 (W5100S) + RAK19018 PoE.

Excluded from the host workspace. Own `Cargo.lock` and `[lints]`.

## Hardware map

WisBlock IO SPI to W5100S on **SPIM2** (not SPIM3 — nRF52840 erratum 198 corrupts SPIM3 TX): SCK `P0.03`, MISO `P0.29`, MOSI `P0.30`, CS `P0.26`, RST `P0.21` (WB_IO3), INT `P0.10` (WB_IO6, NFC pad — crate sets `nfc-pins-as-gpio`). `P1.02` (WB_IO2) must be high for 3V3_S.

On-board SX1262 on **SPIM1** (`TWISPI1`; Meshtastic `variants/nrf52840/rak4631/variant.h`): SCK `P1.11`, MOSI `P1.12`, MISO `P1.13`, NSS `P1.10`, RESET `P1.06`, BUSY `P1.14`, DIO1 `P1.15`, antenna power `P1.05`. DIO2 is RF switch (do not drive `P1.07` / TXEN). DIO3 is 1.8 V TCXO. US LongFast: 906.875 MHz, SF11, BW250, CR 4/5, sync `0x2b` → SX126x `0x24B4`, preamble 16. LoRa TX is **inhibited** until the control interface arms it (`POST /lora/tx` body `arm`, or PhoneAPI `AdminMessage.set_config` `lora.tx_enabled`; needs an antenna). UDP mesh TX is unaffected.

Adafruit nRF52 + S140 own `0x0..0x26000` and `0xF4000..0x100000`. embassy-boot is the Adafruit application at `0x26000`; ACTIVE `0x2D000` (392K), DFU `0x8F000` (396K).

App USB CDC-ACM (VID:PID `1209:4631`) is independent of the Adafruit UF2 bootloader's USB.

## Flash

From repo root:

```
./scripts/flash-rak4631.sh
```

That builds both bins, writes `target/rak4631/firmware.uf2` (boot + app), `firmware.hex` (serial DFU), and `active.bin` (unsigned ACTIVE payload). It copies the UF2 to `/Volumes/RAK4631` when that volume responds, otherwise Adafruit serial DFU on `/dev/cu.usbmodem2401`. Double-tap RESET if the UF2 volume is mounted but I/O hangs.

UF2 family id is `0x239A0029` (stock RAK4631 Adafruit bootloader 0.4.2 VID:PID), and every block's `targetAddr` is 256-byte aligned. Generic `0xADA52840` or ELF `p_paddr` leftovers like `0x270cc` are ignored by ghostfat, so the board stays in MSC.

## Signed OTA

Every HTTP and USB update is a MOTA frame: 80-byte header (`MOTA` + version + image length + CRC-32 + 64-byte Ed25519 signature) then raw `active.bin`. embassy-boot hashes the image with SHA-512 and `verify_and_mark_updated` checks Ed25519 over that 64-byte digest. Unsigned, truncated, oversized, CRC-mismatched, or tampered images never call `mark_updated`.

The first upgrade onto this firmware is the exception: the currently running unsigned HTTP `/ota` on `192.168.2.5` still accepts raw `active.bin`. POST this image unsigned once, wait for `boot confirmed` on `:4404`, then use only signed MOTA frames.

Sign / send (stdlib Python 3):

```
# once, off-repo:
./scripts/ota-usb keygen
# production builds:
OTA_VERIFY_PUBKEY=~/.config/meshtastic-rust/ota-signing.pub cargo build ...
# CI / bring-up uses shells/rak4631/keys/dev.pub (DEV only).

./scripts/ota-usb sign target/rak4631/active.bin
./scripts/ota-usb http http://192.168.2.5/ota target/rak4631/active.bin
./scripts/ota-usb send --port /dev/ttyACM0 target/rak4631/active.bin
```

Private key: `$OTA_SIGNING_KEY` or `~/.config/meshtastic-rust/ota-signing.key` (32-byte seed). Never commit it. Public key: `$OTA_VERIFY_PUBKEY` (32 raw bytes) or `shells/rak4631/keys/dev.pub`.

The new image pets the 30 s bootloader WDT only after `mark_booted` succeeds (DHCP + W5100S link up). An unconfirmed image is reset by that WDT and reverted by embassy-boot.

## Network

DHCP on W5100S. Then:

- TCP `:80` — thin HTTP adapter over the same control interface: `GET /`, `GET /logs`, `POST /send`, `POST /lora/tx` (`arm` / `inhibit`), `POST /ota` (MOTA frame, `Content-Length`), `POST /reboot`
- TCP `:4404` — live log stream, or framed PhoneAPI (`0x94 0xC3` `ToRadio`/`FromRadio`) if the client starts with that magic
- USB CDC-ACM — MOTA OTA (`scripts/ota-usb`) or framed PhoneAPI; first bytes demux
- UDP `224.0.0.69:4403` and `239.0.0.69:4403` — protobuf `MeshPacket` (LongFast / `AQ==`)
- LoRa SX1262 — raw Meshtastic frames; `MuxRadio` fans TX to both, router history dedups RX echo
