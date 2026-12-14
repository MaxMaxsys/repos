#!/usr/bin/env python3
"""Упаковка плоского бинарника пользовательской программы в формат AsterEXE.

Заголовок 40 байт (little-endian):
    magic[8]="ASTREXE\\0", version u32=1, header_size u32=40,
    load_addr u64=0x200000, size u64, checksum u32, flags u32
"""
import struct
import sys
from pathlib import Path

EXE_MAGIC = b"ASTREXE\0"
EXE_VERSION = 1
EXE_HEADER_SIZE = 40
USER_BASE = 0x200000


def checksum(data: bytes) -> int:
    return sum(data) & 0xFFFFFFFF


def main() -> int:
    if len(sys.argv) != 3:
        print("usage: mkexe.py <in.bin> <out.exe>")
        return 2
    src = Path(sys.argv[1]).read_bytes()
    if not src:
        print("error: пустой бинарник")
        return 1
    header = struct.pack(
        "<8sIIQQII",
        EXE_MAGIC, EXE_VERSION, EXE_HEADER_SIZE, USER_BASE, len(src), checksum(src), 0,
    )
    assert len(header) == EXE_HEADER_SIZE
    Path(sys.argv[2]).write_bytes(header + src)
    print(f"mkexe: {sys.argv[2]} ({len(header) + len(src)} Б, код {len(src)} Б, сумма 0x{checksum(src):08x})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
