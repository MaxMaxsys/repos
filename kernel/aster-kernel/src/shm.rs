//! Быстрый канал кадров для браузерного окна: ivshmem (PCI 1af4:1110).
//!
//! QEMU отображает общий файл 4 МиБ в 64-битный BAR2 устройства; ядро
//! видит его тождественно в первых 4 ГиБ и копирует туда изменившиеся
//! прямоугольники заднего буфера. Формат в памяти (little-endian):
//!   0x0000: u32 magic (0x41535446), u32 width, u32 height, u32 seq
//!   0x0100: u32 count, count * [u32 x, y, w, h]
//!   0x2000: кадр 1024x768x4 (пиксели 0x00RRGGBB)
//! seq нечётный — идёт запись, чётный — кадр готов. Хост читает только
//! чётный seq и проверяет, что он не изменился во время копирования.

use aster_console::debugcon;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

pub const WIDTH: usize = 1024;
pub const HEIGHT: usize = 768;
pub const STRIDE: usize = WIDTH * 4;
pub const SHM_SIZE: usize = 4 * 1024 * 1024;
const SLOT_BASE: usize = 0x100;
const BUF_BASE: usize = 0x2000;
const MAX_RECTS: usize = 508;
pub const MAGIC: u32 = 0x4153_5446; // "ASTF"

static ACTIVE: AtomicBool = AtomicBool::new(false);
static BASE: AtomicUsize = AtomicUsize::new(0);
/// Последний опубликованный чётный seq (следующий кадр: +1 запись, +2 готов).
static SEQ: AtomicU32 = AtomicU32::new(0);

#[inline]
unsafe fn pci_cfg_addr(dev: u8, func: u8, off: u8) -> u32 {
    0x8000_0000u32 | ((dev as u32) << 11) | ((func as u32) << 8) | ((off as u32) & 0xFC)
}

#[inline]
fn pci_read32(dev: u8, func: u8, off: u8) -> u32 {
    let addr = unsafe { pci_cfg_addr(dev, func, off) };
    let mut v: u32;
    unsafe {
        core::arch::asm!("out dx, eax", in("dx") 0xCF8u16, in("eax") addr, options(nomem, nostack, preserves_flags));
        core::arch::asm!("in eax, dx", out("eax") v, in("dx") 0xCFCu16, options(nomem, nostack, preserves_flags));
    }
    v
}

#[inline]
fn pci_write32(dev: u8, func: u8, off: u8, val: u32) {
    let addr = unsafe { pci_cfg_addr(dev, func, off) };
    unsafe {
        core::arch::asm!("out dx, eax", in("dx") 0xCF8u16, in("eax") addr, options(nomem, nostack, preserves_flags));
        core::arch::asm!("out dx, eax", in("dx") 0xCFCu16, in("eax") val, options(nomem, nostack, preserves_flags));
    }
}

/// Найти ivshmem-plain (1af4:1110), включить память и вернуть адрес BAR2.
fn find_ivshmem() -> Option<usize> {
    for dev in 0..32u8 {
        let id = pci_read32(dev, 0, 0x00);
        if id == 0xFFFF_FFFF {
            continue;
        }
        let vendor = (id & 0xFFFF) as u16;
        let device = (id >> 16) as u16;
        if vendor != 0x1AF4 || device != 0x1110 {
            continue;
        }
        let cmd = pci_read32(dev, 0, 0x04) & 0xFFFF;
        if cmd & 0x2 == 0 {
            pci_write32(dev, 0, 0x04, cmd | 0x2);
        }
        let low = pci_read32(dev, 0, 0x18);
        let high = pci_read32(dev, 0, 0x1C);
        // BAR2: 64-битная память (тип 0b10).
        if low & 0x7 != 0x4 {
            return None;
        }
        let bar = ((low & !0xF) as u64) | ((high as u64) << 32);
        if bar != 0 && bar + SHM_SIZE as u64 <= 0x1_0000_0000 {
            return Some(bar as usize);
        }
        return None;
    }
    None
}

