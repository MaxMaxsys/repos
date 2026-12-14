//! Управление памятью: аллокатор физических кадров (4 КиБ, по карте E820)
//! и куча ядра с собственным аллокатором (связный список свободных блоков
//! с разбиением и слиянием соседей) для `alloc` (Box, Vec, String).

use crate::sync::IrqLock;
use aster_boot_info::E820Entry;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr;

pub const PAGE_SIZE: u64 = 4096;
const MAX_PHYS_BYTES: u64 = 4 * 1024 * 1024 * 1024; // тождественное отображение — 4 ГиБ
const MAX_FRAMES: usize = (MAX_PHYS_BYTES / PAGE_SIZE) as usize; // 1_048_576
const BITMAP_BYTES: usize = MAX_FRAMES / 8; // 128 КиБ

/// Область кучи ядра (физически = виртуально, тождественное отображение).
pub const HEAP_START: usize = 0x400000;
pub const HEAP_SIZE: usize = 2 * 1024 * 1024;

/// Задний буфер композитора Aster Shell: 3 МиБ сразу после кучи
/// (1024×768×32). Резервируется в аллокаторе кадров.
pub const BACKBUF_START: usize = 0x600000;
pub const BACKBUF_SIZE: usize = 3 * 1024 * 1024;

/// Кэшированные поверхности окон (по 3 МиБ, 1024×768×32) и кэш обоев.
/// Композитор рисует содержимое окна в его поверхность только при
/// изменении, а кадр собирает быстрыми копированиями (blit).
pub const SURF_START: usize = 0x900000;
pub const SURF_SIZE: usize = 3 * 1024 * 1024;
pub const SURF_COUNT: usize = 5;
pub const WALLPAPER_START: usize = SURF_START + SURF_COUNT * SURF_SIZE;
pub const WALLPAPER_SIZE: usize = SURF_SIZE;

const fn align_up(v: usize, a: usize) -> usize {
    (v + a - 1) & !(a - 1)
}

// ---------------------------------------------------------------------------
// Физические кадры
// ---------------------------------------------------------------------------

pub struct PhysAlloc {
    bitmap: [u8; BITMAP_BYTES],
    total: usize,
    used: usize,
}

impl PhysAlloc {
    const fn new() -> Self {
        PhysAlloc { bitmap: [0; BITMAP_BYTES], total: 0, used: 0 }
    }

    #[inline]
    fn is_used(&self, frame: usize) -> bool {
        self.bitmap[frame / 8] & (1 << (frame % 8)) != 0
    }

    #[inline]
    fn mark_used(&mut self, frame: usize) {
        self.bitmap[frame / 8] |= 1 << (frame % 8);
    }

    #[inline]
    fn mark_free(&mut self, frame: usize) {
        self.bitmap[frame / 8] &= !(1 << (frame % 8));
    }

    fn free_count(&self) -> usize {
        let mut n = 0usize;
        for &b in self.bitmap.iter() {
            n += b.count_zeros() as usize;
        }
        // последние биты за пределами MAX_FRAMES отсутствуют (MAX_FRAMES кратно 8)
        n
    }

