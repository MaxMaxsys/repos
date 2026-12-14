//! Aster Boot 0.1 · stage2 (64-битный long mode, Rust).
//!
//! Задачи загрузчика:
//!   1. показать «печатный лист» загрузки на экране VGA (свой шрифт + кириллица);
//!   2. проверить линию A20, разобрать карту памяти E820 из BIOS;
//!   3. найти накопитель (ATA PIO) и прочитать заголовок ядра;
//!   4. загрузить ядро в память и сверить контрольную сумму;
//!   5. заполнить BootInfo, вывести отладочные строки в порт 0xE9 и передать
//!      управление ядру (RDI = указатель на BootInfo).

#![no_std]
#![no_main]

mod ata;
mod entry;

use aster_boot_info::{
    BOOT_INFO_ADDR, BOOT_INFO_MAGIC, BOOT_INFO_VERSION, BootInfo, E820_ADDR, E820_ENTRY_SIZE,
    E820Entry, INIT_LOAD_ADDR, INIT_MODULE_MAGIC, INIT_MODULE_VERSION, KERNEL_HDR_MAGIC,
    KERNEL_HDR_VERSION, KERNEL_LOAD_ADDR, KernelHeader,
};
use aster_console::attr::*;
use aster_console::{Console, debugcon, encode, vga_hide_cursor, vga_load_builtin_font};
use core::arch::asm;
use core::arch::x86_64::_rdtsc;
use core::fmt::Write as _;
use core::hint::spin_loop;
use core::ptr::{read_volatile, write_volatile};
use core::slice;

const STAGE2_BASE: u64 = 0x10000;
/// Параметры фреймбуфера, которые 16-битный стаб оставил в низкой памяти.
const HANDOFF_FB_ADDR: u64 = 0x0528;
const HANDOFF_FB_PITCH: u64 = 0x0530;
const HANDOFF_FB_W: u64 = 0x0534;
const HANDOFF_FB_H: u64 = 0x0536;
const HANDOFF_FB_BPP: u64 = 0x0538;
const HANDOFF_FB_OK: u64 = 0x0539;
const KERNEL_HDR_LBA: u32 = 193;
const KERNEL_LBA: u32 = 194;
const MAX_KERNEL_BYTES: u64 = 8 * 1024 * 1024;
const MAX_INIT_BYTES: u64 = 512 * 1024;

// Цвета «печатного листа» (синий фон, как в HTML-прототипе).
const INK: u8 = INK_ON_BLUE;
const SOFT: u8 = GRAY_ON_BLUE;
const YEL: u8 = YELLOW_ON_BLUE;
const GRN: u8 = GREEN_ON_BLUE;
const LINE: u8 = 0x19; // светло-голубой на синем — линейки и трек прогресса
const BAR_BG: u8 = WHITE_ON_BLACK;
const BAR_DIM: u8 = GRAY_ON_BLACK;
const ALERT: u8 = 0x4F; // белый на красном — плашка ошибки

/// Пауза для наглядности экрана (по счётчику TSC).
const STEP_TICKS: u64 = 450_000_000;
const TOTAL_STEPS: usize = 6;

const STEP_LABEL_COL: usize = 6;
const STEP_RESULT_COL: usize = 34;
const STEP_ROW0: usize = 11;

unsafe extern "C" {
    static __image_end: u8;
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    debugcon("S2: PANIC\n");
    let mut c = Console::new();
    c.fill_rect(0, 19, 80, 1, b' ', ALERT);
    c.write_at(2, 19, "ПАНИКА в stage2", ALERT);
    let mut msg = Fmt::new();
    let _ = write!(msg, "{}", info);
    c.write_at(2, 20, msg.as_str(), INK);
    halt()
}

fn halt() -> ! {
    loop {
        unsafe { asm!("cli", "hlt") };
    }
}

fn pause() {
    pause_ticks(STEP_TICKS);
}

fn pause_ticks(ticks: u64) {
    let start = unsafe { _rdtsc() };
    while unsafe { _rdtsc() }.wrapping_sub(start) < ticks {
        spin_loop();
    }
}

