//! Графическая оболочка Aster Shell: рабочий стол, окна, док-панель,
//! меню приложений и приложения (терминал, файлы, заметки, счётчик, система).

pub mod apps;
mod render;

use crate::keyboard;
use crate::mouse;
use crate::pit;
use crate::sync::IrqLock;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use apps::*;
use aster_boot_info::BootInfo;
use aster_console::debugcon;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static OUTQ: IrqLock<Vec<String>> = IrqLock::new(Vec::new());

// Пользовательская оболочка aster-sh: id задачи, входные символы от окна
// терминала и выходной поток TTY.
static SHELL_TASK: AtomicU32 = AtomicU32::new(0);
static TTY_IN: IrqLock<Vec<u8>> = IrqLock::new(Vec::new());
static TTY_OUT: IrqLock<Vec<u8>> = IrqLock::new(Vec::new());
const TTY_IN_MAX: usize = 128;
const TTY_OUT_MAX: usize = 4096;

/// Привязать терминал оболочки к пользовательскому процессу aster-sh.
/// Выходной поток не очищаем: новая задача могла успеть вывести приветствие
/// и приглашение раньше, чем ядро дойдёт до привязки (при вытеснении).
pub fn attach_user_shell(id: u32) {
    TTY_IN.lock().clear();
    SHELL_TASK.store(id, Ordering::Release);
}

pub fn detach_user_shell() {
    SHELL_TASK.store(0, Ordering::Release);
    TTY_IN.lock().clear();
    TTY_OUT.lock().clear();
}

pub fn user_shell_running() -> bool {
    SHELL_TASK.load(Ordering::Acquire) != 0
}

pub fn user_shell_id() -> u32 {
    SHELL_TASK.load(Ordering::Acquire)
}

/// Вызов TTY_READ: забрать символ, введённый в окне терминала.
pub fn tty_pop_in() -> Option<u8> {
    let mut q = TTY_IN.lock();
    if q.is_empty() {
        None
    } else {
        Some(q.remove(0))
    }
}

fn tty_push_in(ch: u8) {
    let mut q = TTY_IN.lock();
    if q.len() < TTY_IN_MAX {
        q.push(ch);
    }
}

/// Вызов TTY_WRITE: добавить байты в выходной поток терминала.
pub fn tty_push_out(bytes: &[u8]) {
    let mut q = TTY_OUT.lock();
    if q.len() < TTY_OUT_MAX {
        let room = TTY_OUT_MAX - q.len();
        q.extend_from_slice(&bytes[..bytes.len().min(room)]);
    }
}

fn take_tty_out() -> Vec<u8> {
    let mut q = TTY_OUT.lock();
    q.drain(..).collect::<Vec<u8>>()
}

/// Активна ли графическая оболочка (тогда текстовая консоль ядра молчит).
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Строка вывода пользовательской задачи или ядра для терминала оболочки.
pub fn push_output(line: &str) {
    if !active() {
        return;
    }
    let mut q = OUTQ.lock();
    if q.len() < 200 {
        q.push(String::from(line));
    }
}

fn take_output() -> Vec<String> {
    let mut q = OUTQ.lock();
    q.drain(..).collect::<Vec<String>>()
}

#[derive(Clone, Copy)]
pub struct Win {
    pub kind: AppKind,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub visible: bool,
    pub maximized: bool,
    pub saved: (i32, i32, i32, i32),
}

#[derive(Clone, Copy)]
enum Drag {
    Move { kind: AppKind, off_x: i32, off_y: i32 },
    Resize { kind: AppKind },
}

impl Drag {
    fn kind(self) -> AppKind {
        match self {
            Drag::Move { kind, .. } | Drag::Resize { kind } => kind,
        }
    }
}

pub struct Ui {
    pub wins: Vec<Win>,
    pub z: Vec<AppKind>,
    pub focused: Option<AppKind>,
    pub launcher: bool,
    pub term: TerminalApp,
    pub files: FilesApp,
    pub notes: NotesApp,
    pub calc: CalcApp,
    pub dark: bool,
    pub accent: Accent,
    pub tick: u64,
    drag: Option<Drag>,
    last_mouse: (i32, i32),
    last_click_kind: Option<AppKind>,
    last_click_tick: u64,
}

fn kind_index(kind: AppKind) -> usize {
    match kind {
        AppKind::Terminal => 0,
        AppKind::Files => 1,
        AppKind::Notes => 2,
        AppKind::Calc => 3,
        AppKind::About => 4,
    }
}

fn inside(x: i32, y: i32, r: (i32, i32, i32, i32)) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

