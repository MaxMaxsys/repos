#!/usr/bin/env python3
"""Создание образа файловой системы AsterFS (формат 1, 1536 блоков по 512 Б).

Раскладка тома:
    блок 0          суперблок (ASTRFS01)
    блок 1          битовая карта блоков
    блоки 2..65     таблица инодов (128 x 256 Б)
    блоки 66..1535  данные

По умолчанию создаёт демонстрационные каталоги и файлы; дополнительные
файлы задаются ключом --file /путь=хост-файл.

Пример:
    mkfs.py build/fs.img --file /bin/hello=build/hello.exe
"""
import argparse
import struct
import sys
from pathlib import Path

SECTOR = 512
MAGIC = b"ASTRFS01"
VERSION = 1
TOTAL_BLOCKS = 1536
INODE_COUNT = 128
INODE_SIZE = 256
DIRENT_SIZE = 64
NAME_MAX = 56
BITMAP_START = 1
BITMAP_BLOCKS = 1
INODE_START = 2
INODE_BLOCKS = (INODE_COUNT * INODE_SIZE) // SECTOR  # 64
DATA_START = INODE_START + INODE_BLOCKS  # 66
ROOT_INODE = 1
S_IFDIR = 0x4000
S_IFREG = 0x8000
KIND_FILE = 1
KIND_DIR = 2


def align_checksum(words: bytes) -> int:
    return sum(struct.unpack(f"<{len(words) // 4}I", words)) & 0xFFFFFFFF


