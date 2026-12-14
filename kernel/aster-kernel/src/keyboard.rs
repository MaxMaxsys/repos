//! Клавиатура PS/2 (IRQ1, скан-код Set 1): раскладки US и RU (ЙЦУКЕН).
//! IRQ складывает символы (в UTF-8) в кольцевой буфер, основной цикл их разбирает.
//! Раскладка переключается правым Ctrl.

use aster_console::{debugcon, inb, outb};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

const BUF_SIZE: usize = 128;

// Специальные коды клавиш: управляющие символы, не пересекаются с ASCII и UTF-8.
pub const KEY_UP: u8 = 0x11;
pub const KEY_DOWN: u8 = 0x12;
pub const KEY_LEFT: u8 = 0x13;
pub const KEY_RIGHT: u8 = 0x14;
pub const KEY_DELETE: u8 = 0x15;
pub const KEY_PGUP: u8 = 0x16;
pub const KEY_PGDN: u8 = 0x17;
pub const KEY_HOME: u8 = 0x18;
pub const KEY_END: u8 = 0x19;
/// Ctrl+L — очистить экран терминала.
pub const KEY_CLEAR: u8 = 0x0C;

pub const LAYOUT_EN: u8 = 0;
pub const LAYOUT_RU: u8 = 1;

static DATA: [AtomicU8; BUF_SIZE] = [const { AtomicU8::new(0) }; BUF_SIZE];
static HEAD: AtomicUsize = AtomicUsize::new(0);
static TAIL: AtomicUsize = AtomicUsize::new(0);
static SHIFT_L: AtomicBool = AtomicBool::new(false);
static SHIFT_R: AtomicBool = AtomicBool::new(false);
static CTRL: AtomicBool = AtomicBool::new(false);
static CAPS: AtomicBool = AtomicBool::new(false);
static EXTENDED: AtomicBool = AtomicBool::new(false);
static LAYOUT: AtomicU8 = AtomicU8::new(LAYOUT_EN);

pub fn init() {
    unsafe {
        // сбросить всё, что BIOS мог оставить в буфере контроллера
        for _ in 0..32 {
            if inb(0x64) & 1 == 0 {
                break;
            }
            let _ = inb(0x60);
        }
        outb(0x64, 0xAE); // включить интерфейс клавиатуры
    }
}

/// Текущая раскладка: `LAYOUT_EN` или `LAYOUT_RU`.
pub fn layout() -> u8 {
    LAYOUT.load(Ordering::Relaxed)
}

pub fn layout_name() -> &'static str {
    if layout() == LAYOUT_RU { "RU" } else { "EN" }
}

fn toggle_layout() {
    let next = if layout() == LAYOUT_RU { LAYOUT_EN } else { LAYOUT_RU };
    LAYOUT.store(next, Ordering::Relaxed);
    if next == LAYOUT_RU {
        debugcon("K: kbd layout=ru\n");
    } else {
        debugcon("K: kbd layout=en\n");
    }
}

pub fn on_irq() {
    // читаем только данные клавиатуры (бит 5 статуса = данные от мыши/AUX)
    loop {
        let st = unsafe { inb(0x64) };
        if st & 0x01 == 0 || st & 0x20 != 0 {
            break;
        }
        let code = unsafe { inb(0x60) };
        handle_scancode(code);
    }
}

fn push(ch: u8) {
    let head = HEAD.load(Ordering::Relaxed);
    let next = (head + 1) % BUF_SIZE;
    if next != TAIL.load(Ordering::Acquire) {
        DATA[head].store(ch, Ordering::Relaxed);
        HEAD.store(next, Ordering::Release);
    }
}

fn push_char(ch: char) {
    let mut buf = [0u8; 4];
    let s = ch.encode_utf8(&mut buf);
    for &b in s.as_bytes() {
        push(b);
    }
}

pub fn pop() -> Option<u8> {
    let tail = TAIL.load(Ordering::Relaxed);
    if tail == HEAD.load(Ordering::Acquire) {
        return None;
    }
    let ch = DATA[tail].load(Ordering::Relaxed);
    TAIL.store((tail + 1) % BUF_SIZE, Ordering::Release);
    Some(ch)
}

fn shift_down() -> bool {
    SHIFT_L.load(Ordering::Relaxed) || SHIFT_R.load(Ordering::Relaxed)
}