impl Ui {
    fn new() -> Self {
        let mut wins = Vec::new();
        for kind in APP_ORDER {
            let (x, y, w, h) = kind.default_rect();
            wins.push(Win {
                kind,
                x,
                y,
                w,
                h,
                visible: kind == AppKind::Terminal,
                maximized: false,
                saved: (x, y, w, h),
            });
        }
        // Терминал — сверху и в фокусе
        let z = vec![
            AppKind::Files,
            AppKind::Notes,
            AppKind::Calc,
            AppKind::About,
            AppKind::Terminal,
        ];
        Ui {
            wins,
            z,
            focused: Some(AppKind::Terminal),
            launcher: false,
            term: TerminalApp::new(),
            files: FilesApp::new(),
            notes: NotesApp::new(),
            calc: CalcApp::new(),
            dark: false,
            accent: Accent::Blue,
            tick: 0,
            drag: None,
            last_mouse: (-1, -1),
            last_click_kind: None,
            last_click_tick: 0,
        }
    }

    pub fn win(&self, kind: AppKind) -> Option<&Win> {
        self.wins.get(kind_index(kind))
    }

    fn win_mut(&mut self, kind: AppKind) -> Option<&mut Win> {
        self.wins.get_mut(kind_index(kind))
    }

    pub fn mouse_pos(&self) -> (i32, i32) {
        self.last_mouse
    }

    fn bring_front(&mut self, kind: AppKind) {
        self.z.retain(|k| *k != kind);
        self.z.push(kind);
        self.focused = Some(kind);
    }

    fn toggle_maximize(&mut self, kind: AppKind, force_restore: bool) {
        let (sw, sh) = (self.screen_w(), self.screen_h());
        let mut state = "max";
        if let Some(w) = self.win_mut(kind) {
            if w.maximized || force_restore {
                if w.maximized {
                    let (sx, sy, sw0, sh0) = w.saved;
                    w.x = sx.clamp(0, (sw - sw0).max(0));
                    w.y = sy.clamp(TOP_H, (sh - sh0 - 8).max(TOP_H));
                    w.w = sw0;
                    w.h = sh0;
                    w.maximized = false;
                }
                state = "restore";
            } else {
                w.saved = (w.x, w.y, w.w, w.h);
                w.x = 0;
                w.y = TOP_H;
                w.w = sw;
                w.h = (sh - TOP_H - 64).max(120);
                w.maximized = true;
            }
        }
        let mut d = String::new();
        let _ = writeln!(d, "K: ui maximize app={} state={}", kind.id_str(), state);
        debugcon(&d);
    }

    fn open_app(&mut self, kind: AppKind) {
        if let Some(w) = self.win_mut(kind) {
            w.visible = true;
        }
        self.bring_front(kind);
        if kind == AppKind::Files {
            self.files.refresh(true);
        }
        let mut d = String::new();
        let _ = writeln!(d, "K: ui open app={}", kind.id_str());
        debugcon(&d);
    }

    fn close_app(&mut self, kind: AppKind) {
        if let Some(w) = self.win_mut(kind) {
            w.visible = false;
        }
        if self.drag.map(|d| d.kind()) == Some(kind) {
            self.drag = None;
        }
        self.z.retain(|k| *k != kind);
        self.z.insert(0, kind);
        let next = self
            .z
            .iter()
            .rev()
            .find(|k| self.win(**k).map(|w| w.visible).unwrap_or(false))
            .copied();
        self.focused = next;
    }

    fn minimize_app(&mut self, kind: AppKind) {
        if let Some(w) = self.win_mut(kind) {
            w.visible = false;
        }
        if self.drag.map(|d| d.kind()) == Some(kind) {
            self.drag = None;
        }
        if self.focused == Some(kind) {
            let next = self
                .z
                .iter()
                .rev()
                .find(|k| **k != kind && self.win(**k).map(|w| w.visible).unwrap_or(false))
                .copied();
            self.focused = next;
        }
        let mut d = String::new();
        let _ = writeln!(d, "K: ui minimize app={}", kind.id_str());
        debugcon(&d);
    }

    fn hit_win(&self, x: i32, y: i32) -> Option<AppKind> {
        for kind in self.z.iter().rev() {
            if let Some(w) = self.win(*kind) {
                if w.visible && inside(x, y, (w.x, w.y, w.w, w.h)) {
                    return Some(*kind);
                }
            }
        }
        None
    }

