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
}

pub fn palette(dark: bool, accent: Accent) -> Palette {
    let accent_rgb = match (dark, accent) {
        (false, Accent::Blue) => 0x3646E0,
        (false, Accent::Pink) => 0xE0366B,
        (false, Accent::Orange) => 0xE67A2A,
        (true, Accent::Blue) => 0x6F7FFF,
        (true, Accent::Pink) => 0xFF5C8A,
        (true, Accent::Orange) => 0xFF9A4D,
    };
    if dark {
        Palette {
            paper: 0x14171F,
            surface: 0x1C2230,
            ink: 0xE9EDE3,
            muted: 0x9AA3B2,
            line: 0x303A4D,
            accent: accent_rgb,
            pink: 0xFF5C8A,
            yellow: 0xFFD866,
            white: 0xFFFFFF,
        }
    } else {
        Palette {
            paper: 0xE8ECE2,
            surface: 0xFAFBF6,
            ink: 0x14171F,
            muted: 0x6B7068,
            line: 0xBFC6B7,
            accent: accent_rgb,
            pink: 0xE0366B,
            yellow: 0xF0C23C,
            white: 0xFFFFFF,
        }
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

#[derive(Clone, Copy)]
struct WinCache {
    valid: bool,
    rev: u64,
    w: i32,
    h: i32,
    focused: bool,
    dark: bool,
    accent: u8,
    hover: u8,
}

const EMPTY_WIN_CACHE: WinCache = WinCache {
    valid: false,
    rev: 0,
    w: 0,
    h: 0,
    focused: false,
    dark: false,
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
    let key = (ui.dark as u64)
        | ((accent_code(ui.accent) as u64) << 1)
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
        let dark = ui.dark;
        let accent = accent_code(ui.accent);
        let old = c.wc[idx];
        if old.valid
            && old.rev == rev
            && old.w == win.w
            && old.h == win.h
            && old.focused == focused
            && old.dark == dark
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
            dark,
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
    // Окна снизу вверх: тень + блит готовой поверхности.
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
        if ui.focused == Some(*kind) {
            fill(win.x + 7, win.y + 7, win.w, win.h, pal.accent);
        } else {
            fill(win.x + 5, win.y + 5, win.w, win.h, pal.ink);
        }
        let idx = win_index(*kind);
        fb::blit_src(
            surf_addr(idx),
            SURF_PITCH,
            0,
            0,
            win.w as usize,
            win.h as usize,
            win.x,
            win.y,
        );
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
    let pal = palette(ui.dark, ui.accent);
    ensure_wallpaper(ui, &pal);
    ensure_window_caches(ui, info, &pal);
    fb::clear_clip();
    compose_rect(ui, info, &pal, (0, 0, fbi.width as i32, fbi.height as i32));
    draw_cursor();
}

/// Перерисовать только прямоугольную область сцены (без курсора):
/// композитор копирует в неё обои и готовые поверхности окон.
pub fn render_rect(ui: &Ui, info: &'static BootInfo, rect: (i32, i32, i32, i32)) {
    let pal = palette(ui.dark, ui.accent);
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
    let (x, y, w, h) = (0i32, 0i32, win.w, win.h);
    let ox = win.x;
    let oy = win.y;
    fill(x, y, w, h, pal.surface);
    stroke(x, y, w, h, 2, pal.ink);

    let tb_bg = if focused { pal.ink } else { pal.surface };
    let tb_fg = if focused { pal.paper } else { pal.ink };
    fill(x + 2, y + 2, w - 4, TITLE_H - 2, tb_bg);
    fill(x + 2, y + TITLE_H - 2, w - 4, 2, if focused { pal.accent } else { pal.line });
    let title_chars = ((w - 120) / 8).max(1) as usize;
    text_clip(x + 12, y + 7, title_chars, win.kind.title(), tb_fg, Some(tb_bg), 1);

    let min = (x + w - 52, y + 6, 20, 18);
    let min_hov = hovered(ui, ox, oy, min.0, min.1, min.2, min.3);
    fill(min.0, min.1, min.2, min.3, pal.yellow);
    stroke(min.0, min.1, min.2, min.3, if min_hov { 2 } else { 1 }, if min_hov { pal.white } else { pal.ink });
    text_center(min.0 + 10, min.1 + 1, "_", pal.ink, None, 1);

    let max = (x + w - 76, y + 6, 20, 18);
    let max_hov = hovered(ui, ox, oy, max.0, max.1, max.2, max.3);
    fill(max.0, max.1, max.2, max.3, pal.accent);
    stroke(max.0, max.1, max.2, max.3, if max_hov { 2 } else { 1 }, if max_hov { pal.white } else { pal.ink });
    let sq = if win.maximized { pal.yellow } else { pal.white };
    stroke(max.0 + 5, max.1 + 4, 10, 10, 1, sq);
    if win.maximized {
        fill(max.0 + 3, max.1 + 3, 4, 4, sq);
        fill(max.0 + 13, max.1 + 11, 4, 4, sq);
    }

    let close = (x + w - 28, y + 6, 20, 18);
    let close_hov = hovered(ui, ox, oy, close.0, close.1, close.2, close.3);
    fill(close.0, close.1, close.2, close.3, pal.pink);
    stroke(close.0, close.1, close.2, close.3, if close_hov { 2 } else { 1 }, if close_hov { pal.white } else { pal.ink });
    text_center(close.0 + 10, close.1 + 1, "x", pal.white, None, 1);

    // Уголок изменения размера: три диагональных штриха в правом нижнем углу.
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
                    text(cur_x, input_y, s, pal.surface, Some(pal.accent), 1);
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
                    (pal.accent, pal.white)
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
    fill(sr.0, sr.1, sr.2, sr.3, pal.accent);
    stroke(sr.0, sr.1, sr.2, sr.3, 2, if sr_hov { pal.yellow } else { pal.ink });
    text_center(sr.0 + sr.2 / 2, sr.1 + 4, "Сохранить", pal.white, None, 1);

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
                    text(cur_x, cur_y, s, pal.surface, Some(pal.accent), 1);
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
                "=" => (pal.accent, pal.white),
                "C" => (pal.pink, pal.white),
                "<" => (pal.yellow, pal.ink),
                _ => (pal.paper, pal.ink),
            };
            fill(r.0, r.1, r.2, r.3, bg);
            stroke(r.0, r.1, r.2, r.3, 2, pal.ink);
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
    fill(tr.0, tr.1, tr.2, tr.3, pal.paper);
    stroke(tr.0, tr.1, tr.2, tr.3, 2, pal.ink);
    let tlabel = if ui.dark { "Тема: тёмная" } else { "Тема: светлая" };
    text_center(tr.0 + tr.2 / 2, tr.1 + 5, tlabel, pal.ink, None, 1);

    text(cx + 16, cy + ABOUT_SWATCH_Y - 22, "Акцент", pal.muted, Some(pal.surface), 1);
    for i in 0..3 {
        let sr = about_swatch_rect(cx, cy, i);
        let col = match ACCENTS[i] {
            Accent::Blue => 0x3646E0,
            Accent::Pink => 0xE0366B,
            Accent::Orange => 0xE67A2A,
        };
        fill(sr.0, sr.1, sr.2, sr.3, col);
        stroke(sr.0, sr.1, sr.2, sr.3, 2, pal.ink);
        if ui.accent == ACCENTS[i] {
            stroke(sr.0 - 4, sr.1 - 4, sr.2 + 8, sr.3 + 8, 2, pal.ink);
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
    // Тёмная панель в обеих темах: жёлтые часы и индикатор раскладки читаются.
    let bg = if ui.dark { pal.surface } else { pal.ink };
    let fg = if ui.dark { pal.ink } else { pal.paper };
    fill(0, 0, w, TOP_H, bg);
    fill(0, TOP_H - 2, w, 2, pal.yellow);
    text(12, 6, "*", pal.yellow, Some(bg), 1);
    text(28, 6, "ASTER OS", fg, Some(bg), 1);
    let active = match ui.focused {
        Some(k) => k.title(),
        None => "рабочий стол",
    };
    let middle = format!("Aster Shell 0.2 · {}", active);
    text(140, 6, &middle, fg, Some(bg), 1);
    let secs = ui.tick / crate::pit::HZ;
    let clock = format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60);
    text_right(w - 14, 6, &clock, pal.yellow, Some(bg), 1);
    text_right(w - 94, 6, crate::keyboard::layout_name(), pal.yellow, Some(bg), 1);
}

fn draw_dock(ui: &Ui, w: i32, h: i32, pal: &Palette) {
    let panel = dock_panel(w, h);
    fill(panel.0 + 5, panel.1 + 5, panel.2, panel.3, pal.accent);
    fill(panel.0, panel.1, panel.2, panel.3, pal.surface);
    stroke(panel.0, panel.1, panel.2, panel.3, 2, pal.ink);
    for i in 0..6usize {
        let cell = dock_cell(panel, i);
        let hov = hovered(ui, 0, 0, cell.0, cell.1, cell.2, cell.3);
        if i == 5 {
            // Меню приложений
            if ui.launcher {
                fill(cell.0 + 2, cell.1 + 2, cell.2 - 4, cell.3 - 4, pal.accent);
            } else if hov {
                fill(cell.0 + 2, cell.1 + 2, cell.2 - 4, cell.3 - 4, pal.paper);
                stroke(cell.0 + 2, cell.1 + 2, cell.2 - 4, cell.3 - 4, 1, pal.accent);
            }
            let fg = if ui.launcher { pal.white } else { pal.ink };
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
            fill(cell.0 + 2, cell.1 + 2, cell.2 - 4, cell.3 - 4, pal.accent);
        } else if hov {
            fill(cell.0 + 2, cell.1 + 2, cell.2 - 4, cell.3 - 4, pal.paper);
            stroke(cell.0 + 2, cell.1 + 2, cell.2 - 4, cell.3 - 4, 1, pal.accent);
        }
        let on_accent = focused;
        let label_fg = if focused { pal.white } else { pal.ink };
        draw_icon(kind, cell.0 + 26, cell.1 + 5, pal, on_accent);
        text_center(cell.0 + 36, cell.1 + 30, kind.title(), label_fg, None, 1);
        if visible && !focused {
            fill(cell.0 + 56, cell.1 + 6, 6, 6, pal.accent);
        }
    }
}

fn draw_launcher(ui: &Ui, w: i32, h: i32, pal: &Palette) {
    let panel = launcher_panel(w, h);
    fill(panel.0 + 8, panel.1 + 8, panel.2, panel.3, pal.ink);
    fill(panel.0, panel.1, panel.2, panel.3, pal.surface);
    stroke(panel.0, panel.1, panel.2, panel.3, 2, pal.ink);
    let head_bg = if ui.dark { pal.surface } else { pal.ink };
    let head_fg = if ui.dark { pal.ink } else { pal.paper };
    fill(panel.0 + 2, panel.1 + 2, panel.2 - 4, 40, head_bg);
    text(panel.0 + 20, panel.1 + 14, "Приложения", head_fg, Some(head_bg), 1);
    text_right(panel.0 + panel.2 - 20, panel.1 + 14, "клик - открыть · Esc - закрыть", pal.yellow, Some(head_bg), 1);

    for i in 0..5usize {
        let r = launcher_card(w, h, i);
        let kind = APP_ORDER[i];
        let hov = hovered(ui, 0, 0, r.0, r.1, r.2, r.3);
        fill(r.0 + 4, r.1 + 4, r.2, r.3, if hov { pal.accent } else { pal.ink });
        fill(r.0, r.1, r.2, r.3, pal.paper);
        stroke(r.0, r.1, r.2, r.3, if hov { 3 } else { 2 }, if hov { pal.accent } else { pal.ink });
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
