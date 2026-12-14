//! Базовые функции работы с памятью (memset/memcpy/memmove/memcmp).
//!
//! В `#![no_std]`-сборке без `compiler_builtins` LLVM всё равно генерирует
//! вызовы этих функций (например, для обнуления локальных буферов и копирования
//! структур), поэтому загрузчик и ядро предоставляют их сами — на `rep`-инструкциях.

use core::arch::asm;
use core::ffi::c_void;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memset(dst: *mut c_void, c: i32, n: usize) -> *mut c_void {
    let d = dst as *mut u8;
    unsafe {
        asm!(
            "rep stosb",
            inout("rdi") d => _,
            in("rcx") n,
            in("al") c as u8,
            options(nostack, preserves_flags),
        );
    }
    dst
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memcpy(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    unsafe {
        asm!(
            "rep movsb",
            inout("rdi") dst as *mut u8 => _,
            inout("rsi") src as *const u8 => _,
            in("rcx") n,
            options(nostack, preserves_flags),
        );
    }
    dst
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memmove(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    if (dst as usize) <= (src as usize) || (dst as usize) >= (src as usize).saturating_add(n) {
        return unsafe { memcpy(dst, src, n) };
    }
    // Перекрытие: копируем с конца.
    let d = dst as *mut u8;
    let s = src as *const u8;
    unsafe {
        asm!(
            "std",
            "rep movsb",
            "cld",
            inout("rdi") d.add(n - 1) => _,
            inout("rsi") s.add(n - 1) => _,
            in("rcx") n,
            options(nostack),
        );
    }
    dst
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memcmp(a: *const c_void, b: *const c_void, n: usize) -> i32 {
    let a = a as *const u8;
    let b = b as *const u8;
    let mut i = 0;
    while i < n {
        let x = unsafe { core::ptr::read_volatile(a.add(i)) };
        let y = unsafe { core::ptr::read_volatile(b.add(i)) };
        if x != y {
            return x as i32 - y as i32;
        }
        i += 1;
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn bcmp(a: *const c_void, b: *const c_void, n: usize) -> i32 {
    unsafe { memcmp(a, b, n) }
}
