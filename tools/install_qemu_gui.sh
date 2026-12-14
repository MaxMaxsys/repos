#!/usr/bin/env bash
# Установка GTK/SDL UI-модулей QEMU и libvte в ~/.local/qemu-root (без root).
# Нужна, когда системный qemu-system-x86_64 собран без GUI (-display help -> only none).
set -euo pipefail

QEMU_ROOT="${QEMU_ROOT:-$HOME/.local/qemu-root}"
QEMU_VER="${QEMU_VER:-$(pacman -Q qemu-common 2>/dev/null | awk '{print $2}')}"
VTE_VER="${VTE_VER:-0.84.1-1}"
SDL_IMAGE_VER="${SDL_IMAGE_VER:-2.8.12-2}"
BASE="https://archive.archlinux.org/packages"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

fetch() {
    local pkg="$1" ver="$2" file="$1-$2-x86_64.pkg.tar.zst"
    local url="$BASE/${pkg:0:1}/$pkg/$file"
    if [ -f "$TMP/$file" ]; then return; fi
    echo "-> $file"
    curl -fsSL --retry 3 --retry-delay 2 --max-time 120 -o "$TMP/$file" "$url"
}

[ -n "$QEMU_VER" ] || { echo "не найдена установленная версия qemu-common" >&2; exit 1; }
fetch qemu-ui-gtk "$QEMU_VER"
fetch qemu-ui-opengl "$QEMU_VER"
fetch qemu-ui-sdl "$QEMU_VER"
fetch vte3 "$VTE_VER"
fetch sdl2_image "$SDL_IMAGE_VER"

rm -rf "$QEMU_ROOT"
mkdir -p "$QEMU_ROOT"
for f in "$TMP"/*.pkg.tar.zst; do
    bsdtar -xf "$f" -C "$QEMU_ROOT"
done

QEMU_MODULE_DIR="$QEMU_ROOT/usr/lib/qemu" \
LD_LIBRARY_PATH="$QEMU_ROOT/usr/lib" \
    qemu-system-x86_64 -display help 2>&1 | grep -E '^(none|gtk|sdl)$'
echo "готово: $QEMU_ROOT"
