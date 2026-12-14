//! Aster Console — минимальный драйвер текстового режима VGA (80×25).
//!
//! Используется загрузчиком stage2 и ядром. Умеет:
//! - писать символы с атрибутами цвета в текстовый буфер 0xB8000;
//! - переводить кириллицу UTF-8 в кодовые позиции CP866;
//! - рисовать крупный «печатный» логотип полублоками (▀) с офсетной тенью;
//! - выводить отладочные строки в порт 0xE9 (isa-debugcon в QEMU);
//! - работать с портами ввода-вывода (для ATA PIO и шрифта VGA).

#![no_std]

pub mod fb;
pub mod font;
pub mod mem;
pub mod vga_font;

use core::fmt;
use core::ptr::{read_volatile, write_volatile};

pub const VGA_ADDR: usize = 0xB8000;
pub const COLS: usize = 80;
pub const ROWS: usize = 25;

/// Атрибут знакоместа VGA: (фон << 4) | текст.
/// Мигание отключено стабом stage2 (INT 10h AX=1003h), поэтому фон — 0..15.
pub mod attr {
    // лист загрузчика: синий фон
    pub const INK_ON_BLUE: u8 = 0x1F; // белый на синем
    pub const GRAY_ON_BLUE: u8 = 0x17; // светло-серый на синем
    pub const YELLOW_ON_BLUE: u8 = 0x1E; // жёлтый на синем
    pub const PINK_ON_BLUE: u8 = 0x1D; // розовый на синем
    pub const GREEN_ON_BLUE: u8 = 0x1A; // зелёный на синем
    pub const CYAN_ON_BLUE: u8 = 0x1B; // голубой на синем
    pub const RED_ON_BLUE: u8 = 0x1C; // красный на синем
    pub const BLACK_ON_BLUE: u8 = 0x10; // чёрный на синем

    // экран ядра: чёрный фон
    pub const WHITE_ON_BLACK: u8 = 0x0F;
    pub const GRAY_ON_BLACK: u8 = 0x07;
    pub const DIM_ON_BLACK: u8 = 0x08;
    pub const YELLOW_ON_BLACK: u8 = 0x0E;
    pub const PINK_ON_BLACK: u8 = 0x0D;
    pub const GREEN_ON_BLACK: u8 = 0x0A;
    pub const CYAN_ON_BLACK: u8 = 0x0B;
    pub const BLUE_ON_BLACK: u8 = 0x09;
    pub const RED_ON_BLACK: u8 = 0x0C;

    // палитра
    pub const BLACK: u8 = 0;
    pub const BLUE: u8 = 1;
    pub const GRAY: u8 = 7;
    pub const PINK: u8 = 13;
    pub const YELLOW: u8 = 14;
    pub const WHITE: u8 = 15;
}

/// Порт ввода-вывода: записать байт.
#[inline]
pub unsafe fn outb(port: u16, value: u8) {
    unsafe {
        core::arch::asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
    }
}

/// Порт ввода-вывода: прочитать байт.
#[inline]
pub unsafe fn inb(port: u16) -> u8 {
    let v: u8;
    unsafe {
        core::arch::asm!("in al, dx", out("al") v, in("dx") port, options(nomem, nostack, preserves_flags));
    }
    v
}

/// Порт ввода-вывода: записать слово.
#[inline]
pub unsafe fn outw(port: u16, value: u16) {
    unsafe {
        core::arch::asm!("out dx, ax", in("dx") port, in("ax") value, options(nomem, nostack, preserves_flags));
    }
}

/// Порт ввода-вывода: прочитать слово.
#[inline]
pub unsafe fn inw(port: u16) -> u16 {
    let v: u16;
    unsafe {
        core::arch::asm!("in ax, dx", out("ax") v, in("dx") port, options(nomem, nostack, preserves_flags));
    }
    v
}

/// Порт ввода-вывода: записать двойное слово (APIC, IOAPIC, PCI).
#[inline]
pub unsafe fn outl(port: u16, value: u32) {
    unsafe {
        core::arch::asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack, preserves_flags));
    }
}

/// Порт ввода-вывода: прочитать двойное слово.
#[inline]
pub unsafe fn inl(port: u16) -> u32 {
    let v: u32;
    unsafe {
        core::arch::asm!("in eax, dx", out("eax") v, in("dx") port, options(nomem, nostack, preserves_flags));
    }
    v
}

