//! Виртуальная память: собственные таблицы страниц ядра (тождественное
//! отображение первых 4 ГиБ страницами по 2 МиБ, только для супервизора)
//! и отдельные таблицы для каждой пользовательской задачи ring 3.
//!
//! У задачи ring 3 своя PML4/PDPT/PD0 и таблица 4-КиБ страниц для окна
//! 0x200000..0x400000: там отображаются её образ (VA 0x200000) и стек
//! (VA 0x2F0000..0x300000) с битом U/S. Остальная память ядра остаётся
//! недоступной для ring 3.

use crate::mem;
use crate::sync::IrqLock;
use alloc::vec::Vec;
use aster_boot_info::{
    USER_BASE, USER_STACK_PAGES, USER_STACK_TOP, USER_WINDOW_SIZE,
};

const PAGE: u64 = 4096;
const TWO_MIB: u64 = 2 * 1024 * 1024;
pub const USER_WINDOW_PAGES: usize = (USER_WINDOW_SIZE / PAGE) as usize;

struct KernelVm {
    pml4: u64,
    pd: [u64; 4],
}

static VM: IrqLock<KernelVm> = IrqLock::new(KernelVm { pml4: 0, pd: [0; 4] });

fn zero_page(phys: u64) {
    unsafe {
        let p = phys as *mut u8;
        for i in 0..PAGE as usize {
            core::ptr::write_volatile(p.add(i), 0);
        }
    }
}

/// Построить таблицы ядра и переключиться на них.
pub fn init() {
    let pml4 = mem::frame_alloc().expect("pml4 frame");
    let pdpt = mem::frame_alloc().expect("pdpt frame");
    let mut pd = [0u64; 4];
    for slot in pd.iter_mut() {
        *slot = mem::frame_alloc().expect("pd frame");
    }
    zero_page(pml4);
    zero_page(pdpt);
    for &p in pd.iter() {
        zero_page(p);
    }
    unsafe {
        // PML4[0] → PDPT
        core::ptr::write_volatile((pml4 as *mut u64).add(0), pdpt | 0x7); // P|RW|US: разрешаем обход таблиц из ring 3
        // PDPT[0..4] → PD0..PD3
        let pp = pdpt as *mut u64;
        for i in 0..4 {
            core::ptr::write_volatile(pp.add(i), pd[i] | 0x3);
        }
    }
    // 4 ГиБ тождественно, 2-МиБ страницы: P | RW | PS (U/S = 0, только ядро)
    let mut addr = 0u64;
    for &p in pd.iter() {
        let table = p as *mut u64;
        for j in 0..512 {
            unsafe {
                core::ptr::write_volatile(table.add(j), addr | 0x83);
            }
            addr += TWO_MIB;
        }
    }
    load_cr3(pml4);
    let mut vm = VM.lock();
    vm.pml4 = pml4;
    vm.pd = pd;
}

pub fn kernel_pml4() -> u64 {
    VM.lock().pml4
}

pub fn load_cr3(cr3: u64) {
    unsafe {
        core::arch::asm!("mov cr3, {}", in(reg) cr3, options(nostack));
    }
}

/// Адресное пространство пользовательской задачи.
pub struct UserVm {
    pub pml4: u64,
    /// Все выделенные физические кадры (таблицы, образ, стек) — для освобождения.
    pub frames: Vec<u64>,
    pub image_pages: usize,
}

/// Создать адресное пространство ring 3: скопировать образ программы
/// `image` в собственные физические кадры и отобразить их по VA 0x200000
/// вместе со стеком.
pub fn create_user_tables(image: &[u8]) -> Option<UserVm> {
    let image_size = image.len() as u64;
    let image_pages = image_size.div_ceil(PAGE) as usize;
    if image_pages == 0 || image_pages >= USER_WINDOW_PAGES - USER_STACK_PAGES {
        return None;
    }
    let mut frames: Vec<u64> = Vec::new();

    let pml4 = mem::frame_alloc()?;
    frames.push(pml4);
    let pdpt = mem::frame_alloc()?;
    frames.push(pdpt);
    let pd0 = mem::frame_alloc()?;
    frames.push(pd0);
    let pt = mem::frame_alloc()?;
    frames.push(pt);
    zero_page(pml4);
    zero_page(pdpt);
    zero_page(pd0);
    zero_page(pt);

    let (kpml4, kpd0) = {
        let vm = VM.lock();
        (vm.pml4, vm.pd[0])
    };
    unsafe {
        core::ptr::write_volatile((pml4 as *mut u64).add(0), pdpt | 0x7); // P|RW|US: разрешаем обход таблиц из ring 3
        let pp = pdpt as *mut u64;
        core::ptr::write_volatile(pp.add(0), pd0 | 0x7); // P|RW|US
        // PDPT[1..4] — таблицы PD1..PD3 ядра (2..4 ГиБ тождественно)
        let kp = kpml4 as *const u64;
        let kpdpt_phys = core::ptr::read_volatile(kp.add(0)) & !0xFFF;
        let kpp = kpdpt_phys as *const u64;
        for i in 1..4 {
            let e = core::ptr::read_volatile(kpp.add(i));
            core::ptr::write_volatile(pp.add(i), e);
        }
        // PD0 — копия таблицы ядра (супервизорные 2-МиБ страницы),
        // но слот окна 0x200000..0x400000 указывает на 4-КиБ таблицу задачи.
        let src = kpd0 as *const u64;
        let dst = pd0 as *mut u64;
        for j in 0..512 {
            core::ptr::write_volatile(dst.add(j), core::ptr::read_volatile(src.add(j)));
        }
        let window_index = (USER_BASE / TWO_MIB) as usize; // 1
        core::ptr::write_volatile(dst.add(window_index), pt | 0x7); // P|RW|US, без PS
    }

    let pt_tbl = pt as *mut u64;
    // Страницы образа: копия из физической памяти (ядро видит её тождественно)
    for page in 0..image_pages {
        let phys = mem::frame_alloc()?;
        frames.push(phys);
        zero_page(phys);
        let off = page as u64 * PAGE;
        let len = (image_size - off).min(PAGE) as usize;
        unsafe {
            let src = image.as_ptr().add(off as usize);
            let dst = phys as *mut u8;
            core::ptr::copy_nonoverlapping(src, dst, len);
            core::ptr::write_volatile(pt_tbl.add(page), phys | 0x07); // P|RW|US
        }
    }
    // Стек пользователя — страницы прямо под USER_STACK_TOP, только для ring 3
    let stack_first = ((USER_STACK_TOP - USER_BASE) / PAGE) as usize - USER_STACK_PAGES;
    for i in 0..USER_STACK_PAGES {
        let phys = mem::frame_alloc()?;
        frames.push(phys);
        zero_page(phys);
        unsafe {
            core::ptr::write_volatile(pt_tbl.add(stack_first + i), phys | 0x07);
        }
    }
    Some(UserVm { pml4, frames, image_pages })
}

/// Проверка, что диапазон [ptr, ptr+len) целиком лежит в отображённой
/// пользовательской памяти задачи (образ или стек).
pub fn user_range_valid(ptr: u64, len: u64, image_pages: usize) -> bool {
    let page = PAGE;
    let image_len = image_pages as u64 * page;
    let stack_start = USER_STACK_TOP - USER_STACK_PAGES as u64 * page;
    let Some(end) = ptr.checked_add(len) else {
        return false;
    };
    let in_image = ptr >= USER_BASE && end <= USER_BASE + image_len;
    let in_stack = ptr >= stack_start && end <= USER_STACK_TOP;
    in_image || in_stack
}
