//! Графический фреймбуфер VBE/VESA (32 бита на пиксель).
//!
//! Консоль в графическом режиме рисует те же знакоместа 80×25 шрифтом 8×16
//! из `vga_font.rs` цветами 16-цветной палитры VGA. Фреймбуфер настраивается
//! один раз при старте (stage2 или ядро) через `init`.

use crate::vga_font::GLYPHS;
use core::cell::UnsafeCell;

pub const GLYPH_W: usize = 8;
pub const GLYPH_H: usize = 16;

#[derive(Clone, Copy)]
pub struct FbInfo {
    /// Физический адрес линейного фреймбуфера (тождественно отображён).
    pub addr: usize,
    /// Байт в одной строке (pitch).
    pub pitch: usize,
    pub width: usize,
    pub height: usize,
    pub bpp: u32,
}

struct FbCell(UnsafeCell<Option<FbInfo>>);
unsafe impl Sync for FbCell {}
static FB: FbCell = FbCell(UnsafeCell::new(None));

/// Необязательная цель рисования (задний буфер): если задана, все
/// примитивы пишут в неё, а в настоящий фреймбуфер кадр попадает через
/// `present_rect` одной быстрой копией.
struct TargetCell(UnsafeCell<Option<(usize, usize)>>);
unsafe impl Sync for TargetCell {}
static TARGET: TargetCell = TargetCell(UnsafeCell::new(None));

pub fn set_target(addr: usize, pitch: usize) {
    unsafe { *TARGET.0.get() = Some((addr, pitch)); }
}

pub fn clear_target() {
    unsafe { *TARGET.0.get() = None; }
}

/// Текущая цель рисования (адрес, pitch), если задана.
pub fn target() -> Option<(usize, usize)> {
    target_addr()
}

#[inline]
fn target_addr() -> Option<(usize, usize)> {
    unsafe { *TARGET.0.get() }
}

/// Скопировать прямоугольник из заднего буфера в настоящий фреймбуфер.
/// Рисование в задний буфер идёт без трогания видеопамяти, поэтому
/// промежуточные состояния кадра не видны (нет мерцания при drag).
pub fn present_rect(x: usize, y: usize, w: usize, h: usize) {
    let Some(real) = info() else { return };
    let Some((taddr, tpitch)) = target_addr() else { return };
    let x0 = x.min(real.width);
    let y0 = y.min(real.height);
    let x1 = x.saturating_add(w).min(real.width);
    let y1 = y.saturating_add(h).min(real.height);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let count = x1 - x0;
    let dst_stride = real.pitch / 4;
    let src_stride = tpitch / 4;
    let dst = real.addr as *mut u32;
    let src = taddr as *const u32;
    for py in y0..y1 {
        let d = unsafe { dst.add(py * dst_stride + x0) };
        let s = unsafe { src.add(py * src_stride + x0) };
        unsafe {
            core::arch::asm!(
                "cld",
                "rep movsd",
                inout("rdi") d => _,
                inout("rsi") s => _,
                inout("rcx") count => _,
                options(nostack, preserves_flags),
            );
        }
    }
}

