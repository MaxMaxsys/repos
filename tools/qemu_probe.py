#!/usr/bin/env python3
"""Запуск образа Aster OS в QEMU, снятие экранов VGA, ввод с клавиатуры и
проверка debugcon-лога.

Пример:
    qemu_probe.py build/aster.img --debug build/debug.log \
        --shot-at 1.2:build/shot-stage2.png \
        --keys-at 2.2:h e l p ret --shot-at 3.5:build/shot-kernel.png \
        --total 4.0 --expect "S2: jumping to kernel" --expect "K: boot ok"

Экран снимается через монитор QEMU (`screendump`, формат PPM) и переводится
в PNG на чистом Python (zlib/struct), без внешних зависимостей.
Клавиши отправляются через монитор (`sendkey`) — так работают IRQ1 и PS/2.
"""
import argparse
import os
import socket
import struct
import subprocess
import tempfile
import time
import zlib
from pathlib import Path


def ppm_to_png(ppm: bytes, png_path: Path) -> tuple[int, int]:
    """Конвертирует бинарный PPM (P6) в PNG без внешних зависимостей."""
    if not ppm.startswith(b"P6"):
        raise ValueError("not a P6 PPM")
    pos = 2
    tokens = []
    while len(tokens) < 3:
        while ppm[pos : pos + 1] in b" \t\r\n":
            pos += 1
        if ppm[pos : pos + 1] == b"#":
            while ppm[pos : pos + 1] not in b"\r\n":
                pos += 1
            continue
        start = pos
        while ppm[pos : pos + 1] not in b" \t\r\n":
            pos += 1
        tokens.append(int(ppm[start:pos]))
    pos += 1  # единственный пробельный символ после maxval
    w, h, maxv = tokens
    assert maxv == 255
    rgb = ppm[pos : pos + w * h * 3]

    def chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    raw = bytearray()
    stride = w * 3
    for y in range(h):
        raw.append(0)
        raw += rgb[y * stride : (y + 1) * stride]
    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(bytes(raw), 9))
    png += chunk(b"IEND", b"")
    png_path.parent.mkdir(parents=True, exist_ok=True)
    png_path.write_bytes(png)
    return w, h


class Monitor:
    """Постоянное подключение к монитору QEMU (unix-сокет)."""

    def __init__(self, path: str):
        self.path = path
        self.sock: socket.socket | None = None

    def connect(self, timeout: float = 3.0) -> bool:
        deadline = time.time() + timeout
        while time.time() < deadline:
            try:
                s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                s.settimeout(2)
                s.connect(self.path)
                self.sock = s
                time.sleep(0.12)
                self._drain()
                return True
            except OSError:
                time.sleep(0.02)
        return False

    def _drain(self, wait: float = 0.01) -> str:
        if not self.sock:
            return ""
        out = b""
        self.sock.settimeout(wait)
        try:
            while True:
                d = self.sock.recv(65536)
                if not d:
                    break
                out += d
        except (socket.timeout, OSError):
            pass
        return out.decode(errors="replace")

    def cmd(self, line: str, wait: float = 0.03) -> str:
        if not self.sock:
            return ""
        try:
            self.sock.sendall(line.encode() + b"\n")
        except OSError:
            return ""
        time.sleep(wait)
        return self._drain()

    def close(self):
        if self.sock:
            try:
                self.sock.close()
            except OSError:
                pass
            self.sock = None