    fn init(&mut self, e820: &[E820Entry], kernel_end: u64) {
        self.bitmap.fill(0xFF); // всё занято
        let mut total = 0usize;
        for e in e820 {
            if !e.is_usable() {
                continue;
            }
            let start = (align_up(e.base as usize, PAGE_SIZE as usize) as u64 / PAGE_SIZE) as usize;
            let end_raw = e.base.saturating_add(e.length) / PAGE_SIZE;
            let end = end_raw.min(MAX_FRAMES as u64) as usize;
            for f in start..end {
                if self.is_used(f) {
                    self.mark_free(f);
                    total += 1;
                }
            }
        }
        self.total = total;
        self.used = 0;

        // Резервируем: первые 1 МиБ (BIOS, stage2, BootInfo, E820),
        // образ ядра, область кучи.
        let reserve = |p: &mut Self, f: usize| {
            if f < MAX_FRAMES && !p.is_used(f) {
                p.mark_used(f);
                p.used += 1;
            }
        };
        for f in 0..(0x100000 / PAGE_SIZE as usize) {
            reserve(self, f);
        }
        let kstart = (0x100000u64 / PAGE_SIZE) as usize;
        let kend = (align_up(kernel_end as usize, PAGE_SIZE as usize) / PAGE_SIZE as usize).min(MAX_FRAMES);
        for f in kstart..kend {
            reserve(self, f);
        }
        let hstart = HEAP_START / PAGE_SIZE as usize;
        let hend = (HEAP_START + HEAP_SIZE) / PAGE_SIZE as usize;
        for f in hstart..hend.min(MAX_FRAMES) {
            reserve(self, f);
        }
        // Задний буфер графического композитора.
        let bstart = BACKBUF_START / PAGE_SIZE as usize;
        let bend = (BACKBUF_START + BACKBUF_SIZE) / PAGE_SIZE as usize;
        for f in bstart..bend.min(MAX_FRAMES) {
            reserve(self, f);
        }
        // Поверхности окон и кэш обоев.
        let sstart = SURF_START / PAGE_SIZE as usize;
        let send = (WALLPAPER_START + WALLPAPER_SIZE) / PAGE_SIZE as usize;
        for f in sstart..send.min(MAX_FRAMES) {
            reserve(self, f);
        }
        // Окно пользователя 0x200000..0x400000: там лежит загруженный
        // загрузчиком модуль init и виртуальные адреса ring 3.
        let ustart = (aster_boot_info::USER_BASE / PAGE_SIZE) as usize;
        let uend = ((aster_boot_info::USER_BASE + aster_boot_info::USER_WINDOW_SIZE) / PAGE_SIZE) as usize;
        for f in ustart..uend.min(MAX_FRAMES) {
            reserve(self, f);
        }
    }

    fn alloc_frame(&mut self) -> Option<u64> {
        for f in 0..MAX_FRAMES {
            if !self.is_used(f) {
                self.mark_used(f);
                self.used += 1;
                return Some(f as u64 * PAGE_SIZE);
            }
        }
        None
    }

    fn free_frame(&mut self, addr: u64) -> bool {
        let f = (addr / PAGE_SIZE) as usize;
        if f >= MAX_FRAMES || !self.is_used(f) {
            return false;
        }
        self.mark_free(f);
        self.used -= 1;
        true
    }
}

static PHYS: IrqLock<PhysAlloc> = IrqLock::new(PhysAlloc::new());

pub struct FrameStats {
    pub total: usize,
    pub used: usize,
    pub free: usize,
}

pub fn frame_stats() -> FrameStats {
    let p = PHYS.lock();
    FrameStats { total: p.total, used: p.used, free: p.free_count() }
}

pub fn frame_alloc() -> Option<u64> {
    PHYS.lock().alloc_frame()
}

pub fn frame_free(addr: u64) -> bool {
    PHYS.lock().free_frame(addr)
}

// ---------------------------------------------------------------------------
// Куча ядра
// ---------------------------------------------------------------------------

const BLOCK_ALIGN: usize = 16;
const HDR: usize = 16;
const MIN_BLOCK: usize = HDR + 16;
const ALLOC_MAGIC: usize = 0x4153_5445_5200_0001;

#[repr(C)]
struct BlockHeader {
    /// Размер полезной части блока (без заголовка).
    size: usize,
    /// В свободном блоке — следующий свободный; в занятом — метка ALLOC_MAGIC.
    next: *mut BlockHeader,
}

pub struct Heap {
    head: *mut BlockHeader,
    start: usize,
    end: usize,
    alloc_blocks: usize,
    alloc_bytes: usize,
    free_bytes: usize,
}

impl Heap {
    const fn new() -> Self {
        Heap {
            head: ptr::null_mut(),
            start: 0,
            end: 0,
            alloc_blocks: 0,
            alloc_bytes: 0,
            free_bytes: 0,
        }
    }

    unsafe fn init(&mut self, start: usize, size: usize) {
        let start = align_up(start, BLOCK_ALIGN);
        let end = (start + size) & !(BLOCK_ALIGN - 1);
        self.start = start;
        self.end = end;
        self.alloc_blocks = 0;
        self.alloc_bytes = 0;
        self.free_bytes = end - start - HDR;
        let h = start as *mut BlockHeader;
        unsafe {
            ptr::write(h, BlockHeader { size: self.free_bytes, next: ptr::null_mut() });
        }
        self.head = h;
    }