    fn on_mouse(&mut self, ev: mouse::MouseEvent, info: &'static BootInfo) {
        let (x, y) = (ev.x, ev.y);
        if !ev.pressed {
            if let Some(d) = self.drag.take() {
                let kind = d.kind();
                if let Some(w) = self.win(kind) {
                    let mut log = String::new();
                    match d {
                        Drag::Move { .. } => {
                            let _ = writeln!(
                                log,
                                "K: ui drag app={} x={} y={}",
                                kind.id_str(),
                                w.x,
                                w.y
                            );
                        }
                        Drag::Resize { .. } => {
                            let _ = writeln!(
                                log,
                                "K: ui resize app={} w={} h={}",
                                kind.id_str(),
                                w.w,
                                w.h
                            );
                        }
                    }
                    debugcon(&log);
                }
            }
            return;
        }
        // Нажатие вне заголовка сбрасывает ожидание двойного клика.
        let prev_click = self.last_click_kind;
        let prev_click_tick = self.last_click_tick;
        self.last_click_kind = None;
        // 1. Меню приложений поверх всего
        if self.launcher {
            for (i, kind) in APP_ORDER.iter().enumerate() {
                let r = launcher_card(self.screen_w(), self.screen_h(), i);
                if inside(x, y, r) {
                    self.launcher = false;
                    self.open_app(*kind);
                    return;
                }
            }
            let p = launcher_panel(self.screen_w(), self.screen_h());
            if !inside(x, y, p) {
                self.launcher = false;
                debugcon("K: ui launcher close\n");
            }
            return;
        }
        // 2. Док-панель
        let panel = dock_panel(self.screen_w(), self.screen_h());
        if inside(x, y, panel) {
            for i in 0..6usize {
                let cell = dock_cell(panel, i);
                if inside(x, y, cell) {
                    if i == 5 {
                        self.launcher = true;
                        debugcon("K: ui launcher open\n");
                    } else {
                        let kind = APP_ORDER[i];
                        let active = self.focused == Some(kind)
                            && self.win(kind).map(|w| w.visible).unwrap_or(false);
                        if active {
                            self.minimize_app(kind);
                        } else {
                            self.open_app(kind);
                        }
                    }
                    return;
                }
            }
            return;
        }
        // 3. Верхняя панель: клик по марке открывает меню
        if y < TOP_H {
            if x < 130 {
                self.launcher = !self.launcher;
                debugcon("K: ui launcher toggle\n");
            }
            return;
        }
        // 4. Окна (сверху вниз по z-порядку)
        if let Some(kind) = self.hit_win(x, y) {
            let w = *self.win(kind).unwrap();
            let close = (w.x + w.w - 28, w.y + 6, 20, 18);
            let min = (w.x + w.w - 52, w.y + 6, 20, 18);
            let max = (w.x + w.w - 76, w.y + 6, 20, 18);
            if inside(x, y, close) {
                self.close_app(kind);
                return;
            }
            if inside(x, y, max) {
                self.toggle_maximize(kind, false);
                self.bring_front(kind);
                return;
            }
            if inside(x, y, min) {
                self.minimize_app(kind);
                return;
            }
            if y < w.y + TITLE_H {
                self.bring_front(kind);
                let now = pit::ticks();
                if prev_click == Some(kind)
                    && now.saturating_sub(prev_click_tick) <= pit::HZ / 2
                {
                    self.toggle_maximize(kind, false);
                    return;
                }
                self.last_click_kind = Some(kind);
                self.last_click_tick = now;
                if !w.maximized {
                    self.drag = Some(Drag::Move {
                        kind,
                        off_x: x - w.x,
                        off_y: y - w.y,
                    });
                }
                return;
            }
            self.bring_front(kind);
            // Уголок изменения размера в правом нижнем углу окна.
            if !w.maximized
                && inside(x, y, (w.x + w.w - 18, w.y + w.h - 18, 18, 18))
            {
                self.drag = Some(Drag::Resize { kind });
                return;
            }
            // Содержимое окна
            let cx = w.x + 2;
            let cy = w.y + TITLE_H;
            let cw = w.w - 4;
            match kind {
                AppKind::Terminal => {}
                AppKind::Files => {
                    if y >= cy + FILE_ROWS_TOP {
                        let visible = files_visible_rows(w.h);
                        let scroll = self.files.effective_scroll(visible);
                        let idx = ((y - (cy + FILE_ROWS_TOP)) / FILE_ROW_H) as usize;
                        if idx < visible {
                            let row = scroll + idx;
                            if let Some((path, text)) = self.files.activate_row(row) {
                                self.notes.open_file(path, text);
                                self.open_app(AppKind::Notes);
                            }
                        }
                    }
                }
                AppKind::Notes => {
                    if inside(x, y, notes_save_rect(cx, cy, cw)) {
                        self.notes.save();
                    } else if y >= cy + 66 {
                        let cols = notes_max_chars(w.w);
                        let vis = notes_visible_rows(w.h);
                        self.notes.click_at(x - (cx + 8), y - (cy + 66), cols, vis);
                    }
                }
                AppKind::Calc => {
                    for r in 0..5usize {
                        for c in 0..4usize {
                            let br = calc_button_rect(cx, cy, r, c);
                            if inside(x, y, br) {
                                self.calc.press(CALC_BUTTONS[r][c]);
                                return;
                            }
                        }
                    }
                }
                AppKind::About => {
                    if inside(x, y, about_theme_rect(cx, cy)) {
                        self.dark = !self.dark;
                        let mut d = String::new();
                        let _ = writeln!(d, "K: ui theme={}", if self.dark { "dark" } else { "light" });
                        debugcon(&d);
                    } else {
                        for i in 0..3usize {
                            if inside(x, y, about_swatch_rect(cx, cy, i)) {
                                self.accent = ACCENTS[i];
                                let mut d = String::new();
                                let _ = writeln!(d, "K: ui accent={}", self.accent.name());
                                debugcon(&d);
                            }
                        }
                    }
                }
            }
            let _ = info;
        }
    }

