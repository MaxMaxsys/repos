//! IDT, PIC 8259 и общий диспетчер прерываний, исключений и системных вызовов.
//!
//! `interrupt_dispatch` возвращает указатель на кадр прерывания, с которого
//! нужно продолжить выполнение (обычно свой же кадр, но при переключении
//! задачи — кадр следующей). `isr_common` загружает этот указатель в RSP.

use crate::sync::{IrqLock, irq_save, irq_restore};
use crate::util::Fmt;
use aster_console::{debugcon, outb};
use core::arch::{asm, global_asm};
use core::fmt::Write as _;

// Стабы векторов 0..255, сгенерированные build.rs (isr_0..isr_255 + isr_table).
global_asm!(include_str!(concat!(env!("OUT_DIR"), "/isr_stubs.s")));

// Общий обработчик: сохраняет регистры, вызывает Rust-диспетчер и
// восстанавливает состояние ТОГО кадра, который вернул диспетчер.
global_asm!(
    r#"
.code64
.section .text
.globl isr_common
isr_common:
    push r15
    push r14
    push r13
    push r12
    push r11
    push r10
    push r9
    push r8
    push rbp
    push rdi
    push rsi
    push rdx
    push rcx
    push rbx
    push rax
    mov rdi, rsp
    and rsp, -16
    call interrupt_dispatch
    mov rsp, rax
    pop rax
    pop rbx
    pop rcx
    pop rdx
    pop rsi
    pop rdi
    pop rbp
    pop r8
    pop r9
    pop r10
    pop r11
    pop r12
    pop r13
    pop r14
    pop r15
    add rsp, 16
    iretq
"#
);

