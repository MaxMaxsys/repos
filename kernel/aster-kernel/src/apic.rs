//! Local APIC и IOAPIC: периодический таймер 250 Гц и маршрутизация
//! клавиатуры (GSI1) и мыши (GSI12) без контроллера 8259.
//! Если APIC недоступен, ядро остаётся на PIC + PIT.

use aster_console::{inb, outb};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// Стандартный адрес IOAPIC в PC/QEMU (ACPI MADT).
const IOAPIC_BASE: usize = 0xFEC0_0000;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static LAPIC_BASE: AtomicU64 = AtomicU64::new(0);
static LAPIC_ID: AtomicU32 = AtomicU32::new(0);
static TIMER_INITIAL: AtomicU32 = AtomicU32::new(0);

#[inline]
fn lapic_read(reg: u32) -> u32 {
    let base = LAPIC_BASE.load(Ordering::Relaxed) as usize;
    unsafe { core::ptr::read_volatile((base + reg as usize) as *const u32) }
}

#[inline]
fn lapic_write(reg: u32, val: u32) {
    let base = LAPIC_BASE.load(Ordering::Relaxed) as usize;
    unsafe { core::ptr::write_volatile((base + reg as usize) as *mut u32, val) };
}

fn ioapic_read(reg: u32) -> u32 {
    unsafe {
        core::ptr::write_volatile(IOAPIC_BASE as *mut u32, reg);
        core::ptr::read_volatile((IOAPIC_BASE + 0x10) as *const u32)
    }
}

fn ioapic_write(reg: u32, val: u32) {
    unsafe {
        core::ptr::write_volatile(IOAPIC_BASE as *mut u32, reg);
        core::ptr::write_volatile((IOAPIC_BASE + 0x10) as *mut u32, val);
    }
}

fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    unsafe {
        core::arch::asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nomem, nostack));
    }
    ((hi as u64) << 32) | lo as u64
}

fn wrmsr(msr: u32, val: u64) {
    unsafe {
        core::arch::asm!(
            "wrmsr",
            in("ecx") msr,
            in("eax") val as u32,
            in("edx") (val >> 32) as u32,
            options(nomem, nostack),
        );
    }
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub fn base() -> u64 {
    LAPIC_BASE.load(Ordering::Relaxed)
}

pub fn id() -> u32 {
    LAPIC_ID.load(Ordering::Relaxed)
}

pub fn timer_initial() -> u32 {
    TIMER_INITIAL.load(Ordering::Relaxed)
}

/// EOI в Local APIC.
pub fn eoi() {
    if active() {
        lapic_write(0xB0, 0);
    }
}

fn route_gsi(gsi: u32, vector: u8) {
    let dest = LAPIC_ID.load(Ordering::Relaxed) << 24;
    ioapic_write(0x10 + gsi * 2 + 1, dest); // старшее слово: адресат (LAPIC ID)
    // младшее слово: фиксированная доставка, физический адресат, фронт,
    // активный уровень high, без маски
    ioapic_write(0x10 + gsi * 2, (vector as u32) & 0xFF);
}

/// Включить Local APIC + IOAPIC и запустить таймер с частотой `pit::HZ`.
/// true — APIC взят в работу, 8259 замаскирован.
pub fn init() -> bool {
    let has_apic = core::arch::x86_64::__cpuid(1).edx & (1 << 9) != 0;
    if !has_apic {
        return false;
    }
    // IA32_APIC_BASE (0x1B): включить APIC и узнать базовый физический адрес.
    let mut base_msr = rdmsr(0x1B);
    if base_msr & (1 << 11) == 0 {
        base_msr |= 1 << 11;
        wrmsr(0x1B, base_msr);
    }
    let base = base_msr & 0xFFFF_F000;
    if base == 0 {
        return false;
    }
    LAPIC_BASE.store(base, Ordering::Relaxed);

    // Spurious Interrupt Vector Register: включить APIC, вектор 0xFF.
    lapic_write(0xF0, 0x100 | 0xFF);
    let id = lapic_read(0x20) >> 24;
    LAPIC_ID.store(id, Ordering::Relaxed);
    lapic_write(0x80, 0); // TPR = 0 (принимать все приоритеты)

    // Маскируем LVT, пока настраиваемся; LINT0/1 не нужны — 8259 отключён.
    lapic_write(0x320, 0x0001_0000); // таймер
    lapic_write(0x350, 0x0001_0000); // LINT0
    lapic_write(0x360, 0x0001_0000); // LINT1
    lapic_write(0x370, 0x0001_0000); // ошибка APIC

    // IOAPIC: маскируем все линии, открываем GSI1 (клавиатура) и GSI12 (мышь).
    let ver = ioapic_read(0x01);
    let max_redir = ((ver >> 16) & 0xFF) + 1;
    if max_redir == 0 || max_redir > 64 {
        return false;
    }
    for gsi in 0..max_redir {
        ioapic_write(0x10 + gsi * 2 + 1, 0);
        ioapic_write(0x10 + gsi * 2, 0x0001_0000);
    }
    route_gsi(1, 0x21);
    route_gsi(12, 0x2C);

    // 8259 полностью замаскирован: таймер теперь LAPIC, ввод — IOAPIC.
    unsafe {
        outb(0x21, 0xFF);
        outb(0xA1, 0xFF);
    }

    // Калибровка LAPIC-таймера по PIT, канал 2 (интервал 10 мс).
    lapic_write(0x3E0, 0x03); // делитель 16
    lapic_write(0x320, 0x0001_0000); // one-shot, замаскирован
    lapic_write(0x380, 0xFFFF_FFFF);
    let elapsed = unsafe {
        let p61 = inb(0x61);
        outb(0x61, p61 & !0x03);
        outb(0x43, 0xB0); // канал 2, режим 0, lo/hi, двоичный
        let div: u16 = 11932; // 1193182 Гц / 100
        outb(0x42, (div & 0xFF) as u8);
        outb(0x42, (div >> 8) as u8);
        outb(0x61, (p61 & !0x02) | 0x01); // гейт вкл
        let mut spins = 0u32;
        while inb(0x61) & 0x20 == 0 && spins < 20_000_000 {
            spins += 1;
            core::hint::spin_loop();
        }
        if inb(0x61) & 0x20 == 0 {
            return false;
        }
        let cur = lapic_read(0x390);
        0xFFFF_FFFFu32.wrapping_sub(cur)
    };
    if elapsed < 1000 {
        return false;
    }
    TIMER_INITIAL.store(elapsed, Ordering::Relaxed);
    // Калибровка дала число тиков LAPIC за 10 мс; пересчитываем период
    // на частоту планировщика pit::HZ.
    let reload = (((elapsed as u64) * 100 / crate::pit::HZ).max(1000)) as u32;
    // Периодический режим, вектор 32 (IRQ0-обработчик).
    lapic_write(0x320, 0x0002_0000 | 32);
    lapic_write(0x380, reload);
    ACTIVE.store(true, Ordering::Relaxed);
    true
}
