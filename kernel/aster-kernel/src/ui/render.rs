//! Отрисовка графической оболочки Aster Shell на VBE-фреймбуфере 1024×768×32.

use super::apps::*;
use super::{Ui, TOP_H};
use alloc::format;
use alloc::string::String;
use aster_boot_info::BootInfo;
use aster_console::fb;
use core::cell::UnsafeCell;

#[derive(Clone, Copy)]
pub struct Palette {
    pub paper: u32,
    pub surface: u32,
    pub ink: u32,
    pub muted: u32,
    pub line: u32,
    pub accent: u32,
    pub pink: u32,
    pub yellow: u32,
    pub white: u32,
    pub on_accent: u32,
}

pub fn palette(theme: Theme, accent: Accent) -> Palette {
    let accent_rgb = match (theme, accent) {
        (Theme::Contrast, _) => 0xFFD400,
        (Theme::Light, Accent::Blue) => 0x3646E0,
        (Theme::Light, Accent::Pink) => 0xE0366B,
        (Theme::Light, Accent::Orange) => 0xE67A2A,
        (Theme::Light, Accent::Purple) => 0x5B43D6,
        (Theme::Dark, Accent::Purple) => 0x7C5CFF,
        (Theme::Dark, Accent::Blue) => 0x6F7FFF,
        (Theme::Dark, Accent::Pink) => 0xFF5C8A,
        (Theme::Dark, Accent::Orange) => 0xFF9A4D,
    };
    match theme {
        Theme::Dark => Palette {
            paper: 0x0D0F17,
            surface: 0x161A26,
            ink: 0xECEFF7,
            muted: 0x98A1B8,
            line: 0x2A3145,
            accent: accent_rgb,
            pink: 0xFF6B9A,
            yellow: 0xFFD866,
            white: 0xFFFFFF,
            on_accent: 0xFFFFFF,
        },
        Theme::Light => Palette {
            paper: 0xE8ECE2,
            surface: 0xFAFBF6,
            ink: 0x14171F,
            muted: 0x6B7068,
            line: 0xBFC6B7,
            accent: accent_rgb,
            pink: 0xE0366B,
            yellow: 0xF0C23C,
            white: 0xFFFFFF,
            on_accent: 0xFFFFFF,
        },
        Theme::Contrast => Palette {
            paper: 0x000000,
            surface: 0x101010,
            ink: 0xFFFFFF,
            muted: 0xD6D6D6,
            line: 0x5A5A5A,
            accent: accent_rgb,
            pink: 0xFF4D8D,
            yellow: 0xFFFF00,
            white: 0xFFFFFF,
            on_accent: 0x111111,
        },
    }
}

fn theme_code(t: Theme) -> u8 {
    match t {
        Theme::Light => 0,
        Theme::Dark => 1,
        Theme::Contrast => 2,
    }
}

fn fill(x: i32, y: i32, w: i32, h: i32, c: u32) {
    if w <= 0 || h <= 0 || x + w <= 0 || y + h <= 0 {
        return;
    }
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).max(0);
    let y1 = (y + h).max(0);
    fb::fill_rect(x0 as usize, y0 as usize, (x1 - x0) as usize, (y1 - y0) as usize, c);
}

fn stroke(x: i32, y: i32, w: i32, h: i32, t: i32, c: u32) {
    if w <= 0 || h <= 0 || t <= 0 {
        return;
    }
    fb::stroke_rect(x.max(0) as usize, y.max(0) as usize, w as usize, h as usize, t as usize, c);
}

fn fill_round_rect(x: i32, y: i32, w: i32, h: i32, r: i32, c: u32) {
    if w <= 0 || h <= 0 {
        return;
    }
    let r = r.min(w / 2).min(h / 2);
    if r <= 0 {
        fill(x, y, w, h, c);
        return;
    }
    fill(x + r, y, w - 2 * r, h, c);
    fill(x, y + r, w, h - 2 * r, c);
    fb::fill_circle(x + r, y + r, r, c);
    fb::fill_circle(x + w - r - 1, y + r, r, c);
    fb::fill_circle(x + r, y + h - r - 1, r, c);
    fb::fill_circle(x + w - r - 1, y + h - r - 1, r, c);
}

fn round_inset(dy: i32, h: i32, r: i32) -> i32 {
    if r <= 0 {
        return 0;
    }
    let d = if dy < r {
        dy
    } else if dy >= h - r {
        h - 1 - dy
    } else {
        return 0;
    };
    let r4 = 4 * r * r;
    let ay = 2 * r - 2 * d - 1;
    let mut inset = 0;
    while inset < r {
        let ax = 2 * r - 2 * inset - 1;
        if ax * ax + ay * ay <= r4 {
            break;
        }
        inset += 1;
    }
    inset
}

fn fill_round_top(x: i32, y: i32, w: i32, h: i32, r: i32, c: u32) {
    let r = r.min(w / 2).min(h);
    for dy in 0..h {
        let inset = if dy < r { round_inset(dy, h + r, r) } else { 0 };
        fill(x + inset, y + dy, w - 2 * inset, 1, c);
    }
}

fn stroke_round_rect(x: i32, y: i32, w: i32, h: i32, r: i32, t: i32, c: u32) {
    if w <= 0 || h <= 0 || t <= 0 {
        return;
    }
    let r = r.min(w / 2).min(h / 2).max(1);
    let inner_r = (r - t).max(0);
    for dy in 0..h {
        let oi = round_inset(dy, h, r);
        let ox0 = x + oi;
        let ox1 = x + w - oi;
        if dy >= t && dy < h - t {
            let ii = t + round_inset(dy - t, h - 2 * t, inner_r);
            let ix0 = x + ii;
            let ix1 = x + w - ii;
            if ix0 > ox0 {
                fill(ox0, y + dy, ix0 - ox0, 1, c);
            }
            if ox1 > ix1 {
                fill(ix1, y + dy, ox1 - ix1, 1, c);
            }
        } else {
            fill(ox0, y + dy, ox1 - ox0, 1, c);
        }
    }
}

/// Наведение курсора на прямоугольник в локальных координатах холста
/// с началом в (ox, oy) (для поверхности окна это его экранный x,y).
fn hovered(ui: &Ui, ox: i32, oy: i32, x: i32, y: i32, w: i32, h: i32) -> bool {
    let (mx, my) = ui.mouse_pos();
    let lx = mx - ox;
    let ly = my - oy;
    lx >= x && lx < x + w && ly >= y && ly < y + h
}

fn draw_scrollbar(
    x: i32,
    y: i32,
    h: i32,
    total: usize,
    visible: usize,
    offset: usize,
    pal: &Palette,
    track: u32,
) {
    if visible == 0 || total <= visible || h <= 4 {
        return;
    }
    fill(x, y, 4, h, track);
    let th = (((visible as i64 * h as i64) / total as i64).max(16)).min(h as i64) as i32;
    let max_off = total - visible;
    let off = offset.min(max_off);
    let top = y + ((off as i64 * (h - th) as i64) / max_off.max(1) as i64) as i32;
    fill(x, top, 4, th, pal.accent);
}

fn text(x: i32, y: i32, s: &str, fg: u32, bg: Option<u32>, scale: usize) {
    if x < 0 || y < 0 {
        return;
    }
    fb::draw_text_rgb(x as usize, y as usize, s, fg, bg, scale);
}

