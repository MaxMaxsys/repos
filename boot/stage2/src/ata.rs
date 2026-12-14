//! Минимальный драйвер ATA PIO (LBA28, опрос статуса, без прерываний).
//! Работает с ведущим устройством primary IDE-канала (порты 0x1F0..0x1F7).

use aster_console::{inb, inw, outb};

const BASE: u16 = 0x1F0;
const CTRL: u16 = 0x3F6;

/// Сведения о накопителе из команды IDENTIFY DEVICE.
pub struct AtaInfo {
    pub model: [u8; 40],
    pub model_len: usize,
}

impl AtaInfo {
    pub fn model_str(&self) -> &str {
        core::str::from_utf8(&self.model[..self.model_len]).unwrap_or("ATA")
    }
}

fn delay_400ns() {
    unsafe {
        for _ in 0..4 {
            let _ = inb(CTRL);
        }
    }
}

/// Ждём сброса BSY. false — таймаут или «плавающая шина» (нет устройства).
fn wait_not_busy() -> bool {
    for _ in 0..2_000_000 {
        let st = unsafe { inb(BASE + 7) };
        if st == 0xFF {
            return false;
        }
        if st & 0x80 == 0 {
            return true;
        }
    }
    false
}

/// Ждём DRQ (данные готовы) при отсутствии ERR/DF.
fn wait_drq() -> Result<(), ()> {
    for _ in 0..4_000_000 {
        let st = unsafe { inb(BASE + 7) };
        if st & 0x80 != 0 {
            continue;
        }
        if st & 0x21 != 0 {
            return Err(());
        }
        if st & 0x08 != 0 {
            return Ok(());
        }
    }
    Err(())
}

/// IDENTIFY DEVICE (0xEC) и разбор строки модели.
pub fn identify() -> Option<AtaInfo> {
    unsafe {
        outb(BASE + 6, 0xA0);
        delay_400ns();
        outb(BASE + 2, 0);
        outb(BASE + 3, 0);
        outb(BASE + 4, 0);
        outb(BASE + 5, 0);
        outb(BASE + 7, 0xEC);
        delay_400ns();

        let st = inb(BASE + 7);
        if st == 0 || st == 0xFF {
            return None;
        }
        if !wait_not_busy() {
            return None;
        }
        // У ATAPI здесь ненулевые сигнатуры, у обычного ATA — нули.
        if inb(BASE + 4) != 0 || inb(BASE + 5) != 0 {
            return None;
        }
        if wait_drq().is_err() {
            return None;
        }

        let mut words = [0u16; 256];
        for w in words.iter_mut() {
            *w = inw(BASE);
        }

        let mut model = [0u8; 40];
        let mut len = 0usize;
        for i in 0..20 {
            let w = words[27 + i];
            for b in [(w >> 8) as u8, (w & 0xFF) as u8] {
                if b >= 0x20 && b < 0x7F && len < 40 {
                    model[len] = b;
                    len += 1;
                }
            }
        }
        while len > 0 && model[len - 1] == b' ' {
            len -= 1;
        }
        Some(AtaInfo { model, model_len: len })
    }
}

/// Прочитать `count` секторов начиная с LBA28 `lba` в физическую память `dst`.
/// Большие объёмы автоматически режутся на команды до 128 секторов.
pub fn read_sectors(mut lba: u32, mut count: u32, mut dst: *mut u8) -> Result<(), ()> {
    if count == 0 {
        return Ok(());
    }
    unsafe {
        if !wait_not_busy() {
            return Err(());
        }
        while count > 0 {
            let chunk = count.min(128) as u8;
            outb(BASE + 6, 0xE0 | ((lba >> 24) & 0x0F) as u8);
            delay_400ns();
            outb(BASE + 2, chunk);
            outb(BASE + 3, (lba & 0xFF) as u8);
            outb(BASE + 4, ((lba >> 8) & 0xFF) as u8);
            outb(BASE + 5, ((lba >> 16) & 0xFF) as u8);
            outb(BASE + 7, 0x20); // READ SECTORS

            let mut p = dst as *mut u16;
            for _ in 0..chunk {
                wait_drq()?;
                for _ in 0..256 {
                    let w = inw(BASE);
                    core::ptr::write_volatile(p, w);
                    p = p.add(1);
                }
                delay_400ns();
            }
            lba += chunk as u32;
            count -= chunk as u32;
            dst = p as *mut u8;
        }
    }
    Ok(())
}