/// Маленький буфер для форматирования без аллокатора.
struct Fmt {
    data: [u8; 128],
    len: usize,
}

impl Fmt {
    fn new() -> Self {
        Fmt { data: [0; 128], len: 0 }
    }
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.data[..self.len]).unwrap_or("")
    }
}

impl core::fmt::Write for Fmt {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        let n = bytes.len().min(self.data.len() - self.len);
        self.data[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
        Ok(())
    }
}

fn draw_chrome(c: &mut Console) {
    c.clear(INK);
    // Верхняя панель
    c.fill_rect(0, 0, 80, 1, b' ', BAR_BG);
    c.write_at(1, 0, "ASTER BOOT 0.2", BAR_BG);
    c.write_right(80, 0, "BIOS → x86_64 · long mode ", BAR_DIM);

    // Логотип: жёлтая звёздочка + белый ASTER с розовой офсетной тенью
    c.draw_big(4, 3, "*", YELLOW, BLUE, None, 2);
    c.draw_big(18, 3, "ASTER", WHITE, BLUE, Some(PINK), 2);

    c.write_at(4, 8, "рабочая станция · загрузчик Aster Boot 0.2", SOFT);
    c.fill_rect(4, 9, 72, 1, encode('─'), LINE);

    // Подвал
    c.write_at(4, 23, "BIOS → real16 → protected32 → long64", SOFT);
    c.write_right(76, 23, "лист 01 · Aster Boot", SOFT);
}

/// Показать выполненный шаг в таблице-логе и обновить прогресс-бар.
fn step(c: &mut Console, idx: usize, label: &str, result: &str) {
    let row = STEP_ROW0 + idx;
    c.write_at(4, row, "•", YEL);
    c.write_at(STEP_LABEL_COL, row, label, INK);
    c.write_at(STEP_RESULT_COL, row, result, GRN);

    let pct = ((idx + 1) * 100 / TOTAL_STEPS) as u32;
    c.progress(4, 21, 60, pct, INK, LINE);
    let mut p = Fmt::new();
    let _ = write!(p, "{:>3}%", pct);
    c.write_at(66, 21, p.as_str(), INK);
    pause();
}

/// Остановить загрузку с понятной ошибкой на экране и в debugcon.
fn fail(c: &mut Console, title: &str, detail: &str, debug_tag: &str) -> ! {
    c.fill_rect(0, 19, 80, 1, b' ', ALERT);
    c.write_at(2, 19, title, ALERT);
    c.write_at(4, 20, detail, INK);
    let mut m = Fmt::new();
    let _ = write!(m, "S2: FAIL {} ({})\n", debug_tag, detail_ascii(detail));
    debugcon(m.as_str());
    halt()
}

/// В debugcon пишем только ASCII, поэтому русские детали заменяем тегом.
fn detail_ascii(_detail: &str) -> &'static str {
    "see screen"
}

