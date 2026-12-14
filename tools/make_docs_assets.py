#!/usr/bin/env python3
"""Снимает скриншоты и гифку для документации (docs/images/).

Запускает свежий образ Aster OS без окна, проходит OOBE, открывает демо-сценарий
и делает стабильные снимки через stop/screendump/cont монитора QEMU.
"""
import os
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

from qemu_probe import Monitor, ppm_to_png

ROOT = Path(__file__).resolve().parent.parent
BUILD = ROOT / "build"
OUT = ROOT / "docs" / "images"


class Session:
    def __init__(self, image: Path, log_path: Path):
        self.tmp = tempfile.TemporaryDirectory(prefix="aster-docs-")
        self.tmpdir = Path(self.tmp.name)
        self.sock = str(self.tmpdir / "monitor.sock")
        self.log_path = log_path
        if log_path.exists():
            log_path.unlink()
        cmd = [
            "qemu-system-x86_64",
            "-drive", f"file={image},format=raw,if=ide,index=0,media=disk",
            "-m", "128M",
            "-display", "none",
            "-no-reboot",
            "-debugcon", f"file:{log_path}",
            "-monitor", f"unix:{self.sock},server,nowait",
        ]
        self.proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        self.mon = Monitor(self.sock)
        deadline = time.time() + 5
        while time.time() < deadline and not os.path.exists(self.sock) and self.proc.poll() is None:
            time.sleep(0.01)
        if not self.mon.connect(3.0):
            raise RuntimeError("не удалось подключиться к монитору QEMU")

    def log(self) -> str:
        try:
            return self.log_path.read_text(errors="replace")
        except OSError:
            return ""

    def wait_for(self, needle: str, timeout: float = 8.0):
        deadline = time.time() + timeout
        while time.time() < deadline:
            if needle in self.log():
                return
            time.sleep(0.03)
        raise TimeoutError(f"в логе нет {needle!r}")

    def key(self, name: str, wait: float = 0.04):
        self.mon.cmd(f"sendkey {name} 30", wait=wait)

    def keys(self, names: list[str], wait: float = 0.035):
        for k in names:
            self.key(k, wait)

    def type_text(self, text: str, wait: float = 0.035):
        names = []
        for ch in text:
            if ch == " ":
                names.append("spc")
            elif ch == "/":
                names.append("slash")
            elif ch == ".":
                names.append("dot")
            elif ch == "-":
                names.append("minus")
            else:
                names.append(ch)
        self.keys(names, wait)

    def move(self, dx: int, dy: int, wait: float = 0.05):
        self.mon.cmd(f"mouse_move {dx} {dy}", wait=wait)

    def click(self, wait: float = 0.08):
        self.mon.cmd("mouse_button 1", wait=0.08)
        self.mon.cmd("mouse_button 0", wait=wait)

    def snap(self, path: Path):
        path.parent.mkdir(parents=True, exist_ok=True)
        ppm = self.tmpdir / "screen.ppm"
        if ppm.exists():
            ppm.unlink()
        self.mon.cmd("stop", wait=0.08)
        self.mon.cmd(f"screendump {ppm}", wait=0.3)
        self.mon.cmd("cont", wait=0.03)
        if not ppm.exists():
            raise RuntimeError(f"screendump не создал {ppm}")
        ppm_to_png(ppm.read_bytes(), path)
        print("snap:", path.relative_to(ROOT))

    def close(self):
        try:
            self.mon.cmd("quit", wait=0.15)
        except Exception:
            pass
        self.mon.close()
        try:
            self.proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        self.tmp.cleanup()


def capture_screens():
    image = BUILD / "docs.img"
    shutil.copyfile(BUILD / "aster.img", image)
    s = Session(image, BUILD / "docs.log")
    try:
        s.wait_for("K: ui oobe start")
        time.sleep(0.35)
        s.snap(OUT / "oobe-1-welcome.png")
        s.key("ret")
        s.wait_for("K: ui oobe step=2")
        time.sleep(0.3)
        s.snap(OUT / "oobe-2-theme.png")
        s.key("ret")
        s.wait_for("K: ui oobe step=3")
        time.sleep(0.3)
        s.snap(OUT / "oobe-3-start.png")
        s.key("ret")
        s.wait_for("K: ui oobe done theme=dark")
        s.wait_for("aster-sh.txt")
        time.sleep(0.55)
        s.snap(OUT / "demo-desktop.png")

        # Показать aster-sh в работе: cat /docs/guide.txt
        s.type_text("cat /docs/guide.txt")
        s.key("ret")
        s.wait_for("K: tty Добро пожаловать в Aster OS!")
        time.sleep(0.25)
        s.snap(OUT / "terminal-aster-sh.png")

        # Файлы: клик по доку «Файлы» (из курсора 506,374 в 404,736)
        s.move(-102, 362)
        s.click()
        s.wait_for("K: ui open app=files")
        time.sleep(0.3)
        s.key("down")
        s.key("down")
        time.sleep(0.2)
        s.snap(OUT / "files.png")

        # Открыть guide.txt в Заметках: курсор (404,736) -> (700,232)
        s.move(296, -504)
        s.click()
        s.wait_for("K: ui files open file=/docs/guide.txt")
        time.sleep(0.45)
        s.snap(OUT / "notes.png")

        # Меню приложений: из (700,232) в центр ячейки «Меню» (692,736)
        s.move(-8, 504)
        s.click()
        time.sleep(0.35)
        s.snap(OUT / "menu.png")
        s.key("esc")
        time.sleep(0.15)
    finally:
        s.close()


def capture_gif():
    src = BUILD / "docs.img"
    image = BUILD / "docs-drag.img"
    shutil.copyfile(src, image)
    frames_dir = BUILD / "docs-gif"
    if frames_dir.exists():
        shutil.rmtree(frames_dir)
    frames_dir.mkdir(parents=True)
    s = Session(image, BUILD / "docs-drag.log")
    try:
        s.wait_for("K: ui demo start")
        s.wait_for("aster-sh.txt")
        time.sleep(0.55)
        # Терминал в демо-раскладке: (36,64,520,430); тащим за заголовок (200,79).
        s.move(-306, -295)
        s.mon.cmd("mouse_button 1", wait=0.12)
        frames = []
        # 18 кадров плавного перетаскивания на +180,+108
        for i in range(1, 19):
            s.move(10, 6, wait=0.05)
            time.sleep(0.025)
            p = frames_dir / f"frame_{i:02d}.png"
            s.snap(p)
            frames.append(p)
        s.mon.cmd("mouse_button 0", wait=0.1)
        time.sleep(0.2)
        final = frames_dir / "frame_19.png"
        s.snap(final)
        frames.append(final)
    finally:
        s.close()

    gif = OUT / "drag.gif"
    delay = "8"
    cmd = [
        "convert",
        "-delay", delay,
        "-loop", "0",
        "-resize", "640x480",
    ] + [str(p) for p in frames] + ["-layers", "Optimize", str(gif)]
    try:
        subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    except Exception:
        subprocess.run(cmd[:-2] + [str(gif)], check=True)
    print("gif:", gif.relative_to(ROOT), gif.stat().st_size, "bytes")


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    capture_screens()
    capture_gif()
    print("готово")


if __name__ == "__main__":
    main()
