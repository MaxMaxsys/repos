//! Экран ядра: верхняя панель с часами, журнал загрузки, область вывода
//! оболочки с прокруткой и строка ввода. Доступ к экрану — через SCREEN.

use aster_console::attr::*;
use aster_console::{Console, encode, fb};
use crate::sync::IrqLock;
use crate::util::Fmt;
use core::fmt::Write as _;

const DIM: u8 = DIM_ON_BLACK;
const ALERT: u8 = 0x4F; // белый на красном

const TOP_LEFT: u8 = INK_ON_BLUE;
const TOP_RIGHT: u8 = CYAN_ON_BLUE;

pub const BOOT_ROW0: usize = 9;
const OUT_X: usize = 4;
const OUT_W: usize = 72;
const OUT_R0: usize = 17;
const OUT_R1: usize = 21;
const INPUT_ROW: usize = 22;
const INPUT_X: usize = 4;
const INPUT_COL0: usize = 11; // сразу после "aster> "

pub struct Screen {
    c: Console,
    out_row: usize,
    out_col: usize,
    shown_sec: u64,
}

const CURSOR_W: usize = 12;
const CURSOR_H: usize = 19;
const CURSOR_OUTLINE: [u16; CURSOR_H] = [
    0x8000, 0xC000, 0xA000, 0x9000, 0x8800, 0x8400, 0x8200, 0x8100, 0x8080, 0x8040, 0x8020,
    0x8010, 0x83E0, 0x9200, 0xA900, 0xC480, 0x8280, 0x0180, 0x0000,
];
const CURSOR_FILL: [u16; CURSOR_H] = [
    0x0000, 0x0000, 0x4000, 0x6000, 0x7000, 0x7800, 0x7C00, 0x7E00, 0x7F00, 0x7F80, 0x7FC0,
    0x7FE0, 0x7C00, 0x6C00, 0x4600, 0x0300, 0x0080, 0x0000, 0x0000,
];

fn draw_cursor_at(x: usize, y: usize) {
    for row in 0..CURSOR_H {
        let o = CURSOR_OUTLINE[row];
        let f = CURSOR_FILL[row];
        if o == 0 && f == 0 {
            continue;
        }
        for col in 0..CURSOR_W {
            let bit = 0x8000u16 >> col;
            if o & bit != 0 {
                fb::put_pixel(x + col, y + row, 0x000000);
            } else if f & bit != 0 {
                fb::put_pixel(x + col, y + row, 0xFFFFFF);
            }
        }
    }
}

impl Screen {
    const fn new() -> Self {
        Screen { c: Console::new(), out_row: OUT_R0, out_col: 0, shown_sec: 0 }
    }

    fn draw_clock(&mut self, secs: u64) {
        let h = secs / 3600;
        let m = (secs / 60) % 60;
        let s = secs % 60;
        let mut f = Fmt::new();
        let _ = write!(f, "{:02}:{:02}:{:02} · {} Гц · long mode ", h, m, s, crate::pit::HZ);
        self.c.write_right(80, 0, f.as_str(), TOP_RIGHT);
    }

    /// Перерисовать курсор мыши поверх содержимого экрана.
    fn overlay_cursor(&self) {
        if self.c.framebuffer() {
            let (x, y) = crate::mouse::pos();
            draw_cursor_at(x.max(0) as usize, y.max(0) as usize);
        }
    }

    fn scroll(&mut self) {
        self.c.scroll_region(OUT_X, OUT_W, OUT_R0, OUT_R1);
    }

    fn newline(&mut self) {
        self.out_col = 0;
        if self.out_row >= OUT_R1 {
            self.scroll();
        } else {
            self.out_row += 1;
        }
    }

    fn putc(&mut self, ch: char) {
        if ch == '\n' {
            self.newline();
            return;
        }
        if self.out_col >= OUT_W {
            self.newline();
        }
        self.c.put(OUT_X + self.out_col, self.out_row, encode(ch), WHITE_ON_BLACK);
        self.out_col += 1;
    }
}

static SCREEN: IrqLock<Screen> = IrqLock::new(Screen::new());