class Mkfs:
    def __init__(self, label: str = "AsterFS"):
        self.label = label
        self.blocks = [bytearray(SECTOR) for _ in range(TOTAL_BLOCKS)]
        self.bitmap = bytearray(TOTAL_BLOCKS // 8)
        for b in range(DATA_START):
            self.bit_set(b, True)
        self.inodes = [self._empty_inode() for _ in range(INODE_COUNT)]
        root = self.alloc_inode()
        assert root == ROOT_INODE
        self.inodes[root].update(mode=S_IFDIR | 0o755, nlink=1)

    @staticmethod
    def _empty_inode():
        return {
            "mode": 0, "uid": 0, "gid": 0, "nlink": 0, "size": 0, "blocks": 0,
            "flags": 0, "direct": [0] * 12, "indirect": 0,
        }

    # --- битовая карта ---
    def bit_get(self, b: int) -> bool:
        return bool(self.bitmap[b // 8] & (1 << (b % 8)))

    def bit_set(self, b: int, used: bool):
        if used:
            self.bitmap[b // 8] |= 1 << (b % 8)
        else:
            self.bitmap[b // 8] &= ~(1 << (b % 8)) & 0xFF

    def alloc_block(self) -> int:
        for b in range(DATA_START, TOTAL_BLOCKS):
            if not self.bit_get(b):
                self.bit_set(b, True)
                return b
        raise RuntimeError("AsterFS: нет свободных блоков")

    def alloc_inode(self) -> int:
        for i in range(1, INODE_COUNT):
            if self.inodes[i]["mode"] == 0:
                return i
        raise RuntimeError("AsterFS: нет свободных инодов")

    # --- блоки инода ---
    def inode_block(self, ino: int, logical: int):
        inode = self.inodes[ino]
        if logical < 12:
            b = inode["direct"][logical]
            return b if b else None
        idx = logical - 12
        if idx >= SECTOR // 4 or inode["indirect"] == 0:
            return None
        b = struct.unpack_from("<I", self.blocks[inode["indirect"]], idx * 4)[0]
        return b if b else None

    def ensure_block(self, ino: int, logical: int) -> int:
        inode = self.inodes[ino]
        existing = self.inode_block(ino, logical)
        if existing:
            return existing
        if logical < 12:
            b = self.alloc_block()
            inode["direct"][logical] = b
            inode["blocks"] += 1
            return b
        idx = logical - 12
        if idx >= SECTOR // 4:
            raise RuntimeError("AsterFS: файл слишком велик")
        if inode["indirect"] == 0:
            inode["indirect"] = self.alloc_block()
        ib = self.blocks[inode["indirect"]]
        old = struct.unpack_from("<I", ib, idx * 4)[0]
        if old:
            return old
        b = self.alloc_block()
        struct.pack_into("<I", ib, idx * 4, b)
        inode["blocks"] += 1
        return b

    def write_data(self, ino: int, data: bytes):
        inode = self.inodes[ino]
        nblocks = (len(data) + SECTOR - 1) // SECTOR
        for i in range(nblocks):
            b = self.ensure_block(ino, i)
            chunk = data[i * SECTOR:(i + 1) * SECTOR]
            self.blocks[b][:len(chunk)] = chunk
            if len(chunk) < SECTOR:
                self.blocks[b][len(chunk):] = bytes(SECTOR - len(chunk))
        inode["size"] = len(data)

    # --- каталоги ---
    @staticmethod
    def pack_dirent(ino: int, name: str, kind: int) -> bytes:
        nb = name.encode("utf-8")
        if not nb or len(nb) > NAME_MAX or b"/" in nb or b"\0" in nb:
            raise ValueError(f"недопустимое имя: {name!r}")
        return struct.pack("<IBBH56s", ino, len(nb), kind, 0, nb)

    def read_entries(self, dir_ino: int):
        inode = self.inodes[dir_ino]
        out = {}
        for i in range((inode["size"] + SECTOR - 1) // SECTOR):
            b = self.inode_block(dir_ino, i)
            if b is None:
                continue
            blk = self.blocks[b]
            for slot in range(SECTOR // DIRENT_SIZE):
                off = slot * DIRENT_SIZE
                cino, nlen, kind, _res, raw = struct.unpack_from("<IBBH56s", blk, off)
                if cino and nlen <= NAME_MAX:
                    out[raw[:nlen].decode("utf-8")] = cino
        return out

    def add_entry(self, dir_ino: int, name: str, child_ino: int, kind: int):
        entry = self.pack_dirent(child_ino, name, kind)
        inode = self.inodes[dir_ino]
        nblocks = (inode["size"] + SECTOR - 1) // SECTOR
        for i in range(nblocks):
            b = self.inode_block(dir_ino, i)
            if b is None:
                continue
            blk = self.blocks[b]
            for slot in range(SECTOR // DIRENT_SIZE):
                off = slot * DIRENT_SIZE
                if struct.unpack_from("<I", blk, off)[0] == 0:
                    blk[off:off + DIRENT_SIZE] = entry
                    return
        logical = inode["size"] // SECTOR
        b = self.ensure_block(dir_ino, logical)
        inode["size"] = (logical + 1) * SECTOR
        self.blocks[b][:DIRENT_SIZE] = entry

    def resolve(self, path: str) -> int:
        if not path.startswith("/"):
            raise ValueError("путь должен быть абсолютным")
        cur = ROOT_INODE
        for comp in path.split("/"):
            if not comp or comp == ".":
                continue
            entries = self.read_entries(cur)
            if comp not in entries:
                raise FileNotFoundError(path)
            cur = entries[comp]
        return cur

    def split_parent(self, path: str):
        trimmed = path.rstrip("/")
        if not trimmed:
            raise ValueError("недопустимый путь")
        idx = trimmed.rfind("/")
        parent_path = trimmed[:idx] if idx > 0 else "/"
        name = trimmed[idx + 1:]
        parent = self.resolve(parent_path)
        if not (self.inodes[parent]["mode"] & 0xF000) == S_IFDIR:
            raise NotADirectoryError(parent_path)
        if name in self.read_entries(parent):
            raise FileExistsError(path)
        return parent, name

    def mkdir(self, path: str, mode: int = 0o755, uid: int = 0, gid: int = 0) -> int:
        parent, name = self.split_parent(path)
        ino = self.alloc_inode()
        self.inodes[ino].update(mode=S_IFDIR | mode, uid=uid, gid=gid, nlink=1)
        self.add_entry(parent, name, ino, KIND_DIR)
        return ino

    def add_file(self, path: str, data: bytes, mode: int = 0o644, uid: int = 0, gid: int = 0) -> int:
        parent, name = self.split_parent(path)
        ino = self.alloc_inode()
        self.inodes[ino].update(mode=S_IFREG | mode, uid=uid, gid=gid, nlink=1)
        self.write_data(ino, data)
        self.add_entry(parent, name, ino, KIND_FILE)
        return ino

    def build(self) -> bytes:
        # Таблица инодов
        table = bytearray(INODE_BLOCKS * SECTOR)
        for i, inode in enumerate(self.inodes):
            raw = struct.pack(
                "<4H3I12II",
                inode["mode"], inode["uid"], inode["gid"], inode["nlink"],
                inode["size"], inode["blocks"], inode["flags"],
                *inode["direct"], inode["indirect"],
            ).ljust(INODE_SIZE, b"\0")
            table[i * INODE_SIZE:(i + 1) * INODE_SIZE] = raw
        for i in range(INODE_BLOCKS):
            self.blocks[INODE_START + i][:] = table[i * SECTOR:(i + 1) * SECTOR]

        # Битовая карта (блоки после DATA_START, которых нет в карте, не используются)
        map_bytes = bytearray(BITMAP_BLOCKS * SECTOR)
        map_bytes[:len(self.bitmap)] = self.bitmap
        for i in range(BITMAP_BLOCKS):
            self.blocks[BITMAP_START + i][:] = map_bytes[i * SECTOR:(i + 1) * SECTOR]

        free_blocks = sum(1 for b in range(TOTAL_BLOCKS) if not self.bit_get(b))
        free_inodes = sum(1 for i in range(1, INODE_COUNT) if self.inodes[i]["mode"] == 0)

        first = struct.pack(
            "<8s12I",
            MAGIC, VERSION, SECTOR, TOTAL_BLOCKS, INODE_COUNT, DATA_START, ROOT_INODE,
            free_blocks, free_inodes, BITMAP_START, BITMAP_BLOCKS, INODE_START, INODE_BLOCKS,
        )
        assert len(first) == 56
        sb = first + struct.pack("<I", align_checksum(first))
        sb += self.label.encode("utf-8")[:31].ljust(32, b"\0")
        sb = sb.ljust(SECTOR, b"\0")
        self.blocks[0][:] = sb
        return b"".join(self.blocks)


DEFAULT_README = (
    "AsterFS 1.0 - файловая система Aster OS.\n"
    "Том смонтирован ядром Aster Kernel 0.7.\n"
    "Блок 512 байт, суперблок, битовая карта, 128 инодов,\n"
    "12 прямых и 1 косвенный указатель блоков в каждом иноде.\n"
    "Команды: ls, cat, write, mkdir, rm, stat, chmod, df, run.\n"
)
DEFAULT_MOTD = "Добро пожаловать в Aster OS!\n"
DEFAULT_DOCS = (
    "Устройство AsterFS:\n"
    "- блок 0: суперблок (магия ASTRFS01, версия, геометрия, счётчики);\n"
    "- блок 1: битовая карта занятых блоков (1 бит на блок);\n"
    "- блоки 2..65: 128 инодов по 256 байт (mode, uid, gid, размер, указатели);\n"
    "- блоки 66..: данные файлов и записи каталогов по 64 байта.\n"
    "Права доступа хранятся в mode (rwxrwxrwx), владелец - uid/gid.\n"
)
DEFAULT_SECRET = "секрет: файл принадлежит uid 1000, права 0600\n"
DEFAULT_GUIDE = (
    "Добро пожаловать в Aster OS!\n"
    "Это демо-каталог /docs: здесь лежат небольшие подсказки.\n"
    "- Терминал: команда `sh` запускает aster-sh (ring 3), `help` - команды ядра.\n"
    "- Файлы: стрелки выбирают строку, Enter открывает каталог или файл.\n"
    "- Заметки: текст сохраняется кнопкой \"Сохранить\" в AsterFS.\n"
    "- Меню в доке: кнопка \"Демо\" заново открывает этот сценарий.\n"
)
DEFAULT_SH_DOCS = (
    "aster-sh - пользовательская оболочка Aster OS (ring 3, /bin/sh).\n"
    "Команды: help, ls, cat, write, mkdir, rm, cd, pwd, clear, history,\n"
    "run, echo, pid, ticks, uptime, exit.\n"
    "Пример: write /docs/note.txt privet, затем cat /docs/note.txt.\n"
    "Tab дополняет команды и пути, Up/Down листают историю.\n"
)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("output", help="выходной образ (1536 блоков = 768 КиБ)")
    ap.add_argument("--label", default="AsterFS")
    ap.add_argument("--file", action="append", default=[], metavar="PATH=HOST")
    args = ap.parse_args()

    fs = Mkfs(args.label)
    fs.mkdir("/bin")
    fs.mkdir("/etc")
    fs.mkdir("/docs")
    fs.add_file("/readme.txt", DEFAULT_README.encode("utf-8"))
    fs.add_file("/etc/motd", DEFAULT_MOTD.encode("utf-8"))
    fs.add_file("/docs/asterfs.txt", DEFAULT_DOCS.encode("utf-8"))
    fs.add_file("/secret.txt", DEFAULT_SECRET.encode("utf-8"), mode=0o600, uid=1000, gid=1000)
    for spec in args.file:
        if "=" not in spec:
            print(f"error: --file ожидает /путь=файл, получено {spec!r}")
            return 2
        vpath, host = spec.split("=", 1)
        data = Path(host).read_bytes() if host else b""
        ino = fs.add_file(vpath, data)
        print(f"mkfs: {vpath} ← {host} ({len(data)} Б, инод {ino})")
    # Документация для демо-сценария (добавляется после пользовательских --file,
    # чтобы не сдвигать иноды /bin/hello и /bin/sh).
    for path, text in (("/docs/guide.txt", DEFAULT_GUIDE), ("/docs/aster-sh.txt", DEFAULT_SH_DOCS)):
        data = text.encode("utf-8")
        ino = fs.add_file(path, data)
        print(f"mkfs: {path} ({len(data)} Б, инод {ino})")

    image = fs.build()
    assert len(image) == TOTAL_BLOCKS * SECTOR
    out = Path(args.output)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(image)
    used = TOTAL_BLOCKS - sum(1 for b in range(TOTAL_BLOCKS) if not fs.bit_get(b))
    print(f"mkfs: {out} - AsterFS 1.0 «{args.label}», {TOTAL_BLOCKS} блоков x 512 Б, "
          f"занято {used}, свободно {TOTAL_BLOCKS - used}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
