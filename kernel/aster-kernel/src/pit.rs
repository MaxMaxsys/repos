//! Программируемый таймер PIT (канал 0), 250 Гц, прерывание IRQ0.

use aster_console::outb;
use core::sync::atomic::{AtomicU64, Ordering};

pub const HZ: u64 = 250;
const PIT_BASE_HZ: u64 = 1_193_182;

static TICKS: AtomicU64 = AtomicU64::new(0);

pub fn init() {
    let div = (PIT_BASE_HZ + HZ / 2) / HZ; // 4773 → 250.01 Гц
    unsafe {
        outb(0x43, 0x36); // канал 0, доступ lo/hi, режим 3 (меандр), двоичный
        outb(0x40, (div & 0xFF) as u8);
        outb(0x40, ((div >> 8) & 0xFF) as u8);
    }
}

/// Вызывается из обработчика IRQ0; возвращает новый номер тика.
pub fn on_tick() -> u64 {
    TICKS.fetch_add(1, Ordering::Relaxed) + 1
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}
