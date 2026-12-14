//! Собственная GDT и TSS ядра (long mode).

use crate::sync::{IrqLock, irq_save, irq_restore};
use core::arch::asm;

pub const KERNEL_CODE: u16 = 0x08;
pub const KERNEL_DATA: u16 = 0x10;
#[allow(dead_code)]
pub const USER_DATA: u16 = 0x18;
#[allow(dead_code)]
pub const USER_CODE: u16 = 0x20;
pub const TSS_SELECTOR: u16 = 0x28;

/// 64-битный TSS (104 байта): RSP0 для переходов ring3 → ring0 и IST.
#[repr(C, packed)]
pub struct TaskStateSegment {
    reserved0: u32,
    rsp: [u64; 3],
    reserved1: u64,
    ist: [u64; 7],
    reserved2: u64,
    reserved3: u16,
    iomap_base: u16,
}

impl TaskStateSegment {
    const fn new() -> Self {
        TaskStateSegment {
            reserved0: 0,
            rsp: [0; 3],
            reserved1: 0,
            ist: [0; 7],
            reserved2: 0,
            reserved3: 0,
            iomap_base: core::mem::size_of::<TaskStateSegment>() as u16,
        }
    }
}

#[repr(C, align(8))]
struct Gdt {
    entries: [u64; 7],
}

impl Gdt {
    const fn new() -> Self {
        Gdt { entries: [0; 7] }
    }
}

#[repr(C, packed)]
struct TablePointer {
    limit: u16,
    base: u64,
}

static GDT: IrqLock<Gdt> = IrqLock::new(Gdt::new());
static TSS: IrqLock<TaskStateSegment> = IrqLock::new(TaskStateSegment::new());

fn tss_descriptor(base: u64, limit: u64) -> u64 {
    let mut d = 0u64;
    d |= limit & 0xF_FFFF;
    d |= (base & 0xFF_FFFF) << 16;
    d |= 0x89u64 << 40; // присутствует, DPL 0, доступный 64-битный TSS
    d |= ((limit >> 16) & 0xF) << 48;
    d |= ((base >> 24) & 0xFF) << 56;
    d
}

/// Обновляет RSP0 в TSS — стек ядра, на который процессор переключится
/// при прерывании или системном вызове из ring 3.
pub fn set_rsp0(addr: u64) {
    let mut tss = TSS.lock();
    tss.rsp[0] = addr;
}

pub fn init() {
    let flags = irq_save();
    let tss_addr = {
        let mut tss = TSS.lock();
        tss.rsp[0] = 0x7C000; // стек ядра для прерываний (на будущее, ring3 → ring0)
        &*tss as *const TaskStateSegment as u64
    };
    {
        let mut gdt = GDT.lock();
        gdt.entries[0] = 0x0000_0000_0000_0000; // null
        gdt.entries[1] = 0x00AF_9A00_0000_FFFF; // 0x08: код ядра 64
        gdt.entries[2] = 0x00CF_9200_0000_FFFF; // 0x10: данные ядра
        gdt.entries[3] = 0x00CF_F200_0000_FFFF; // 0x18: данные пользователя (DPL3)
        gdt.entries[4] = 0x00AF_FA00_0000_FFFF; // 0x20: код пользователя 64 (DPL3)
        gdt.entries[5] = tss_descriptor(tss_addr, 103);
        gdt.entries[6] = tss_addr >> 32;

        let ptr = TablePointer {
            limit: (core::mem::size_of::<Gdt>() - 1) as u16,
            base: gdt.entries.as_ptr() as u64,
        };
        unsafe {
            asm!("lgdt [{0}]", in(reg) &ptr, options(nostack, readonly));
            asm!(
                "mov ax, 0x10",
                "mov ds, ax",
                "mov es, ax",
                "mov ss, ax",
                "mov fs, ax",
                "mov gs, ax",
                out("ax") _,
                options(nostack),
            );
        }
    }
    let sel: u16 = TSS_SELECTOR;
    unsafe {
        asm!("ltr word ptr [{0}]", in(reg) &sel, options(nostack, readonly));
    }
    irq_restore(flags);
}
