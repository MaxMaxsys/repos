//! Драйвер мыши PS/2 (порт AUX i8042, IRQ12): пакеты из 3 байт,
//! положение курсора и кнопки. Курсор рисуется на фреймбуфере (screen.rs).

use crate::sync::IrqLock;
use crate::util::Fmt;
use aster_console::{debugcon, inb, outb};
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

const CURSOR_W: i32 = 12;
const CURSOR_H: i32 = 19;

#[derive(Clone, Copy)]
pub struct MouseInfo {
    pub x: i32,
    pub y: i32,
    pub buttons: u8,
    pub packets: u64,
    pub dx_total: i64,
    pub dy_total: i64,
}

struct MouseState {
    x: i32,
    y: i32,
    buttons: u8,
    packets: u64,
    dx_total: i64,
    dy_total: i64,
    cycle: usize,
    bytes: [u8; 3],
}

static STATE: IrqLock<MouseState> = IrqLock::new(MouseState {
    x: 0,
    y: 0,
    buttons: 0,
    packets: 0,
    dx_total: 0,
    dy_total: 0,
    cycle: 0,
    bytes: [0; 3],
});

static READY: AtomicBool = AtomicBool::new(false);

/// Очередь нажатий/отпусканий левой кнопки для графической оболочки.
/// Упаковка: бит 31 — нажатие (1) / отпускание (0), биты 16..25 — x, 0..9 — y.
const EVQ_SIZE: usize = 16;
static EVQ: [AtomicU32; EVQ_SIZE] = [const { AtomicU32::new(0) }; EVQ_SIZE];
static EVQ_HEAD: AtomicUsize = AtomicUsize::new(0);
static EVQ_TAIL: AtomicUsize = AtomicUsize::new(0);

fn push_event(x: i32, y: i32, pressed: bool) {
    let head = EVQ_HEAD.load(Ordering::Relaxed);
    let next = (head + 1) % EVQ_SIZE;
    if next == EVQ_TAIL.load(Ordering::Acquire) {
        return;
    }
    let packed = ((pressed as u32) << 31)
        | (((x.max(0) as u32) & 0x3FF) << 16)
        | ((y.max(0) as u32) & 0x3FF);
    EVQ[head].store(packed, Ordering::Relaxed);
    EVQ_HEAD.store(next, Ordering::Release);
}

/// Событие мыши для оболочки.
pub struct MouseEvent {
    pub x: i32,
    pub y: i32,
    pub pressed: bool,
}

pub fn pop_event() -> Option<MouseEvent> {
    let tail = EVQ_TAIL.load(Ordering::Relaxed);
    if tail == EVQ_HEAD.load(Ordering::Acquire) {
        return None;
    }
    let v = EVQ[tail].load(Ordering::Relaxed);
    EVQ_TAIL.store((tail + 1) % EVQ_SIZE, Ordering::Release);
    Some(MouseEvent {
        x: ((v >> 16) & 0x3FF) as i32,
        y: (v & 0x3FF) as i32,
        pressed: v & (1 << 31) != 0,
    })
}