/// Проверка линии A20: адреса X и X+1 МиБ не должны пересекаться.
fn a20_active() -> bool {
    unsafe {
        let lo = 0x20000 as *mut u8;
        let hi = 0x120000 as *mut u8;
        let old_lo = read_volatile(lo);
        let old_hi = read_volatile(hi);
        write_volatile(lo, 0x00);
        write_volatile(hi, 0xFF);
        let ok1 = read_volatile(lo) == 0x00;
        write_volatile(lo, 0xFF);
        write_volatile(hi, 0x00);
        let ok2 = read_volatile(lo) == 0xFF;
        write_volatile(lo, old_lo);
        write_volatile(hi, old_hi);
        ok1 && ok2
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn stage2_main(boot_drive: u64, e820_count: u64) -> ! {
    // Фреймбуфер VBE (если стаб смог включить графический режим)
    let fb_w = unsafe { read_volatile(HANDOFF_FB_W as *const u16) } as u32;
    let fb_h = unsafe { read_volatile(HANDOFF_FB_H as *const u16) } as u32;
    let fb_pitch = unsafe { read_volatile(HANDOFF_FB_PITCH as *const u32) };
    let fb_addr = unsafe { read_volatile(HANDOFF_FB_ADDR as *const u64) };
    let fb_bpp = unsafe { read_volatile(HANDOFF_FB_BPP as *const u8) } as u32;
    let fb_ok = unsafe { read_volatile(HANDOFF_FB_OK as *const u8) } != 0;
    let mut fb_active = false;
    if fb_ok {
        fb_active = aster_console::fb::init(aster_console::fb::FbInfo {
            addr: fb_addr as usize,
            pitch: fb_pitch as usize,
            width: fb_w as usize,
            height: fb_h as usize,
            bpp: fb_bpp,
        });
    }
    if fb_active {
        let mut m = Fmt::new();
        let _ = writeln!(
            m,
            "S2: framebuffer {}x{}x{} @ 0x{:x} pitch={}",
            fb_w, fb_h, fb_bpp, fb_addr, fb_pitch
        );
        debugcon(m.as_str());
    } else {
        debugcon("S2: framebuffer off (VGA text)\n");
        vga_load_builtin_font();
        vga_hide_cursor();
    }
    let mut c = Console::new();
    c.attach_framebuffer();
    draw_chrome(&mut c);

    debugcon("S2: aster boot 0.2 stage2\n");
    pause();

    // Шаг 1. Процессор уже в long mode — сюда попали через стаб.
    step(&mut c, 0, "процессор", "x86_64 · long mode включён");

    // Шаг 2. Линия A20 (включена стабом; проверяем записью/чтением).
    if !a20_active() {
        fail(&mut c, "  загрузка остановлена: линия A20 не отвечает",
             "адреса выше 1 МБ заворачиваются в младшую память", "a20");
    }
    debugcon("S2: a20 active\n");
    step(&mut c, 1, "линия A20", "активна · память выше 1 МБ");

    // Шаг 3. Карта памяти E820.
    if e820_count == 0 || e820_count > 128 {
        fail(&mut c, "  загрузка остановлена: BIOS не вернул карту E820",
             "не удалось определить доступную память", "e820");
    }
    let e820 = unsafe { slice::from_raw_parts(E820_ADDR as *const E820Entry, e820_count as usize) };
    let usable_bytes = e820
        .iter()
        .filter(|e| e.is_usable())
        .map(|e| e.length)
        .fold(0u64, u64::saturating_add);
    let usable_mb = usable_bytes / (1024 * 1024);
    {
        let mut m = Fmt::new();
        let _ = write!(m, "S2: e820 entries={} usable_mb={}\n", e820_count, usable_mb);
        debugcon(m.as_str());
    }
    {
        let mut r = Fmt::new();
        let _ = write!(r, "{} областей · {} МБ доступно", e820_count, usable_mb);
        step(&mut c, 2, "память E820", r.as_str());
    }

    // Шаг 4. Накопитель ATA (primary master, LBA28).
    let Some(ata) = ata::identify() else {
        fail(&mut c, "  загрузка остановлена: накопитель ATA не найден",
             "ожидается диск на primary master (порты 0x1F0..0x1F7)", "ata");
    };
    {
        let model = ata.model_str();
        let mut m = Fmt::new();
        let _ = write!(m, "S2: ata model={}\n", model);
        debugcon(m.as_str());
    }
    {
        let mut show: &str = ata.model_str();
        if show.len() > 30 {
            show = &show[..30];
        }
        let mut r = Fmt::new();
        let _ = write!(r, "{} · ATA PIO", show);
        step(&mut c, 3, "накопитель ATA", r.as_str());
    }

    // Шаг 5. Заголовок ядра, загрузка, контрольная сумма.
    let mut hdr_buf = [0u8; 512];
    if ata::read_sectors(KERNEL_HDR_LBA, 1, hdr_buf.as_mut_ptr()).is_err() {
        fail(&mut c, "  загрузка остановлена: ошибка чтения заголовка ядра",
             "сектор LBA 193 не прочитан с накопителя", "hdr-read");
    }
    let hdr: KernelHeader = unsafe { core::ptr::read_unaligned(hdr_buf.as_ptr() as *const KernelHeader) };
    if !hdr.is_valid() || hdr.magic != KERNEL_HDR_MAGIC {
        fail(&mut c, "  загрузка остановлена: заголовок ядра не опознан",
             "нет сигнатуры ASTRKRNL в секторе LBA 193", "hdr-magic");
    }
    if hdr.version != KERNEL_HDR_VERSION {
        fail(&mut c, "  загрузка остановлена: неподдерживаемая версия заголовка",
             "загрузчик Aster Boot 0.1 ждёт заголовок версии 1", "hdr-version");
    }
    if hdr.load_addr != KERNEL_LOAD_ADDR {
        fail(&mut c, "  загрузка остановлена: неверный адрес загрузки ядра",
             "ядро должно грузиться по физическому адресу 0x100000", "hdr-addr");
    }
    if hdr.size == 0 || hdr.size > MAX_KERNEL_BYTES || hdr.entry_offset as u64 >= hdr.size {
        fail(&mut c, "  загрузка остановлена: некорректный размер ядра",
             "размер или точка входа в заголовке вне допустимых пределов", "hdr-size");
    }
    {
        let mut m = Fmt::new();
        let _ = write!(
            m,
            "S2: kernel header ok size={} checksum=0x{:08x}\n",
            hdr.size, hdr.checksum
        );
        debugcon(m.as_str());
    }
    let kernel_sectors = hdr.size.div_ceil(512) as u32;
    if ata::read_sectors(KERNEL_LBA, kernel_sectors, hdr.load_addr as *mut u8).is_err() {
        fail(&mut c, "  загрузка остановлена: ошибка чтения образа ядра",
             "диск вернул ошибку при чтении секторов ядра", "kernel-read");
    }
    let mut sum: u32 = 0;
    unsafe {
        for i in 0..hdr.size {
            sum = sum.wrapping_add(read_volatile((hdr.load_addr + i) as *const u8) as u32);
        }
    }
    if sum != hdr.checksum {
        let mut m = Fmt::new();
        let _ = write!(m, "S2: FAIL kernel checksum got=0x{:08x}\n", sum);
        debugcon(m.as_str());
        fail(&mut c, "  загрузка остановлена: контрольная сумма ядра не совпала",
             "образ на диске повреждён, пересоберите aster.img", "kernel-sum");
    }
    debugcon("S2: kernel loaded at 0x100000 checksum ok\n");
    {
        let mut r = Fmt::new();
        let _ = write!(r, "{} Б → 0x{:x} · сумма ок", hdr.size, hdr.load_addr);
        step(&mut c, 4, "ядро Aster Kernel", r.as_str());
    }

    // Модуль init (ring 3) лежит сразу после ядра: заголовок ASTRINIT + образ.
    let init_hdr_lba = KERNEL_LBA + kernel_sectors;
    let mut init_buf = [0u8; 512];
    if ata::read_sectors(init_hdr_lba, 1, init_buf.as_mut_ptr()).is_err() {
        fail(&mut c, "  загрузка остановлена: ошибка чтения заголовка init",
             "сектор с заголовком модуля init не прочитан с накопителя", "init-hdr-read");
    }
    let ihdr: KernelHeader = unsafe { core::ptr::read_unaligned(init_buf.as_ptr() as *const KernelHeader) };
    if ihdr.magic != INIT_MODULE_MAGIC || ihdr.version != INIT_MODULE_VERSION {
        fail(&mut c, "  загрузка остановлена: модуль init не опознан",
             "нет сигнатуры ASTRINIT сразу после образа ядра", "init-magic");
    }
    if ihdr.load_addr != INIT_LOAD_ADDR {
        fail(&mut c, "  загрузка остановлена: неверный адрес загрузки init",
             "модуль init должен грузиться по физическому адресу 0x300000", "init-addr");
    }
    if ihdr.size == 0 || ihdr.size > MAX_INIT_BYTES || ihdr.entry_offset != 0 {
        fail(&mut c, "  загрузка остановлена: некорректный размер init",
             "размер или точка входа модуля init вне допустимых пределов", "init-size");
    }
    {
        let mut m = Fmt::new();
        let _ = write!(m, "S2: init header ok size={} checksum=0x{:08x}\n", ihdr.size, ihdr.checksum);
        debugcon(m.as_str());
    }
    let init_sectors = ihdr.size.div_ceil(512) as u32;
    if ata::read_sectors(init_hdr_lba + 1, init_sectors, ihdr.load_addr as *mut u8).is_err() {
        fail(&mut c, "  загрузка остановлена: ошибка чтения модуля init",
             "диск вернул ошибку при чтении секторов init", "init-read");
    }
    let mut init_sum: u32 = 0;
    unsafe {
        for i in 0..ihdr.size {
            init_sum = init_sum.wrapping_add(read_volatile((ihdr.load_addr + i) as *const u8) as u32);
        }
    }
    if init_sum != ihdr.checksum {
        let mut m = Fmt::new();
        let _ = write!(m, "S2: FAIL init checksum got=0x{:08x}\n", init_sum);
        debugcon(m.as_str());
        fail(&mut c, "  загрузка остановлена: контрольная сумма init не совпала",
             "модуль init на диске повреждён, пересоберите aster.img", "init-sum");
    }
    debugcon("S2: init module loaded at 0x300000 checksum ok\n");

    // Шаг 6. BootInfo и передача управления.
    let stage2_size = unsafe { (&__image_end as *const u8 as u64).wrapping_sub(STAGE2_BASE) };
    let info = BootInfo {
        magic: BOOT_INFO_MAGIC,
        version: BOOT_INFO_VERSION,
        kernel_phys: hdr.load_addr,
        kernel_size: hdr.size,
        kernel_entry: hdr.load_addr + hdr.entry_offset as u64,
        kernel_checksum: hdr.checksum,
        mem_map_addr: E820_ADDR,
        mem_map_count: e820_count as u32,
        mem_map_entry_size: E820_ENTRY_SIZE,
        total_memory_bytes: usable_bytes,
        boot_drive,
        stage2_phys: STAGE2_BASE,
        stage2_size,
        vga_text_addr: aster_console::VGA_ADDR as u64,
        screen_cols: aster_console::COLS as u32,
        screen_rows: aster_console::ROWS as u32,
        init_phys: ihdr.load_addr,
        init_size: ihdr.size,
        init_checksum: ihdr.checksum,
        fb_addr: if fb_active { fb_addr } else { 0 },
        fb_pitch: if fb_active { fb_pitch } else { 0 },
        fb_width: if fb_active { fb_w } else { 0 },
        fb_height: if fb_active { fb_h } else { 0 },
        fb_bpp: if fb_active { fb_bpp } else { 0 },
    };
    debugcon("S2: bootinfo at 0x6000 magic=ASTR\n");
    unsafe {
        write_volatile(BOOT_INFO_ADDR as *mut BootInfo, info);
    }
    {
        let mut r = Fmt::new();
        let _ = write!(r, "BootInfo @ 0x{:x} · магия ASTR", BOOT_INFO_ADDR);
        step(&mut c, 5, "протокол Aster Boot", r.as_str());
    }

    c.write_at(4, 18, "→ передача управления ядру Aster Kernel...", YEL);
    debugcon("S2: jumping to kernel\n");
    pause_ticks(STEP_TICKS * 2);

    let entry_addr = info.kernel_entry as usize;
    let info_ref: &BootInfo = unsafe { &*(BOOT_INFO_ADDR as *const BootInfo) };
    let entry: extern "C" fn(&BootInfo) -> ! = unsafe { core::mem::transmute(entry_addr) };
    entry(info_ref);
}