/// Скопировать прямоугольник из внешнего буфера (src_addr, src_pitch)
/// в текущую цель рисования в точку (dx, dy) с учётом обрезки и границ
/// экрана. Копирование построчное через `rep movsd`.
pub fn blit_src(
    src_addr: usize,
    src_pitch: usize,
    sx: usize,
    sy: usize,
    w: usize,
    h: usize,
    dx: i32,
    dy: i32,
) {
    let Some(info) = draw_info() else { return };
    if w == 0 || h == 0 {
        return;
    }
    let (clx0, cly0, clx1, cly1) = match clip() {
        Some(c) => c,
        None => (0, 0, info.width, info.height),
    };
    let x0 = dx.max(0).max(clx0 as i32);
    let y0 = dy.max(0).max(cly0 as i32);
    let x1 = dx
        .saturating_add(w as i32)
        .min(info.width as i32)
        .min(clx1 as i32);
    let y1 = dy
        .saturating_add(h as i32)
        .min(info.height as i32)
        .min(cly1 as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let sx0 = sx + (x0 - dx) as usize;
    let sy0 = sy + (y0 - dy) as usize;
    let count = (x1 - x0) as usize;
    let dst_stride = info.pitch / 4;
    let src_stride = src_pitch / 4;
    let dst = info.addr as *mut u32;
    let src = src_addr as *const u32;
    for row in 0..(y1 - y0) as usize {
        let d = unsafe { dst.add((y0 as usize + row) * dst_stride + x0 as usize) };
        let s = unsafe { src.add((sy0 + row) * src_stride + sx0) };
        unsafe {
            core::arch::asm!(
                "cld",
                "rep movsd",
                inout("rdi") d => _,
                inout("rsi") s => _,
                inout("rcx") count => _,
                options(nostack, preserves_flags),
            );
        }
    }
}

/// Масштабированный блит из внешнего буфера (ближайший сосед): исходный
/// прямоугольник sw×sh рисуется в (dx, dy) размером dw×dh с учётом обрезки.
pub fn blit_scaled(
    src_addr: usize,
    src_pitch: usize,
    sw: usize,
    sh: usize,
    dx: i32,
    dy: i32,
    dw: usize,
    dh: usize,
) {
    let Some(info) = draw_info() else { return };
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return;
    }
    let (clx0, cly0, clx1, cly1) = match clip() {
        Some(c) => c,
        None => (0, 0, info.width, info.height),
    };
    let x0 = dx.max(0).max(clx0 as i32);
    let y0 = dy.max(0).max(cly0 as i32);
    let x1 = dx
        .saturating_add(dw as i32)
        .min(info.width as i32)
        .min(clx1 as i32);
    let y1 = dy
        .saturating_add(dh as i32)
        .min(info.height as i32)
        .min(cly1 as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let dst_stride = info.pitch / 4;
    let src_stride = src_pitch / 4;
    let dst = info.addr as *mut u32;
    let src = src_addr as *const u32;
    let step_x = ((sw as i64) << 16) / dw as i64;
    let base_acc = ((x0 - dx) as i64 * (sw as i64) * 65536) / dw as i64;
    for py in y0..y1 {
        let sy = (((py - dy) as i64 * sh as i64) / dh as i64) as usize;
        let srow = unsafe { src.add(sy.min(sh - 1) * src_stride) };
        let drow = unsafe { dst.add(py as usize * dst_stride) };
        let mut acc = base_acc;
        for px in x0..x1 {
            let sx = ((acc >> 16) as usize).min(sw - 1);
            unsafe {
                core::ptr::write(drow.add(px as usize), core::ptr::read(srow.add(sx)));
            }
            acc += step_x;
        }
    }
}

/// Прочитать пиксель текущей цели рисования (заднего буфера или фреймбуфера).
#[inline]
pub fn get_target_pixel(x: i32, y: i32) -> u32 {
    let Some(info) = draw_info() else { return 0 };
    if x < 0 || y < 0 || x as usize >= info.width || y as usize >= info.height {
        return 0;
    }
    let stride = info.pitch / 4;
    unsafe { core::ptr::read_volatile((info.addr as *const u32).add(y as usize * stride + x as usize)) }
}

/// Записать пиксель в текущую цель рисования без учёта обрезки.
#[inline]
pub fn set_target_pixel(x: i32, y: i32, rgb: u32) {
    let Some(info) = draw_info() else { return };
    if x < 0 || y < 0 || x as usize >= info.width || y as usize >= info.height {
        return;
    }
    let stride = info.pitch / 4;
    unsafe { core::ptr::write_volatile((info.addr as *mut u32).add(y as usize * stride + x as usize), rgb) };
}

/// Прямоугольник обрезки отрисовки (x0, y0, x1, y1), x1/y1 не включительно.
struct ClipCell(UnsafeCell<Option<(usize, usize, usize, usize)>>);
unsafe impl Sync for ClipCell {}
static CLIP: ClipCell = ClipCell(UnsafeCell::new(None));

/// Ограничить вывод графики прямоугольником (x, y, w, h). Все примитивы
/// (fill_rect, draw_glyph_rgb, put_pixel...) пишут только внутрь обрезки.
pub fn set_clip(x: usize, y: usize, w: usize, h: usize) {
    let Some(info) = info() else { return };
    let x0 = x.min(info.width);
    let y0 = y.min(info.height);
    let x1 = x.saturating_add(w).min(info.width);
    let y1 = y.saturating_add(h).min(info.height);
    if x1 <= x0 || y1 <= y0 {
        unsafe { *CLIP.0.get() = Some((0, 0, 0, 0)); }
    } else {
        unsafe { *CLIP.0.get() = Some((x0, y0, x1, y1)); }
    }
}

pub fn clear_clip() {
    unsafe { *CLIP.0.get() = None; }
}

#[inline]
fn clip() -> Option<(usize, usize, usize, usize)> {
    unsafe { *CLIP.0.get() }
}

/// Включить графический режим консоли. false — режим не подходит,
/// консоль остаётся в текстовом VGA.
pub fn init(info: FbInfo) -> bool {
    if info.addr == 0 || info.bpp != 32 || info.width < 640 || info.height < 400 || info.pitch < info.width * 4 {
        return false;
    }
    unsafe {
        *FB.0.get() = Some(info);
    }
    true
}

pub fn info() -> Option<FbInfo> {
    unsafe { *FB.0.get() }
}

pub fn active() -> bool {
    info().is_some()
}

/// Информация о поверхности, в которую сейчас идёт рисование
/// (задний буфер, если задан, иначе сам фреймбуфер).
#[inline]
fn draw_info() -> Option<FbInfo> {
    let mut inf = info()?;
    if let Some((addr, pitch)) = target_addr() {
        inf.addr = addr;
        inf.pitch = pitch;
    }
    Some(inf)
}

/// Палитра VGA/CGA (16 цветов), формат 0x00RRGGBB.
const PALETTE: [u32; 16] = [
    0x000000, 0x0000AA, 0x00AA00, 0x00AAAA, 0xAA0000, 0xAA00AA, 0xAA5500, 0xAAAAAA,
    0x555555, 0x5555FF, 0x55FF55, 0x55FFFF, 0xFF5555, 0xFF55FF, 0xFFFF55, 0xFFFFFF,
];

pub fn color(idx: u8) -> u32 {
    PALETTE[(idx & 0x0F) as usize]
}

const fn build_font_lut() -> [[u8; 16]; 256] {
    let mut lut = [[0u8; 16]; 256];
    let mut i = 0;
    while i < GLYPHS.len() {
        lut[GLYPHS[i].0 as usize] = GLYPHS[i].1;
        i += 1;
    }
    lut
}

/// Прямая таблица «код → 16 строк растра»: O(1) на глиф вместо
/// линейного поиска по GLYPHS на каждый символ кадра.
static FONT_LUT: [[u8; 16]; 256] = build_font_lut();

#[inline]
fn glyph(code: u8) -> &'static [u8; 16] {
    &FONT_LUT[code as usize]
}