    fn on_key(&mut self, ch: u8, info: &'static BootInfo) {
        if self.launcher {
            if ch == keyboard::KEY_ESC {
                self.launcher = false;
                debugcon("K: ui launcher close\n");
            }
            return;
        }
        let Some(kind) = self.focused else { return };
        let visible = self.win(kind).map(|w| w.visible).unwrap_or(false);
        if !visible {
            return;
        }
        if kind == AppKind::Terminal && user_shell_running() {
            tty_push_in(ch);
            return;
        }
        match kind {
            AppKind::Terminal => self.term.on_key(ch, info),
            AppKind::Notes => {
                let (cols, vis) = match self.win(AppKind::Notes) {
                    Some(w) => (notes_max_chars(w.w), notes_visible_rows(w.h)),
                    None => (1, 1),
                };
                self.notes.on_key(ch, cols, vis);
            }
            AppKind::Files => {
                let vis = self
                    .win(AppKind::Files)
                    .map(|w| files_visible_rows(w.h))
                    .unwrap_or(1);
                if let Some((path, text)) = self.files.on_key(ch, vis) {
                    self.notes.open_file(path, text);
                    self.open_app(AppKind::Notes);
                }
            }
            AppKind::Calc => self.calc.on_key(ch),
            AppKind::About => {}
        }
    }

    fn update_drag(&mut self, pos: (i32, i32)) {
        let Some(d) = self.drag else { return };
        let (sw, sh) = (self.screen_w(), self.screen_h());
        match d {
            Drag::Move { kind, off_x, off_y } => {
                let mut moved = false;
                if let Some(w) = self.win_mut(kind) {
                    let max_x = (sw - w.w).max(0);
                    let max_y = (sh - w.h - 8).max(TOP_H);
                    let nx = (pos.0 - off_x).clamp(0, max_x);
                    let ny = (pos.1 - off_y).clamp(TOP_H, max_y);
                    if nx != w.x || ny != w.y {
                        moved = true;
                    }
                    w.x = nx;
                    w.y = ny;
                }
                if moved {
                    // Перетаскивание — не двойной клик.
                    self.last_click_kind = None;
                }
            }
            Drag::Resize { kind } => {
                let (min_w, min_h) = kind.min_size();
                if let Some(w) = self.win_mut(kind) {
                    if w.maximized {
                        return;
                    }
                    let max_w = (sw - w.x).max(min_w);
                    let max_h = (sh - w.y - 4).max(min_h);
                    w.w = (pos.0 - w.x + 2).clamp(min_w, max_w);
                    w.h = (pos.1 - w.y + 2).clamp(min_h, max_h);
                }
            }
        }
    }

    fn screen_w(&self) -> i32 {
        aster_console::fb::info().map(|i| i.width as i32).unwrap_or(1024)
    }

    fn screen_h(&self) -> i32 {
        aster_console::fb::info().map(|i| i.height as i32).unwrap_or(768)
    }

