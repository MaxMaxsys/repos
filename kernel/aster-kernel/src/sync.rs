//! Синхронизация однопроцессорного ядра: запрет прерываний и IrqLock.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

/// Сохранить RFLAGS и запретить прерывания.
#[inline]
pub fn irq_save() -> u64 {
    let flags: u64;
    unsafe {
        asm!("pushfq", "pop {}", out(reg) flags, options(nomem, nostack));
        asm!("cli", options(nomem, nostack));
    }
    flags
}

/// Восстановить RFLAGS (включить прерывания, если они были включены).
#[inline]
pub fn irq_restore(flags: u64) {
    if flags & (1 << 9) != 0 {
        unsafe { asm!("sti", options(nomem, nostack)) };
    }
}

/// Спин-блокировка с маскированием прерываний: на однопроцессорной машине
/// достаточно запретить прерывания на время критической секции.
pub struct IrqLock<T> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

// Ядро однопроцессорное; доступ к данным сериализуется через IrqLock.
unsafe impl<T> Sync for IrqLock<T> {}

pub struct IrqGuard<'a, T> {
    lock: &'a IrqLock<T>,
    flags: u64,
}

impl<T> IrqLock<T> {
    pub const fn new(data: T) -> Self {
        IrqLock { locked: AtomicBool::new(false), data: UnsafeCell::new(data) }
    }

    pub fn lock(&self) -> IrqGuard<'_, T> {
        let flags = irq_save();
        while self.locked.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        IrqGuard { lock: self, flags }
    }
}

impl<T> Deref for IrqGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.lock.data.get() }
    }
}

impl<T> DerefMut for IrqGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T> Drop for IrqGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
        irq_restore(self.flags);
    }
}
