//! Aster Kernel 0.7 — этап 6: пользовательское пространство (файловые, spawn и TTY syscall-ы, aster-sh).
//!
//! Принимает управление от Aster Boot (RDI = &BootInfo). Инициализирует
//! GDT/TSS, IDT, Local APIC + IOAPIC (таймер 250 Гц), клавиатуру и мышь PS/2,
//! память (E820, куча, таблицы страниц), планировщик, потоки ядра и процесс
//! ring 3 из модуля init, затем — интерактивную оболочку.
//! Экран — графический VBE-фреймбуфер (если загрузчик его включил),
//! иначе текстовый VGA.

#![no_std]
#![no_main]

extern crate alloc;

mod apic;
mod ata;
mod demo;
mod fs;
mod gdt;
mod idt;
mod keyboard;
mod mem;
mod mouse;
mod pit;
mod sched;
mod screen;
mod shell;
mod shm;
mod sync;
mod syscall;
mod ui;
mod util;
mod vm;

use aster_boot_info::{
    BOOT_INFO_MAGIC, BOOT_INFO_VERSION, BootInfo, E820_ENTRY_SIZE, E820Entry, INIT_LOAD_ADDR,
};
use aster_console::{Console, debugcon};
use core::arch::{asm, naked_asm};
use core::fmt::Write as _;
use core::slice;
use util::Fmt;

unsafe extern "C" {
    static __kernel_end: u8;
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    unsafe { asm!("cli") };
    debugcon("K: PANIC\n");
    let mut c = Console::new();
    c.attach_framebuffer();
    c.fill_rect(0, 19, 80, 1, b' ', 0x4F);
    c.write_at(2, 19, "  ПАНИКА в ядре", 0x4F);
    let mut m = Fmt::new();
    let _ = write!(m, "{}", info);
    c.write_at(2, 20, m.as_str(), 0x0F);
    let mut d = Fmt::new();
    let _ = write!(d, "K: PANIC {}\n", info.message());
    debugcon(d.as_str());
    util::halt()
}

/// Точка входа: RDI = указатель на BootInfo от загрузчика.
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    naked_asm!(
        "cli",
        "cld",
        "mov r15, rdi",
        "mov rsp, 0x7C000",
        "and rsp, -16",
        "lea rdi, [rip + __bss_start]",
        "lea rcx, [rip + __bss_end]",
        "sub rcx, rdi",
        "xor eax, eax",
        "rep stosb",
        "mov rdi, r15",
        "call kmain",
        "2:",
        "cli",
        "hlt",
        "jmp 2b",
    );
}

