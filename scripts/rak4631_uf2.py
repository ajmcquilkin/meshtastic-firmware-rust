#!/usr/bin/env python3
"""Pack RAK4631 ELFs into Adafruit nRF52840 UF2 (family 0xADA52840), Intel HEX, or raw bin."""

from __future__ import annotations

import argparse
import struct
import sys
from pathlib import Path

UF2_MAGIC_START0 = 0x0A324655
UF2_MAGIC_START1 = 0x9E5D5157
UF2_MAGIC_END = 0x0AB16F30
UF2_FLAG_FAMILYID = 0x00002000
NRF52840_FAMILY = 0xADA52840
PAYLOAD = 256


def load_elf_segments(path: Path) -> list[tuple[int, bytes]]:
    data = path.read_bytes()
    if data[:4] != b"\x7fELF":
        raise SystemExit(f"{path}: not ELF")
    (ei_class, ei_data) = struct.unpack_from("BB", data, 4)
    if ei_class != 1 or ei_data != 1:
        raise SystemExit(f"{path}: need ELF32 little-endian")
    e_phoff = struct.unpack_from("<I", data, 28)[0]
    e_phentsize, e_phnum = struct.unpack_from("<HH", data, 42)
    segs: list[tuple[int, bytes]] = []
    for i in range(e_phnum):
        off = e_phoff + i * e_phentsize
        p_type, p_offset, p_vaddr, p_paddr, p_filesz, p_memsz, _p_flags, p_align = (
            struct.unpack_from("<IIIIIIII", data, off)
        )
        if p_type != 1 or p_filesz == 0:
            continue
        payload = data[p_offset : p_offset + p_filesz]
        if len(payload) != p_filesz:
            raise SystemExit(f"{path}: truncated PT_LOAD")
        segs.append((p_paddr, payload))
        _ = (p_vaddr, p_memsz, p_align)
    if not segs:
        raise SystemExit(f"{path}: no PT_LOAD")
    segs.sort(key=lambda s: s[0])
    return segs


def pack_uf2(chunks: list[tuple[int, bytes]]) -> bytes:
    blocks: list[tuple[int, bytes]] = []
    for addr, payload in chunks:
        offset = 0
        while offset < len(payload):
            piece = payload[offset : offset + PAYLOAD]
            pad = piece + b"\x00" * (PAYLOAD - len(piece))
            blocks.append((addr + offset, pad))
            offset += PAYLOAD
    out = bytearray()
    total = len(blocks)
    for i, (addr, pad) in enumerate(blocks):
        header = struct.pack(
            "<IIIIIIII",
            UF2_MAGIC_START0,
            UF2_MAGIC_START1,
            UF2_FLAG_FAMILYID,
            addr,
            PAYLOAD,
            i,
            total,
            NRF52840_FAMILY,
        )
        out.extend(header)
        out.extend(pad)
        out.extend(b"\x00" * (476 - PAYLOAD))
        out.extend(struct.pack("<I", UF2_MAGIC_END))
    return bytes(out)


def pack_bin(chunks: list[tuple[int, bytes]]) -> bytes:
    if not chunks:
        return b""
    start = chunks[0][0]
    end = max(addr + len(payload) for addr, payload in chunks)
    buf = bytearray(b"\xff" * (end - start))
    for addr, payload in chunks:
        off = addr - start
        buf[off : off + len(payload)] = payload
    return bytes(buf)


def _ihex_rec(addr16: int, rtype: int, data: bytes) -> str:
    payload = bytes([len(data), (addr16 >> 8) & 0xFF, addr16 & 0xFF, rtype]) + data
    csum = (0x100 - (sum(payload) & 0xFF)) & 0xFF
    return ":" + payload.hex().upper() + f"{csum:02X}"


def pack_ihex(chunks: list[tuple[int, bytes]]) -> str:
    lines: list[str] = []
    ext: int | None = None
    for addr, payload in chunks:
        offset = 0
        while offset < len(payload):
            base = addr + offset
            hi = base >> 16
            if hi != ext:
                lines.append(_ihex_rec(0, 0x04, bytes([(hi >> 8) & 0xFF, hi & 0xFF])))
                ext = hi
            chunk = payload[offset : offset + 16]
            lines.append(_ihex_rec(base & 0xFFFF, 0x00, chunk))
            offset += len(chunk)
    lines.append(":00000001FF")
    return "\n".join(lines) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("elf", nargs="+", type=Path)
    ap.add_argument("-o", "--output", type=Path, required=True)
    ap.add_argument(
        "--format",
        choices=("uf2", "bin", "hex"),
        default="uf2",
        help="uf2 (default), contiguous bin from lowest PT_LOAD, or Intel HEX",
    )
    args = ap.parse_args()
    chunks: list[tuple[int, bytes]] = []
    for elf in args.elf:
        chunks.extend(load_elf_segments(elf))
    chunks.sort(key=lambda s: s[0])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    if args.format == "uf2":
        data = pack_uf2(chunks)
        args.output.write_bytes(data)
        print(f"wrote {args.output} ({len(data)} bytes, {len(data) // 512} blocks)", file=sys.stderr)
    elif args.format == "bin":
        data = pack_bin(chunks)
        args.output.write_bytes(data)
        print(
            f"wrote {args.output} ({len(data)} bytes from {chunks[0][0]:#x})",
            file=sys.stderr,
        )
    else:
        text = pack_ihex(chunks)
        args.output.write_text(text)
        print(f"wrote {args.output} ({len(text)} chars)", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