/// Нарисовать знакоместо (8×16 пикселей) шрифтом `code` цветами fg/bg
/// по пиксельным координатам (px, py).
pub fn draw_glyph(px: usize, py: usize, code: u8, fg: u32, bg: u32) {
    let Some(info) = info() else { return };
    if px + GLYPH_W > info.width || py + GLYPH_H > info.height {
        return;
    }
    let rows = glyph(code);
    let stride = info.pitch / 4;
    let vram = info.addr as *mut u32;
    for gy in 0..GLYPH_H {
        let bits = rows[gy];
        let line = unsafe { vram.add((py + gy) * stride + px) };
        for gx in 0..GLYPH_W {
            let c = if bits & (0x80 >> gx) != 0 { fg } else { bg };
            unsafe { core::ptr::write_volatile(line.add(gx), c) };
        }
    }
}

/// Заполнить весь экран одним цветом (ускоренно через rep stosd).
pub fn fill_screen(rgb: u32) {
    let Some(info) = draw_info() else { return };
    if clip().is_some() {
        fill_rect(0, 0, info.width, info.height, rgb);
        return;
    }
    let stride = info.pitch / 4;
    let total = info.height * stride;
    let vram = info.addr as *mut u32;
    unsafe {
        core::arch::asm!(
            "cld",
            "rep stosd",
            inout("rdi") vram => _,
            inout("rcx") total => _,
            in("eax") rgb,
            options(nostack, preserves_flags),
        );
    }
}