def parse_events(args) -> list[tuple[float, str, object]]:
    events: list[tuple[float, str, object]] = []
    for v in args.shot_at:
        t, path = v.split(":", 1)
        events.append((float(t), "shot", path))
    if args.shot:
        events.append((args.delay, "shot", args.shot))
    for v in args.keys_at:
        t, keys = v.split(":", 1)
        events.append((float(t), "keys", keys.split()))
    for v in args.monitor_at:
        t, mcmd = v.split(":", 1)
        events.append((float(t), "monitor", mcmd))
    events.sort(key=lambda e: e[0])
    return events


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("image")
    ap.add_argument("--debug", default="build/debug.log")
    ap.add_argument("--shot", default="", help="одиночный снимок экрана (см. --delay)")
    ap.add_argument("--delay", type=float, default=1.2, help="секунд до снятия --shot")
    ap.add_argument("--shot-at", action="append", default=[], help="TIME:PATH — снимок в момент TIME")
    ap.add_argument("--keys-at", action="append", default=[], help="TIME:KEYS — sendkey (напр. '2.0:h e l p ret')")
    ap.add_argument("--monitor-at", action="append", default=[], help="TIME:CMD — команда монитора QEMU (напр. '2.0:mouse_move 120 60')")
    ap.add_argument("--total", type=float, default=0.0, help="секунд до остановки QEMU (0 — после последнего события + 0.5)")
    ap.add_argument("--mem", default="128M")
    ap.add_argument("--expect", action="append", default=[])
    ap.add_argument("--no-reboot", action="store_true", default=True)
    ap.add_argument("--extra", action="append", default=[], help="доп. аргументы QEMU")
    args = ap.parse_args()

    events = parse_events(args)
    total = args.total if args.total > 0 else (events[-1][0] + 0.5 if events else 2.0)

    debug_path = Path(args.debug)
    debug_path.parent.mkdir(parents=True, exist_ok=True)
    if debug_path.exists():
        debug_path.unlink()

    exited_early = False
    with tempfile.TemporaryDirectory(prefix="aster-qemu-") as tmp:
        sock = os.path.join(tmp, "monitor.sock")
        cmd = [
            "qemu-system-x86_64",
            "-drive", f"file={args.image},format=raw,if=ide,index=0,media=disk",
            "-m", args.mem,
            "-display", "none",
            "-no-reboot",
            "-debugcon", f"file:{debug_path}",
            "-monitor", f"unix:{sock},server,nowait",
        ] + args.extra
        proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        t0 = time.time()
        mon = Monitor(sock)
        try:
            while time.time() - t0 < 5.0 and not os.path.exists(sock) and proc.poll() is None:
                time.sleep(0.005)
            if proc.poll() is not None and not os.path.exists(sock):
                exited_early = True
                print("warning: QEMU exited before the monitor socket appeared")
            elif not mon.connect(3.0):
                print("warning: не удалось подключиться к монитору QEMU")

            for t, kind, payload in events:
                wait = t - (time.time() - t0)
                if wait > 0:
                    time.sleep(wait)
                if proc.poll() is not None:
                    exited_early = True
                    print(f"event at {t:.2f}s skipped ({kind}: QEMU exited early)")
                    break
                if kind == "shot":
                    path = str(payload)
                    ppm_path = os.path.join(tmp, "screen.ppm")
                    if os.path.exists(ppm_path):
                        os.unlink(ppm_path)
                    mon.cmd(f"screendump {ppm_path}", wait=0.35)
                    if os.path.exists(ppm_path):
                        w, h = ppm_to_png(Path(ppm_path).read_bytes(), Path(path))
                        print(f"screenshot: {path} ({w}x{h})")
                    else:
                        print(f"screenshot: FAILED {path} (no ppm produced)")
                elif kind == "monitor":
                    mon.cmd(str(payload), wait=0.05)
                    print(f"monitor at {t:.2f}s: {payload}")
                elif kind == "keys":
                    keys = payload
                    for k in keys:
                        mon.cmd(f"sendkey {k}", wait=0.035)
                    print(f"keys at {t:.2f}s: {' '.join(keys)}")

            rest = total - (time.time() - t0)
            if rest > 0 and not exited_early:
                time.sleep(rest)
            if not exited_early:
                mon.cmd("quit", wait=0.1)
        finally:
            mon.close()
            try:
                proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()

    log = debug_path.read_text(errors="replace") if debug_path.exists() else ""
    print("--- debugcon ---")
    print(log if log else "(пусто)")
    ok = not exited_early
    for e in args.expect:
        found = e in log
        print(f"expect {e!r}: {'OK' if found else 'MISSING'}")
        ok = ok and found
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
