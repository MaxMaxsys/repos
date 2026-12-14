use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

const STUB_COUNT: u32 = 256;
const ERROR_CODE_VECTORS: &[u32] = &[8, 10, 11, 12, 13, 14, 17, 21, 29, 30];

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    println!("cargo:rustc-link-arg=-T{dir}/kernel.ld");
    println!("cargo:rustc-link-arg=-no-pie");
    println!("cargo:rerun-if-changed=kernel.ld");
    println!("cargo:rerun-if-changed=src");

    // Генерируем ассемблерные стабы векторов 0..47: исключения CPU и IRQ.
    // Каждый стаб кладёт на стек код ошибки (или 0) и номер вектора и уходит
    // в общий обработчик isr_common.
    let mut asm = String::new();
    asm.push_str(".section .text\n");
    for v in 0..STUB_COUNT {
        let _ = writeln!(asm, ".global isr_{v}");
        let _ = writeln!(asm, "isr_{v}:");
        if !ERROR_CODE_VECTORS.contains(&v) {
            asm.push_str("    push 0\n");
        }
        let _ = writeln!(asm, "    push {v}");
        asm.push_str("    jmp isr_common\n");
    }
    asm.push_str("\n.section .rodata\n.global isr_table\n.align 8\nisr_table:\n");
    for v in 0..STUB_COUNT {
        let _ = writeln!(asm, "    .quad isr_{v}");
    }
    fs::write(out_dir.join("isr_stubs.s"), asm).unwrap();
}
