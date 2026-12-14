#!/usr/bin/env python3
"""Живое окно Aster OS в браузере: QEMU с VNC + HTTP/WebSocket-мост.

Запускает QEMU (VBE-фреймбуфер 1024x768, без локального окна), отдаёт
страницу с RFB-клиентом (canvas) по HTTP, проксирует VNC через WebSocket
и пересылает мышь (абсолютные координаты) и клавиши в монитор QEMU.

Использование:
    python3 tools/qemu_web.py [--port 4174] [--vnc-display 7] [--mem 128M]
"""
import argparse
import base64
import hashlib
import json
import mmap
import os
import select
import shutil
import signal
import sys
import socket
import struct
import subprocess
import tempfile
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUILD = ROOT / "build"
HTML_FILE = Path(__file__).resolve().parent / "aster_web.html"
WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


class Qemu:
    def __init__(
        self,
        image: Path,
        mem: str,
        vnc_display: int,
        log_file: Path | None = None,
        shm_path: Path | None = None,
    ):
        self.tmp = tempfile.mkdtemp(prefix="aster-web-")
        self.mon_path = os.path.join(self.tmp, "monitor.sock")
        self.vnc_port = 5900 + vnc_display
        self.vnc_display = vnc_display
        self.shm_path = shm_path
        cmd = [
            "qemu-system-x86_64",
            "-drive", f"file={image},format=raw,if=ide,index=0,media=disk",
            "-m", mem,
            "-display", "none",
            "-vnc", f"127.0.0.1:{vnc_display},non-adaptive=on,lossy=off",
            "-monitor", f"unix:{self.mon_path},server,nowait",
            "-no-reboot",
            "-debugcon", f"file:{log_file or (BUILD / 'live.log')}",
        ]
        if shm_path is not None:
            # Общая память для быстрого канала кадров (ivshmem, BAR2 4 МиБ).
            cmd += [
                "-object", f"memory-backend-file,id=asterfb,size=4M,share=on,mem-path={shm_path}",
                "-device", "ivshmem-plain,memdev=asterfb",
            ]
        self.proc = subprocess.Popen(
            cmd,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
        self.mon_lock = threading.Lock()
        self.mon_sock = None
        self.cursor = [506, 374]  # стартовая позиция курсора Aster (mouse::init)
        self.buttons = 0
        deadline = time.time() + 8.0
        while time.time() < deadline:
            if os.path.exists(self.mon_path):
                try:
                    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                    s.connect(self.mon_path)
                    s.settimeout(0.2)
                    self.mon_sock = s
                    break
                except OSError:
                    pass
            if self.proc.poll() is not None:
                err = self.proc.stderr.read().decode(errors="replace") if self.proc.stderr else ""
                raise RuntimeError(f"QEMU завершился: {err.strip()}")
            time.sleep(0.03)
        if not self.mon_sock:
            raise RuntimeError("не удалось подключиться к монитору QEMU")
        # дождаться VNC-порта
        deadline = time.time() + 5.0
        while time.time() < deadline:
            try:
                s = socket.create_connection(("127.0.0.1", self.vnc_port), timeout=0.3)
                s.close()
                break
            except OSError:
                time.sleep(0.05)
        time.sleep(0.1)
        self._drain_monitor()

    def _drain_monitor(self) -> str:
        if not self.mon_sock:
            return ""
        out = b""
        try:
            while True:
                r, _, _ = select.select([self.mon_sock], [], [], 0.0)
                if not r:
                    break
                d = self.mon_sock.recv(65536)
                if not d:
                    break
                out += d
        except OSError:
            pass
        return out.decode(errors="replace")

    def _cmd_locked(self, line: str, wait: float = 0.0):
        if not self.mon_sock:
            return
        self._drain_monitor()
        try:
            self.mon_sock.sendall(line.encode() + b"\n")
        except OSError:
            return
        if wait > 0:
            time.sleep(wait)
        self._drain_monitor()

    def cmd(self, line: str):
        with self.mon_lock:
            self._cmd_locked(line)

    def _move_locked(self, x: int, y: int):
        # Aster ограничивает курсор: x <= 1024-12, y <= 768-19
        x = max(0, min(1024 - 12, x))
        y = max(0, min(768 - 19, y))
        dx = x - self.cursor[0]
        dy = y - self.cursor[1]
        if dx == 0 and dy == 0:
            return
        self.cursor[0], self.cursor[1] = x, y
        # PS/2 мышь теряет часть большого относительного сдвига за один
        # mouse_move: шлём его порциями по 200 px (в пределах 9-битного
        # поля пакета PS/2), давая гостю короткую паузу на обработку IRQ12.
        step = 200
        first = True
        while dx != 0 or dy != 0:
            sx = max(-step, min(step, dx))
            sy = max(-step, min(step, dy))
            dx -= sx
            dy -= sy
            self._cmd_locked(f"mouse_move {sx} {sy}", wait=0.002 if first else 0.003)
            first = False

    def mouse_move(self, x: int, y: int):
        with self.mon_lock:
            self._move_locked(x, y)

    def mouse_button(self, down: bool):
        val = 1 if down else 0
        with self.mon_lock:
            if self.buttons == val:
                return
            self.buttons = val
            self._cmd_locked(f"mouse_button {val}")

    def pointer(self, x, y, down):
        # Перемещение и нажатие одной операцией: клик не промахивается мимо цели.
        with self.mon_lock:
            if x is not None and y is not None:
                self._move_locked(x, y)
            if down is not None:
                val = 1 if down else 0
                if self.buttons != val:
                    self.buttons = val
                    self._cmd_locked(f"mouse_button {val}")

    def key(self, name: str):
        if not name or not all(c.isalnum() or c in "_-" for c in name):
            return
        # Короткое удержание клавиши (30 мс вместо 100) — меньше задержка
        # между нажатиями при быстром наборе.
        self.cmd(f"sendkey {name} 30")

    def stop(self):
        try:
            self.cmd("quit")
        except Exception:
            pass
        try:
            self.proc.wait(timeout=2)
        except Exception:
            self.proc.kill()
        try:
            shutil.rmtree(self.tmp, ignore_errors=True)
        except Exception:
            pass


SHM_MAGIC = 0x41535446  # "ASTF"
SHM_SIZE = 4 * 1024 * 1024
SHM_STRIDE = 1024 * 4
SHM_BUF = 0x2000
SHM_SLOT = 0x100
SHM_W, SHM_H = 1024, 768


class ShmSource:
    """Читает кадры из общей памяти ivshmem, которую пишет ядро Aster OS."""

    def __init__(self, path: Path):
        self.path = path
        self.fd = os.open(str(path), os.O_RDWR)
        self.mm = mmap.mmap(self.fd, SHM_SIZE, access=mmap.ACCESS_WRITE)

    def close(self):
        try:
            self.mm.close()
        except Exception:
            pass
        try:
            os.close(self.fd)
        except OSError:
            pass

    def read_frame(self, last_seq: int, first: bool):
        """Вернуть (seq, payload) очередного готового кадра или None."""
        mm = self.mm
        try:
            if struct.unpack_from("<I", mm, 0)[0] != SHM_MAGIC:
                return None
            seq = struct.unpack_from("<I", mm, 12)[0]
            if seq == 0 or (seq & 1) or seq == last_seq:
                return None
            if seq < last_seq:
                first = True
            need_full = first or last_seq == 0 or seq > last_seq + 2
            rects = []
            if not need_full:
                count = struct.unpack_from("<I", mm, SHM_SLOT)[0]
                if 0 < count <= 508:
                    mv = memoryview(mm)
                    base = SHM_SLOT + 4
                    for i in range(count):
                        x, y, w, h = struct.unpack_from("<4I", mm, base + i * 16)
                        x1 = min(SHM_W, x + w)
                        y1 = min(SHM_H, y + h)
                        if x < SHM_W and y < SHM_H and x1 > x and y1 > y:
                            rects.append((x, y, x1 - x, y1 - y))
                    mv.release()
            if need_full or not rects:
                rects = [(0, 0, SHM_W, SHM_H)]
            head = bytearray(struct.pack("<III", 1, seq, len(rects)))
            for (x, y, w, h) in rects:
                head += struct.pack("<HHHH", x, y, w, h)
            parts = [bytes(head)]
            for (x, y, w, h) in rects:
                for row in range(y, y + h):
                    off = SHM_BUF + row * SHM_STRIDE + x * 4
                    parts.append(mm[off : off + w * 4])
            seq2 = struct.unpack_from("<I", mm, 12)[0]
            if seq2 != seq:
                return None
            payload = b"".join(parts)
            return seq, payload
        except (struct.error, ValueError, OSError):
            return None


class BridgeState:
    """Активное WebSocket-соединение и его пара потоков к VNC."""

    def __init__(self):
        self.lock = threading.Lock()
        self.active = None


STATE = BridgeState()
QEMU: Qemu | None = None
SHM: ShmSource | None = None


def ws_frame(payload: bytes, opcode: int = 0x2) -> bytes:
    n = len(payload)
    head = bytearray([0x80 | opcode])
    if n < 126:
        head.append(n)
    elif n < 65536:
        head.append(126)
        head += struct.pack(">H", n)
    else:
        head.append(127)
        head += struct.pack(">Q", n)
    return bytes(head) + payload


class ActiveBridge:
    def __init__(self, client_sock, client_rfile):
        self.client_sock = client_sock
        self.client_rfile = client_rfile
        self.vnc = None
        self.closed = threading.Event()
        self.send_lock = threading.Lock()

    def send_ws(self, data: bytes):
        with self.send_lock:
            if self.closed.is_set():
                return
            try:
                self.client_sock.sendall(data)
            except OSError:
                self.closed.set()

    def vnc_to_ws(self):
        try:
            while not self.closed.is_set():
                data = self.vnc.recv(262144)
                if not data:
                    break
                self.send_ws(ws_frame(data))
        except OSError:
            pass
        self.close()

    def ws_to_vnc(self):
        r = self.client_rfile
        try:
            while not self.closed.is_set():
                hdr = r.read(2)
                if len(hdr) < 2:
                    break
                b0, b1 = hdr[0], hdr[1]
                opcode = b0 & 0x0F
                masked = b1 & 0x80
                ln = b1 & 0x7F
                if ln == 126:
                    ln = struct.unpack(">H", r.read(2))[0]
                elif ln == 127:
                    ln = struct.unpack(">Q", r.read(8))[0]
                mask = r.read(4) if masked else b""
                payload = r.read(ln) if ln else b""
                if masked and ln:
                    payload = bytes(payload[i] ^ mask[i & 3] for i in range(ln))
                if opcode == 0x8:  # close
                    try:
                        self.send_ws(ws_frame(payload[:2], opcode=0x8))
                    except Exception:
                        pass
                    break
                if opcode == 0x9:  # ping
                    self.send_ws(ws_frame(payload, opcode=0xA))
                    continue
                if opcode in (0x1, 0x2, 0x0) and payload:
                    if self.vnc:
                        self.vnc.sendall(payload)
        except OSError:
            pass
        self.close()

    def close(self):
        if self.closed.is_set() and self.vnc is None:
            return
        self.closed.set()
        for s in (self.vnc, self.client_sock):
            if s:
                try:
                    s.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
                try:
                    s.close()
                except OSError:
                    pass
        self.vnc = None


def open_vnc(port: int) -> socket.socket:
    last = None
    for _ in range(30):
        try:
            s = socket.create_connection(("127.0.0.1", port), timeout=1.0)
            s.settimeout(None)
            s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            return s
        except OSError as e:
            last = e
            time.sleep(0.05)
    raise last or OSError("VNC connection failed")


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        pass

    def _write(self, data: bytes):
        # Браузер часто обрывает фоновые запросы ввода (fetch без ожидания
        # ответа, перезагрузка вкладки) — это нормально, не шумим трейсбеками.
        try:
            self.wfile.write(data)
            return True
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError, OSError):
            self.close_connection = True
            return False

    def _json(self, code: int, obj):
        data = json.dumps(obj).encode()
        try:
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError, OSError):
            self.close_connection = True
            return
        self._write(data)

    def _html(self, data: bytes):
        try:
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError, OSError):
            self.close_connection = True
            return
        self._write(data)

    def do_GET(self):
        url = urllib.parse.urlparse(self.path)
        if url.path in ("/", "/index.html"):
            try:
                self._html(HTML_FILE.read_bytes())
            except OSError as e:
                self.send_error(500, str(e))
            return
        if url.path == "/status":
            self._json(200, {
                "ok": QEMU is not None and QEMU.proc.poll() is None,
                "cursor": QEMU.cursor if QEMU else None,
                "vnc_port": QEMU.vnc_port if QEMU else None,
                "shm": SHM is not None,
            })
            return
        if url.path == "/config":
            self._json(200, {
                "shm": SHM is not None,
                "width": SHM_W,
                "height": SHM_H,
            })
            return
        if url.path == "/favicon.ico":
            self.send_response(204)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if url.path in ("/mouse", "/button", "/key"):
            self._input(url.path, urllib.parse.parse_qs(url.query))
            return
        if url.path == "/ws" and self.headers.get("Upgrade", "").lower() == "websocket":
            self.handle_ws()
            return
        if url.path == "/ws_fb" and self.headers.get("Upgrade", "").lower() == "websocket":
            self.handle_ws_fb()
            return
        self.send_error(404)

    def _input(self, path: str, qs: dict):
        try:
            if path == "/mouse":
                x = int(float(qs.get("x", ["0"])[0]))
                y = int(float(qs.get("y", ["0"])[0]))
                QEMU.mouse_move(x, y)
            elif path == "/button":
                down_s = qs.get("down", [None])[0]
                down = None if down_s is None else (down_s == "1")
                x = qs.get("x", [None])[0]
                y = qs.get("y", [None])[0]
                QEMU.pointer(
                    int(float(x)) if x is not None else None,
                    int(float(y)) if y is not None else None,
                    down,
                )
            elif path == "/key":
                name = qs.get("name", [""])[0]
                QEMU.key(name)
            else:
                self.send_error(404)
                return
        except Exception as e:
            self._json(500, {"ok": False, "error": str(e)})
            return
        self._json(200, {"ok": True})

    def do_POST(self):
        url = urllib.parse.urlparse(self.path)
        if url.path in ("/mouse", "/button", "/key"):
            self._input(url.path, urllib.parse.parse_qs(url.query))
            return
        self.send_error(404)

    def _accept_ws(self) -> bool:
        key = self.headers.get("Sec-WebSocket-Key", "")
        accept = base64.b64encode(hashlib.sha1((key + WS_GUID).encode()).digest()).decode()
        try:
            self.send_response(101, "Switching Protocols")
            self.send_header("Upgrade", "websocket")
            self.send_header("Connection", "Upgrade")
            self.send_header("Sec-WebSocket-Accept", accept)
            self.end_headers()
        except OSError:
            return False
        # BaseHTTPRequestHandler мог буферизовать данные — работаем с rfile/wfile напрямую
        self.close_connection = True
        try:
            self.connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        except OSError:
            pass
        return True

    def handle_ws_fb(self):
        if SHM is None:
            self.send_error(404)
            return
        if not self._accept_ws():
            return
        sock = self.connection
        closed = threading.Event()

        def reader():
            try:
                while not closed.is_set():
                    data = sock.recv(1024)
                    if not data:
                        break
            except OSError:
                pass
            closed.set()

        threading.Thread(target=reader, daemon=True).start()
        last_seq = 0
        first = True
        try:
            while not closed.is_set():
                res = SHM.read_frame(last_seq, first)
                if res is None:
                    time.sleep(0.002)
                    continue
                last_seq, payload = res
                first = False
                sock.sendall(ws_frame(payload))
        except OSError:
            pass
        finally:
            closed.set()
            try:
                sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def handle_ws(self):
        if not self._accept_ws():
            return
        with STATE.lock:
            if STATE.active:
                STATE.active.close()
                STATE.active = None
            bridge = ActiveBridge(self.connection, self.rfile)
            try:
                bridge.vnc = open_vnc(QEMU.vnc_port)
            except Exception:
                bridge.close()
                return
            STATE.active = bridge
        t1 = threading.Thread(target=bridge.vnc_to_ws, daemon=True)
        t2 = threading.Thread(target=bridge.ws_to_vnc, daemon=True)
        t1.start()
        t2.start()
        t1.join()
        t2.join()