fn handle_scancode(code: u8) {
    if code == 0xE0 {
        EXTENDED.store(true, Ordering::Relaxed);
        return;
    }
    if EXTENDED.swap(false, Ordering::Relaxed) {
        if code & 0x80 == 0 {
            match code {
                0x1D => toggle_layout(), // правый Ctrl — переключение раскладки
                0x1C => push(b'\n'),    // Enter на цифровом блоке
                0x48 => push(KEY_UP),
                0x50 => push(KEY_DOWN),
                0x4B => push(KEY_LEFT),
                0x4D => push(KEY_RIGHT),
                0x53 => push(KEY_DELETE),
                0x49 => push(KEY_PGUP),
                0x51 => push(KEY_PGDN),
                0x47 => push(KEY_HOME),
                0x4F => push(KEY_END),
                _ => {}
            }
        }
        return;
    }
    let pressed = code & 0x80 == 0;
    let sc = code & 0x7F;
    match sc {
        0x2A => {
            SHIFT_L.store(pressed, Ordering::Relaxed);
            return;
        }
        0x36 => {
            SHIFT_R.store(pressed, Ordering::Relaxed);
            return;
        }
        0x1D => {
            CTRL.store(pressed, Ordering::Relaxed);
            return;
        }
        0x3A => {
            if pressed {
                CAPS.fetch_xor(true, Ordering::Relaxed);
            }
            return;
        }
        0x01 => {
            if pressed {
                push(KEY_ESC);
            }
            return;
        }
        _ => {}
    }
    if !pressed {
        return;
    }
    if CTRL.load(Ordering::Relaxed) {
        // Ctrl+L — очистка экрана; остальные сочетания с Ctrl не печатают символы.
        if sc == 0x26 {
            push(KEY_CLEAR);
        }
        return;
    }
    if let Some(ch) = translate(sc) {
        push_char(ch);
    }
}

pub const KEY_ESC: u8 = 0x1B;

const NORMAL: [u8; 58] = [
    0, 0, b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', b'9', b'0', b'-', b'=', 0x08, b'\t', b'q',
    b'w', b'e', b'r', b't', b'y', b'u', b'i', b'o', b'p', b'[', b']', b'\n', 0, b'a', b's', b'd',
    b'f', b'g', b'h', b'j', b'k', b'l', b';', b'\'', b'`', 0, b'\\', b'z', b'x', b'c', b'v', b'b',
    b'n', b'm', b',', b'.', b'/', 0, b'*', 0, b' ',
];

const SHIFTED: [u8; 58] = [
    0, 0, b'!', b'@', b'#', b'$', b'%', b'^', b'&', b'*', b'(', b')', b'_', b'+', 0x08, b'\t', b'Q',
    b'W', b'E', b'R', b'T', b'Y', b'U', b'I', b'O', b'P', b'{', b'}', b'\n', 0, b'A', b'S', b'D',
    b'F', b'G', b'H', b'J', b'K', b'L', b':', b'"', b'~', 0, b'|', b'Z', b'X', b'C', b'V', b'B',
    b'N', b'M', b'<', b'>', b'?', 0, b'*', 0, b' ',
];

// ЙЦУКЕН: строчная и прописная буквы по скан-коду (0 — не буква).
const RU_LOWER: [char; 58] = [
    '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0',
    'й', 'ц', 'у', 'к', 'е', 'н', 'г', 'ш', 'щ', 'з', 'х', 'ъ', '\0', '\0', 'ф', 'ы', 'в', 'а',
    'п', 'р', 'о', 'л', 'д', 'ж', 'э', 'ё', '\0', '\0', 'я', 'ч', 'с', 'м', 'и', 'т', 'ь', 'б',
    'ю', '.', '\0', '\0', '\0', '\0',
];

const RU_UPPER: [char; 58] = [
    '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0', '\0',
    'Й', 'Ц', 'У', 'К', 'Е', 'Н', 'Г', 'Ш', 'Щ', 'З', 'Х', 'Ъ', '\0', '\0', 'Ф', 'Ы', 'В', 'А',
    'П', 'Р', 'О', 'Л', 'Д', 'Ж', 'Э', 'Ё', '\0', '\0', 'Я', 'Ч', 'С', 'М', 'И', 'Т', 'Ь', 'Б',
    'Ю', ',', '\0', '\0', '\0', '\0',
];

fn translate(sc: u8) -> Option<char> {
    let idx = sc as usize;
    if idx >= NORMAL.len() {
        return None;
    }
    let caps = CAPS.load(Ordering::Relaxed);
    let shift = shift_down();
    if layout() == LAYOUT_RU {
        let lower = RU_LOWER[idx];
        if lower != '\0' {
            let up = shift ^ caps;
            return Some(if up { RU_UPPER[idx] } else { lower });
        }
        return match sc {
            0x0E => Some('\x08'),
            0x0F => Some('\t'),
            0x1C => Some('\n'),
            0x02..=0x0B => {
                let base = b"1234567890"[(sc - 0x02) as usize];
                let sym = b"!\"#;%:?*()"[(sc - 0x02) as usize];
                Some(if shift { sym as char } else { base as char })
            }
            0x0C => Some(if shift { '_' } else { '-' }),
            0x0D => Some(if shift { '+' } else { '=' }),
            0x2B => Some(if shift { '/' } else { '\\' }),
            0x35 => Some(if shift { ',' } else { '.' }),
            0x39 => Some(' '),
            _ => None,
        };
    }
    let base = NORMAL[idx];
    let is_letter = base.is_ascii_lowercase();
    let up = shift ^ (caps && is_letter);
    let ch = if up { SHIFTED[idx] } else { base };
    if ch == 0 { None } else { Some(ch as char) }
}