fn text_clip(x: i32, y: i32, max_chars: usize, s: &str, fg: u32, bg: Option<u32>, scale: usize) {
    if x < 0 || y < 0 || max_chars == 0 {
        return;
    }
    fb::draw_text_max(x as usize, y as usize, max_chars, s, fg, bg, scale);
}

fn text_center(cx: i32, y: i32, s: &str, fg: u32, bg: Option<u32>, scale: usize) {
    let w = fb::text_width(s, scale) as i32;
    text(cx - w / 2, y, s, fg, bg, scale);
}

fn text_right(rx: i32, y: i32, s: &str, fg: u32, bg: Option<u32>, scale: usize) {
    let w = fb::text_width(s, scale) as i32;
    text(rx - w, y, s, fg, bg, scale);
}

fn draw_wallpaper(w: i32, h: i32, pal: &Palette) {
    // Линейка: вертикальные направляющие, как на печатном листе
    let mut x = 64;
    while x < w {
        fill(x, TOP_H, 1, h - TOP_H, pal.line);
        x += 64;
    }
    // Печатные фигуры: круг акцента, розовый круг и жёлтая рамка
    fb::fill_circle(w - 200, 200, 130, pal.accent);
    fb::fill_circle(w - 300, 280, 78, pal.pink);
    stroke(w - 470, 120, 150, 150, 5, pal.yellow);
    fill(w - 470 + 18, 120 + 18, 24, 24, pal.ink);
}

