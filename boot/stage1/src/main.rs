//! Aster Boot · stage1 (MBR, 512 байт).
//!
//! Единственный 16-битный кусок загрузчика, который BIOS загружает по адресу
//! 0x7C00 и запускает в реальном режиме. Задача stage1 минимальна:
//! проверить расширения LBA у INT 13h и загрузить stage2 (96 КиБ, LBA 1..192)
//! в память по адресу 0x10000, после чего передать управление туда.
//!
//! Вся остальная логика загрузчика написана на Rust.

#![no_std]
#![no_main]

use core::arch::global_asm;

global_asm!(
    r#"
.section .boot, "ax", @progbits
.code16

.set ORG,       0x7C00
.set DAP_OFF,   0x0180
.set DRIVE_OFF, 0x0190
.set CHUNK_OFF, 0x0191
.set MSG_OFF,   0x01A0

.globl _mbr_start
_mbr_start:
    cli
    xor ax, ax
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov sp, ORG
    sti
    cld
    mov byte ptr [ORG + DRIVE_OFF], dl

    # Check INT 13h LBA extensions (AH=41h).
    mov ah, 0x41
    mov bx, 0x55AA
    mov dl, byte ptr [ORG + DRIVE_OFF]
    int 0x13
    jc 2f
    cmp bx, 0xAA55
    jne 2f
    test cx, 1
    jnz 3f

2:
    mov si, ORG + MSG_OFF
1:
    mov al, byte ptr [si]
    test al, al
    jz 4f
    mov ah, 0x0E
    mov bx, 0x0007
    int 0x10
    inc si
    jmp 1b
4:
    cli
    hlt
    jmp 4b

3:
    # stage2 = three reads of 64 sectors (32 KiB each):
    #   LBA 1   -> 0x1000:0x0000
    #   LBA 65  -> 0x1800:0x0000
    #   LBA 129 -> 0x2000:0x0000
    mov byte ptr [ORG + CHUNK_OFF], 0
.load_loop:
    mov al, byte ptr [ORG + CHUNK_OFF]
    xor ah, ah
    shl ax, 6
    inc ax
    mov word ptr [ORG + DAP_OFF + 8], ax

    xor ah, ah
    mov al, byte ptr [ORG + CHUNK_OFF]
    shl ax, 11
    add ax, 0x1000
    mov word ptr [ORG + DAP_OFF + 6], ax

    mov word ptr [ORG + DAP_OFF + 4], 0
    mov byte ptr [ORG + DAP_OFF + 2], 64

    mov ah, 0x42
    mov dl, byte ptr [ORG + DRIVE_OFF]
    mov si, ORG + DAP_OFF
    int 0x13
    jc 2b

    inc byte ptr [ORG + CHUNK_OFF]
    cmp byte ptr [ORG + CHUNK_OFF], 3
    jb .load_loop

    mov dl, byte ptr [ORG + DRIVE_OFF]
    # Far jump 0x1000:0x0000 -> stage2.
    .byte 0xEA, 0x00, 0x00, 0x00, 0x10

.org DAP_OFF, 0
    .byte 16, 0
    .byte 64, 0
    .word 0, 0x1000
    .quad 1
.org DRIVE_OFF, 0
    .byte 0
.org CHUNK_OFF, 0
    .byte 0
.org MSG_OFF, 0
    .asciz "Aster Boot: disk read error"
.org 510, 0
    .word 0xAA55
"#
);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
