#!/usr/bin/env python3
"""Fail unless rak4631 boot/app ELFs land in the Adafruit + embassy-boot map."""

from __future__ import annotations

import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGET = (
    ROOT
    / "shells"
    / "rak4631"
    / "target"
    / "thumbv7em-none-eabihf"
    / "debug"
)

# Adafruit nRF52 + S140: app base 0x26000. embassy-boot 24K, state 4K, ACTIVE 392K.
BOOT_ORIGIN = 0x26000
BOOT_END = 0x2C000
BOOT_FLASH_MAX = BOOT_END - BOOT_ORIGIN
APP_ORIGIN = 0x2D000
APP_END = 0x8F000
APP_FLASH_MAX = APP_END - APP_ORIGIN
RAM_BASE = 0x20000000
BOOT_RAM_MAX = 64 * 1024
APP_RAM_MAX = 256 * 1024


def load_phdrs(path: Path) -> list[tuple[int, int, int, int]]:
    data = path.read_bytes()
    if data[:4] != b"\x7fELF":
        raise SystemExit(f"{path}: not ELF")
    e_phoff = struct.unpack_from("<I", data, 28)[0]
    e_phentsize, e_phnum = struct.unpack_from("<HH", data, 42)
    segs: list[tuple[int, int, int, int]] = []
    for i in range(e_phnum):
        off = e_phoff + i * e_phentsize
        p_type, _p_offset, p_vaddr, p_paddr, p_filesz, p_memsz, _p_flags, _p_align = (
            struct.unpack_from("<IIIIIIII", data, off)
        )
        if p_type != 1:
            continue
        segs.append((p_paddr, p_vaddr, p_filesz, p_memsz))
    if not segs:
        raise SystemExit(f"{path}: no PT_LOAD")
    return segs


def check(path: Path, origin: int, end: int, flash_max: int, ram_max: int, name: str) -> None:
    segs = load_phdrs(path)
    flash = [(paddr, filesz) for paddr, _vaddr, filesz, _memsz in segs if filesz and paddr < RAM_BASE]
    if not flash:
        raise SystemExit(f"{name}: no flash PT_LOAD")
    start = min(s[0] for s in flash)
    last = max(s[0] + s[1] for s in flash)
    if start != origin:
        raise SystemExit(f"{name}: PT_LOAD starts at {start:#x}, expected {origin:#x}")
    if last > end:
        raise SystemExit(f"{name}: PT_LOAD ends at {last:#x}, limit {end:#x}")
    flash_bytes = last - start
    ram_bytes = sum(memsz for _paddr, vaddr, _filesz, memsz in segs if vaddr >= RAM_BASE)
    if ram_bytes > ram_max:
        raise SystemExit(f"{name}: RAM {ram_bytes} exceeds {ram_max}")
    print(
        f"{name}: flash {start:#x}..{last:#x} {flash_bytes} / {flash_max} bytes; "
        f"RAM {ram_bytes} / {ram_max} bytes"
    )


def main() -> int:
    check(
        TARGET / "mesh-rak4631-boot",
        BOOT_ORIGIN,
        BOOT_END,
        BOOT_FLASH_MAX,
        BOOT_RAM_MAX,
        "boot",
    )
    check(
        TARGET / "mesh-rak4631",
        APP_ORIGIN,
        APP_END,
        APP_FLASH_MAX,
        APP_RAM_MAX,
        "app",
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
