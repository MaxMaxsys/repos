//! Aster hello — пользовательская программа, которая хранится в AsterFS
//! (/bin/hello) и запускается по команде оболочки `run /bin/hello`.
//! Загружается ядром с диска в окно ring 3 (VA 0x200000).

#![no_std]
#![no_main]

use aster_boot_info::syscall;
use core::arch::{asm, naked_asm};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    sys_exit(102);
}

#[inline(always)]
fn syscall(num: u64, a: u64, b: u64) -> u64 {
    let ret: u64;
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") num => ret,
            in("rdi") a,
            in("rsi") b,
            options(nostack),
        );
    }
    ret
}

fn sys_exit(code: u64) -> ! {
    syscall(syscall::EXIT, code, 0);
    loop {
        unsafe { asm!("hlt") };
    }
}

fn sys_write(s: &[u8]) {
    syscall(syscall::WRITE, s.as_ptr() as u64, s.len() as u64);
}

fn sys_ticks() -> u64 {
    syscall(syscall::TICKS, 0, 0)
}

fn write_dec(mut v: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    sys_write(&buf[i..]);
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    naked_asm!(
        "and rsp, -16",
        "call user_main",
        "xor edi, edi",
        "xor eax, eax",
        "int 0x80",
        "2:",
        "cli",
        "hlt",
        "jmp 2b",
    );
}

#[unsafe(no_mangle)]
pub extern "C" fn user_main() -> ! {
    sys_write("U: привет из AsterFS! программа /bin/hello загружена с диска\n".as_bytes());
    sys_write(b"U: CS=0x");
    let cs: u16;
    unsafe {
        asm!("mov {0:x}, cs", out(reg) cs, options(nomem, nostack));
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hex = [0u8; 4];
    for i in 0..4 {
        hex[3 - i] = HEX[((cs >> (i * 4)) & 0xF) as usize];
    }
    sys_write(&hex);
    sys_write(b", CPL=");
    write_dec((cs & 3) as u64);
    sys_write(b"\n");
    sys_write(b"U: pid=");
    write_dec(syscall(syscall::GETPID, 0, 0));
    sys_write(b", ticks=");
    write_dec(sys_ticks());
    sys_write(b"\n");
    sys_write("U: программа завершается штатно, код 0\n".as_bytes());
    sys_exit(0)
}