    /// Области, где наведение курсора меняет отрисовку (док, карточки меню,
    /// кнопки окна). Нужны для частичной перерисовки при движении мыши.
    fn hover_rects(&self, old: (i32, i32), new: (i32, i32)) -> Vec<(i32, i32, i32, i32)> {
        let mut out = Vec::new();
        let (sw, sh) = (self.screen_w(), self.screen_h());
        let panel = dock_panel(sw, sh);
        if inside(old.0, old.1, panel) || inside(new.0, new.1, panel) {
            out.push((panel.0 - 8, panel.1 - 8, panel.2 + 16, panel.3 + 12));
        }
        if self.launcher {
            for i in 0..5usize {
                let c = launcher_card(sw, sh, i);
                if inside(old.0, old.1, c) || inside(new.0, new.1, c) {
                    out.push((c.0 - 6, c.1 - 6, c.2 + 16, c.3 + 16));
                }
            }
        }
        for kind in &self.z {
            if let Some(w) = self.win(*kind) {
                if !w.visible {
                    continue;
                }
                if w.kind == AppKind::Notes {
                    let sr = notes_save_rect(w.x + 2, w.y + TITLE_H, w.w - 4);
                    if inside(old.0, old.1, sr) || inside(new.0, new.1, sr) {
                        out.push((sr.0 - 2, sr.1 - 2, sr.2 + 6, sr.3 + 6));
                    }
                }
                let min = (w.x + w.w - 52, w.y + 6, 20, 18);
                let max = (w.x + w.w - 76, w.y + 6, 20, 18);
                let close = (w.x + w.w - 28, w.y + 6, 20, 18);
                if inside(old.0, old.1, min)
                    || inside(new.0, new.1, min)
                    || inside(old.0, old.1, max)
                    || inside(new.0, new.1, max)
                    || inside(old.0, old.1, close)
                    || inside(new.0, new.1, close)
                {
                    out.push((w.x, w.y, w.w, TITLE_H + 2));
                }
            }
        }
        out
    }

    /// Прямоугольник окна с рамкой и тенью — область, которую занимает окно.
    fn win_dirty_rect(&self, kind: AppKind) -> Option<(i32, i32, i32, i32)> {
        let w = self.win(kind)?;
        if !w.visible {
            return None;
        }
        let (sw, sh) = (self.screen_w(), self.screen_h());
        let x0 = (w.x - 2).max(0);
        let y0 = (w.y - 2).max(0);
        let x1 = (w.x + w.w + 8).min(sw);
        let y1 = (w.y + w.h + 8).min(sh);
        if x1 > x0 && y1 > y0 {
            Some((x0, y0, x1 - x0, y1 - y0))
        } else {
            None
        }
    }
}

fn cursor_rect(pos: (i32, i32)) -> (i32, i32, i32, i32) {
    (pos.0, pos.1, 12, 19)
}

fn add_rect(rects: &mut Vec<(i32, i32, i32, i32)>, r: (i32, i32, i32, i32)) {
    if r.2 > 0 && r.3 > 0 {
        rects.push(r);
    }
}

#[derive(PartialEq, Eq)]
struct UiHashes {
    global: u64,
    term: u64,
    files: u64,
    notes: u64,
    calc: u64,
}

fn h_mix(h: &mut u64, v: u64) {
    *h ^= v;
    *h = h.wrapping_mul(0x100000001b3);
}

fn h_str(h: &mut u64, s: &str) {
    h_mix(h, s.len() as u64);
    for b in s.bytes() {
        h_mix(h, b as u64);
    }
}

fn h_opt_str(h: &mut u64, s: &Option<String>) {
    match s {
        Some(v) => {
            h_mix(h, 1);
            h_str(h, v);
        }
        None => h_mix(h, 0),
    }
}

