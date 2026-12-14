#!/usr/bin/env python3
"""Сборка загрузочного образа Aster OS (raw, 1.44 МиБ).

Раскладка диска (сектор 512 байт):
    LBA 0            stage1 (MBR, 512 байт)
    LBA 1..192       stage2 (резерв 96 КиБ)
    LBA 193          заголовок ядра KernelHeader (512 байт)
    LBA 194..        образ ядра (плоский бинарник, грузится по 0x100000)
    далее            заголовок модуля init (512 байт, магия ASTRINIT)
    далее            образ init (плоский бинарник, грузится по 0x300000)
    LBA 768..2303    файловая система AsterFS (1536 блоков по 512 байт)
"""
import struct
import sys
from pathlib import Path

SECTOR = 512
STAGE2_LBA = 1
STAGE2_MAX_SECTORS = 192
KERNEL_HDR_LBA = 193
KERNEL_LBA = 194
IMAGE_SECTORS = 2880  # 1.44 МиБ
KERNEL_HDR_MAGIC = b"ASTRKRNL"
KERNEL_HDR_VERSION = 1
KERNEL_LOAD_ADDR = 0x100000
INIT_MODULE_MAGIC = b"ASTRINIT"
INIT_MODULE_VERSION = 1
INIT_LOAD_ADDR = 0x300000
FS_LBA = 768
FS_SECTORS = 1536


def checksum(data: bytes) -> int:
    return sum(data) & 0xFFFFFFFF


def main() -> int:
    if len(sys.argv) != 7:
        print("usage: mkimage.py <stage1.bin> <stage2.bin> <kernel.bin> <init.bin> <fs.img> <out.img>")
        return 2
    stage1_p, stage2_p, kernel_p, init_p, fs_p, out_p = map(Path, sys.argv[1:7])
    stage1 = stage1_p.read_bytes()
    stage2 = stage2_p.read_bytes()
    kernel = kernel_p.read_bytes()
    init = init_p.read_bytes()
    fs = fs_p.read_bytes()

    if len(stage1) != SECTOR:
        print(f"error: stage1 must be exactly {SECTOR} bytes, got {len(stage1)}")
        return 1
    if stage1[-2:] != b"\x55\xaa":
        print("error: stage1 has no 0x55AA boot signature")
        return 1
    if len(stage2) > STAGE2_MAX_SECTORS * SECTOR:
        print(f"error: stage2 is {len(stage2)} bytes, max {STAGE2_MAX_SECTORS * SECTOR}")
        return 1
    if len(kernel) == 0:
        print("error: empty kernel image")
        return 1
    if len(init) == 0:
        print("error: empty init module image")
        return 1
    if len(fs) != FS_SECTORS * SECTOR:
        print(f"error: AsterFS image must be {FS_SECTORS * SECTOR} bytes, got {len(fs)}")
        return 1

    header = struct.pack(
        "<8sIIQQII",
        KERNEL_HDR_MAGIC,
        KERNEL_HDR_VERSION,
        0,  # entry_offset (точка входа — первый байт образа)
        KERNEL_LOAD_ADDR,
        len(kernel),
        checksum(kernel),
        0,  # flags
    )
    header = header.ljust(SECTOR, b"\0")

    init_header = struct.pack(
        "<8sIIQQII",
        INIT_MODULE_MAGIC,
        INIT_MODULE_VERSION,
        0,  # entry_offset
        INIT_LOAD_ADDR,
        len(init),
        checksum(init),
        0,  # flags
    ).ljust(SECTOR, b"\0")

    kernel_offset = KERNEL_LBA * SECTOR
    kernel_sectors = (len(kernel) + SECTOR - 1) // SECTOR
    init_hdr_lba = KERNEL_LBA + kernel_sectors
    init_offset = (init_hdr_lba + 1) * SECTOR
    if init_offset + len(init) > FS_LBA * SECTOR:
        print("error: kernel + init do not fit into image before AsterFS")
        return 1
    fs_offset = FS_LBA * SECTOR
    if fs_offset + len(fs) > IMAGE_SECTORS * SECTOR:
        print("error: AsterFS does not fit into image")
        return 1

    image = bytearray(IMAGE_SECTORS * SECTOR)
    image[0:SECTOR] = stage1
    image[STAGE2_LBA * SECTOR : STAGE2_LBA * SECTOR + len(stage2)] = stage2
    image[KERNEL_HDR_LBA * SECTOR : KERNEL_HDR_LBA * SECTOR + SECTOR] = header
    image[kernel_offset : kernel_offset + len(kernel)] = kernel
    image[init_hdr_lba * SECTOR : init_hdr_lba * SECTOR + SECTOR] = init_header
    image[init_offset : init_offset + len(init)] = init
    image[fs_offset : fs_offset + len(fs)] = fs

    out_p.parent.mkdir(parents=True, exist_ok=True)
    out_p.write_bytes(image)
    print(
        f"image: {out_p} ({len(image)} bytes)\n"
        f"  stage1 : {len(stage1)} B @ LBA 0\n"
        f"  stage2 : {len(stage2)} B @ LBA {STAGE2_LBA} ({len(stage2) // SECTOR + 1} sectors)\n"
        f"  kheader: 512 B @ LBA {KERNEL_HDR_LBA}\n"
        f"  kernel : {len(kernel)} B @ LBA {KERNEL_LBA}, load 0x{KERNEL_LOAD_ADDR:x}, "
        f"checksum 0x{checksum(kernel):08x}\n"
        f"  iheader: 512 B @ LBA {init_hdr_lba}\n"
        f"  init   : {len(init)} B @ LBA {init_hdr_lba + 1}, load 0x{INIT_LOAD_ADDR:x}, "
        f"checksum 0x{checksum(init):08x}\n"
        f"  asterfs: {len(fs)} B @ LBA {FS_LBA} ({FS_SECTORS} blocks)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