fn wait_write() -> bool {
    for _ in 0..200_000 {
        if unsafe { inb(0x64) } & 2 == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn wait_read() -> bool {
    for _ in 0..200_000 {
        if unsafe { inb(0x64) } & 1 != 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn kbd_cmd(cmd: u8) -> bool {
    if !wait_write() {
        return false;
    }
    unsafe { outb(0x64, cmd) };
    true
}

/// Отправить байт мыши (через 0xD4) и дождаться ответа (ACK = 0xFA).
fn aux_write(val: u8) -> Option<u8> {
    if !kbd_cmd(0xD4) || !wait_write() {
        return None;
    }
    unsafe { outb(0x60, val) };
    if wait_read() {
        Some(unsafe { inb(0x60) })
    } else {
        None
    }
}

pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

pub fn pos() -> (i32, i32) {
    let st = STATE.lock();
    (st.x, st.y)
}

pub fn info() -> MouseInfo {
    let st = STATE.lock();
    MouseInfo {
        x: st.x,
        y: st.y,
        buttons: st.buttons,
        packets: st.packets,
        dx_total: st.dx_total,
        dy_total: st.dy_total,
    }
}

/// Инициализация i8042 AUX: прерывание IRQ12, поток данных, стартовая позиция.
pub fn init() -> bool {
    if !kbd_cmd(0xA8) {
        return false; // включить порт AUX
    }
    // Конфигурация контроллера: bit1 = прерывание AUX, bit5 = 0 (такт включён).
    if !kbd_cmd(0x20) || !wait_read() {
        return false;
    }
    let mut cfg = unsafe { inb(0x60) };
    cfg |= 0x02;
    cfg &= !0x20;
    if !kbd_cmd(0x60) || !wait_write() {
        return false;
    }
    unsafe { outb(0x60, cfg) };
    // Настройки по умолчанию и включение передачи данных.
    if aux_write(0xF6) != Some(0xFA) {
        return false;
    }
    // Частота опроса 200 Гц (0xF3 200), затем включение потока данных.
    if aux_write(0xF3) != Some(0xFA) {
        return false;
    }
    if aux_write(200) != Some(0xFA) {
        return false;
    }
    if aux_write(0xF4) != Some(0xFA) {
        return false;
    }
    {
        let mut st = STATE.lock();
        if let Some(i) = aster_console::fb::info() {
            st.x = (i.width as i32 - CURSOR_W) / 2;
            st.y = (i.height as i32 - CURSOR_H) / 2;
        } else {
            st.x = 400;
            st.y = 200;
        }
    }
    READY.store(true, Ordering::Relaxed);
    crate::screen::cursor_show();
    true
}

/// IRQ12: читаем байты AUX, собираем пакеты из 3 байт, двигаем курсор.
pub fn on_irq() {
    loop {
        let status = unsafe { inb(0x64) };
        if status & 0x21 != 0x21 {
            break;
        }
        let byte = unsafe { inb(0x60) };
        let mut moved: Option<(i32, i32, i32, i32)> = None;
        let mut click: Option<(i32, i32, u8)> = None;
        {
            let mut st = STATE.lock();
            // Пакет начинается с байта с установленным битом 3; ACK (0xFA) и
            // прочие внепакетные байты пропускаем.
            if st.cycle == 0 && byte & 0x08 == 0 {
                continue;
            }
            let idx = st.cycle;
            st.bytes[idx] = byte;
            st.cycle += 1;
            if st.cycle == 3 {
                st.cycle = 0;
                let b0 = st.bytes[0];
                // PS/2: дельта — 9-битное знаковое число; старший (знаковый)
                // бит лежит в байте 0 (bit4 для X, bit5 для Y).
                let raw_dx = ((b0 as i32 & 0x10) << 4) | st.bytes[1] as i32;
                let dx = if raw_dx & 0x100 != 0 { raw_dx - 0x200 } else { raw_dx };
                let raw_dy = ((b0 as i32 & 0x20) << 3) | st.bytes[2] as i32;
                let dy = if raw_dy & 0x100 != 0 { raw_dy - 0x200 } else { raw_dy }; // положительное — вверх
                st.packets += 1;
                st.dx_total += dx as i64;
                st.dy_total += dy as i64;
                let buttons = b0 & 0x07;
                let old_left = (st.buttons & 1) != 0;
                let new_left = (buttons & 1) != 0;
                let left_pressed = new_left && !old_left;
                let left_released = !new_left && old_left;
                st.buttons = buttons;
                let (w, h) = match aster_console::fb::info() {
                    Some(i) => (i.width as i32, i.height as i32),
                    None => (640, 400),
                };
                let ox = st.x;
                let oy = st.y;
                st.x = (st.x + dx).clamp(0, (w - CURSOR_W).max(0));
                st.y = (st.y - dy).clamp(0, (h - CURSOR_H).max(0));
                moved = Some((ox, oy, st.x, st.y));
                if left_pressed {
                    click = Some((st.x, st.y, buttons));
                    push_event(st.x, st.y, true);
                } else if left_released {
                    push_event(st.x, st.y, false);
                }
            }
        }
        if let Some((ox, oy, nx, ny)) = moved {
            crate::screen::cursor_move(ox, oy, nx, ny);
        }
        if let Some((x, y, buttons)) = click {
            let mut f = Fmt::new();
            let _ = writeln!(f, "K: mouse click x={} y={} buttons={}", x, y, buttons);
            debugcon(f.as_str());
        }
    }
}