pub fn init() {
    let mut s = SCREEN.lock();
    s.c.attach_framebuffer();
    s.c.clear(WHITE_ON_BLACK);

    // Верхняя панель
    s.c.fill_rect(0, 0, 80, 1, b' ', INK_ON_BLUE);
    s.c.write_at(1, 0, "ASTER KERNEL 0.7", TOP_LEFT);
    s.draw_clock(0);

    // Логотип и подзаголовок
    s.c.draw_big(4, 2, "*", YELLOW, BLACK, None, 2);
    s.c.draw_big(18, 2, "ASTER", WHITE, BLACK, Some(PINK), 2);
    s.c.write_at(4, 6, "Aster Kernel 0.7 · этап 6 · пользовательское пространство Aster OS", WHITE_ON_BLACK);
    s.c.write_at(4, 7, "управление принято от Aster Boot 0.2 · x86_64 · long mode", DIM);
    s.c.fill_rect(4, 8, 72, 1, encode('─'), DIM);
    s.c.fill_rect(4, 16, 72, 1, encode('─'), DIM);

    // Подсказка внизу
    s.c.write_at(4, 24, "help: справка · Enter: ввод · Backspace: стереть", DIM);
    s.c.write_right(76, 24, "лист 02 · aster kernel", DIM);

    s.out_row = OUT_R0;
    s.out_col = 0;
}

pub fn boot_line(idx: usize, text: &str) {
    let mut s = SCREEN.lock();
    let row = BOOT_ROW0 + idx;
    s.c.write_at(4, row, "■", GREEN_ON_BLACK);
    s.c.write_at(6, row, text, WHITE_ON_BLACK);
    s.overlay_cursor();
}

pub fn boot_done(text: &str) {
    let mut s = SCREEN.lock();
    s.c.write_at(4, 15, "■", GREEN_ON_BLACK);
    s.c.write_at(6, 15, text, GREEN_ON_BLACK);
    s.overlay_cursor();
}

pub fn on_tick(ticks: u64) {
    if crate::ui::active() {
        return;
    }
    let sec = ticks / crate::pit::HZ;
    let mut s = SCREEN.lock();
    if sec != s.shown_sec {
        s.shown_sec = sec;
        s.draw_clock(sec);
        s.overlay_cursor();
    }
}

pub fn draw_input(buf: &[u8]) {
    let mut s = SCREEN.lock();
    s.c.fill_rect(INPUT_X, INPUT_ROW, 76, 1, b' ', WHITE_ON_BLACK);
    s.c.write_at(INPUT_X, INPUT_ROW, "aster> ", YELLOW_ON_BLACK);
    let mut x = INPUT_COL0;
    for &b in buf {
        if x < 79 {
            s.c.put(x, INPUT_ROW, b, WHITE_ON_BLACK);
        }
        x += 1;
    }
    if x < 79 {
        s.c.put(x, INPUT_ROW, b'_', DIM);
    }
    s.overlay_cursor();
}

pub fn puts(text: &str) {
    if crate::ui::active() {
        return;
    }
    let mut s = SCREEN.lock();
    for ch in text.chars() {
        s.putc(ch);
    }
    s.overlay_cursor();
}

pub fn newline() {
    if crate::ui::active() {
        return;
    }
    let mut s = SCREEN.lock();
    s.newline();
    s.overlay_cursor();
}

pub fn clear_output() {
    if crate::ui::active() {
        return;
    }
    let mut s = SCREEN.lock();
    for r in OUT_R0..=OUT_R1 {
        s.c.fill_rect(OUT_X, r, OUT_W, 1, b' ', WHITE_ON_BLACK);
    }
    s.out_row = OUT_R0;
    s.out_col = 0;
    s.overlay_cursor();
}

/// Показать курсор мыши в его текущей позиции (после инициализации мыши).
pub fn cursor_show() {
    if crate::ui::active() {
        return;
    }
    let s = SCREEN.lock();
    s.overlay_cursor();
}

/// Передвинуть курсор: стереть старую позицию (перерисовать знакоместа
/// из теневой сетки) и нарисовать стрелку в новой.
pub fn cursor_move(old_x: i32, old_y: i32, new_x: i32, new_y: i32) {
    if crate::ui::active() {
        return;
    }
    let mut s = SCREEN.lock();
    if !s.c.framebuffer() {
        return;
    }
    s.c.redraw_pixel_rect(old_x.max(0) as usize, old_y.max(0) as usize, CURSOR_W, CURSOR_H);
    draw_cursor_at(new_x.max(0) as usize, new_y.max(0) as usize);
}

pub fn fatal(title: &str, detail: &str) -> ! {
    {
        let mut s = SCREEN.lock();
        s.c.fill_rect(0, 19, 80, 1, b' ', ALERT);
        s.c.write_at(2, 19, title, ALERT);
        s.c.fill_rect(0, 20, 80, 1, b' ', WHITE_ON_BLACK);
        s.c.write_at(4, 20, detail, WHITE_ON_BLACK);
    }
    crate::util::halt()
}