    unsafe fn alloc(&mut self, layout: Layout) -> *mut u8 {
        let align = layout.align().max(BLOCK_ALIGN);
        if !align.is_power_of_two() {
            return ptr::null_mut();
        }
        // размер выделения округляем вверх до 16 байт, чтобы заголовки
        // остатков всегда лежали на границе блока
        let size = align_up(layout.size().max(1), BLOCK_ALIGN);
        let mut prev: *mut BlockHeader = ptr::null_mut();
        let mut cur = self.head;
        unsafe {
            while !cur.is_null() {
                let b = cur as usize;
                let old_size = (*cur).size;
                let e = b + HDR + old_size;
                let user = match (b + HDR).checked_add(align - 1) {
                    Some(x) => x & !(align - 1),
                    None => return ptr::null_mut(),
                };
                let Some(alloc_end) = user.checked_add(size) else {
                    return ptr::null_mut();
                };
                if alloc_end <= e {
                    let hdr_addr = user - HDR;
                    let prefix_len = hdr_addr - b;
                    if prefix_len != 0 && prefix_len < MIN_BLOCK {
                        prev = cur;
                        cur = (*cur).next;
                        continue;
                    }
                    let next = (*cur).next;
                    let suffix_len = e - alloc_end;
                    let make_suffix = suffix_len >= MIN_BLOCK;
                    let alloc_block_end = if make_suffix { alloc_end } else { e };
                    let alloc_payload_cap = alloc_block_end - user;

                    // Перестраиваем список: [префикс?] → [суффикс?] → next
                    let mut after: *mut BlockHeader = next;
                    let mut new_free_total = 0usize;
                    if make_suffix {
                        let s = alloc_end as *mut BlockHeader;
                        ptr::write(s, BlockHeader { size: suffix_len - HDR, next });
                        after = s;
                        new_free_total += suffix_len - HDR;
                    }
                    if prefix_len != 0 {
                        let p = b as *mut BlockHeader;
                        ptr::write(p, BlockHeader { size: prefix_len - HDR, next: after });
                        new_free_total += prefix_len - HDR;
                        if prev.is_null() {
                            self.head = p;
                        } else {
                            (*prev).next = p;
                        }
                    } else if prev.is_null() {
                        self.head = after;
                    } else {
                        (*prev).next = after;
                    }

                    self.free_bytes = self.free_bytes - old_size + new_free_total;
                    self.alloc_blocks += 1;
                    self.alloc_bytes += alloc_payload_cap;

                    let h = hdr_addr as *mut BlockHeader;
                    ptr::write(h, BlockHeader { size: alloc_payload_cap, next: ALLOC_MAGIC as *mut BlockHeader });
                    return user as *mut u8;
                }
                prev = cur;
                cur = (*cur).next;
            }
        }
        ptr::null_mut()
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8) {
        if ptr.is_null() {
            return;
        }
        let h = (ptr as usize).wrapping_sub(HDR) as *mut BlockHeader;
        if (h as usize) < self.start || (h as usize) >= self.end {
            return;
        }
        unsafe {
            if (*h).next != ALLOC_MAGIC as *mut BlockHeader {
                return; // двойное освобождение или чужой указатель
            }
            let payload_cap = (*h).size;
            let block_start = h as usize;
            self.alloc_blocks -= 1;
            self.alloc_bytes -= payload_cap;
            self.free_bytes += payload_cap;

            // Ищем место вставки в списке, упорядоченном по адресу.
            let mut prev: *mut BlockHeader = ptr::null_mut();
            let mut cur = self.head;
            while !cur.is_null() && (cur as usize) < block_start {
                prev = cur;
                cur = (*cur).next;
            }

            // (h).size уже равен payload_cap — подходит для свободного блока.
            (*h).next = cur;
            let mut merged = h;
            if !prev.is_null() {
                let prev_end = prev as usize + HDR + (*prev).size;
                if prev_end == block_start {
                    (*prev).size += HDR + payload_cap;
                    merged = prev;
                } else {
                    (*prev).next = h;
                }
            } else {
                self.head = h;
            }
            // Слияние со следующим блоком.
            if !cur.is_null() && (merged as usize + HDR + (*merged).size) == cur as usize {
                (*merged).size += HDR + (*cur).size;
                (*merged).next = (*cur).next;
            }
        }
    }
}

