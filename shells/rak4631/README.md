# shells/rak4631

nRF52840 Embassy firmware for RAK4631 + RAK13800 (W5100S) + RAK19018 PoE.

Excluded from the host workspace. Own `Cargo.lock` and `[lints]`.

## Hardware map

WisBlock IO SPI to W5100S on **SPIM2** (not SPIM3 — nRF52840 erratum 198 corrupts SPIM3 TX): SCK `P0.03`, MISO `P0.29`, MOSI `P0.30`, CS `P0.26`, RST `P0.21` (WB_IO3), INT `P0.10` (WB_IO6, NFC pad — crate sets `nfc-pins-as-gpio`). `P1.02` (WB_IO2) must be high for 3V3_S.

Adafruit nRF52 + S140 own `0x0..0x26000` and `0xF4000..0x100000`. embassy-boot is the Adafruit application at `0x26000`; ACTIVE `0x2D000` (392K), DFU `0x8F000` (396K).

## Flash

From repo root:

```
./scripts/flash-rak4631.sh
```

That builds both bins, writes `target/rak4631/firmware.uf2` (boot + app), `firmware.hex` (serial DFU), and `active.bin` (Ethernet OTA payload). It copies the UF2 to `/Volumes/RAK4631` when that volume responds, otherwise Adafruit serial DFU on `/dev/cu.usbmodem2401`. Double-tap RESET if the UF2 volume is mounted but I/O hangs.

UF2 family id is `0x239A0029` (stock RAK4631 Adafruit bootloader 0.4.2 VID:PID), and every block's `targetAddr` is 256-byte aligned. Generic `0xADA52840` or ELF `p_paddr` leftovers like `0x270cc` are ignored by ghostfat, so the board stays in MSC.

OTA after the first image is up: `POST /ota` with `Content-Length` ≤ 392K (ACTIVE) and the raw `active.bin` body. The new image pets the 30 s bootloader WDT only after `mark_booted` succeeds (DHCP + W5100S link up). An unconfirmed image is reset by that WDT and reverted by embassy-boot.

## Network

DHCP on W5100S. Then:

- TCP `:80` — `GET /`, `GET /logs`, `POST /send`, `POST /ota` (raw ACTIVE bin, `Content-Length`), `POST /reboot`
- TCP `:4404` — live log stream
- UDP `224.0.0.69:4403` and `239.0.0.69:4403` — protobuf `MeshPacket` (LongFast / `AQ==`)