/// Отпечатки видимого состояния оболочки: по ним клик мышью решает,
/// что именно перерисовать — всё окно приложения, а не весь экран.
fn hash_ui(ui: &Ui) -> UiHashes {
    let mut g = 0xcbf29ce484222325u64;
    match ui.focused {
        Some(k) => h_mix(&mut g, (kind_index(k) + 1) as u64),
        None => h_mix(&mut g, 0),
    }
    h_mix(&mut g, ui.launcher as u64);
    h_mix(&mut g, ui.dark as u64);
    h_str(&mut g, ui.accent.name());
    for k in &ui.z {
        h_mix(&mut g, (kind_index(*k) + 10) as u64);
    }
    for w in &ui.wins {
        h_mix(&mut g, (kind_index(w.kind) + 20) as u64);
        h_mix(&mut g, w.x as u32 as u64);
        h_mix(&mut g, w.y as u32 as u64);
        h_mix(&mut g, w.w as u32 as u64);
        h_mix(&mut g, w.h as u32 as u64);
        h_mix(&mut g, w.visible as u64);
        h_mix(&mut g, w.maximized as u64);
    }

    let mut th = 0xcbf29ce484222325u64;
    for b in ui.term.tty_partial.iter() {
        h_mix(&mut th, *b as u64);
    }
    h_str(&mut th, &ui.term.input);
    h_mix(&mut th, ui.term.cursor as u64);
    h_mix(&mut th, ui.term.lines.len() as u64);
    h_mix(&mut th, ui.term.scroll as u64);
    if let Some(last) = ui.term.lines.last() {
        h_str(&mut th, last);
    }

    let mut fh = 0xcbf29ce484222325u64;
    h_str(&mut fh, &ui.files.path);
    h_opt_str(&mut fh, &ui.files.error);
    h_mix(&mut fh, ui.files.selected as u64);
    h_mix(&mut fh, ui.files.scroll as u64);
    for r in &ui.files.rows {
        h_str(&mut fh, &r.name);
        h_mix(&mut fh, r.is_dir as u64);
        h_mix(&mut fh, r.size as u64);
    }

    let mut nh = 0xcbf29ce484222325u64;
    h_str(&mut nh, &ui.notes.path);
    h_str(&mut nh, &ui.notes.status);
    h_str(&mut nh, &ui.notes.text);
    h_mix(&mut nh, ui.notes.cursor as u64);
    h_mix(&mut nh, ui.notes.scroll as u64);

    let mut ch = 0xcbf29ce484222325u64;
    h_str(&mut ch, &ui.calc.expr);
    h_str(&mut ch, &ui.calc.result);
    h_mix(&mut ch, ui.calc.error as u64);

    UiHashes { global: g, term: th, files: fh, notes: nh, calc: ch }
}

/// Склеить близкие/пересекающиеся прямоугольники перед показом на экран:
/// при перетаскивании старая и новая области окна копируются одним куском.
fn merge_present_rects(rects: Vec<(i32, i32, i32, i32)>) -> Vec<(i32, i32, i32, i32)> {
    let mut out: Vec<(i32, i32, i32, i32)> = Vec::new();
    for mut r in rects {
        let mut i = 0;
        while i < out.len() {
            let o = out[i];
            let ux0 = o.0.min(r.0);
            let uy0 = o.1.min(r.1);
            let ux1 = (o.0 + o.2).max(r.0 + r.2);
            let uy1 = (o.1 + o.3).max(r.1 + r.3);
            let ua = (ux1 - ux0) as i64 * (uy1 - uy0) as i64;
            let oa = o.2 as i64 * o.3 as i64;
            let ra = r.2 as i64 * r.3 as i64;
            if ua <= (oa + ra) * 2 + 1024 {
                r = (ux0, uy0, ux1 - ux0, uy1 - uy0);
                out.swap_remove(i);
                i = 0;
            } else {
                i += 1;
            }
        }
        out.push(r);
    }
    out
}

