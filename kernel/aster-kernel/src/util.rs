//! Мелкие утилиты: форматирование без аллокатора и вечная остановка.

use core::arch::asm;

/// Маленький буфер для форматирования без кучи (безопасно использовать до
/// инициализации аллокатора и в обработчиках исключений).
pub struct Fmt {
    data: [u8; 160],
    len: usize,
}

impl Fmt {
    pub const fn new() -> Self {
        Fmt { data: [0; 160], len: 0 }
    }
    pub fn as_str(&self) -> &str {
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

pub fn halt() -> ! {
    loop {
        unsafe { asm!("cli", "hlt") };
    }
}