unsafe extern "C" {
    static isr_table: [u64; 256];
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InterruptFrame {
    pub rax: u64,
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rbp: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub vector: u64,
    pub error: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct IdtEntry {
    offset_lo: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_hi: u32,
    zero: u32,
}

impl IdtEntry {
    const fn zero() -> Self {
        IdtEntry { offset_lo: 0, selector: 0, ist: 0, type_attr: 0, offset_mid: 0, offset_hi: 0, zero: 0 }
    }
    fn new(addr: u64, selector: u16, type_attr: u8) -> Self {
        IdtEntry {
            offset_lo: addr as u16,
            selector,
            ist: 0,
            type_attr,
            offset_mid: (addr >> 16) as u16,
            offset_hi: (addr >> 32) as u32,
            zero: 0,
        }
    }
}

#[repr(C, align(16))]
struct Idt {
    entries: [IdtEntry; 256],
}

impl Idt {
    const fn new() -> Self {
        Idt { entries: [IdtEntry::zero(); 256] }
    }
}

#[repr(C, packed)]
struct TablePointer {
    limit: u16,
    base: u64,
}

static IDT: IrqLock<Idt> = IrqLock::new(Idt::new());

fn io_wait() {
    unsafe { outb(0x80, 0) };
}

fn pic_remap() {
    unsafe {
        outb(0x20, 0x11);
        io_wait();
        outb(0xA0, 0x11);
        io_wait();
        outb(0x21, 0x20); // master → векторы 32..39
        io_wait();
        outb(0xA1, 0x28); // slave → векторы 40..47
        io_wait();
        outb(0x21, 0x04);
        io_wait();
        outb(0xA1, 0x02);
        io_wait();
        outb(0x21, 0x01);
        io_wait();
        outb(0xA1, 0x01);
        io_wait();
        outb(0x21, 0xF8); // IRQ0 (таймер), IRQ1 (клавиатура), IRQ2 (каскад)
        io_wait();
        outb(0xA1, 0xEF); // IRQ12 (мышь, линия 4 ведомого)
    }
}

pub const SYSCALL_VECTOR: usize = 0x80;

pub fn init() {
    let flags = irq_save();
    {
        let mut idt = IDT.lock();
        let table = core::ptr::addr_of!(isr_table) as *const u64;
        for i in 0..256usize {
            let addr = unsafe { *table.add(i) };
            // Системный вызов доступен из ring 3 (DPL=3).
            let type_attr = if i == SYSCALL_VECTOR { 0xEE } else { 0x8E };
            idt.entries[i] = IdtEntry::new(addr, crate::gdt::KERNEL_CODE, type_attr);
        }
        let ptr = TablePointer {
            limit: (256 * 16 - 1) as u16,
            base: idt.entries.as_ptr() as u64,
        };
        unsafe {
            asm!("lidt [{0}]", in(reg) &ptr, options(nostack, readonly));
        }
    }
    pic_remap();
    irq_restore(flags);
}

fn exception_name(v: u64) -> &'static str {
    match v {
        0 => "#DE деление на ноль",
        1 => "#DB отладка",
        3 => "#BP точка останова",
        4 => "#OF переполнение",
        5 => "#BR выход за границы",
        6 => "#UD неверная инструкция",
        7 => "#NM устройство недоступно",
        8 => "#DF двойной сбой",
        10 => "#TS неверный TSS",
        11 => "#NP сегмент отсутствует",
        12 => "#SS сбой стека",
        13 => "#GP общая защита",
        14 => "#PF страница отсутствует",
        16 => "#MF сбой x87",
        17 => "#AC проверка выравнивания",
        18 => "#MC машинная проверка",
        19 => "#XM SIMD-исключение",
        20 => "#VE виртуализация",
        21 => "#CP контрольная точка",
        _ => "исключение процессора",
    }
}

fn exception(frame: &InterruptFrame) -> ! {
    unsafe { asm!("cli") };
    let mut f = Fmt::new();
    let _ = writeln!(
        f,
        "K: EXCEPTION vector={} error=0x{:x} rip=0x{:016x} rsp=0x{:016x}",
        frame.vector, frame.error, frame.rip, frame.rsp
    );
    if frame.vector == 14 {
        let cr2: u64;
        unsafe { asm!("mov {}, cr2", out(reg) cr2) };
        let _ = writeln!(f, "K: EXCEPTION cr2=0x{:016x}", cr2);
    }
    debugcon(f.as_str());
    let mut title = Fmt::new();
    let _ = write!(title, "  исключение {}: {}", frame.vector, exception_name(frame.vector));
    let mut detail = Fmt::new();
    let _ = write!(
        detail,
        "код ошибки 0x{:x} · RIP 0x{:016x} · RSP 0x{:016x}",
        frame.error, frame.rip, frame.rsp
    );
    crate::screen::fatal(title.as_str(), detail.as_str())
}

#[unsafe(no_mangle)]
pub extern "C" fn interrupt_dispatch(frame: *mut InterruptFrame) -> *mut InterruptFrame {
    let vec = unsafe { (*frame).vector };
    if vec < 32 {
        let cs = unsafe { (*frame).cs };
        if cs & 3 == 3 {
            let error = unsafe { (*frame).error };
            return crate::sched::user_fault(frame, vec, error);
        }
        exception(unsafe { &*frame });
    }
    if vec == SYSCALL_VECTOR as u64 {
        return crate::syscall::dispatch(unsafe { &mut *frame });
    }
    if (32..48).contains(&vec) {
        let irq = vec - 32;
        let mut result = frame;
        match irq {
            0 => {
                let n = crate::pit::on_tick();
                crate::screen::on_tick(n);
                result = crate::sched::on_timer(frame);
            }
            1 => crate::keyboard::on_irq(),
            12 => crate::mouse::on_irq(),
            _ => {}
        }
        if crate::apic::active() {
            crate::apic::eoi();
        } else {
            unsafe {
                if irq >= 8 {
                    outb(0xA0, 0x20);
                }
                outb(0x20, 0x20);
            }
        }
        return result;
    }
    frame
}