/// Главный цикл графической оболочки. Вызывается из kmain после загрузки
/// драйверов, памяти, AsterFS и планировщика.
pub fn run(info: &'static BootInfo) -> ! {
    ACTIVE.store(true, Ordering::Release);
    let mut ui = Ui::new();
    debugcon("K: ui ready\n");
    let mut need_full = true;
    let mut rects: Vec<(i32, i32, i32, i32)> = Vec::new();
    let mut last_sec = 0u64;
    let mut tty_log: Vec<u8> = Vec::new();
    let mut cursor_drawn = (-1i32, -1i32);
    let mut drag_drawn: Option<(AppKind, (i32, i32, i32, i32))> = None;
    // Кадровый цикл ~60 Гц: события копятся и схлопываются, кадр рисуется
    // раз в 4 тика таймера (250 Гц / 4 = 62,5 Гц).
    let frame_ticks = (pit::HZ / 60).max(1);
    let mut next_frame = 0u64;

    // Задний буфер: вся отрисовка идёт в него, на экран попадает только
    // готовая копия изменившихся прямоугольников (без промежуточных кадров).
    let (sw, sh) = (ui.screen_w(), ui.screen_h());
    let mut backbuf = false;
    let mut back_pitch = sw as usize * 4;
    if let Some(fbi) = aster_console::fb::info() {
        let need = fbi.width * fbi.height * 4;
        if need > 0 && need <= crate::mem::BACKBUF_SIZE && fbi.pitch >= fbi.width * 4 {
            aster_console::fb::set_target(crate::mem::BACKBUF_START, fbi.width * 4);
            back_pitch = fbi.width * 4;
            backbuf = true;
        }
    }

    let shm_active = crate::shm::init();

    loop {
        // Поток TTY от aster-sh: в терминал и в debugcon (для тестов).
        // Дренируем до проверки завершения, чтобы не потерять последний вывод.
        let mut term_touch = false;
        let tty = take_tty_out();
        if !tty.is_empty() {
            for &b in &tty {
                if b == b'\n' {
                    debugcon("K: tty ");
                    let line = String::from_utf8_lossy(&tty_log);
                    debugcon(&line);
                    debugcon("\n");
                    tty_log.clear();
                } else if b == 0x08 {
                    tty_log.pop();
                } else if tty_log.len() < 240 {
                    tty_log.push(b);
                }
            }
            ui.term.tty_bytes(&tty);
            term_touch = true;
        }

        // Пользовательская оболочка завершилась — вернуть терминал ядру.
        let sid = user_shell_id();
        if sid != 0 && !crate::sched::task_alive(sid) {
            detach_user_shell();
            ui.term.push_line("[ядро] пользовательская оболочка aster-sh завершена");
            debugcon("K: ui shell detached\n");
            term_touch = true;
        }

        let pending = take_output();
        if !pending.is_empty() {
            for line in pending {
                ui.term.push_line(&line);
            }
            term_touch = true;
        }
        if term_touch {
            if let Some(r) = ui.win_dirty_rect(AppKind::Terminal) {
                add_rect(&mut rects, r);
            } else {
                need_full = true;
            }
        }

        // Кнопки мыши: по отпечаткам состояния понимаем, что изменилось.
        // Перетаскивание уже сфокусированного окна и клики по его заголовку
        // вообще не требуют перерисовки — драг рисуется частичными областями.
        let mut mouse_before: Option<UiHashes> = None;
        while let Some(ev) = mouse::pop_event() {
            if mouse_before.is_none() {
                mouse_before = Some(hash_ui(&ui));
            }
            ui.on_mouse(ev, info);
        }
        if let Some(before) = mouse_before {
            let after = hash_ui(&ui);
            if after.global != before.global {
                need_full = true;
            } else {
                let mut app_changed = false;
                if after.term != before.term {
                    if let Some(r) = ui.win_dirty_rect(AppKind::Terminal) {
                        add_rect(&mut rects, r);
                        app_changed = true;
                    } else {
                        need_full = true;
                    }
                }
                if after.files != before.files {
                    if let Some(r) = ui.win_dirty_rect(AppKind::Files) {
                        add_rect(&mut rects, r);
                        app_changed = true;
                    } else {
                        need_full = true;
                    }
                }
                if after.notes != before.notes {
                    if let Some(r) = ui.win_dirty_rect(AppKind::Notes) {
                        add_rect(&mut rects, r);
                        app_changed = true;
                    } else {
                        need_full = true;
                    }
                }
                if after.calc != before.calc {
                    if let Some(r) = ui.win_dirty_rect(AppKind::Calc) {
                        add_rect(&mut rects, r);
                        app_changed = true;
                    } else {
                        need_full = true;
                    }
                }
                if app_changed && cursor_drawn.0 >= 0 {
                    add_rect(&mut rects, cursor_rect(cursor_drawn));
                }
            }
        }

        // Движение мыши: только курсор (и окно, если его тащат).
        let pos = mouse::pos();
        if pos != ui.last_mouse {
            let drag_kind = ui.drag.map(|d| d.kind());
            let old_rect_before = drag_kind.and_then(|k| ui.win_dirty_rect(k));
            if drag_kind.is_none() {
                for r in ui.hover_rects(ui.last_mouse, pos) {
                    add_rect(&mut rects, r);
                }
            }
            ui.last_mouse = pos;
            if ui.drag.is_some() {
                ui.update_drag(pos);
            }
            if let Some(kind) = drag_kind {
                if let Some((dk, dr)) = drag_drawn {
                    if dk == kind {
                        add_rect(&mut rects, dr);
                    } else if let Some(r) = old_rect_before {
                        add_rect(&mut rects, r);
                    }
                } else if let Some(r) = old_rect_before {
                    add_rect(&mut rects, r);
                }
                if let Some(r) = ui.win_dirty_rect(kind) {
                    add_rect(&mut rects, r);
                }
            }
            if cursor_drawn.0 >= 0 {
                add_rect(&mut rects, cursor_rect(cursor_drawn));
            }
            add_rect(&mut rects, cursor_rect(pos));
        }

        // Клавиатура: перерисовываем изменившиеся окна (или весь экран,
        // если сменилось глобальное состояние вроде фокуса/меню/видимости).
        let mut keys_before: Option<UiHashes> = None;
        let launcher_before = ui.launcher;
        let layout_before = keyboard::layout();
        while let Some(ch) = keyboard::pop() {
            if keys_before.is_none() {
                keys_before = Some(hash_ui(&ui));
            }
            ui.on_key(ch, info);
        }
        if keyboard::layout() != layout_before {
            let sw = ui.screen_w();
            add_rect(&mut rects, (sw - 120, 0, 120, TOP_H));
        }
        if let Some(keys_before) = keys_before {
            let keys_after = hash_ui(&ui);
            if launcher_before || ui.launcher || keys_after.global != keys_before.global {
                need_full = true;
            } else {
                let mut changed = false;
                if keys_after.term != keys_before.term {
                    if let Some(r) = ui.win_dirty_rect(AppKind::Terminal) {
                        add_rect(&mut rects, r);
                        changed = true;
                    } else {
                        need_full = true;
                    }
                }
                if keys_after.files != keys_before.files {
                    if let Some(r) = ui.win_dirty_rect(AppKind::Files) {
                        add_rect(&mut rects, r);
                        changed = true;
                    } else {
                        need_full = true;
                    }
                }
                if keys_after.notes != keys_before.notes {
                    if let Some(r) = ui.win_dirty_rect(AppKind::Notes) {
                        add_rect(&mut rects, r);
                        changed = true;
                    } else {
                        need_full = true;
                    }
                }
                if keys_after.calc != keys_before.calc {
                    if let Some(r) = ui.win_dirty_rect(AppKind::Calc) {
                        add_rect(&mut rects, r);
                        changed = true;
                    } else {
                        need_full = true;
                    }
                }
                if !changed {
                    if let Some(kind) = ui.focused {
                        if let Some(r) = ui.win_dirty_rect(kind) {
                            add_rect(&mut rects, r);
                        } else {
                            need_full = true;
                        }
                    } else {
                        need_full = true;
                    }
                }
            }
            if cursor_drawn.0 >= 0 {
                add_rect(&mut rects, cursor_rect(cursor_drawn));
            }
        }

        // Часы и индикатор раскладки в правой части верхней панели.
        let t = pit::ticks();
        ui.tick = t;
        let sec = t / pit::HZ;
        if sec != last_sec {
            last_sec = sec;
            let sw = ui.screen_w();
            add_rect(&mut rects, (sw - 120, 0, 120, TOP_H));
            if cursor_drawn.0 >= 0 {
                add_rect(&mut rects, cursor_rect(cursor_drawn));
            }
        }

        let cur = mouse::pos();
        let due = cursor_drawn.0 < 0 || t >= next_frame;
        if due && (need_full || !rects.is_empty()) {
            next_frame = (t / frame_ticks + 1) * frame_ticks;
            let mut present_full = false;
            let mut present_list: Vec<(i32, i32, i32, i32)> = Vec::new();
            if need_full {
                rects.clear();
                render::render(&ui, info);
                need_full = false;
                cursor_drawn = cur;
                drag_drawn = ui
                    .drag
                    .and_then(|d| ui.win_dirty_rect(d.kind()).map(|r| (d.kind(), r)));
                present_full = true;
            } else {
                let drawn: Vec<(i32, i32, i32, i32)> = rects.drain(..).collect();
                let merged = merge_present_rects(drawn);
                for r in &merged {
                    render::render_rect(&ui, info, *r);
                }
                render::draw_cursor_overlay();
                cursor_drawn = cur;
                drag_drawn = ui
                    .drag
                    .and_then(|d| ui.win_dirty_rect(d.kind()).map(|r| (d.kind(), r)));
                present_list = merged;
            }
            if backbuf {
                if shm_active {
                    // Быстрый канал кадров для браузера (ivshmem): одна
                    // публикация seq на кадр вместо копирования в VRAM.
                    if present_full {
                        let one = [(0i32, 0i32, sw, sh)];
                        crate::shm::present(crate::mem::BACKBUF_START, back_pitch, &one);
                    } else {
                        crate::shm::present(crate::mem::BACKBUF_START, back_pitch, &present_list);
                    }
                } else if present_full {
                    aster_console::fb::present_rect(0, 0, sw as usize, sh as usize);
                } else {
                    for r in present_list {
                        aster_console::fb::present_rect(
                            r.0.max(0) as usize,
                            r.1.max(0) as usize,
                            r.2 as usize,
                            r.3 as usize,
                        );
                    }
                }
            }
        }
        unsafe { core::arch::asm!("hlt") };
    }
}