fn draw_cursor() {
    const OUTLINE: [u16; 19] = [
        0x8000, 0xC000, 0xA000, 0x9000, 0x8800, 0x8400, 0x8200, 0x8100, 0x8080, 0x8040, 0x8020,
        0x8010, 0x83E0, 0x9200, 0xA900, 0xC480, 0x8280, 0x0180, 0x0000,
    ];
    const FILL_C: [u16; 19] = [
        0x0000, 0x0000, 0x4000, 0x6000, 0x7000, 0x7800, 0x7C00, 0x7E00, 0x7F00, 0x7F80, 0x7FC0,
        0x7FE0, 0x7C00, 0x6C00, 0x4600, 0x0300, 0x0080, 0x0000, 0x0000,
    ];
    let (px, py) = crate::mouse::pos();
    if px < 0 || py < 0 {
        return;
    }
    let (px, py) = (px as usize, py as usize);
    for row in 0..19usize {
        let o = OUTLINE[row];
        let f = FILL_C[row];
        if o == 0 && f == 0 {
            continue;
        }
        for col in 0..12usize {
            let bit = 0x8000u16 >> col;
            if o & bit != 0 {
                fb::put_pixel(px + col, py + row, 0x000000);
            } else if f & bit != 0 {
                fb::put_pixel(px + col, py + row, 0xFFFFFF);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Кэшированные поверхности окон и обоев + композитор (блиты)
// ---------------------------------------------------------------------------

pub const SURF_PITCH: usize = 1024 * 4;

pub const WIN_RADIUS: i32 = 10;

fn cut_corner(lx: i32, ly: i32, w: i32, h: i32, r: i32) -> bool {
    if r <= 0 || w <= 0 || h <= 0 {
        return false;
    }
    let in_left = lx < r;
    let in_right = lx >= w - r;
    let in_top = ly < r;
    let in_bottom = ly >= h - r;
    if !((in_left || in_right) && (in_top || in_bottom)) {
        return false;
    }
    let mx = if in_left { lx } else { w - 1 - lx };
    let my = if in_top { ly } else { h - 1 - ly };
    if mx < 0 || my < 0 || mx >= r || my >= r {
        return false;
    }
    let ax = 2 * r - 2 * mx - 1;
    let ay = 2 * r - 2 * my - 1;
    ax * ax + ay * ay > 4 * r * r
}

/// Блит поверхности окна с закруглёнными углами: угловые пиксели, выходящие
/// за скругление, восстанавливаются из фона (который уже лежит в цели).
fn blit_surface_rounded(
    src_addr: usize,
    sw: i32,
    sh: i32,
    dx: i32,
    dy: i32,
    dw: i32,
    dh: i32,
    radius: i32,
    clip: (i32, i32, i32, i32),
) {
    if sw <= 0 || sh <= 0 || dw <= 0 || dh <= 0 {
        return;
    }
    let r = radius.min(dw / 2).min(dh / 2).min(16);
    let mut saved: [(i32, i32, u32); 4 * 16 * 16] = [(0, 0, 0); 1024];
    let mut n = 0usize;
    let (cx0, cy0, cx1, cy1) = clip;
    if r > 0 {
        for side_y in 0..2 {
            for side_x in 0..2 {
                for j in 0..r {
                    for i in 0..r {
                        let lx = if side_x == 0 { i } else { dw - 1 - i };
                        let ly = if side_y == 0 { j } else { dh - 1 - j };
                        if !cut_corner(lx, ly, dw, dh, r) {
                            continue;
                        }
                        let px = dx + lx;
                        let py = dy + ly;
                        if px >= cx0 && px < cx1 && py >= cy0 && py < cy1 && n < saved.len() {
                            saved[n] = (px, py, fb::get_target_pixel(px, py));
                            n += 1;
                        }
                    }
                }
            }
        }
    }
    if dw == sw && dh == sh {
        fb::blit_src(src_addr, SURF_PITCH, 0, 0, sw as usize, sh as usize, dx, dy);
    } else {
        fb::blit_scaled(
            src_addr,
            SURF_PITCH,
            sw as usize,
            sh as usize,
            dx,
            dy,
            dw as usize,
            dh as usize,
        );
    }
    for k in 0..n {
        let (px, py, c) = saved[k];
        fb::set_target_pixel(px, py, c);
    }
}

fn draw_win_surface(
    idx: usize,
    win: &super::Win,
    scale: i32,
    focused: bool,
    pal: &Palette,
    clip: (i32, i32, i32, i32),
) {
    let scale = scale.clamp(850, 1000);
    let dw = (win.w * scale / 1000).max(1);
    let dh = (win.h * scale / 1000).max(1);
    let dx = win.x + (win.w - dw) / 2;
    let dy = win.y + (win.h - dh) / 2;
    let radius = (WIN_RADIUS * scale / 1000).max(4);
    if focused {
        fill_round_rect(dx + 7, dy + 7, dw, dh, radius, pal.accent);
    } else {
        fill_round_rect(dx + 5, dy + 5, dw, dh, radius, pal.ink);
    }
    blit_surface_rounded(
        surf_addr(idx),
        win.w,
        win.h,
        dx,
        dy,
        dw,
        dh,
        radius,
        clip,
    );
}

#[derive(Clone, Copy)]
struct WinCache {
    valid: bool,
    rev: u64,
    w: i32,
    h: i32,
    focused: bool,
    theme: u8,
    accent: u8,
    hover: u8,
}

const EMPTY_WIN_CACHE: WinCache = WinCache {
    valid: false,
    rev: 0,
    w: 0,
    h: 0,
    focused: false,
    theme: 0,
    accent: 0,
    hover: 0,
};

struct RenderCache {
    wall_valid: bool,
    wall_key: u64,
    wc: [WinCache; 5],
}

struct CacheCell(UnsafeCell<RenderCache>);
unsafe impl Sync for CacheCell {}
static CACHE: CacheCell = CacheCell(UnsafeCell::new(RenderCache {
    wall_valid: false,
    wall_key: 0,
    wc: [EMPTY_WIN_CACHE; 5],
}));

fn cache() -> &'static mut RenderCache {
    unsafe { &mut *CACHE.0.get() }
}

fn win_index(kind: AppKind) -> usize {
    match kind {
        AppKind::Terminal => 0,
        AppKind::Files => 1,
        AppKind::Notes => 2,
        AppKind::Calc => 3,
        AppKind::About => 4,
    }
}

fn surf_addr(idx: usize) -> usize {
    crate::mem::SURF_START + idx * crate::mem::SURF_SIZE
}

fn accent_code(a: Accent) -> u8 {
    match a {
        Accent::Blue => 0,
        Accent::Pink => 1,
        Accent::Orange => 2,
        Accent::Purple => 3,
    }
}

fn inside_rect(mx: i32, my: i32, r: (i32, i32, i32, i32)) -> bool {
    mx >= r.0 && mx < r.0 + r.2 && my >= r.1 && my < r.1 + r.3
}

fn hover_bits(ui: &Ui, win: &super::Win) -> u8 {
    let (mx, my) = ui.mouse_pos();
    let min = (win.x + win.w - 52, win.y + 6, 20, 18);
    let max = (win.x + win.w - 76, win.y + 6, 20, 18);
    let close = (win.x + win.w - 28, win.y + 6, 20, 18);
    let mut bits = 0u8;
    if inside_rect(mx, my, min) {
        bits |= 1;
    }
    if inside_rect(mx, my, max) {
        bits |= 2;
    }
    if inside_rect(mx, my, close) {
        bits |= 4;
    }
    if win.kind == AppKind::Notes {
        let sr = notes_save_rect(win.x + 2, win.y + TITLE_H, win.w - 4);
        if inside_rect(mx, my, sr) {
            bits |= 8;
        }
    }
    bits
}

fn app_rev(ui: &Ui, kind: AppKind) -> u64 {
    match kind {
        AppKind::Terminal => ui.term.rev,
        AppKind::Files => ui.files.rev,
        AppKind::Notes => ui.notes.rev,
        AppKind::Calc => ui.calc.rev,
        AppKind::About => {
            let frames = crate::mem::frame_stats().free as u64;
            let fsv = match crate::fs::stats() {
                Some(st) => {
                    st.used_blocks as u64
                        | (st.total_blocks as u64) << 16
                        | (st.inode_count as u64) << 32
                }
                None => 0,
            };
            frames.wrapping_mul(0x100000001b3) ^ fsv
        }
    }
}

fn ensure_wallpaper(ui: &Ui, pal: &Palette) {
    let Some(fbi) = fb::info() else { return };
    let w = fbi.width as i32;
    let h = fbi.height as i32;
    let key = (theme_code(ui.theme) as u64)
        | ((accent_code(ui.accent) as u64) << 2)
        | ((w as u64) << 8)
        | ((h as u64) << 24);
    let c = cache();
    if c.wall_valid && c.wall_key == key {
        return;
    }
    let prev = fb::target();
    fb::set_target(crate::mem::WALLPAPER_START, fbi.width * 4);
    fb::clear_clip();
    fb::fill_screen(pal.paper);
    draw_wallpaper(w, h, pal);
    fb::clear_clip();
    match prev {
        Some((a, p)) => fb::set_target(a, p),
        None => fb::clear_target(),
    }
    c.wall_valid = true;
    c.wall_key = key;
}

fn ensure_window_caches(ui: &Ui, info: &'static BootInfo, pal: &Palette) {
    let c = cache();
    for idx in 0..5usize {
        let kind = APP_ORDER[idx];
        let Some(win) = ui.win(kind) else { continue };
        if !win.visible {
            c.wc[idx].valid = false;
            continue;
        }
        let focused = ui.focused == Some(kind);
        let hover = hover_bits(ui, win);
        let rev = app_rev(ui, kind);
        let theme = theme_code(ui.theme);
        let accent = accent_code(ui.accent);
        let old = c.wc[idx];
        if old.valid
            && old.rev == rev
            && old.w == win.w
            && old.h == win.h
            && old.focused == focused
            && old.theme == theme
            && old.accent == accent
            && old.hover == hover
        {
            continue;
        }
        let prev = fb::target();
        fb::set_target(surf_addr(idx), SURF_PITCH);
        fb::clear_clip();
        fb::set_clip(0, 0, win.w.max(1) as usize, win.h.max(1) as usize);
        draw_window_local(ui, win, pal, info, focused);
        fb::clear_clip();
        match prev {
            Some((a, p)) => fb::set_target(a, p),
            None => fb::clear_target(),
        }
        c.wc[idx] = WinCache {
            valid: true,
            rev,
            w: win.w,
            h: win.h,
            focused,
            theme,
            accent,
            hover,
        };
    }
}

fn compose_rect(
    ui: &Ui,
    info: &'static BootInfo,
    pal: &Palette,
    rect: (i32, i32, i32, i32),
) {
    let Some(fbi) = fb::info() else { return };
    let sw = fbi.width as i32;
    let sh = fbi.height as i32;
    let x0 = rect.0.max(0);
    let y0 = rect.1.max(0);
    let x1 = (rect.0 + rect.2).min(sw);
    let y1 = (rect.1 + rect.3).min(sh);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let w = (x1 - x0) as usize;
    let h = (y1 - y0) as usize;
    fb::clear_clip();
    fb::set_clip(x0 as usize, y0 as usize, w, h);
    // Обои из кэша.
    fb::blit_src(
        crate::mem::WALLPAPER_START,
        sw as usize * 4,
        x0 as usize,
        y0 as usize,
        w,
        h,
        x0,
        y0,
    );
    let rx0 = x0;
    let ry0 = y0;
    let rx1 = x1;
    let ry1 = y1;
    // Окна снизу вверх: тень + блит готовой поверхности (с учётом анимации
    // масштаба при открытии). Углы скругляются восстановлением фона.
    let clip = (rx0, ry0, rx1, ry1);
    for kind in ui.z.iter() {
        let Some(win) = ui.win(*kind) else { continue };
        if !win.visible || win.w <= 0 || win.h <= 0 {
            continue;
        }
        // Тень выступает на 7 px вправо/вниз.
        if win.x + win.w + 8 <= rx0
            || win.x >= rx1
            || win.y + win.h + 8 <= ry0
            || win.y >= ry1
        {
            continue;
        }
        let idx = win_index(*kind);
        let scale = ui.open_scale(*kind, ui.tick);
        draw_win_surface(idx, win, scale, ui.focused == Some(*kind), pal, clip);
    }
    // Закрывающееся окно: лёгкое уменьшение поверх остальных окон.
    for i in 0..5usize {
        let kind = APP_ORDER[i];
        if !ui.is_closing(kind) {
            continue;
        }
        let Some(win) = ui.win(kind) else { continue };
        if win.w <= 0 || win.h <= 0 {
            continue;
        }
        if win.x + win.w + 8 <= rx0
            || win.x >= rx1
            || win.y + win.h + 8 <= ry0
            || win.y >= ry1
        {
            continue;
        }
        let scale = ui.open_scale(kind, ui.tick);
        draw_win_surface(i, win, scale, false, pal, clip);
    }
    if ry0 < TOP_H {
        draw_topbar(ui, sw, pal);
    }
    let panel = dock_panel(sw, sh);
    if rx1 > panel.0 - 2 && rx0 < panel.0 + panel.2 + 8 && ry1 > panel.1 - 2 && ry0 < panel.1 + panel.3 + 8 {
        draw_dock(ui, sw, sh, pal);
    }
    if ui.launcher {
        let lp = launcher_panel(sw, sh);
        if rx1 > lp.0 - 2 && rx0 < lp.0 + lp.2 + 10 && ry1 > lp.1 - 2 && ry0 < lp.1 + lp.3 + 10 {
            draw_launcher(ui, sw, sh, pal);
        }
    }
    fb::clear_clip();
    let _ = info;
}

/// Полный кадр: кэши, композиция всей сцены и курсор.
pub fn render(ui: &Ui, info: &'static BootInfo) {
    let Some(fbi) = fb::info() else { return };
    let pal = palette(ui.theme, ui.accent);
    ensure_wallpaper(ui, &pal);
    ensure_window_caches(ui, info, &pal);
    fb::clear_clip();
    compose_rect(ui, info, &pal, (0, 0, fbi.width as i32, fbi.height as i32));
    if ui.oobe.is_some() {
        fb::clear_clip();
        draw_oobe(ui, &pal);
    }
    draw_cursor();
}

/// Перерисовать только прямоугольную область сцены (без курсора):
/// композитор копирует в неё обои и готовые поверхности окон.
pub fn render_rect(ui: &Ui, info: &'static BootInfo, rect: (i32, i32, i32, i32)) {
    let pal = palette(ui.theme, ui.accent);
    ensure_wallpaper(ui, &pal);
    ensure_window_caches(ui, info, &pal);
    compose_rect(ui, info, &pal, rect);
}

/// Наложить курсор мыши поверх уже перерисованных областей.
pub fn draw_cursor_overlay() {
    fb::clear_clip();
    draw_cursor();
}

fn draw_window_local(
    ui: &Ui,
    win: &super::Win,
    pal: &Palette,
    info: &'static BootInfo,
    focused: bool,
) {
    // Рисуем окно в его собственную поверхность, начало координат — (0, 0).
    // Углы скругляются уже при композиции (маска + восстановление фона).
    let (x, y, w, h) = (0i32, 0i32, win.w, win.h);
    let ox = win.x;
    let oy = win.y;
    fill(x, y, w, h, pal.surface);

    let tb_bg = if focused { pal.accent } else { pal.paper };
    let tb_fg = if focused { pal.on_accent } else { pal.ink };
    fill(x, y, w, TITLE_H, tb_bg);
    fill(x, y + TITLE_H - 1, w, 1, pal.line);
    let title_chars = ((w - 120) / 8).max(1) as usize;
    text_clip(x + 14, y + 7, title_chars, win.kind.title(), tb_fg, Some(tb_bg), 1);

    let btn_border = |hov: bool| if hov { pal.white } else { pal.ink };

    let min = (x + w - 52, y + 6, 20, 18);
    let min_hov = hovered(ui, ox, oy, min.0, min.1, min.2, min.3);
    fill_round_rect(min.0, min.1, min.2, min.3, 5, pal.yellow);
    stroke_round_rect(min.0, min.1, min.2, min.3, 5, if min_hov { 2 } else { 1 }, btn_border(min_hov));
    text_center(min.0 + 10, min.1 + 1, "_", pal.ink, None, 1);

    let max = (x + w - 76, y + 6, 20, 18);
    let max_hov = hovered(ui, ox, oy, max.0, max.1, max.2, max.3);
    let max_bg = if focused { pal.paper } else { pal.accent };
    fill_round_rect(max.0, max.1, max.2, max.3, 5, max_bg);
    stroke_round_rect(max.0, max.1, max.2, max.3, 5, if max_hov { 2 } else { 1 }, btn_border(max_hov));
    let mc = if focused { pal.ink } else { pal.on_accent };
    let sq = if win.maximized { pal.yellow } else { mc };
    stroke(max.0 + 5, max.1 + 4, 10, 10, 1, sq);
    if win.maximized {
        fill(max.0 + 3, max.1 + 3, 4, 4, sq);
        fill(max.0 + 13, max.1 + 11, 4, 4, sq);
    }

    let close = (x + w - 28, y + 6, 20, 18);
    let close_hov = hovered(ui, ox, oy, close.0, close.1, close.2, close.3);
    fill_round_rect(close.0, close.1, close.2, close.3, 5, pal.pink);
    stroke_round_rect(close.0, close.1, close.2, close.3, 5, if close_hov { 2 } else { 1 }, btn_border(close_hov));
    text_center(close.0 + 10, close.1 + 1, "x", pal.white, None, 1);

    // Уголок изменения размера: три диагональных точки в правом нижнем углу.
    if !win.maximized {
        let gc = if focused { pal.accent } else { pal.muted };
        for i in 0..3i32 {
            for j in 0..=i {
                fill(x + w - 6 - i * 4, y + h - 6 - j * 4, 2, 2, gc);
            }
        }
    }

    let cx = x + 2;
    let cy = y + TITLE_H;
    let cw = w - 4;
    let ch = h - TITLE_H - 2;
    match win.kind {
        AppKind::Terminal => draw_terminal(ui, cx, cy, cw, ch, pal, focused),
        AppKind::Files => draw_files(ui, cx, cy, cw, ch, pal),
        AppKind::Notes => draw_notes(ui, cx, cy, cw, ch, pal, focused, ox, oy),
        AppKind::Calc => draw_calc(ui, cx, cy, cw, ch, pal),
        AppKind::About => draw_about(ui, cx, cy, cw, ch, pal, info),
    }
    // Закруглённая рамка поверх содержимого.
    stroke_round_rect(
        x,
        y,
        w,
        h,
        WIN_RADIUS,
        2,
        if focused { pal.accent } else { pal.line },
    );
}

fn draw_terminal(ui: &Ui, cx: i32, cy: i32, cw: i32, ch: i32, pal: &Palette, focused: bool) {
    let bg = 0x12151C;
    let fg = 0xE8ECE2;
    let track = 0x232A38;
    fill(cx, cy, cw, ch, bg);
    let pad = 8;
    let line_h = 16;
    let input_y = cy + ch - pad - line_h;
    let rows = ((input_y - (cy + pad)) / line_h).max(1) as usize;
    let max_chars = ((cw - pad * 2 - 6) / 8).max(1) as usize;
    let lines = &ui.term.lines;
    let sb_x = cx + cw - 12;
    if crate::ui::user_shell_running() {
        let rows_above = rows.saturating_sub(1).max(1);
        let end = lines.len().saturating_sub(ui.term.scroll);
        let start = end.saturating_sub(rows_above);
        for (i, line) in lines[start..end].iter().enumerate() {
            let y = cy + pad + i as i32 * line_h;
            text_clip(cx + pad, y, max_chars, line, fg, Some(bg), 1);
        }
        let off = lines.len().saturating_sub(rows_above).saturating_sub(ui.term.scroll);
        draw_scrollbar(sb_x, cy + pad, rows_above as i32 * line_h, lines.len(), rows_above, off, pal, track);
        let partial = String::from_utf8_lossy(&ui.term.tty_partial);
        text_clip(cx + pad, input_y, max_chars, &partial, fg, Some(bg), 1);
        if focused {
            let n = partial.chars().count().min(max_chars);
            let cur_x = cx + pad + (n as i32) * 8;
            if cur_x + 8 <= cx + cw - pad {
                fill(cur_x, input_y, 8, 16, pal.accent);
            }
        }
        return;
    }
    let end = lines.len().saturating_sub(ui.term.scroll);
    let start = end.saturating_sub(rows);
    for (i, line) in lines[start..end].iter().enumerate() {
        let y = cy + pad + i as i32 * line_h;
        text_clip(cx + pad, y, max_chars, line, fg, Some(bg), 1);
    }
    let off = lines.len().saturating_sub(rows).saturating_sub(ui.term.scroll);
    draw_scrollbar(sb_x, cy + pad, rows as i32 * line_h, lines.len(), rows, off, pal, track);
    // Строка ввода с курсором и горизонтальной прокруткой.
    let prompt = "aster> ";
    text(cx + pad, input_y, prompt, pal.yellow, Some(bg), 1);
    let in_x = cx + pad + fb::text_width(prompt, 1) as i32;
    let in_max = max_chars.saturating_sub(prompt.len()).max(1);
    let input = &ui.term.input;
    let cur_byte = ui.term.cursor.min(input.len());
    let cur_byte = if input.is_char_boundary(cur_byte) {
        cur_byte
    } else {
        input.len()
    };
    let cursor_col = input[..cur_byte].chars().count();
    let start_col = if cursor_col >= in_max { cursor_col + 1 - in_max } else { 0 };
    if start_col == 0 {
        text_clip(in_x, input_y, in_max, input, fg, Some(bg), 1);
    } else {
        let shown: String = input.chars().skip(start_col).collect();
        text_clip(in_x, input_y, in_max, &shown, fg, Some(bg), 1);
    }
    if focused {
        let col = cursor_col.saturating_sub(start_col);
        let cur_x = in_x + (col as i32) * 8;
        if cur_x + 8 <= cx + cw - pad {
            fill(cur_x, input_y, 8, 16, pal.accent);
            if let Some(ch) = input[cur_byte..].chars().next() {
                if ch != '\n' {
                    let mut b = [0u8; 4];
                    let s = ch.encode_utf8(&mut b);
                    text(cur_x, input_y, s, pal.on_accent, Some(pal.accent), 1);
                }
            }
        }
    }
}

fn draw_files(ui: &Ui, cx: i32, cy: i32, cw: i32, ch: i32, pal: &Palette) {
    fill(cx, cy, cw, ch, pal.surface);
    let max_chars = ((cw - 26) / 8).max(1) as usize;
    text_clip(cx + 10, cy + 8, max_chars, &format!("AsterFS: {}", ui.files.path), pal.ink, Some(pal.surface), 1);
    match &ui.files.error {
        Some(e) => {
            text_clip(cx + 10, cy + 24, max_chars, e, pal.pink, Some(pal.surface), 1);
        }
        None => {
            let n = ui.files.rows.len();
            let word = if n % 10 == 1 && n % 100 != 11 {
                "объект"
            } else if (2..=4).contains(&(n % 10)) && !(12..=14).contains(&(n % 100)) {
                "объекта"
            } else {
                "объектов"
            };
            let hint = format!("{} {} · стрелки - выбор · Enter - открыть", n, word);
            text_clip(cx + 10, cy + 24, max_chars, &hint, pal.muted, Some(pal.surface), 1);
            let visible = ((ch - FILE_ROWS_TOP - 4) / FILE_ROW_H).max(0) as usize;
            if visible == 0 || ui.files.rows.is_empty() {
                return;
            }
            let scroll = ui.files.effective_scroll(visible);
            let selected = ui.files.selected.min(ui.files.rows.len() - 1);
            for vi in 0..visible {
                let ri = scroll + vi;
                if ri >= ui.files.rows.len() {
                    break;
                }
                let row = &ui.files.rows[ri];
                let y = cy + FILE_ROWS_TOP + vi as i32 * FILE_ROW_H;
                let sel = ri == selected;
                let (row_bg, fg) = if sel {
                    (pal.accent, pal.on_accent)
                } else if row.is_dir {
                    (pal.surface, pal.accent)
                } else {
                    (pal.surface, pal.ink)
                };
                if sel {
                    fill(cx + 6, y - 1, cw - 12, FILE_ROW_H - 2, pal.accent);
                }
                let line = if row.is_dir {
                    format!("[d]          {}", row.name)
                } else {
                    format!("    {:>6}  {}", row.size, row.name)
                };
                text_clip(cx + 10, y, max_chars, &line, fg, Some(row_bg), 1);
            }
            draw_scrollbar(
                cx + cw - 10,
                cy + FILE_ROWS_TOP,
                visible as i32 * FILE_ROW_H - 4,
                ui.files.rows.len(),
                visible,
                scroll,
                pal,
                pal.line,
            );
        }
    }
}

fn draw_notes(ui: &Ui, cx: i32, cy: i32, cw: i32, ch: i32, pal: &Palette, focused: bool, ox: i32, oy: i32) {
    fill(cx, cy, cw, ch, pal.surface);
    let path_chars = ((cw - 130) / 8).max(1) as usize;
    text_clip(cx + 10, cy + 10, path_chars, &ui.notes.path, pal.ink, Some(pal.surface), 1);
    let sr = notes_save_rect(cx, cy, cw);
    let sr_hov = hovered(ui, ox, oy, sr.0, sr.1, sr.2, sr.3);
    fill(sr.0 + 2, sr.1 + 2, sr.2, sr.3, pal.ink);
    fill_round_rect(sr.0, sr.1, sr.2, sr.3, 6, pal.accent);
    stroke_round_rect(sr.0, sr.1, sr.2, sr.3, 6, 2, if sr_hov { pal.yellow } else { pal.accent });
    text_center(sr.0 + sr.2 / 2, sr.1 + 4, "Сохранить", pal.on_accent, None, 1);

    let status_y = cy + 38;
    text_clip(cx + 10, status_y, ((cw - 20) / 8) as usize, &ui.notes.status, pal.muted, Some(pal.surface), 1);
    fill(cx + 8, status_y + 20, cw - 16, 2, pal.ink);

    let area_x = cx + 8;
    let area_y = cy + 66;
    let line_h = 16;
    let cols = (((cw - 24) / 8).max(1)) as usize;
    let visible = ((ch - 6 - 66) / line_h).max(1) as usize;
    let rows = notes_visual_rows(&ui.notes.text, cols);
    let (cur_row, cur_col) = notes_cursor_row_col(&rows, &ui.notes.text, ui.notes.cursor);
    let mut scroll = ui.notes.scroll.min(rows.len().saturating_sub(visible));
    if cur_row < scroll {
        scroll = cur_row;
    }
    if cur_row >= scroll + visible {
        scroll = cur_row + 1 - visible;
    }
    let end = (scroll + visible).min(rows.len());
    for ri in scroll..end {
        let (st, en) = rows[ri];
        let y = area_y + (ri - scroll) as i32 * line_h;
        text_clip(area_x, y, cols, &ui.notes.text[st..en], pal.ink, Some(pal.surface), 1);
    }
    if focused && cur_row >= scroll && cur_row < scroll + visible && cur_col < cols {
        let cur_x = area_x + cur_col as i32 * 8;
        let cur_y = area_y + (cur_row - scroll) as i32 * line_h;
        fill(cur_x, cur_y, 8, 16, pal.accent);
        if ui.notes.cursor < ui.notes.text.len() {
            if let Some(ch) = ui.notes.text[ui.notes.cursor..].chars().next() {
                if ch != '\n' {
                    let mut b = [0u8; 4];
                    let s = ch.encode_utf8(&mut b);
                    text(cur_x, cur_y, s, pal.on_accent, Some(pal.accent), 1);
                }
            }
        }
    }
    if rows.len() > visible {
        draw_scrollbar(
            cx + cw - 12,
            area_y,
            visible as i32 * line_h,
            rows.len(),
            visible,
            scroll,
            pal,
            pal.line,
        );
    }
}

fn draw_calc(ui: &Ui, cx: i32, cy: i32, cw: i32, ch: i32, pal: &Palette) {
    fill(cx, cy, cw, ch, pal.surface);
    let disp = (cx + 8, cy + 8, cw - 16, 76);
    fill(disp.0, disp.1, disp.2, disp.3, pal.paper);
    stroke(disp.0, disp.1, disp.2, disp.3, 2, pal.ink);
    let expr_chars = ((disp.2 - 16) / 8).max(1) as usize;
    text_clip(disp.0 + 8, disp.1 + 8, expr_chars, &ui.calc.expr, pal.muted, Some(pal.paper), 1);
    let res_chars = ((disp.2 - 16) / 16).max(1) as usize;
    let res_color = if ui.calc.error { pal.pink } else { pal.accent };
    text_clip(disp.0 + 8, disp.1 + 34, res_chars, &ui.calc.result, res_color, Some(pal.paper), 2);

    for row in 0..5usize {
        for col in 0..4usize {
            let label = CALC_BUTTONS[row][col];
            if label.is_empty() {
                continue;
            }
            let r = calc_button_rect(cx, cy, row, col);
            fill(r.0 + 2, r.1 + 2, r.2, r.3, pal.ink);
            let (bg, fg) = match label {
                "=" => (pal.accent, pal.on_accent),
                "C" => (pal.pink, 0xFFFFFF),
                "<" => (pal.yellow, pal.ink),
                _ => (pal.paper, pal.ink),
            };
            fill_round_rect(r.0, r.1, r.2, r.3, 6, bg);
            stroke_round_rect(r.0, r.1, r.2, r.3, 6, 2, pal.ink);
            text_center(r.0 + r.2 / 2, r.1 + 12, label, fg, None, 1);
        }
    }
}

fn draw_about(ui: &Ui, cx: i32, cy: i32, cw: i32, ch: i32, pal: &Palette, info: &'static BootInfo) {
    fill(cx, cy, cw, ch, pal.surface);
    text(cx + 16, cy + 10, "Aster OS 0.2", pal.ink, Some(pal.surface), 2);
    let mem_mb = info.total_memory_bytes / (1024 * 1024);
    let frames = crate::mem::frame_stats();
    let fsline = match crate::fs::stats() {
        Some(st) => format!(
            "AsterFS: занято {} из {} блоков, инодов {}",
            st.used_blocks, st.total_blocks, st.inode_count
        ),
        None => String::from("AsterFS: не смонтирована"),
    };
    let lines = [
        String::from("Оболочка: Aster Shell 0.2 - графический композитор"),
        String::from("Ядро: Aster Kernel 0.7 - этап 6 из 8"),
        String::from("Загрузчик: Aster Boot 0.2 - VBE 1024x768x32"),
        format!("Память: {} МБ, свободно кадров {}", mem_mb, frames.free),
        fsline,
        String::from("Планировщик: вытесняющий round-robin, ring 3"),
        format!("Таймер: {} Гц · квант планировщика 20 мс", crate::pit::HZ),
        String::from("Клавиатура: US/RU, Right Ctrl - переключение раскладки"),
    ];
    let max_chars = ((cw - 32) / 8).max(1) as usize;
    for (i, line) in lines.iter().enumerate() {
        text_clip(cx + 16, cy + 56 + i as i32 * 20, max_chars, line, pal.ink, Some(pal.surface), 1);
    }
    text(cx + 16, cy + ABOUT_THEME_Y - 24, "Оформление", pal.muted, Some(pal.surface), 1);
    let tr = about_theme_rect(cx, cy);
    fill_round_rect(tr.0, tr.1, tr.2, tr.3, 6, pal.paper);
    stroke_round_rect(tr.0, tr.1, tr.2, tr.3, 6, 2, pal.ink);
    let tlabel = ui.theme.about_title();
    text_center(tr.0 + tr.2 / 2, tr.1 + 5, tlabel, pal.ink, None, 1);

    text(cx + 16, cy + ABOUT_SWATCH_Y - 22, "Акцент", pal.muted, Some(pal.surface), 1);
    for i in 0..4 {
        let sr = about_swatch_rect(cx, cy, i);
        let col = match ACCENTS[i] {
            Accent::Blue => 0x3646E0,
            Accent::Pink => 0xE0366B,
            Accent::Orange => 0xE67A2A,
            Accent::Purple => 0x7C5CFF,
        };
        fill_round_rect(sr.0, sr.1, sr.2, sr.3, 8, col);
        stroke_round_rect(sr.0, sr.1, sr.2, sr.3, 8, 2, pal.ink);
        if ui.accent == ACCENTS[i] {
            stroke_round_rect(sr.0 - 4, sr.1 - 4, sr.2 + 8, sr.3 + 8, 10, 2, pal.ink);
        }
    }
}

fn draw_icon(kind: AppKind, x: i32, y: i32, pal: &Palette, on_accent: bool) {
    const DARK: u32 = 0x14171F;
    match kind {
        AppKind::Terminal => {
            fill(x, y, 20, 20, DARK);
            if on_accent {
                stroke(x - 1, y - 1, 22, 22, 2, pal.white);
            }
            text(x + 2, y + 2, ">_", pal.yellow, None, 1);
        }
        AppKind::Files => {
            fill(x, y, 9, 5, pal.yellow);
            fill(x, y + 4, 20, 14, pal.yellow);
            stroke(x, y, 20, 18, 1, DARK);
            fill(x + 3, y + 9, 12, 2, DARK);
        }
        AppKind::Notes => {
            fill(x, y, 20, 20, pal.paper);
            stroke(x, y, 20, 20, 2, if on_accent { pal.white } else { pal.ink });
            for i in 0..3 {
                fill(x + 4, y + 6 + i * 4, 12, 2, if on_accent { pal.white } else { pal.ink });
            }
        }
        AppKind::Calc => {
            fill(x, y, 20, 20, DARK);
            for r in 0..2 {
                for c in 0..2 {
                    let col = if r == 1 && c == 1 { pal.yellow } else { pal.white };
                    fill(x + 4 + c * 7, y + 4 + r * 7, 5, 5, col);
                }
            }
        }
        AppKind::About => {
            let bg = if on_accent { DARK } else { pal.accent };
            fb::fill_circle(x + 10, y + 10, 9, bg);
            text(x + 6, y + 2, "i", pal.white, None, 1);
        }
    }
}

fn draw_topbar(ui: &Ui, w: i32, pal: &Palette) {
    // Тонкая тёмная панель: марка, активное окно, CPU, раскладка и часы.
    let bg = match ui.theme {
        Theme::Dark => pal.surface,
        Theme::Light => pal.ink,
        Theme::Contrast => 0x000000,
    };
    let fg = match ui.theme {
        Theme::Light => pal.paper,
        _ => pal.ink,
    };
    fill(0, 0, w, TOP_H, bg);
    fill(0, TOP_H - 1, w, 1, pal.accent);
    text(12, 5, "*", pal.accent, Some(bg), 1);
    text(28, 5, "ASTER OS", fg, Some(bg), 1);
    let active = match ui.focused {
        Some(k) => k.title(),
        None => "рабочий стол",
    };
    let middle = format!("Aster Shell 0.2 · {}", active);
    text(140, 5, &middle, fg, Some(bg), 1);
    let secs = ui.tick / crate::pit::HZ;
    let clock = format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60);
    text_right(w - 12, 5, &clock, pal.yellow, Some(bg), 1);
    text_right(w - 92, 5, crate::keyboard::layout_name(), pal.yellow, Some(bg), 1);
    let cpu = format!("CPU {}%", ui.cpu_pct);
    let cpu_w = fb::text_width(&cpu, 1) as i32;
    let cpu_col = if ui.cpu_pct >= 80 { pal.pink } else { pal.muted };
    text_right(w - 124, 5, &cpu, cpu_col, Some(bg), 1);
    let bx = w - 124 - cpu_w - 18;
    for i in 0..4i32 {
        let on = ui.cpu_pct > (i as u32) * 25;
        let bh = 4 + i * 2;
        fill(bx + i * 4, 20 - bh, 3, bh, if on { cpu_col } else { pal.line });
    }
}

fn draw_dock(ui: &Ui, w: i32, h: i32, pal: &Palette) {
    let panel = dock_panel(w, h);
    fill_round_rect(panel.0 + 5, panel.1 + 5, panel.2, panel.3, 18, pal.accent);
    fill_round_rect(panel.0, panel.1, panel.2, panel.3, 18, pal.surface);
    stroke_round_rect(panel.0, panel.1, panel.2, panel.3, 18, 2, pal.line);
    for i in 0..6usize {
        let cell = dock_cell(panel, i);
        let hov = hovered(ui, 0, 0, cell.0, cell.1, cell.2, cell.3);
        if i == 5 {
            // Меню приложений
            if ui.launcher {
                fill_round_rect(cell.0 + 2, cell.1 + 2, cell.2 - 4, cell.3 - 4, 14, pal.accent);
            } else if hov {
                fill_round_rect(cell.0 + 2, cell.1 + 2, cell.2 - 4, cell.3 - 4, 14, pal.paper);
                stroke_round_rect(cell.0 + 2, cell.1 + 2, cell.2 - 4, cell.3 - 4, 14, 1, pal.accent);
            }
            let fg = if ui.launcher { pal.on_accent } else { pal.ink };
            for bar in 0..3 {
                fill(cell.0 + 26, cell.1 + 8 + bar * 5, 20, 3, fg);
            }
            text_center(cell.0 + 36, cell.1 + 30, "Меню", fg, None, 1);
            continue;
        }
        let kind = APP_ORDER[i];
        let focused = ui.focused == Some(kind);
        let visible = ui.win(kind).map(|w| w.visible).unwrap_or(false);
        if focused {
            fill_round_rect(cell.0 + 2, cell.1 + 2, cell.2 - 4, cell.3 - 4, 14, pal.accent);
        } else if hov {
            fill_round_rect(cell.0 + 2, cell.1 + 2, cell.2 - 4, cell.3 - 4, 14, pal.paper);
            stroke_round_rect(cell.0 + 2, cell.1 + 2, cell.2 - 4, cell.3 - 4, 14, 1, pal.accent);
        }
        let on_accent = focused;
        let label_fg = if focused { pal.on_accent } else { pal.ink };
        draw_icon(kind, cell.0 + 26, cell.1 + 5, pal, on_accent);
        text_center(cell.0 + 36, cell.1 + 30, kind.title(), label_fg, None, 1);
        if visible && !focused {
            fill_round_rect(cell.0 + 54, cell.1 + 6, 8, 8, 4, pal.accent);
        }
    }
}

fn draw_oobe_button(r: (i32, i32, i32, i32), label: &str, primary: bool, pal: &Palette, hov: bool) {
    if primary {
        fill_round_rect(r.0, r.1, r.2, r.3, 10, pal.accent);
        stroke_round_rect(r.0, r.1, r.2, r.3, 10, if hov { 2 } else { 1 }, if hov { pal.yellow } else { pal.accent });
        text_center(r.0 + r.2 / 2, r.1 + 12, label, pal.on_accent, None, 1);
    } else {
        fill_round_rect(r.0, r.1, r.2, r.3, 10, pal.paper);
        stroke_round_rect(r.0, r.1, r.2, r.3, 10, 2, if hov { pal.accent } else { pal.line });
        text_center(r.0 + r.2 / 2, r.1 + 12, label, pal.ink, None, 1);
    }
}

fn draw_oobe(ui: &Ui, pal: &Palette) {
    let Some(fbi) = fb::info() else { return };
    let (w, h) = (fbi.width as i32, fbi.height as i32);
    let Some(o) = ui.oobe else { return };
    fill(0, 0, w, h, pal.paper);
    draw_wallpaper(w, h, pal);
    let p = oobe_panel(w, h);
    let shadow = match ui.theme {
        Theme::Dark => 0x07080C,
        Theme::Light => pal.line,
        Theme::Contrast => 0x333333,
    };
    fill_round_rect(p.0 + 9, p.1 + 9, p.2, p.3, 20, shadow);
    fill_round_rect(p.0, p.1, p.2, p.3, 20, pal.surface);
    stroke_round_rect(p.0, p.1, p.2, p.3, 20, 2, pal.accent);
    text(p.0 + 34, p.1 + 26, "ASTER OS", pal.accent, Some(pal.surface), 1);
    let ind = format!("Шаг {} из 3", o.step + 1);
    text_right(p.0 + p.2 - 34, p.1 + 26, &ind, pal.muted, Some(pal.surface), 1);
    for i in 0..3usize {
        let on = i as u8 <= o.step;
        fill_round_rect(
            p.0 + p.2 / 2 - 42 + i as i32 * 30,
            p.1 + 48,
            24,
            4,
            2,
            if on { pal.accent } else { pal.line },
        );
    }
    match o.step {
        0 => {
            text_center(p.0 + p.2 / 2, p.1 + 112, "Добро пожаловать в Aster OS", pal.ink, Some(pal.surface), 2);
            text_center(p.0 + p.2 / 2, p.1 + 162, "вашу рабочую станцию", pal.accent, Some(pal.surface), 2);
            let lines = [
                "Своя операционная система: загрузчик, ядро, файловая система,",
                "графическая оболочка и пользовательская оболочка aster-sh.",
                "Через минуту вы увидите, как она работает с файлами и программами.",
            ];
            for (i, l) in lines.iter().enumerate() {
                text_center(p.0 + p.2 / 2, p.1 + 232 + i as i32 * 24, l, pal.ink, Some(pal.surface), 1);
            }
            let nr = oobe_next_rect(w, h);
            draw_oobe_button(nr, "Далее", true, pal, hovered(ui, 0, 0, nr.0, nr.1, nr.2, nr.3));
        }
        1 => {
            text_center(p.0 + p.2 / 2, p.1 + 74, "Выберите тему оформления", pal.ink, Some(pal.surface), 2);
            text_center(
                p.0 + p.2 / 2,
                p.1 + 110,
                "По умолчанию - Aster Dark. Позже тему можно сменить в Системе.",
                pal.muted,
                Some(pal.surface),
                1,
            );
            for i in 0..3usize {
                let th = OOBE_THEMES[i];
                let tpal = palette(th, ui.accent);
                let r = oobe_theme_rect(w, h, i);
                let sel = ui.theme == th;
                let hov = hovered(ui, 0, 0, r.0, r.1, r.2, r.3);
                fill_round_rect(r.0 + 3, r.1 + 3, r.2, r.3, 14, pal.line);
                fill_round_rect(r.0, r.1, r.2, r.3, 14, tpal.paper);
                let pr = (r.0 + 18, r.1 + 18, r.2 - 36, 100);
                fill_round_rect(pr.0 + 4, pr.1 + 4, pr.2, pr.3, 8, tpal.line);
                fill_round_rect(pr.0, pr.1, pr.2, pr.3, 8, tpal.surface);
                fill_round_top(pr.0, pr.1, pr.2, 18, 8, tpal.accent);
                fill(pr.0 + 8, pr.1 + 6, 36, 4, tpal.on_accent);
                fill(pr.0 + 10, pr.1 + 32, pr.2 - 64, 4, tpal.ink);
                fill(pr.0 + 10, pr.1 + 42, pr.2 - 84, 4, tpal.muted);
                fill_round_rect(pr.0 + 10, pr.1 + 62, 48, 18, 4, tpal.accent);
                stroke_round_rect(pr.0, pr.1, pr.2, pr.3, 8, 1, tpal.line);
                text_center(r.0 + r.2 / 2, r.1 + 132, th.title(), tpal.ink, Some(tpal.paper), 1);
                let sub = match th {
                    Theme::Light => "бумага и чернила",
                    Theme::Dark => "Aster Dark · #7C5CFF",
                    Theme::Contrast => "чёрный и жёлтый",
                };
                text_center(r.0 + r.2 / 2, r.1 + 154, sub, tpal.muted, Some(tpal.paper), 1);
                stroke_round_rect(
                    r.0,
                    r.1,
                    r.2,
                    r.3,
                    14,
                    if sel { 3 } else if hov { 2 } else { 1 },
                    if sel { pal.accent } else if hov { pal.yellow } else { pal.line },
                );
                if sel {
                    fill_round_rect(r.0 + r.2 - 32, r.1 + 10, 22, 18, 5, pal.accent);
                    text_center(r.0 + r.2 - 21, r.1 + 11, "v", pal.on_accent, None, 1);
                }
            }
            let br = oobe_back_rect(w, h);
            let nr = oobe_next_rect(w, h);
            draw_oobe_button(br, "Назад", false, pal, hovered(ui, 0, 0, br.0, br.1, br.2, br.3));
            draw_oobe_button(nr, "Далее", true, pal, hovered(ui, 0, 0, nr.0, nr.1, nr.2, nr.3));
        }
        _ => {
            text_center(p.0 + p.2 / 2, p.1 + 74, "С чего начнём?", pal.ink, Some(pal.surface), 2);
            text_center(
                p.0 + p.2 / 2,
                p.1 + 112,
                "Терминал и Файлы откроются вместе - так запускается демо Aster OS.",
                pal.muted,
                Some(pal.surface),
                1,
            );
            for i in 0..2usize {
                let r = oobe_choice_rect(w, h, i);
                let sel = o.choice == i as u8;
                let hov = hovered(ui, 0, 0, r.0, r.1, r.2, r.3);
                fill_round_rect(r.0, r.1, r.2, r.3, 14, pal.paper);
                stroke_round_rect(
                    r.0,
                    r.1,
                    r.2,
                    r.3,
                    14,
                    if sel { 3 } else if hov { 2 } else { 1 },
                    if sel { pal.accent } else if hov { pal.yellow } else { pal.line },
                );
                let kind = if i == 0 { AppKind::Terminal } else { AppKind::Files };
                draw_icon(kind, r.0 + 24, r.1 + 20, pal, false);
                text(r.0 + 58, r.1 + 18, kind.title(), pal.ink, Some(pal.paper), 2);
                let d1 = if i == 0 { "aster-sh и ls /docs" } else { "каталог /docs на диске" };
                let d2 = if i == 0 { "программы из ring 3" } else { "открытие в Заметках" };
                text(r.0 + 24, r.1 + 74, d1, pal.muted, Some(pal.paper), 1);
                text(r.0 + 24, r.1 + 96, d2, pal.muted, Some(pal.paper), 1);
            }
            let br = oobe_back_rect(w, h);
            let nr = oobe_next_rect(w, h);
            draw_oobe_button(br, "Назад", false, pal, hovered(ui, 0, 0, br.0, br.1, br.2, br.3));
            draw_oobe_button(nr, "Начать работу", true, pal, hovered(ui, 0, 0, nr.0, nr.1, nr.2, nr.3));
        }
    }
    let hint = match o.step {
        0 => "Enter или клик по кнопке - продолжить",
        1 => "Enter - далее · стрелки влево/вправо - выбор темы",
        _ => "Enter - начать работу · стрелки - выбрать приложение",
    };
    text_center(w / 2, p.1 + p.3 + 22, hint, pal.ink, None, 1);
}

fn draw_launcher(ui: &Ui, w: i32, h: i32, pal: &Palette) {
    let panel = launcher_panel(w, h);
    fill_round_rect(panel.0 + 6, panel.1 + 6, panel.2, panel.3, 16, pal.accent);
    fill_round_rect(panel.0, panel.1, panel.2, panel.3, 16, pal.surface);
    stroke_round_rect(panel.0, panel.1, panel.2, panel.3, 16, 2, pal.accent);
    let head_bg = if ui.theme == Theme::Light { pal.ink } else { pal.paper };
    let head_fg = if ui.theme == Theme::Light { pal.paper } else { pal.ink };
    fill_round_top(panel.0 + 2, panel.1 + 2, panel.2 - 4, 38, 14, head_bg);
    text(panel.0 + 20, panel.1 + 13, "Приложения", head_fg, Some(head_bg), 1);
    let dr = launcher_demo_rect(w, h);
    let dh = hovered(ui, 0, 0, dr.0, dr.1, dr.2, dr.3);
    fill_round_rect(dr.0, dr.1, dr.2, dr.3, 8, pal.accent);
    stroke_round_rect(dr.0, dr.1, dr.2, dr.3, 8, if dh { 2 } else { 1 }, if dh { pal.yellow } else { pal.accent });
    text_center(dr.0 + dr.2 / 2, dr.1 + 4, "Демо", pal.on_accent, None, 1);

    for i in 0..5usize {
        let r = launcher_card(w, h, i);
        let kind = APP_ORDER[i];
        let hov = hovered(ui, 0, 0, r.0, r.1, r.2, r.3);
        fill_round_rect(r.0 + 4, r.1 + 4, r.2, r.3, 12, if hov { pal.accent } else { pal.ink });
        fill_round_rect(r.0, r.1, r.2, r.3, 12, pal.paper);
        stroke_round_rect(r.0, r.1, r.2, r.3, 12, if hov { 3 } else { 2 }, if hov { pal.accent } else { pal.line });
        draw_icon(kind, r.0 + 44, r.1 + 18, pal, false);
        text_center(r.0 + r.2 / 2, r.1 + 52, kind.title(), pal.ink, Some(pal.paper), 1);
        // Описание переносится по словам (не шире 12 символов)
        let mut line = String::new();
        let mut ly = r.1 + 80;
        for word in kind.desc().split(' ') {
            let cand_len = if line.is_empty() { word.len() } else { line.len() + 1 + word.len() };
            if cand_len > 12 && !line.is_empty() {
                text_center(r.0 + r.2 / 2, ly, &line, pal.muted, Some(pal.paper), 1);
                ly += 18;
                line.clear();
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        if !line.is_empty() {
            text_center(r.0 + r.2 / 2, ly, &line, pal.muted, Some(pal.paper), 1);
        }
        text_center(r.0 + r.2 / 2, r.1 + r.3 - 24, "открыть", pal.accent, Some(pal.paper), 1);
    }
}
