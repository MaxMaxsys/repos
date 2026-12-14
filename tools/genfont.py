#!/usr/bin/env python3
"""Генератор растрового шрифта 8×16 для VGA-консоли Aster OS.

Растеризует глифы JetBrains Mono Medium (pointsize 12, без сглаживания)
в таблицу CP437/CP866 и записывает Rust-файл crates/aster-console/src/vga_font.rs.

Запуск (один раз; результат лежит в репозитории):
    python3 tools/genfont.py
"""
import subprocess
import sys
from pathlib import Path

FONT = "/usr/share/fonts/TTF/JetBrainsMono-Medium.ttf"
POINTSIZE = 12
BASELINE = 12
ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "crates" / "aster-console" / "src" / "vga_font.rs"


def render(ch: str) -> list[int]:
    out = subprocess.run(
        [
            "magick", "-size", "8x16", "xc:black", "+antialias",
            "-font", FONT, "-pointsize", str(POINTSIZE),
            "-fill", "white", "-draw", f"text 0,{BASELINE} '{ch}'",
            "-colorspace", "Gray", "-depth", "8", "gray:-",
        ],
        capture_output=True, check=True,
    ).stdout
    assert len(out) == 128, len(out)
    rows = []
    for r in range(16):
        byte = 0
        for c in range(8):
            if out[r * 8 + c] > 128:
                byte |= 0x80 >> c
        rows.append(byte)
    return rows


def custom(rows: list[int]) -> list[int]:
    assert len(rows) == 16
    return rows


def main() -> int:
    glyphs: dict[int, list[int]] = {}

    # ASCII 0x20..0x7E
    for code in range(0x20, 0x7F):
        glyphs[code] = render(chr(code))

    # Кириллица CP866: заглавные А..П (0x80..0x8F), Р..Я (0x90..0x9F)
    upper_1 = [chr(c) for c in range(ord("А"), ord("П") + 1)]  # 16 букв
    upper_2 = [chr(c) for c in range(ord("Р"), ord("Я") + 1)]  # 16 букв
    lower_1 = [chr(c) for c in range(ord("а"), ord("п") + 1)]
    lower_2 = [chr(c) for c in range(ord("р"), ord("я") + 1)]
    assert len(upper_1) == 16 and len(upper_2) == 16 and len(lower_1) == 16 and len(lower_2) == 16
    for i, ch in enumerate(upper_1):
        glyphs[0x80 + i] = render(ch)
    for i, ch in enumerate(upper_2):
        glyphs[0x90 + i] = render(ch)
    for i, ch in enumerate(lower_1):
        glyphs[0xA0 + i] = render(ch)
    for i, ch in enumerate(lower_2):
        glyphs[0xE0 + i] = render(ch)
    glyphs[0xF0] = render("Ё")
    glyphs[0xF1] = render("ё")

    # Спецсимволы
    glyphs[0x1A] = render("→") if any(render("→")) else custom([0] * 7 + [0x18, 0x3C, 0x7E, 0x7E, 0x3C, 0x18] + [0] * 3)
    glyphs[0xFA] = render("·")
    glyphs[0xF9] = render("•")
    glyphs[0xC4] = custom([0] * 7 + [0xFF, 0xFF] + [0] * 7)                 # ─
    glyphs[0xB3] = custom([0x18] * 16)                                       # │
    glyphs[0xDB] = custom([0xFF] * 16)                                       # █
    glyphs[0xDF] = custom([0xFF] * 8 + [0x00] * 8)                           # ▀
    glyphs[0xDC] = custom([0x00] * 8 + [0xFF] * 8)                           # ▄
    glyphs[0xB0] = custom([0x88 if r % 2 == 0 else 0x22 for r in range(16)]) # ░
    glyphs[0xB1] = custom([0xAA if r % 2 == 0 else 0x55 for r in range(16)]) # ▒
    glyphs[0xB2] = custom([0x77 if r % 2 == 0 else 0xDD for r in range(16)]) # ▓
    glyphs[0xFE] = custom([0x00, 0x00] + [0x7E] * 12 + [0x00, 0x00])       # ■

    lines = [
        "// Сгенерировано tools/genfont.py — не редактировать вручную.",
        "// Растровый шрифт 8×16 (JetBrains Mono Medium, 12 px) в кодировке CP437/CP866.",
        "",
        "pub const GLYPHS: &[(u8, [u8; 16])] = &[",
    ]
    for code in sorted(glyphs):
        rows = glyphs[code]
        row_s = ", ".join(f"0x{b:02X}" for b in rows)
        lines.append(f"    (0x{code:02X}, [{row_s}]),")
    lines.append("];")
    lines.append("")
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print(f"written {OUT} ({len(glyphs)} glyphs, {OUT.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
