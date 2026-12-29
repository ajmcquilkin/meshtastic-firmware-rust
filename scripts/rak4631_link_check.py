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
APP_ORIGIN = 0x2D000
APP_END = 0x8F000


def load_paddrs(path: Path) -> list[tuple[int, int]]:
    data = path.read_bytes()
    if data[:4] != b"\x7fELF":
        raise SystemExit(f"{path}: not ELF")
    e_phoff = struct.unpack_from("<I", data, 28)[0]
    e_phentsize, e_phnum = struct.unpack_from("<HH", data, 42)
    segs: list[tuple[int, int]] = []
    for i in range(e_phnum):
        off = e_phoff + i * e_phentsize
        p_type, _p_offset, _p_vaddr, p_paddr, p_filesz, _p_memsz, _p_flags, _p_align = (
            struct.unpack_from("<IIIIIIII", data, off)
        )
        if p_type != 1 or p_filesz == 0:
            continue
        segs.append((p_paddr, p_filesz))
    if not segs:
        raise SystemExit(f"{path}: no PT_LOAD")
    return segs


def check(path: Path, origin: int, end: int, name: str) -> None:
    segs = load_paddrs(path)
    start = min(s[0] for s in segs)
    last = max(s[0] + s[1] for s in segs)
    if start != origin:
        raise SystemExit(f"{name}: PT_LOAD starts at {start:#x}, expected {origin:#x}")
    if last > end:
        raise SystemExit(f"{name}: PT_LOAD ends at {last:#x}, limit {end:#x}")
    print(f"{name}: {start:#x}..{last:#x} ok")


def main() -> int:
    check(TARGET / "mesh-rak4631-boot", BOOT_ORIGIN, BOOT_END, "boot")
    check(TARGET / "mesh-rak4631", APP_ORIGIN, APP_END, "app")
    return 0


if __name__ == "__main__":
    sys.exit(main())
