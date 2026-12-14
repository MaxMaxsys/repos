#!/usr/bin/env bash
# Запуск Aster OS в отдельном окне QEMU (GTK, запасной вариант — SDL).
# UI-модули QEMU и libvte лежат локально в ~/.local/qemu-root (без root).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
QEMU_ROOT="${QEMU_ROOT:-$HOME/.local/qemu-root}"
export QEMU_MODULE_DIR="$QEMU_ROOT/usr/lib/qemu"
export LD_LIBRARY_PATH="$QEMU_ROOT/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

IMAGE="${1:-$ROOT/build/aster.img}"
[ "$#" -gt 0 ] && shift
LOG="${ASTER_GUI_LOG:-$ROOT/build/gui.log}"
DISPLAY_BACKEND="${ASTER_DISPLAY:-gtk,gl=off}"
MON="${ASTER_GUI_MONITOR:-$ROOT/build/gui-monitor.sock}"
if [ "${ASTER_GUI_DEBUG:-}" = "stdio" ]; then
    DEBUG_ARG="stdio"
else
    DEBUG_ARG="file:$LOG"
fi

rm -f "$MON"
exec qemu-system-x86_64 \
    -name "Aster OS" \
    -drive "file=$IMAGE,format=raw,if=ide,index=0,media=disk" \
    -m 128M \
    -display "$DISPLAY_BACKEND" \
    -monitor "unix:$MON,server,nowait" \
    -no-reboot \
    -debugcon "$DEBUG_ARG" \
    "$@"
