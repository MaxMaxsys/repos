//! Точка входа stage2: 16-битный стаб реального режима и переход в long mode.
//!
//! Это единственный кусок загрузчика, написанный на ассемблере (инлайново внутри
//! Rust-файла). Всё, что можно сделать после включения long mode, делает Rust.
//!
//! Раскладка секции `.boot` (загружается по физическому адресу 0x10000):
//!   0x0000  код стаба: real mode → protected mode (32 бита) → long mode (64 бита)
//!   0x0800  GDT: null, 0x08 — 64-битный код, 0x10 — данные, 0x18 — 32-битный код
//!   0x0840  дескриптор GDTR (6 байт)
//!   0x0900  переменные стаба (boot_drive, e820_count, e820_ptr)
//!   0x1000  PML4, 0x2000 PDPT, 0x3000..0x6000 — PD0..PD3 (тождественное
//!           отображение первых 4 ГиБ страницами по 2 МиБ)
//!
//! Параметры из реального режима передаются в 64-битную часть через
//! низкую память по адресу 0x0500: [0x0520] = boot_drive (u8),
//! [0x0522] = e820_count (u16). Сама карта E820 лежит по адресу 0x5000.

use core::arch::global_asm;

global_asm!(
    r#"
.section .boot, "ax", @progbits
.code16

.set S2,        0x10000
.set GDT_OFF,   0x0800
.set GDTR_OFF,  0x0840
.set VARS_OFF,  0x0900
.set PML4_OFF,  0x1000
.set PDPT_OFF,  0x2000
.set PD0_OFF,   0x3000
.set PD1_OFF,   0x4000
.set PD2_OFF,   0x5000
.set PD3_OFF,   0x6000
.set BOOT_DRIVE_OFF, VARS_OFF + 0
.set E820_COUNT_OFF, VARS_OFF + 2
.set E820_PTR_OFF,   VARS_OFF + 4
.set FB_ADDR_OFF,    VARS_OFF + 8
.set FB_PITCH_OFF,   VARS_OFF + 16
.set FB_W_OFF,       VARS_OFF + 20
.set FB_H_OFF,       VARS_OFF + 22
.set FB_BPP_OFF,     VARS_OFF + 24
.set FB_MODE_OFF,    VARS_OFF + 26
.set FB_CAND_OFF,    VARS_OFF + 28
.set FB_OK_OFF,      VARS_OFF + 30
.set E820_BUF,  0x5000
.set VBE_INFO,  0x8000
.set VBE_MODEINFO, 0x8200
.set VBE_MODELIST, 0x8400
.set HANDOFF,   0x0500

.globl _boot_entry
_boot_entry:
    cli
    # stage1 jumped to 0x1000:0x0000 with DL = boot drive
    mov ax, 0x1000
    mov ds, ax
    mov es, ax
    xor ax, ax
    mov ss, ax
    mov sp, 0x7C00
    sti
    cld
    mov byte ptr [BOOT_DRIVE_OFF], dl

    # ---- E820 memory map (INT 15h) ----
    mov word ptr [E820_COUNT_OFF], 0
    mov word ptr [E820_PTR_OFF], E820_BUF
    xor ebx, ebx
.e820_loop:
    xor ax, ax
    mov es, ax
    mov ax, 0x1000
    mov ds, ax
    mov di, word ptr [E820_PTR_OFF]
    mov eax, 0xE820
    mov edx, 0x534D4150
    mov ecx, 24
    mov dword ptr es:[di + 20], 1
    int 0x15
    push ax
    mov ax, 0x1000
    mov ds, ax
    pop ax
    jc .e820_done
    cmp eax, 0x534D4150
    jne .e820_done
    xor ax, ax
    mov es, ax
    mov di, word ptr [E820_PTR_OFF]
    cmp ecx, 20
    jb .e820_next
    mov eax, dword ptr es:[di + 8]
    mov edx, dword ptr es:[di + 12]
    or eax, edx
    jz .e820_next
    add word ptr [E820_PTR_OFF], 24
    inc word ptr [E820_COUNT_OFF]
    cmp word ptr [E820_COUNT_OFF], 128
    jae .e820_done
.e820_next:
    test ebx, ebx
    jnz .e820_loop
.e820_done:

    # ---- A20 line: BIOS call first, then fast port 0x92 ----
    mov ax, 0x2401
    int 0x15
    mov ax, 0x1000
    mov ds, ax
    in al, 0x92
    or al, 2
    and al, 0xFE
    out 0x92, al

    # ---- Disable text blink: background gets 16 colors (needed for logo) ----
    mov ax, 0x1003
    xor bx, bx
    int 0x10
    mov ax, 0x1000
    mov ds, ax


    # ---- VBE/VESA: выбрать графический режим 32 bpp с линейным фреймбуфером ----
    # Сначала запросить информацию о контроллере (VBE2) в 0:0x8000.
    mov byte ptr [FB_OK_OFF], 0
    mov word ptr [FB_MODE_OFF], 0xFFFF
    mov word ptr [FB_CAND_OFF], 0xFFFF
    xor ax, ax
    mov es, ax
    mov di, VBE_INFO
    mov dword ptr es:[di], 0x32454256      # 'VBE2'
    mov ax, 0x4F00
    int 0x10
    mov dx, 0x1000
    mov ds, dx
    xor dx, dx
    mov es, dx
    cmp ax, 0x004F
    jne .vbe_done
    cmp dword ptr es:[VBE_INFO], 0x41534556   # 'VESA'
    jne .vbe_done

    # Скопировать список режимов (far-указатель в VBE_INFO+14) в 0:0x8400.
    mov si, word ptr es:[VBE_INFO + 0x0E]
    mov ax, word ptr es:[VBE_INFO + 0x10]
    mov ds, ax
    xor cx, cx
    mov di, VBE_MODELIST
.copy_loop:
    mov ax, word ptr [si]
    mov word ptr es:[di], ax
    add si, 2
    add di, 2
    cmp ax, 0xFFFF
    je .copy_done
    inc cx
    cmp cx, 127
    jb .copy_loop
    mov word ptr es:[di], 0xFFFF
.copy_done:
    mov ax, 0x1000
    mov ds, ax

    # Перебор: 32 bpp, packed pixel, graphics + linear, >= 640x480;
    # предпочтение — 1024x768.
    mov si, VBE_MODELIST
.vbe_scan:
    xor dx, dx
    mov es, dx
    mov ax, word ptr es:[si]
    cmp ax, 0xFFFF
    je .vbe_scan_done
    add si, 2
    push si
    mov word ptr [FB_MODE_OFF], ax
    mov cx, ax
    mov di, VBE_MODEINFO
    mov ax, 0x4F01
    int 0x10
    pop si
    mov dx, 0x1000
    mov ds, dx
    xor dx, dx
    mov es, dx
    cmp ax, 0x004F
    jne .vbe_scan
    mov ax, word ptr es:[VBE_MODEINFO + 0]
    and ax, 0x0091
    cmp ax, 0x0091
    jne .vbe_scan
    cmp byte ptr es:[VBE_MODEINFO + 25], 32
    jne .vbe_scan
    mov al, byte ptr es:[VBE_MODEINFO + 27]
    cmp al, 4
    je .vbe_model_ok
    cmp al, 6
    jne .vbe_scan
.vbe_model_ok:
    mov ax, word ptr es:[VBE_MODEINFO + 18]
    cmp ax, 640
    jb .vbe_scan
    mov ax, word ptr es:[VBE_MODEINFO + 20]
    cmp ax, 480
    jb .vbe_scan
    cmp word ptr [FB_CAND_OFF], 0xFFFF
    jne .vbe_check_best
    mov ax, word ptr [FB_MODE_OFF]
    mov word ptr [FB_CAND_OFF], ax
.vbe_check_best:
    cmp word ptr es:[VBE_MODEINFO + 18], 1024
    jne .vbe_scan
    cmp word ptr es:[VBE_MODEINFO + 20], 768
    jne .vbe_scan
    mov ax, word ptr [FB_MODE_OFF]
    mov word ptr [FB_CAND_OFF], ax
    mov word ptr [FB_MODE_OFF], ax
    jmp .vbe_set_mode
.vbe_scan_done:
    mov ax, word ptr [FB_CAND_OFF]
    cmp ax, 0xFFFF
    je .vbe_done
    mov word ptr [FB_MODE_OFF], ax
    mov cx, ax
    xor dx, dx
    mov es, dx
    mov di, VBE_MODEINFO
    mov ax, 0x4F01
    int 0x10
    mov dx, 0x1000
    mov ds, dx
    xor dx, dx
    mov es, dx
    cmp ax, 0x004F
    jne .vbe_done
.vbe_set_mode:
    mov bx, word ptr [FB_MODE_OFF]
    or bx, 0x4000
    mov ax, 0x4F02
    int 0x10
    mov dx, 0x1000
    mov ds, dx
    xor dx, dx
    mov es, dx
    cmp ax, 0x004F
    jne .vbe_done
    mov eax, dword ptr es:[VBE_MODEINFO + 40]    # PhysBasePtr
    mov dword ptr [FB_ADDR_OFF], eax
    mov dword ptr [FB_ADDR_OFF + 4], 0
    movzx eax, word ptr es:[VBE_MODEINFO + 16]   # BytesPerScanLine
    mov dword ptr [FB_PITCH_OFF], eax
    mov ax, word ptr es:[VBE_MODEINFO + 18]
    mov word ptr [FB_W_OFF], ax
    mov ax, word ptr es:[VBE_MODEINFO + 20]
    mov word ptr [FB_H_OFF], ax
    mov byte ptr [FB_BPP_OFF], 32
    mov byte ptr [FB_OK_OFF], 1
.vbe_done:
    mov ax, 0x1000
    mov ds, ax

    # ---- Handoff parameters to 64-bit part at 0x0500 ----
    mov ax, 0x0050
    mov es, ax
    mov al, byte ptr [BOOT_DRIVE_OFF]
    mov byte ptr es:[0x20], al
    mov ax, word ptr [E820_COUNT_OFF]
    mov word ptr es:[0x22], ax
    xor eax, eax
    mov dword ptr es:[0x28], eax
    mov dword ptr es:[0x2C], eax
    mov dword ptr es:[0x30], eax
    mov dword ptr es:[0x34], eax
    mov word ptr es:[0x38], ax
    cmp byte ptr [FB_OK_OFF], 0
    je .no_fb
    mov eax, dword ptr [FB_ADDR_OFF]
    mov dword ptr es:[0x28], eax
    mov eax, dword ptr [FB_PITCH_OFF]
    mov dword ptr es:[0x30], eax
    mov ax, word ptr [FB_W_OFF]
    mov word ptr es:[0x34], ax
    mov ax, word ptr [FB_H_OFF]
    mov word ptr es:[0x36], ax
    mov al, byte ptr [FB_BPP_OFF]
    mov byte ptr es:[0x38], al
    mov byte ptr es:[0x39], 1
.no_fb:

    # ---- Enter protected mode (32-bit temporary code segment 0x18) ----
    cli
    lgdt [GDTR_OFF]
    mov eax, cr0
    or eax, 1
    mov cr0, eax
    .byte 0x66, 0xEA
    .long prot_entry
    .word 0x18

.code32
prot_entry:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov fs, ax
    mov gs, ax
    mov ss, ax
    mov esp, 0x7C000

    # ---- Identity map first 4 GiB with 2 MiB pages (8-byte entries) ----
    mov dword ptr [PML4_OFF + S2], (PDPT_OFF + S2) | 3
    mov dword ptr [PDPT_OFF + S2 + 0], (PD0_OFF + S2) | 3
    mov dword ptr [PDPT_OFF + S2 + 8], (PD1_OFF + S2) | 3
    mov dword ptr [PDPT_OFF + S2 + 16], (PD2_OFF + S2) | 3
    mov dword ptr [PDPT_OFF + S2 + 24], (PD3_OFF + S2) | 3

    mov edi, PD0_OFF + S2
    mov eax, 0x83          # P | RW | PS (2 MiB page); high dword stays zero
    mov ecx, 2048          # 4 PD tables x 512 entries
1:
    stosd
    add edi, 4
    add eax, 0x200000
    loop 1b

    # ---- Enable long mode ----
    mov eax, cr4
    or eax, 0x20           # PAE
    mov cr4, eax
    mov eax, PML4_OFF + S2
    mov cr3, eax
    mov ecx, 0xC0000080    # IA32_EFER
    rdmsr
    or eax, 0x100          # LME
    wrmsr
    mov eax, cr0
    or eax, 0x80000000     # PG
    mov cr0, eax

    # Far jump to 64-bit code segment 0x08
    .byte 0xEA
    .long long_mode
    .word 0x08

.code64
long_mode:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov fs, ax
    mov gs, ax
    mov ss, ax
    cld
    mov esp, 0x7C000
    xor ebp, ebp

    # Zero .bss
    lea rdi, [rip + __bss_start]
    lea rcx, [rip + __bss_end]
    sub rcx, rdi
    xor eax, eax
    rep stosb

    # stage2_main(boot_drive, e820_count)
    xor eax, eax
    mov al, byte ptr [HANDOFF + 0x20]
    mov edi, eax
    xor eax, eax
    mov ax, word ptr [HANDOFF + 0x22]
    mov esi, eax
    call stage2_main
2:
    cli
    hlt
    jmp 2b

.org GDT_OFF, 0
gdt:
    .quad 0x0000000000000000
    .quad 0x00AF9A000000FFFF
    .quad 0x00CF92000000FFFF
    .quad 0x00CF9A000000FFFF
.org GDTR_OFF, 0
gdtr:
    .word 31
    .long gdt
.org PML4_OFF, 0
    .space (PD3_OFF - PML4_OFF + 4096), 0
"#
);
