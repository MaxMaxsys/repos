//! Фоновые потоки ядра: демонстрируют вытесняющую многозадачность.
//! Каждый шаг — активное ожидание без добровольной отдачи процессора,
//! поэтому оба потока продвигаются только за счёт вытеснения по таймеру.

use crate::pit;
use crate::util::Fmt;
use aster_console::debugcon;
use core::fmt::Write as _;

pub extern "C" fn worker_entry(arg: u64) -> ! {
    for step in 1..=3u64 {
        let t0 = pit::ticks();
        while pit::ticks() < t0 + 4 {
            core::hint::spin_loop();
        }
        let mut f = Fmt::new();
        let _ = writeln!(f, "K: worker-{} step {} ticks={}", arg, step, pit::ticks());
        debugcon(f.as_str());
    }
    let mut f = Fmt::new();
    let _ = writeln!(f, "K: worker-{} done", arg);
    debugcon(f.as_str());
    // SYS_EXIT: завершить поток ядра (int 0x80 работает и из ring 0).
    unsafe {
        core::arch::asm!("xor edi, edi", "xor eax, eax", "int 0x80", options(nostack));
    }
    loop {
        unsafe { core::arch::asm!("cli", "hlt") };
    }
}