/// Отладочный вывод в порт 0xE9 (в QEMU — isa-debugcon с ключом -debugcon).
/// На время строки прерывания выключаются, чтобы вывод другой задачи или
/// обработчика не разорвал её посреди строки.
pub fn debugcon(s: &str) {
    use core::arch::asm;
    let flags: u64;
    unsafe {
        asm!("pushfq", "pop {}", out(reg) flags, options(nomem, nostack));
        asm!("cli", options(nomem, nostack, preserves_flags));
    }
    for &b in s.as_bytes() {
        unsafe { outb(0xE9, b) };
    }
    if flags & (1 << 9) != 0 {
        unsafe { asm!("sti", options(nomem, nostack, preserves_flags)) };
    }
}

/// Преобразует char в байт для VGA-консоли: ASCII как есть,
/// строчная кириллица — в кодовые позиции CP866, спецсимволы — в CP437.
pub fn encode(ch: char) -> u8 {
    let c = ch as u32;
    if c < 0x80 {
        return c as u8;
    }
    match ch {
        '█' => 0xDB, // полноэкранный блок
        '▒' => 0xB1,
        '░' => 0xB0,
        '▓' => 0xB2,
        '▀' => 0xDF,
        '▄' => 0xDC,
        '·' => 0xFA,
        '•' => 0xF9,
        '→' => 0x1A,
        '─' => 0xC4,
        '│' => 0xB3,
        '■' => 0xFE,
        'А'..='П' => 0x80 + (c - 'А' as u32) as u8,
        'Р'..='Я' => 0x90 + (c - 'Р' as u32) as u8,
        'а'..='п' => 0xA0 + (c - 'а' as u32) as u8,
        'р'..='я' => 0xE0 + (c - 'р' as u32) as u8,
        'Ё' => 0xF0,
        'ё' => 0xF1,
        _ => b'?',
    }
}

/// Текстовый экран 80×25 поверх VGA.
pub struct Console {
    base: *mut u16,
    pub cols: usize,
    pub rows: usize,
    pub col: usize,
    pub row: usize,
    pub attr: u8,
    /// Графический режим (VBE-фреймбуфер) вместо текстового VGA.
    fb: bool,
    ox: usize,
    oy: usize,
    /// Теневая сетка знакомест для графического режима.
    cells: [u16; COLS * ROWS],
}

impl Default for Console {
    fn default() -> Self {
        Self::new()
    }
}

impl Console {
    pub const fn new() -> Self {
        Self {
            base: VGA_ADDR as *mut u16,
            cols: COLS,
            rows: ROWS,
            col: 0,
            row: 0,
            attr: attr::WHITE_ON_BLACK,
            fb: false,
            ox: 0,
            oy: 0,
            cells: [0; COLS * ROWS],
        }
    }

    /// Подключить графический фреймбуфер, если он настроен через `fb::init`.
    /// Знакоместа 80×25 центрируются на экране. Возвращает true в графическом режиме.
    pub fn attach_framebuffer(&mut self) -> bool {
        if let Some(info) = fb::info() {
            self.fb = true;
            self.ox = info.width.saturating_sub(self.cols * fb::GLYPH_W) / 2;
            self.oy = info.height.saturating_sub(self.rows * fb::GLYPH_H) / 2;
            true
        } else {
            self.fb = false;
            false
        }
    }

    pub fn framebuffer(&self) -> bool {
        self.fb
    }

    fn render_cell(&self, col: usize, row: usize) {
        if !self.fb {
            return;
        }
        let cell = self.cells[row * self.cols + col];
        let ch = cell as u8;
        let attr = (cell >> 8) as u8;
        let fg = fb::color(attr & 0x0F);
        let bg = fb::color((attr >> 4) & 0x0F);
        fb::draw_glyph(self.ox + col * fb::GLYPH_W, self.oy + row * fb::GLYPH_H, ch, fg, bg);
    }

    /// Перерисовать из теневой сетки все знакоместа, пересекающие
    /// пиксельный прямоугольник (используется для стирания курсора мыши).
    pub fn redraw_pixel_rect(&mut self, x: usize, y: usize, w: usize, h: usize) {
        if !self.fb {
            return;
        }
        let Some(info) = fb::info() else { return };
        if x + w <= self.ox || y + h <= self.oy || x >= info.width || y >= info.height {
            return;
        }
        let x0 = x.saturating_sub(self.ox) / fb::GLYPH_W;
        let x1 = ((x + w - 1).saturating_sub(self.ox) / fb::GLYPH_W).min(self.cols - 1);
        let y0 = y.saturating_sub(self.oy) / fb::GLYPH_H;
        let y1 = ((y + h - 1).saturating_sub(self.oy) / fb::GLYPH_H).min(self.rows - 1);
        for r in y0..=y1 {
            for c in x0..=x1 {
                self.render_cell(c, r);
            }
        }
    }

