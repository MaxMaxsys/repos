//! Aster init — первая пользовательская программа (ring 3).
//!
//! Собирается как плоский бинарник и загружается загрузчиком Aster Boot
//! как модуль init. Ядро отображает его в окно 0x200000..0x300000 и запускает
//! на кольце 3. Общение с ядром — только через системные вызовы `int 0x80`.

#![no_std]
#![no_main]

use aster_boot_info::syscall;
use core::arch::{asm, naked_asm};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    sys_exit(101);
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

fn sys_yield() {
    syscall(syscall::YIELD, 0, 0);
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

fn write_hex(v: u64) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 16];
    for i in 0..16 {
        buf[15 - i] = HEX[((v >> (i * 4)) & 0xF) as usize];
    }
    sys_write(&buf);
}

fn write_kv_u64(key: &[u8], v: u64) {
    sys_write(key);
    write_dec(v);
    sys_write(b"\n");
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    naked_asm!(
        "and rsp, -16",
        "call user_main",
        "mov edi, 0",
        "mov eax, 0",
        "int 0x80",
        "2:",
        "cli",
        "hlt",
        "jmp 2b",
    );
}

#[unsafe(no_mangle)]
pub extern "C" fn user_main() -> ! {
    // Действительно ли мы на кольце 3? Читаем селектор CS.
    let cs: u16;
    unsafe {
        asm!("mov {0:x}, cs", out(reg) cs, options(nomem, nostack));
    }
    sys_write(b"U: priwet iz kolca 3 (ring 3)\n");
    sys_write(b"U: CS=0x");
    write_hex(cs as u64);
    sys_write(b", CPL=");
    write_dec((cs & 3) as u64);
    sys_write(b"\n");

    let pid = syscall(syscall::GETPID, 0, 0);
    write_kv_u64(b"U: pid=", pid);

    let t0 = sys_ticks();
    for step in 1..=3u64 {
        sys_yield();
        write_kv_u64(b"U: shag (posle yield) ", step);
    }
    let t1 = sys_ticks();
    write_kv_u64(b"U: tikov mezhdu shagami=", t1.saturating_sub(t0));

    // Проверка изоляции ring 3: адрес ядра 0x100000 для пользователя закрыт.
    // Обращение к нему должно вызвать #PF, и ядро снимет задачу.
    sys_write(b"U: proveryayu izolyaciyu: chitayu 0x100000\n");
    let leaked = unsafe { core::ptr::read_volatile(0x100000 as *const u64) };
    sys_write(b"U: OSHIBKA! kernel memory read: ");
    write_hex(leaked);
    sys_write(b"\n");
    sys_exit(255)
}