static HEAP: IrqLock<Heap> = IrqLock::new(Heap::new());

pub struct HeapStats {
    pub blocks: usize,
    pub used: usize,
    pub free: usize,
    pub size: usize,
}

pub fn heap_stats() -> HeapStats {
    let h = HEAP.lock();
    HeapStats { blocks: h.alloc_blocks, used: h.alloc_bytes, free: h.free_bytes, size: h.end - h.start }
}

pub struct KernelAllocator;

#[global_allocator]
static ALLOCATOR: KernelAllocator = KernelAllocator;

unsafe impl GlobalAlloc for KernelAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { HEAP.lock().alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        unsafe { HEAP.lock().dealloc(ptr) }
    }
}

pub fn init(e820: &[E820Entry], kernel_end: u64) {
    PHYS.lock().init(e820, kernel_end);
    unsafe {
        HEAP.lock().init(HEAP_START, HEAP_SIZE);
    }
}

/// Самопроверка: кадры, Box, Vec, String, цикл выделений, большой буфер.
pub fn self_test() -> bool {
    use alloc::boxed::Box;
    use alloc::string::String;
    use alloc::vec::Vec;
    use core::fmt::Write as _;

    // 1. Физический кадр: запись/чтение и возврат в аллокатор.
    {
        let before = frame_stats().free;
        let Some(addr) = frame_alloc() else { return false };
        unsafe {
            let p = addr as *mut u64;
            ptr::write_volatile(p, 0x1122_3344_5566_7788);
            if ptr::read_volatile(p) != 0x1122_3344_5566_7788 {
                return false;
            }
        }
        if !frame_free(addr) || frame_stats().free != before {
            return false;
        }
    }

    // Базовая статистика кучи: к моменту вызова в ядре уже могут быть
    // живые выделения (задачи планировщика, буферы оболочки), поэтому
    // проверяем отсутствие утечки относительно базы, а не пустую кучу.
    let base_blocks = heap_stats().blocks;
    let base_used = heap_stats().used;

    // 2. Box.
    {
        let b = Box::new(0x1122_3344_5566_7788u64);
        if *b != 0x1122_3344_5566_7788 {
            return false;
        }
    }

    // 3. Vec: 2000 элементов с проверкой суммы.
    {
        let mut v: Vec<u32> = Vec::new();
        for i in 0..2000u32 {
            v.push(i * 3 + 1);
        }
        let mut sum = 0u64;
        for (i, &x) in v.iter().enumerate() {
            if x != i as u32 * 3 + 1 {
                return false;
            }
            sum += x as u64;
        }
        let expect: u64 = (0..2000u64).map(|i| i * 3 + 1).sum();
        if sum != expect || v.len() != 2000 {
            return false;
        }
    }

    // 4. String и форматирование.
    {
        let mut s = String::new();
        if write!(s, "Aster Kernel {}.{}", 0, 4).is_err() {
            return false;
        }
        if s != "Aster Kernel 0.4" {
            return false;
        }
    }

    // 5. Цикл выделения/освобождения (проверка повторного использования блоков).
    {
        let before = heap_stats();
        for _ in 0..1000 {
            let x = Box::new([7u8; 64]);
            if x[63] != 7 {
                return false;
            }
        }
        let after = heap_stats();
        if after.blocks != before.blocks {
            return false;
        }
    }

    // 6. Большой буфер 256 КиБ (проверка разбиения и слияния).
    {
        let mut big: Vec<u8> = Vec::with_capacity(256 * 1024);
        for i in 0..(256 * 1024usize) {
            big.push((i & 0xFF) as u8);
        }
        if big.len() != 256 * 1024 || big[12345] != (12345 & 0xFF) as u8 {
            return false;
        }
    }

    // 7. После всех освобождений статистика кучи должна вернуться к базовой
    // (нет утечек и заброшенных блоков).
    {
        let st = heap_stats();
        if st.blocks != base_blocks || st.used != base_used || st.used + st.free > st.size {
            return false;
        }
    }

    true
}