    /// Сдвинуть область знакомест [x, x+width) на строках top..=bottom вверх
    /// на одну строку; нижняя строка очищается пробелами.
    pub fn scroll_region(&mut self, x: usize, width: usize, top: usize, bottom: usize) {
        if top >= bottom || bottom >= self.rows {
            return;
        }
        let x1 = (x + width).min(self.cols);
        let blank = ((attr::WHITE_ON_BLACK as u16) << 8) | b' ' as u16;
        if self.fb {
            for r in top..bottom {
                for c in x..x1 {
                    self.cells[r * self.cols + c] = self.cells[(r + 1) * self.cols + c];
                }
            }
            for c in x..x1 {
                self.cells[bottom * self.cols + c] = blank;
            }
            for r in top..=bottom {
                for c in x..x1 {
                    self.render_cell(c, r);
                }
            }
        } else {
            for r in top..bottom {
                for c in x..x1 {
                    unsafe {
                        let v = read_volatile(self.cell((r + 1) * self.cols + c));
                        write_volatile(self.cell(r * self.cols + c), v);
                    }
                }
            }
            for c in x..x1 {
                unsafe { write_volatile(self.cell(bottom * self.cols + c), blank) };
            }
        }
    }

    #[inline]
    fn cell(&self, idx: usize) -> *mut u16 {
        unsafe { (self.base as *mut u16).add(idx) }
    }

    /// Записать символ по координатам (0,0 — левый верхний угол).
    #[inline]
    pub fn put(&mut self, col: usize, row: usize, ch: u8, attr: u8) {
        if col < self.cols && row < self.rows {
            let idx = row * self.cols + col;
            if self.fb {
                self.cells[idx] = ((attr as u16) << 8) | ch as u16;
                self.render_cell(col, row);
            } else {
                unsafe { write_volatile(self.cell(idx), ((attr as u16) << 8) | ch as u16) };
            }
        }
    }

    /// Записать char по координатам с перекодировкой.
    #[inline]
    pub fn put_ch(&mut self, col: usize, row: usize, ch: char, attr: u8) {
        self.put(col, row, encode(ch), attr);
    }

    /// Залить экран пробелами с атрибутом, вернуть курсор в начало.
    pub fn clear(&mut self, attr: u8) {
        let blank = ((attr as u16) << 8) | b' ' as u16;
        for c in self.cells.iter_mut() {
            *c = blank;
        }
        if self.fb {
            fb::fill_screen(fb::color((attr >> 4) & 0x0F));
        } else {
            for i in 0..self.cols * self.rows {
                unsafe { write_volatile(self.cell(i), blank) };
            }
        }
        self.col = 0;
        self.row = 0;
        self.attr = attr;
    }