#[unsafe(no_mangle)]
pub extern "C" fn kmain(info: &'static BootInfo) -> ! {
    debugcon("K: aster kernel 0.7 stage2\n");

    // Графический фреймбуфер VBE (если загрузчик смог его включить)
    if info.fb_addr != 0 && info.fb_bpp == 32 && info.fb_width >= 640 && info.fb_height >= 400 {
        let ok = aster_console::fb::init(aster_console::fb::FbInfo {
            addr: info.fb_addr as usize,
            pitch: info.fb_pitch as usize,
            width: info.fb_width as usize,
            height: info.fb_height as usize,
            bpp: info.fb_bpp,
        });
        if ok {
            let mut d = Fmt::new();
            let _ = writeln!(
                d,
                "K: framebuffer {}x{}x{} @ 0x{:x} pitch={}",
                info.fb_width, info.fb_height, info.fb_bpp, info.fb_addr, info.fb_pitch
            );
            debugcon(d.as_str());
        } else {
            debugcon("K: framebuffer rejected, VGA text\n");
            aster_console::vga_hide_cursor();
        }
    } else {
        debugcon("K: framebuffer off (VGA text)\n");
        aster_console::vga_hide_cursor();
    }

    screen::init();

    // Проверка протокола загрузчика (Aster Boot v3)
    let fb_sane = info.fb_width == 0
        || (info.fb_width >= 640
            && info.fb_height >= 400
            && info.fb_bpp == 32
            && info.fb_addr != 0
            && info.fb_pitch as u32 >= info.fb_width * 4);
    if info.magic != BOOT_INFO_MAGIC
        || info.version != BOOT_INFO_VERSION
        || info.mem_map_entry_size != E820_ENTRY_SIZE
        || info.mem_map_count == 0
        || info.mem_map_count as usize > 128
        || info.init_phys != INIT_LOAD_ADDR
        || info.init_size == 0
        || info.init_size > 512 * 1024
        || !fb_sane
    {
        debugcon("K: FAIL invalid bootinfo\n");
        screen::fatal(
            "  ошибка: неверный BootInfo от загрузчика",
            "магия, версия, карта памяти, модуль init или фреймбуфер не совпали с протоколом Aster Boot v3",
        );
    }
    debugcon("K: bootinfo magic ok\n");

    // GDT/TSS и IDT
    gdt::init();
    screen::boot_line(0, "GDT и TSS загружены · селекторы 0x08 / 0x10 / 0x28");
    debugcon("K: gdt+tss loaded\n");

    idt::init();
    let apic_ok = apic::init();
    if apic_ok {
        let mut d = Fmt::new();
        let _ = writeln!(
            d,
            "K: apic enabled base=0x{:x} id={} timer={}hz initial={}",
            apic::base(),
            apic::id(),
            pit::HZ,
            apic::timer_initial()
        );
        debugcon(d.as_str());
        debugcon("K: ioapic keyboard=0x21 mouse=0x2c\n");
        screen::boot_line(1, "IDT: 256 векторов · Local APIC + IOAPIC · таймер 250 Гц");
    } else {
        pit::init();
        debugcon("K: apic unavailable, using PIT+PIC\n");
        screen::boot_line(1, "IDT: 256 векторов · PIC 8259 · таймер PIT 250 Гц");
    }
    debugcon("K: idt ready\n");

    keyboard::init();
    let mouse_ok = mouse::init();
    debugcon("K: keyboard ready\n");
    if mouse_ok {
        debugcon("K: mouse ready\n");
    } else {
        debugcon("K: mouse not found\n");
    }
    if mouse_ok {
        screen::boot_line(3, "клавиатура и мышь PS/2 · IRQ1 / IRQ12");
    } else {
        screen::boot_line(3, "клавиатура PS/2 · IRQ1 · раскладка US");
    }

    unsafe { asm!("sti") };

    // Ждём 30 тиков таймера (~0,3 с), просыпаясь по каждому прерыванию.
    while pit::ticks() < 30 {
        unsafe { asm!("hlt") };
    }
    let t = pit::ticks();
    if apic_ok {
        screen::boot_line(2, "таймер APIC 250 Гц · прерывания включены");
    } else {
        screen::boot_line(2, "таймер PIT 250 Гц · прерывания включены");
    }
    let mut d = Fmt::new();
    let _ = writeln!(d, "K: pit ok ticks={}", t);
    debugcon(d.as_str());

    // Память: кадры по E820 и куча ядра
    let e820 = unsafe {
        slice::from_raw_parts(info.mem_map_addr as *const E820Entry, info.mem_map_count as usize)
    };
    let kernel_end = unsafe { &__kernel_end as *const u8 as u64 };
    mem::init(e820, kernel_end);
    let usable_mb = info.total_memory_bytes / (1024 * 1024);
    let text = alloc::format!(
        "память: {} областей E820 · {} МБ · кадры 4 КиБ",
        e820.len(),
        usable_mb
    );
    screen::boot_line(4, &text);
    let fs = mem::frame_stats();
    let mut d = Fmt::new();
    let _ = writeln!(
        d,
        "K: memory: regions={} usable_mb={} frames_total={} frames_used={} frames_free={}",
        e820.len(),
        usable_mb,
        fs.total,
        fs.used,
        fs.free
    );
    debugcon(d.as_str());

    debugcon("K: heap: 2 MiB at 0x400000\n");

    if !mem::self_test() {
        debugcon("K: heap test FAIL\n");
        screen::fatal(
            "  ошибка: самопроверка памяти не пройдена",
            "аллокатор кадров или кучи вернул неверные данные",
        );
    }
    debugcon("K: heap test ok\n");

    // Файловая система AsterFS с диска (LBA 768, 1536 блоков по 512 Б)
    match fs::init() {
        Ok((label, st)) => {
            let mut d = Fmt::new();
            let _ = writeln!(
                d,
                "K: asterfs mounted label={} blocks={} free_blocks={} inodes={} free_inodes={}",
                label, st.total_blocks, st.free_blocks, st.inode_count, st.free_inodes
            );
            debugcon(d.as_str());
            let line = alloc::format!(
                "куча 2 МБ · ФС AsterFS: {} блоков x 512 Б · {} инодов",
                st.total_blocks, st.inode_count
            );
            screen::boot_line(5, &line);
            if fs::perm_selftest() {
                debugcon("K: asterfs perms ok\n");
            } else {
                debugcon("K: asterfs perms FAIL\n");
            }
        }
        Err(e) => {
            let mut d = Fmt::new();
            let _ = writeln!(d, "K: asterfs mount FAIL {}", e.message());
            debugcon(d.as_str());
            screen::fatal(
                "  ошибка: не удалось смонтировать AsterFS",
                e.message(),
            );
        }
    }

    // Собственные таблицы страниц ядра, планировщик и задачи
    vm::init();
    debugcon("K: paging: own kernel page tables\n");

    let kernel_cr3 = vm::kernel_pml4();
    sched::init(kernel_cr3);
    debugcon("K: scheduler ready\n");

    let worker: extern "C" fn(u64) -> ! = demo::worker_entry;
    sched::spawn_kernel("worker-1", worker as usize as u64, 1);
    sched::spawn_kernel("worker-2", worker as usize as u64, 2);
    debugcon("K: workers spawned\n");

    let init_image = unsafe {
        slice::from_raw_parts(info.init_phys as *const u8, info.init_size as usize)
    };
    match sched::spawn_user("init", init_image) {
        Some(id) => {
            let mut d = Fmt::new();
            let _ = writeln!(
                d,
                "K: user init spawned id={} size={} (ring 3)",
                id, info.init_size
            );
            debugcon(d.as_str());
        }
        None => {
            debugcon("K: FAIL spawn user\n");
            screen::fatal(
                "  ошибка: не удалось создать процесс ring 3",
                "аллокатор кадров или таблицы страниц не смогли разместить модуль init",
            );
        }
    }

    screen::boot_done("готово: этап 6 · пользовательское пространство, Aster Shell, ring 3");
    debugcon("K: shell ready\n");

    if aster_console::fb::active() {
        ui::run(info)
    } else {
        shell::run(info)
    }
}