def main() -> int:
    global QEMU, SHM
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=4174)
    ap.add_argument("--vnc-display", type=int, default=7)
    ap.add_argument("--mem", default="128M")
    ap.add_argument("--image", default=str(BUILD / "aster.img"))
    ap.add_argument("--no-qemu", action="store_true", help="не запускать QEMU (уже запущен)")
    ap.add_argument("--no-shm", action="store_true", help="отключить быстрый канал кадров ivshmem (только VNC)")
    ap.add_argument("--open", action="store_true", help="открыть страницу в браузере")
    args = ap.parse_args()

    image = Path(args.image)
    if not args.no_qemu:
        if not image.exists():
            print("error: нет образа; сначала выполните make image")
            return 1
        live = BUILD / f"live-{args.port}.img"
        log_file = BUILD / f"live-{args.port}.log"
        BUILD.mkdir(exist_ok=True)
        shutil.copyfile(image, live)
        shm_path = None
        if not args.no_shm:
            shm_path = BUILD / f"shm-{args.port}.bin"
            try:
                with open(shm_path, "wb") as f:
                    f.write(b"\0" * SHM_BUF)
                    f.truncate(SHM_SIZE)
            except OSError as e:
                print(f"warning: общая память недоступна ({e}); остаётся VNC")
                shm_path = None
        try:
            QEMU = Qemu(live, args.mem, args.vnc_display, log_file, shm_path)
        except RuntimeError as e:
            print(f"error: не удалось запустить QEMU: {e}")
            print(f"hint: порт VNC {5900 + args.vnc_display} может занимать старый экземпляр; остановите его или укажите --vnc-display")
            return 1
        if shm_path is not None:
            try:
                SHM = ShmSource(shm_path)
            except OSError as e:
                print(f"warning: не удалось открыть общую память ({e}); остаётся VNC")
                SHM = None
        print(f"QEMU запущен: VNC 127.0.0.1:{QEMU.vnc_port}, образ {live}" + (", канал кадров ivshmem" if SHM else ""))

    def _term(signum, frame):
        if QEMU:
            QEMU.stop()
        if SHM:
            SHM.close()
        sys.exit(0)

    signal.signal(signal.SIGTERM, _term)
    signal.signal(signal.SIGINT, _term)

    class QuietServer(ThreadingHTTPServer):
        daemon_threads = True

        def handle_error(self, request, client_address):
            exc = sys.exc_info()[1]
            if isinstance(exc, (BrokenPipeError, ConnectionResetError, ConnectionAbortedError)):
                return
            super().handle_error(request, client_address)

    try:
        server = QuietServer(("127.0.0.1", args.port), Handler)
    except OSError as e:
        print(f"error: порт {args.port} занят ({e}); вероятно, уже запущен другой экземпляр — остановите его или укажите --port")
        if QEMU:
            QEMU.stop()
        return 1
    url = f"http://localhost:{args.port}/"
    print(f"Aster OS: откройте {url}")
    if args.open and (os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY")):
        try:
            subprocess.Popen(
                ["xdg-open", url],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
            )
        except OSError:
            pass
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        if QEMU:
            QEMU.stop()
        if SHM:
            SHM.close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