    /// Залить прямоугольник одним символом.
    pub fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, ch: u8, attr: u8) {
        for r in y..(y + h).min(self.rows) {
            for c in x..(x + w).min(self.cols) {
                self.put(c, r, ch, attr);
            }
        }
    }

    /// Написать строку в позицию (col,row) с атрибутом; вернуть колонку после текста.
    pub fn write_at(&mut self, col: usize, row: usize, s: &str, attr: u8) -> usize {
        let mut x = col;
        for ch in s.chars() {
            if x >= self.cols {
                break;
            }
            self.put(x, row, encode(ch), attr);
            x += 1;
        }
        x
    }

    /// Написать строку так, чтобы она закончилась в колонке `right` (не включая).
    pub fn write_right(&mut self, right: usize, row: usize, s: &str, attr: u8) {
        let n = s.chars().count();
        let x = right.saturating_sub(n);
        self.write_at(x, row, s, attr);
    }

    /// Написать по центру экрана в строке `row`.
    pub fn write_centered(&mut self, row: usize, s: &str, attr: u8) {
        let n = s.chars().count();
        let x = self.cols.saturating_sub(n) / 2;
        self.write_at(x, row, s, attr);
    }

    /// Вывести символ в текущую позицию курсора (с переносом строки по '\n').
    pub fn putc(&mut self, ch: char) {
        if ch == '\n' {
            self.col = 0;
            self.row += 1;
            return;
        }
        if self.col >= self.cols {
            self.col = 0;
            self.row += 1;
        }
        if self.row < self.rows {
            self.put(self.col, self.row, encode(ch), self.attr);
            self.col += 1;
        }
    }

    /// Вывести строку с текущей позиции.
    pub fn puts(&mut self, s: &str) {
        for ch in s.chars() {
            self.putc(ch);
        }
    }

    /// Установить курсор в позицию (col,row) для последующего puts.
    pub fn set_pos(&mut self, col: usize, row: usize) {
        self.col = col;
        self.row = row;
    }

    /// Ширина крупного текста в знакоместах при заданном масштабе по X.
    pub fn big_width(text: &str, scale: usize) -> usize {
        let n = text.chars().count();
        if n == 0 { 0 } else { n * 6 * scale - scale }
    }

    /// Нарисовать крупный текст 5×7 полублоками (▀): каждый пиксель шрифта —
    /// знакоместо 8×8 пикселей, height = 4 строки. `shadow` — цвет офсетной
    /// тени (сдвиг на один пиксель вправо, как при неточной приводке в риск-печати).
    pub fn draw_big(&mut self, x: usize, y: usize, text: &str, fg: u8, bg: u8, shadow: Option<u8>, scale: usize) {
        let width = Self::big_width(text, scale);
        let pitch = 6 * scale;
        let pixel_at = |cell: isize, row: usize| -> bool {
            if cell < 0 || row >= 7 {
                return false;
            }
            let c = cell as usize;
            let idx = c / pitch;
            let within = c % pitch;
            if within >= 5 * scale {
                return false;
            }
            let Some(ch) = text.chars().nth(idx) else { return false };
            let Some(rows) = font::glyph(ch) else { return false };
            let pcol = within / scale;
            (rows[row] >> (4 - pcol)) & 1 != 0
        };
        for band in 0..4usize {
            let r_top = band * 2;
            let r_bot = band * 2 + 1;
            for c in 0..width {
                let mt = pixel_at(c as isize, r_top);
                let mb = pixel_at(c as isize, r_bot);
                let (st, sb) = match shadow {
                    Some(_) => (pixel_at(c as isize - 1, r_top), pixel_at(c as isize - 1, r_bot)),
                    None => (false, false),
                };
                let sh = shadow.unwrap_or(bg);
                let top = if mt { fg } else if st { sh } else { bg };
                let bot = if mb { fg } else if sb { sh } else { bg };
                self.put(x + c, y + band, 0xDF, (bot << 4) | top);
            }
        }
    }

    /// Полоса прогресса: `width` знакомест, `pct` 0..=100.
    pub fn progress(&mut self, x: usize, y: usize, width: usize, pct: u32, fill_attr: u8, track_attr: u8) {
        let filled = (width * pct.min(100) as usize) / 100;
        for i in 0..width {
            if i < filled {
                self.put(x + i, y, 0xDB, fill_attr);
            } else {
                self.put(x + i, y, 0xB0, track_attr);
            }
        }
    }
}

impl fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.puts(s);
        Ok(())
    }
}


/// Загрузить набор глифов 8×16 в шрифт VGA (плоскость 2 видеопамяти).
/// Последовательность регистров повторяет stdvga_load_font из SeaBIOS.
/// После загрузки шрифт действует и в 64-битном режиме — им пользуются
/// и загрузчик, и ядро.
pub fn vga_load_font(glyphs: &[(u8, [u8; 16])]) {
    unsafe {
        // get_font_access: доступ к плоскости 2 через окно 0xA0000
        outb(0x3C4, 0x00); outb(0x3C5, 0x01);
        outb(0x3C4, 0x02); outb(0x3C5, 0x04);
        outb(0x3C4, 0x04); outb(0x3C5, 0x07);
        outb(0x3C4, 0x00); outb(0x3C5, 0x03);
        outb(0x3CE, 0x04); outb(0x3CF, 0x02);
        outb(0x3CE, 0x05); outb(0x3CF, 0x00);
        outb(0x3CE, 0x06); outb(0x3CF, 0x04);

        for (code, rows) in glyphs {
            let dst = (0xA0000 + (*code as usize) * 32) as *mut u8;
            for (i, &b) in rows.iter().enumerate() {
                write_volatile(dst.add(i), b);
            }
        }

        // release_font_access: вернуть текстовый режим
        outb(0x3C4, 0x00); outb(0x3C5, 0x01);
        outb(0x3C4, 0x02); outb(0x3C5, 0x03);
        outb(0x3C4, 0x04); outb(0x3C5, 0x03);
        outb(0x3C4, 0x00); outb(0x3C5, 0x03);
        let misc = inb(0x3CC);
        outb(0x3CE, 0x06); outb(0x3CF, if misc & 0x01 != 0 { 0x0E } else { 0x0A });
        outb(0x3CE, 0x04); outb(0x3CF, 0x00);
        outb(0x3CE, 0x05); outb(0x3CF, 0x10);
    }
}

/// Загрузить встроенный шрифт Aster (ASCII + кириллица + спецсимволы).
pub fn vga_load_builtin_font() {
    vga_load_font(vga_font::GLYPHS);
}

/// Спрятать аппаратный текстовый курсор VGA (CRTC регистр 0x0A, бит 5).
pub fn vga_hide_cursor() {
    unsafe {
        outb(0x3D4, 0x0A);
        let v = inb(0x3D5);
        outb(0x3D5, v | 0x20);
    }
}