/// Написать один пиксель (для курсора мыши и прочей графики).
#[inline]
pub fn put_pixel(x: usize, y: usize, rgb: u32) {
    let Some(info) = draw_info() else { return };
    if x >= info.width || y >= info.height {
        return;
    }
    if let Some((cx0, cy0, cx1, cy1)) = clip() {
        if x < cx0 || x >= cx1 || y < cy0 || y >= cy1 {
            return;
        }
    }
    let stride = info.pitch / 4;
    let vram = info.addr as *mut u32;
    unsafe { core::ptr::write_volatile(vram.add(y * stride + x), rgb) };
}

/// Прочитать пиксель.
#[inline]
pub fn get_pixel(x: usize, y: usize) -> u32 {
    let Some(info) = info() else { return 0 };
    if x >= info.width || y >= info.height {
        return 0;
    }
    let stride = info.pitch / 4;
    let vram = info.addr as *const u32;
    unsafe { core::ptr::read_volatile(vram.add(y * stride + x)) }
}

/// Залить прямоугольник произвольным цветом (0x00RRGGBB) с обрезкой по экрану.
pub fn fill_rect(x: usize, y: usize, w: usize, h: usize, rgb: u32) {
    let Some(info) = draw_info() else { return };
    let mut x0 = x.min(info.width);
    let mut y0 = y.min(info.height);
    let mut x1 = x.saturating_add(w).min(info.width);
    let mut y1 = y.saturating_add(h).min(info.height);
    if let Some((cx0, cy0, cx1, cy1)) = clip() {
        x0 = x0.max(cx0);
        y0 = y0.max(cy0);
        x1 = x1.min(cx1);
        y1 = y1.min(cy1);
    }
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let stride = info.pitch / 4;
    let vram = info.addr as *mut u32;
    let count = x1 - x0;
    for py in y0..y1 {
        let row = unsafe { vram.add(py * stride + x0) };
        unsafe {
            core::arch::asm!(
                "cld",
                "rep stosd",
                inout("rdi") row => _,
                inout("rcx") count => _,
                in("eax") rgb,
                options(nostack, preserves_flags),
            );
        }
    }
}

/// Рамка толщиной `t` пикселей.
pub fn stroke_rect(x: usize, y: usize, w: usize, h: usize, t: usize, rgb: u32) {
    if w == 0 || h == 0 || t == 0 {
        return;
    }
    fill_rect(x, y, w, t, rgb);
    if h > t {
        fill_rect(x, y + h - t, w, t, rgb);
    }
    if h > 2 * t {
        fill_rect(x, y + t, t, h - 2 * t, rgb);
        if w > t {
            fill_rect(x + w - t, y + t, t, h - 2 * t, rgb);
        }
    }
}