/// Инициализация канала кадров. true — устройство найдено и готово.
pub fn init() -> bool {
    let Some(base) = find_ivshmem() else { return false };
    unsafe {
        let h = base as *mut u32;
        core::ptr::write_volatile(h.add(0), MAGIC);
        core::ptr::write_volatile(h.add(1), WIDTH as u32);
        core::ptr::write_volatile(h.add(2), HEIGHT as u32);
        core::ptr::write_volatile(h.add(3), 0); // seq
        core::ptr::write_volatile((base + SLOT_BASE) as *mut u32, 0);
    }
    SEQ.store(0, Ordering::Relaxed);
    BASE.store(base, Ordering::Release);
    ACTIVE.store(true, Ordering::Release);
    let mut d = crate::util::Fmt::new();
    let _ = write!(d, "K: shm display base=0x{:x}\n", base);
    debugcon(d.as_str());
    true
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Скопировать перечисленные прямоугольники из заднего буфера в общий
/// буфер кадра и опубликовать его через seq.
pub fn present(back_addr: usize, back_pitch: usize, rects: &[(i32, i32, i32, i32)]) {
    if !active() || rects.is_empty() {
        return;
    }
    let base = BASE.load(Ordering::Acquire);
    // Проверяем, что хоть один прямоугольник попадает на экран.
    let mut any = false;
    for &r in rects.iter().take(MAX_RECTS) {
        let x0 = r.0.max(0) as usize;
        let y0 = r.1.max(0) as usize;
        let x1 = (r.0 + r.2).max(0).min(WIDTH as i32) as usize;
        let y1 = (r.1 + r.3).max(0).min(HEIGHT as i32) as usize;
        if x1 > x0 && y1 > y0 {
            any = true;
            break;
        }
    }
    if !any {
        return;
    }
    let old = SEQ.fetch_add(2, Ordering::Relaxed);
    let odd = old.wrapping_add(1);
    let even = old.wrapping_add(2);
    unsafe {
        core::ptr::write_volatile((base as *mut u32).add(3), odd);
    }
    core::sync::atomic::fence(Ordering::SeqCst);
    let dst_frame = base + BUF_BASE;
    let slot = base + SLOT_BASE;
    let src_stride = back_pitch / 4;
    let dst_stride = STRIDE / 4;
    let src = back_addr as *const u32;
    let dst = dst_frame as *mut u32;
    let mut count = 0usize;
    for &r in rects.iter().take(MAX_RECTS) {
        let x0 = r.0.max(0) as usize;
        let y0 = r.1.max(0) as usize;
        let x1 = (r.0 + r.2).max(0).min(WIDTH as i32) as usize;
        let y1 = (r.1 + r.3).max(0).min(HEIGHT as i32) as usize;
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let w = x1 - x0;
        for y in y0..y1 {
            let s = unsafe { src.add(y * src_stride + x0) };
            let d = unsafe { dst.add(y * dst_stride + x0) };
            unsafe {
                core::arch::asm!(
                    "cld",
                    "rep movsd",
                    inout("rdi") d => _,
                    inout("rsi") s => _,
                    inout("rcx") w => _,
                    options(nostack, preserves_flags),
                );
            }
        }
        unsafe {
            let sh = slot as *mut u32;
            let o = 1 + count * 4;
            core::ptr::write_volatile(sh.add(o), x0 as u32);
            core::ptr::write_volatile(sh.add(o + 1), y0 as u32);
            core::ptr::write_volatile(sh.add(o + 2), w as u32);
            core::ptr::write_volatile(sh.add(o + 3), (y1 - y0) as u32);
        }
        count += 1;
    }
    unsafe {
        core::ptr::write_volatile((slot as *mut u32).add(0), count as u32);
    }
    core::sync::atomic::fence(Ordering::SeqCst);
    unsafe {
        core::ptr::write_volatile((base as *mut u32).add(3), even);
    }
}