/// Залить круг (целочисленный алгоритм по строкам).
pub fn fill_circle(cx: i32, cy: i32, r: i32, rgb: u32) {
    if r <= 0 {
        return;
    }
    let mut dy = -r;
    while dy <= r {
        let rem = r * r - dy * dy;
        let mut dx = 0i32;
        while (dx + 1) * (dx + 1) <= rem {
            dx += 1;
        }
        let y = cy + dy;
        if y >= 0 {
            let x = cx - dx;
            if x < 0 {
                fill_rect(0, y as usize, (2 * dx - (-x)) as usize, 1, rgb);
            } else {
                fill_rect(x as usize, y as usize, (2 * dx + 1) as usize, 1, rgb);
            }
        }
        dy += 1;
    }
}

/// Нарисовать знакоместо произвольными цветами с масштабом `scale`
/// (1 = 8×16, 2 = 16×32). `bg = None` — рисовать только пиксели глифа.
pub fn draw_glyph_rgb(px: usize, py: usize, code: u8, fg: u32, bg: Option<u32>, scale: usize) {
    let Some(info) = draw_info() else { return };
    if scale == 0 {
        return;
    }
    let gw = GLYPH_W * scale;
    let gh = GLYPH_H * scale;
    let (clx0, cly0, clx1, cly1) = match clip() {
        Some(c) => c,
        None => (0, 0, info.width, info.height),
    };
    let x0 = px.max(clx0).min(info.width);
    let y0 = py.max(cly0).min(info.height);
    let x1 = px.saturating_add(gw).min(clx1).min(info.width);
    let y1 = py.saturating_add(gh).min(cly1).min(info.height);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let rows = glyph(code);
    let stride = info.pitch / 4;
    let vram = info.addr as *mut u32;
    if scale == 1 {
        for y in y0..y1 {
            let bits = rows[y - py];
            let line = unsafe { vram.add(y * stride + x0) };
            for x in x0..x1 {
                let on = bits & (0x80 >> (x - px)) != 0;
                unsafe {
                    match bg {
                        Some(b) => *line.add(x - x0) = if on { fg } else { b },
                        None => {
                            if on {
                                *line.add(x - x0) = fg;
                            }
                        }
                    }
                }
            }
        }
        return;
    }
    for y in y0..y1 {
        let bits = rows[(y - py) / scale];
        let row_ptr = unsafe { vram.add(y * stride + x0) };
        for x in x0..x1 {
            let src_x = (x - px) / scale;
            let on = bits & (0x80 >> src_x) != 0;
            unsafe {
                if let Some(bg_color) = bg {
                    *row_ptr.add(x - x0) = if on { fg } else { bg_color };
                } else if on {
                    *row_ptr.add(x - x0) = fg;
                }
            }
        }
    }
}

/// Нарисовать строку UTF-8 (через таблицу encode) и вернуть её ширину в пикселях.
pub fn draw_text_rgb(
    x: usize,
    y: usize,
    text: &str,
    fg: u32,
    bg: Option<u32>,
    scale: usize,
) -> usize {
    let mut cx = x;
    for ch in text.chars() {
        draw_glyph_rgb(cx, y, crate::encode(ch), fg, bg, scale);
        cx += GLYPH_W * scale;
    }
    cx - x
}

/// Нарисовать не более `max_chars` символов строки (обрезка по ширине).
pub fn draw_text_max(
    x: usize,
    y: usize,
    max_chars: usize,
    text: &str,
    fg: u32,
    bg: Option<u32>,
    scale: usize,
) -> usize {
    let mut cx = x;
    for (i, ch) in text.chars().enumerate() {
        if i >= max_chars {
            break;
        }
        draw_glyph_rgb(cx, y, crate::encode(ch), fg, bg, scale);
        cx += GLYPH_W * scale;
    }
    cx - x
}

/// Ширина строки в пикселях при заданном масштабе.
pub fn text_width(text: &str, scale: usize) -> usize {
    text.chars().count() * GLYPH_W * scale
}
