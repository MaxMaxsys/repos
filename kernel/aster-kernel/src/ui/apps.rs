//! Состояние и логика приложений графической оболочки Aster Shell.

use crate::fs;
use crate::shell::{self, Out};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use aster_boot_info::BootInfo;
use aster_console::debugcon;
use aster_fs::Cred;
use core::fmt::Write as _;

pub const TITLE_H: i32 = 30;
pub const TOP_H: i32 = 26;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AppKind {
    Terminal,
    Files,
    Notes,
    Calc,
    About,
}

pub const APP_ORDER: [AppKind; 5] = [
    AppKind::Terminal,
    AppKind::Files,
    AppKind::Notes,
    AppKind::Calc,
    AppKind::About,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Theme {
    Light,
    Dark,
    Contrast,
}

impl Theme {
    pub fn name(self) -> &'static str {
        match self {
            Theme::Light => "light",
            Theme::Dark => "dark",
            Theme::Contrast => "contrast",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Theme::Light => "Светлая",
            Theme::Dark => "Тёмная",
            Theme::Contrast => "Контрастная",
        }
    }

    pub fn about_title(self) -> &'static str {
        match self {
            Theme::Light => "Тема: светлая",
            Theme::Dark => "Тема: тёмная",
            Theme::Contrast => "Тема: контрастная",
        }
    }

    pub fn from_name(s: &str) -> Option<Theme> {
        match s.trim() {
            "light" => Some(Theme::Light),
            "dark" => Some(Theme::Dark),
            "contrast" => Some(Theme::Contrast),
            _ => None,
        }
    }

    pub fn next(self) -> Theme {
        match self {
            Theme::Light => Theme::Dark,
            Theme::Dark => Theme::Contrast,
            Theme::Contrast => Theme::Light,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Accent {
    Blue,
    Pink,
    Orange,
    Purple,
}

impl Accent {
    pub fn name(self) -> &'static str {
        match self {
            Accent::Blue => "blue",
            Accent::Pink => "pink",
            Accent::Orange => "orange",
            Accent::Purple => "purple",
        }
    }
}

impl AppKind {
    pub fn title(self) -> &'static str {
        match self {
            AppKind::Terminal => "Терминал",
            AppKind::Files => "Файлы",
            AppKind::Notes => "Заметки",
            AppKind::Calc => "Счётчик",
            AppKind::About => "Система",
        }
    }

    pub fn id_str(self) -> &'static str {
        match self {
            AppKind::Terminal => "terminal",
            AppKind::Files => "files",
            AppKind::Notes => "notes",
            AppKind::Calc => "calc",
            AppKind::About => "about",
        }
    }

    pub fn desc(self) -> &'static str {
        match self {
            AppKind::Terminal => "команды и aster-sh",
            AppKind::Files => "файлы AsterFS",
            AppKind::Notes => "заметки и текст",
            AppKind::Calc => "выражения",
            AppKind::About => "о системе",
        }
    }

    pub fn default_rect(self) -> (i32, i32, i32, i32) {
        match self {
            AppKind::Terminal => (60, 70, 660, 420),
            AppKind::Files => (170, 130, 450, 360),
            AppKind::Notes => (430, 110, 500, 390),
            AppKind::Calc => (600, 150, 304, 400),
            AppKind::About => (230, 96, 560, 420),
        }
    }

    /// Минимальный размер окна при изменении размера за угол.
    pub fn min_size(self) -> (i32, i32) {
        match self {
            AppKind::Terminal => (360, 200),
            AppKind::Files => (300, 200),
            AppKind::Notes => (320, 220),
            AppKind::Calc => (304, 400),
            AppKind::About => (500, 390),
        }
    }
}

// ---------- Терминал ----------

struct TermCollector {
    lines: Vec<String>,
    cleared: bool,
}

impl Out for TermCollector {
    fn line(&mut self, line: &str) {
        self.lines.push(String::from(line));
    }
    fn clear(&mut self) {
        self.cleared = true;
    }
}

/// Постепенный декодер UTF-8 из потока байтов клавиатуры.
pub struct Utf8Input {
    buf: [u8; 4],
    len: usize,
    need: usize,
}

impl Utf8Input {
    pub const fn new() -> Self {
        Utf8Input { buf: [0; 4], len: 0, need: 0 }
    }

    pub fn feed(&mut self, b: u8) -> Option<char> {
        if self.len == 0 {
            if b < 0x80 {
                return Some(b as char);
            }
            self.need = if b & 0xE0 == 0xC0 {
                2
            } else if b & 0xF0 == 0xE0 {
                3
            } else if b & 0xF8 == 0xF0 {
                4
            } else {
                return None;
            };
            self.buf[0] = b;
            self.len = 1;
            return None;
        }
        if b & 0xC0 != 0x80 {
            self.len = 0;
            self.need = 0;
            return self.feed(b);
        }
        self.buf[self.len] = b;
        self.len += 1;
        if self.len == self.need {
            let ch = core::str::from_utf8(&self.buf[..self.need])
                .ok()
                .and_then(|s| s.chars().next());
            self.len = 0;
            self.need = 0;
            return ch;
        }
        None
    }
}

fn prev_boundary(s: &str, i: usize) -> usize {
    if i == 0 {
        return 0;
    }
    let mut j = i.min(s.len()) - 1;
    while j > 0 && !s.is_char_boundary(j) {
        j -= 1;
    }
    j
}

fn next_boundary(s: &str, i: usize) -> usize {
    if i >= s.len() {
        return s.len();
    }
    let mut j = i + 1;
    while j < s.len() && !s.is_char_boundary(j) {
        j += 1;
    }
    j.min(s.len())
}

pub struct TerminalApp {
    pub lines: Vec<String>,
    pub input: String,
    /// Позиция курсора в строке ввода (байтовый индекс на границе UTF-8).
    pub cursor: usize,
    /// Недоконченная строка потока TTY (пользовательская оболочка aster-sh).
    pub tty_partial: Vec<u8>,
    pub history: Vec<String>,
    hist_idx: Option<usize>,
    pub scroll: usize,
    pub rev: u64,
    utf8: Utf8Input,
}

impl TerminalApp {
    pub fn new() -> Self {
        let mut t = TerminalApp {
            lines: Vec::new(),
            input: String::new(),
            cursor: 0,
            tty_partial: Vec::new(),
            history: Vec::new(),
            hist_idx: None,
            scroll: 0,
            rev: 1,
            utf8: Utf8Input::new(),
        };
        t.push_line("Aster Shell 0.2 · терминал ядра Aster OS");
        t.push_line("Команда help покажет список команд. Right Ctrl - раскладка RU/EN.");
        t
    }

    pub fn push_line(&mut self, line: &str) {
        // Длинные строки переносим по 78 символов под ширину окна терминала.
        const WRAP: usize = 78;
        let chars: Vec<char> = line.chars().collect();
        if chars.len() <= WRAP {
            self.lines.push(String::from(line));
        } else {
            for chunk in chars.chunks(WRAP) {
                let mut s = String::new();
                for c in chunk {
                    s.push(*c);
                }
                self.lines.push(s);
            }
        }
        if self.lines.len() > 2000 {
            let drop = self.lines.len() - 2000;
            self.lines.drain(0..drop);
        }
        self.scroll = 0;
        self.rev = self.rev.wrapping_add(1);
    }

    /// Принять байты потока TTY от пользовательской оболочки: символы
    /// копятся в недоконченной строке, `\n` завершает строку, `0x08` стирает
    /// последний символ UTF-8, `0x0C` очищает экран.
    pub fn tty_bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.rev = self.rev.wrapping_add(1);
        for &b in bytes {
            match b {
                b'\n' => {
                    let line = String::from_utf8_lossy(&self.tty_partial).into_owned();
                    self.tty_partial.clear();
                    self.push_line(&line);
                }
                0x0C => {
                    self.lines.clear();
                    self.tty_partial.clear();
                    self.scroll = 0;
                }
                0x08 => {
                    while let Some(last) = self.tty_partial.pop() {
                        if last & 0xC0 != 0x80 {
                            break;
                        }
                    }
                }
                _ => {
                    self.tty_partial.push(b);
                    if self.tty_partial.len() > 512 {
                        let drop = self.tty_partial.len() - 256;
                        self.tty_partial.drain(0..drop);
                    }
                }
            }
        }
    }

    pub fn on_key(&mut self, ch: u8, info: &'static BootInfo) {
        use crate::keyboard::*;
        self.rev = self.rev.wrapping_add(1);
        match ch {
            b'\n' => {
                let cmd = self.input.trim();
                let cmd = String::from(cmd);
                if !cmd.is_empty() {
                    self.history.push(cmd.clone());
                    if self.history.len() > 50 {
                        self.history.remove(0);
                    }
                }
                self.hist_idx = None;
                self.input.clear();
                self.cursor = 0;
                self.scroll = 0;
                let mut col = TermCollector { lines: Vec::new(), cleared: false };
                shell::execute(&cmd, info, &mut col);
                if col.cleared {
                    self.lines.clear();
                }
                for l in col.lines {
                    self.push_line(&l);
                }
            }
            0x08 => {
                if self.cursor > 0 {
                    let p = prev_boundary(&self.input, self.cursor);
                    self.input.replace_range(p..self.cursor, "");
                    self.cursor = p;
                }
            }
            KEY_DELETE => {
                if self.cursor < self.input.len() {
                    let n = next_boundary(&self.input, self.cursor);
                    self.input.replace_range(self.cursor..n, "");
                }
            }
            KEY_ESC => {
                self.input.clear();
                self.cursor = 0;
                self.hist_idx = None;
            }
            KEY_UP => {
                if !self.history.is_empty() {
                    let idx = match self.hist_idx {
                        Some(i) => i.saturating_sub(1),
                        None => self.history.len() - 1,
                    };
                    self.hist_idx = Some(idx);
                    self.input = self.history[idx].clone();
                    self.cursor = self.input.len();
                }
            }
            KEY_DOWN => {
                if let Some(i) = self.hist_idx {
                    if i + 1 < self.history.len() {
                        self.hist_idx = Some(i + 1);
                        self.input = self.history[i + 1].clone();
                    } else {
                        self.hist_idx = None;
                        self.input.clear();
                    }
                    self.cursor = self.input.len();
                }
            }
            KEY_LEFT => {
                self.cursor = prev_boundary(&self.input, self.cursor);
            }
            KEY_RIGHT => {
                self.cursor = next_boundary(&self.input, self.cursor);
            }
            KEY_HOME => {
                self.cursor = 0;
            }
            KEY_END => {
                self.cursor = self.input.len();
            }
            KEY_PGUP => {
                let max = self.lines.len().saturating_sub(1);
                self.scroll = (self.scroll + 10).min(max);
            }
            KEY_PGDN => {
                self.scroll = self.scroll.saturating_sub(10);
            }
            KEY_CLEAR => {
                self.lines.clear();
                self.scroll = 0;
            }
            0x20..=0x7E => {
                if self.input.len() < 160 {
                    self.input.insert(self.cursor, ch as char);
                    self.cursor += 1;
                    self.scroll = 0;
                }
            }
            0x80..=0xFF => {
                if let Some(c) = self.utf8.feed(ch) {
                    if self.input.len() + c.len_utf8() <= 160 {
                        self.input.insert(self.cursor, c);
                        self.cursor += c.len_utf8();
                        self.scroll = 0;
                    }
                }
            }
            _ => {}
        }
    }
}

// ---------- Файлы ----------

pub const FILE_ROWS_TOP: i32 = 44;
pub const FILE_ROW_H: i32 = 20;

pub struct FileRow {
    pub name: String,
    pub is_dir: bool,
    pub size: u32,
}

pub struct FilesApp {
    pub path: String,
    pub rows: Vec<FileRow>,
    pub error: Option<String>,
    pub selected: usize,
    pub scroll: usize,
    pub rev: u64,
}

pub fn files_visible_rows(win_h: i32) -> usize {
    let ch = win_h - TITLE_H - 2;
    ((ch - FILE_ROWS_TOP - 4) / FILE_ROW_H).max(0) as usize
}

impl FilesApp {
    pub fn new() -> Self {
        let mut f = FilesApp {
            path: String::from("/"),
            rows: Vec::new(),
            error: None,
            selected: 0,
            scroll: 0,
            rev: 1,
        };
        f.refresh(false);
        f
    }

    pub fn effective_scroll(&self, visible: usize) -> usize {
        if visible == 0 || self.rows.is_empty() {
            return 0;
        }
        let maxs = self.rows.len().saturating_sub(visible);
        let mut sc = self.scroll.min(maxs);
        let sel = self.selected.min(self.rows.len() - 1);
        if sel < sc {
            sc = sel;
        }
        if sel >= sc + visible {
            sc = sel + 1 - visible;
        }
        sc
    }

    pub fn on_key(&mut self, ch: u8, visible: usize) -> Option<(String, String)> {
        use crate::keyboard::*;
        self.rev = self.rev.wrapping_add(1);
        if self.rows.is_empty() {
            if matches!(ch, KEY_LEFT | 0x08) && self.path != "/" {
                self.path = parent_path(&self.path);
                self.refresh(true);
            }
            return None;
        }
        let vis = visible.max(1);
        let last = self.rows.len() - 1;
        match ch {
            KEY_UP => {
                self.selected = self.selected.saturating_sub(1);
            }
            KEY_DOWN => {
                if self.selected < last {
                    self.selected += 1;
                }
            }
            KEY_PGUP => {
                self.selected = self.selected.saturating_sub(vis);
            }
            KEY_PGDN => {
                self.selected = (self.selected + vis).min(last);
            }
            KEY_HOME => {
                self.selected = 0;
            }
            KEY_END => {
                self.selected = last;
            }
            b'\n' => {
                return self.activate_row(self.selected);
            }
            KEY_LEFT | 0x08 => {
                if self.path != "/" {
                    self.path = parent_path(&self.path);
                    self.refresh(true);
                    return None;
                }
            }
            _ => return None,
        }
        self.scroll = self.effective_scroll(visible);
        None
    }

    pub fn refresh(&mut self, log: bool) {
        self.rows.clear();
        self.error = None;
        self.selected = 0;
        self.scroll = 0;
        self.rev = self.rev.wrapping_add(1);
        let path = self.path.clone();
        match fs::with(|fs| fs.read_dir(&path, Cred::ROOT)) {
            Some(Ok(entries)) => {
                if self.path != "/" {
                    self.rows.push(FileRow {
                        name: String::from(".."),
                        is_dir: true,
                        size: 0,
                    });
                }
                let mut dirs: Vec<FileRow> = Vec::new();
                let mut files: Vec<FileRow> = Vec::new();
                for e in entries {
                    let row = FileRow {
                        is_dir: e.kind == aster_fs::KIND_DIR,
                        name: e.name,
                        size: e.size,
                    };
                    if row.is_dir {
                        dirs.push(row);
                    } else {
                        files.push(row);
                    }
                }
                dirs.sort_by(|a, b| a.name.cmp(&b.name));
                files.sort_by(|a, b| a.name.cmp(&b.name));
                self.rows.append(&mut dirs);
                self.rows.append(&mut files);
                if log {
                    let mut d = String::new();
                    let _ = writeln!(d, "K: ui files path={} entries={}", self.path, self.rows.len());
                    debugcon(&d);
                }
            }
            Some(Err(e)) => {
                self.error = Some(String::from(e.message()));
                if log {
                    let mut d = String::new();
                    let _ = writeln!(d, "K: ui files error path={} err={}", self.path, e.message());
                    debugcon(&d);
                }
            }
            None => self.error = Some(String::from("AsterFS не смонтирована")),
        }
    }

    /// Нажатие на строку списка: каталог — перейти внутрь, файл —
    /// вернуть (путь, текст) для открытия в «Заметках».
    pub fn activate_row(&mut self, row: usize) -> Option<(String, String)> {
        if row >= self.rows.len() {
            return None;
        }
        self.selected = row;
        self.rev = self.rev.wrapping_add(1);
        let name = self.rows[row].name.clone();
        let is_dir = self.rows[row].is_dir;
        if is_dir {
            if name == ".." {
                self.path = parent_path(&self.path);
            } else {
                self.path = join_path(&self.path, &name);
            }
            self.refresh(true);
            None
        } else {
            let path = join_path(&self.path, &name);
            let (text, file_len) = match fs::with(|fs| fs.read_file(&path, Cred::ROOT)) {
                Some(Ok(bytes)) => {
                    let len = bytes.len();
                    let text = if len > 32768 {
                        String::from("(файл слишком велик для просмотра)")
                    } else if bytes.contains(&0) || core::str::from_utf8(&bytes).is_err() {
                        // Двоичный файл (например, AsterEXE): в «Заметках» его не показать.
                        alloc::format!(
                            "(двоичный файл, {} Б)\nпрограмма: запуск через sh -> run {}",
                            len,
                            path
                        )
                    } else {
                        String::from_utf8_lossy(&bytes).into_owned()
                    };
                    (text, len)
                }
                Some(Err(e)) => (alloc::format!("(ошибка чтения: {})", e.message()), 0),
                None => (String::from("(AsterFS не смонтирована)"), 0),
            };
            let mut d = String::new();
            let _ = writeln!(d, "K: ui files open file={} bytes={}", path, file_len);
            debugcon(&d);
            Some((path, text))
        }
    }
}

fn parent_path(path: &str) -> String {
    if path == "/" {
        return String::from("/");
    }
    match path.rfind('/') {
        Some(0) => String::from("/"),
        Some(i) => String::from(&path[..i]),
        None => String::from("/"),
    }
}

fn join_path(dir: &str, name: &str) -> String {
    if dir == "/" {
        alloc::format!("/{}", name)
    } else {
        alloc::format!("{}/{}", dir, name)
    }
}

// ---------- Заметки ----------

pub fn notes_save_rect(cx: i32, cy: i32, cw: i32) -> (i32, i32, i32, i32) {
    (cx + cw - 104, cy + 6, 96, 24)
}

pub fn notes_max_chars(win_w: i32) -> usize {
    let cw = win_w - 4;
    (((cw - 24) / 8).max(1)) as usize
}

pub fn notes_visible_rows(win_h: i32) -> usize {
    let ch = win_h - TITLE_H - 2;
    let area_top = 66;
    (((ch - 6 - area_top) / 16).max(1)) as usize
}

pub struct NotesApp {
    pub path: String,
    pub text: String,
    pub status: String,
    /// Позиция курсора в тексте (байтовый индекс на границе UTF-8).
    pub cursor: usize,
    /// Верхняя видимая строка (экранных, с переносом по символам).
    pub scroll: usize,
    pub rev: u64,
    utf8: Utf8Input,
}

/// Разбить текст на экранные строки шириной `cols` символов с переносом.
/// Возвращает диапазоны байтов (начало, конец без перевода строки).
pub fn notes_visual_rows(text: &str, cols: usize) -> Vec<(usize, usize)> {
    let cols = cols.max(1);
    let b = text.as_bytes();
    let mut rows: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    loop {
        let mut j = i;
        while j < b.len() && b[j] != b'\n' {
            j += 1;
        }
        let mut seg = i;
        let mut cnt = 0usize;
        let mut k = i;
        while k < j {
            let lead = b[k];
            let clen = if lead < 0x80 {
                1
            } else if lead & 0xE0 == 0xC0 {
                2
            } else if lead & 0xF0 == 0xE0 {
                3
            } else {
                4
            };
            k = (k + clen).min(j);
            cnt += 1;
            if cnt == cols {
                rows.push((seg, k));
                seg = k;
                cnt = 0;
            }
        }
        if seg < j || seg == i {
            rows.push((seg, j));
        }
        if j < b.len() {
            i = j + 1;
        } else {
            break;
        }
    }
    if rows.is_empty() {
        rows.push((0, 0));
    }
    rows
}

pub fn notes_cursor_row_col(
    rows: &[(usize, usize)],
    text: &str,
    cursor: usize,
) -> (usize, usize) {
    let mut best = (rows.len().saturating_sub(1), 0usize);
    for (ri, &(st, en)) in rows.iter().enumerate() {
        if cursor >= st && cursor <= en {
            let c = text[st..cursor.min(en)].chars().count();
            best = (ri, c);
        }
    }
    best
}

fn notes_row_byte(rows: &[(usize, usize)], text: &str, row: usize, col: usize) -> usize {
    if rows.is_empty() {
        return 0;
    }
    let (st, en) = rows[row.min(rows.len() - 1)];
    let mut pos = st;
    let mut c = 0usize;
    for ch in text[st..en].chars() {
        if c >= col {
            break;
        }
        pos += ch.len_utf8();
        c += 1;
    }
    pos
}

impl NotesApp {
    pub fn new() -> Self {
        let mut n = NotesApp {
            path: String::from("/notes.txt"),
            text: String::new(),
            status: String::from("новая заметка"),
            cursor: 0,
            scroll: 0,
            rev: 1,
            utf8: Utf8Input::new(),
        };
        if let Some(Ok(bytes)) = fs::with(|fs| fs.read_file("/notes.txt", Cred::ROOT)) {
            if bytes.len() <= 32768 {
                n.text = String::from_utf8_lossy(&bytes).into_owned();
                n.status = String::from("загружено из /notes.txt");
                n.cursor = n.text.len();
            }
        }
        n
    }

    pub fn open_file(&mut self, path: String, text: String) {
        self.path = path;
        self.text = text;
        self.status = String::from("открыт файл");
        self.cursor = self.text.len();
        self.scroll = 0;
        self.rev = self.rev.wrapping_add(1);
    }

    /// Поставить курсор по клику в текстовой области (координаты относительно
    /// её левого верхнего угла).
    pub fn click_at(&mut self, rel_x: i32, rel_y: i32, cols: usize, visible: usize) {
        if rel_y < 0 {
            return;
        }
        let cols = cols.max(1);
        let vis = visible.max(1);
        let rows = notes_visual_rows(&self.text, cols);
        let (cur_row, _) = notes_cursor_row_col(&rows, &self.text, self.cursor);
        let mut scroll = self.scroll.min(rows.len().saturating_sub(vis));
        if cur_row < scroll {
            scroll = cur_row;
        }
        if cur_row >= scroll + vis {
            scroll = cur_row + 1 - vis;
        }
        let row = scroll + (rel_y / 16) as usize;
        let col = (rel_x / 8).max(0) as usize;
        if row < rows.len() {
            self.cursor = notes_row_byte(&rows, &self.text, row, col);
        } else {
            self.cursor = self.text.len();
        }
        self.keep_cursor_visible(cols, vis);
        self.rev = self.rev.wrapping_add(1);
    }

    fn touch(&mut self) {
        if !self.status.starts_with("изменено") {
            self.status = String::from("изменено · не сохранено");
        }
    }

    fn insert_str(&mut self, s: &str) {
        if self.text.len() + s.len() <= 8192 {
            self.text.insert_str(self.cursor, s);
            self.cursor += s.len();
            self.touch();
        }
    }

    fn keep_cursor_visible(&mut self, cols: usize, visible: usize) {
        let rows = notes_visual_rows(&self.text, cols);
        let (row, _) = notes_cursor_row_col(&rows, &self.text, self.cursor);
        let vis = visible.max(1);
        if row < self.scroll {
            self.scroll = row;
        } else if row >= self.scroll + vis {
            self.scroll = row + 1 - vis;
        }
        let maxs = rows.len().saturating_sub(vis);
        if self.scroll > maxs {
            self.scroll = maxs;
        }
    }

    pub fn on_key(&mut self, ch: u8, cols: usize, visible: usize) {
        use crate::keyboard::*;
        self.rev = self.rev.wrapping_add(1);
        let cols = cols.max(1);
        match ch {
            b'\n' => {
                self.insert_str("\n");
            }
            0x08 => {
                if self.cursor > 0 {
                    let p = prev_boundary(&self.text, self.cursor);
                    self.text.replace_range(p..self.cursor, "");
                    self.cursor = p;
                    self.touch();
                }
            }
            KEY_DELETE => {
                if self.cursor < self.text.len() {
                    let n = next_boundary(&self.text, self.cursor);
                    self.text.replace_range(self.cursor..n, "");
                    self.touch();
                }
            }
            KEY_LEFT => {
                self.cursor = prev_boundary(&self.text, self.cursor);
            }
            KEY_RIGHT => {
                self.cursor = next_boundary(&self.text, self.cursor);
            }
            KEY_HOME => {
                let st = self.text[..self.cursor].rfind('\n').map(|p| p + 1).unwrap_or(0);
                self.cursor = st;
            }
            KEY_END => {
                let en = self.text[self.cursor..]
                    .find('\n')
                    .map(|p| self.cursor + p)
                    .unwrap_or(self.text.len());
                self.cursor = en;
            }
            KEY_UP | KEY_DOWN | KEY_PGUP | KEY_PGDN => {
                let rows = notes_visual_rows(&self.text, cols);
                let (row, col) = notes_cursor_row_col(&rows, &self.text, self.cursor);
                let vis = visible.max(1);
                let target = match ch {
                    KEY_UP => row.saturating_sub(1),
                    KEY_DOWN => (row + 1).min(rows.len() - 1),
                    KEY_PGUP => row.saturating_sub(vis),
                    _ => (row + vis).min(rows.len() - 1),
                };
                self.cursor = notes_row_byte(&rows, &self.text, target, col);
            }
            0x20..=0x7E => {
                let mut b = [0u8; 1];
                b[0] = ch;
                if let Ok(s) = core::str::from_utf8(&b) {
                    self.insert_str(s);
                }
            }
            0x80..=0xFF => {
                if let Some(c) = self.utf8.feed(ch) {
                    let mut b = [0u8; 4];
                    let s = c.encode_utf8(&mut b);
                    self.insert_str(s);
                }
            }
            _ => {}
        }
        self.keep_cursor_visible(cols, visible);
    }

    pub fn save(&mut self) {
        self.rev = self.rev.wrapping_add(1);
        if self.path.is_empty() {
            self.path = String::from("/notes.txt");
        }
        let data = self.text.as_bytes();
        match fs::with(|fs| fs.write_file(&self.path, data, Cred::ROOT)) {
            Some(Ok(())) => {
                self.status = alloc::format!("сохранено {} Б", data.len());
                let mut d = String::new();
                let _ = writeln!(d, "K: ui notes saved path={} bytes={}", self.path, data.len());
                debugcon(&d);
            }
            Some(Err(e)) => {
                self.status = alloc::format!("ошибка: {}", e.message());
                let mut d = String::new();
                let _ = writeln!(d, "K: ui notes error path={} err={}", self.path, e.message());
                debugcon(&d);
            }
            None => self.status = String::from("AsterFS не смонтирована"),
        }
    }
}

// ---------- Калькулятор ----------

pub const CALC_BTN_W: i32 = 66;
pub const CALC_BTN_H: i32 = 42;
pub const CALC_GAP: i32 = 6;
pub const CALC_TOP: i32 = 96;
pub const CALC_LEFT: i32 = 8;
pub const CALC_BUTTONS: [[&str; 4]; 5] = [
    ["7", "8", "9", "C"],
    ["4", "5", "6", "/"],
    ["1", "2", "3", "*"],
    ["0", "(", ")", "-"],
    ["=", "+", "<", ""],
];

pub fn calc_button_rect(cx: i32, cy: i32, row: usize, col: usize) -> (i32, i32, i32, i32) {
    (
        cx + CALC_LEFT + col as i32 * (CALC_BTN_W + CALC_GAP),
        cy + CALC_TOP + row as i32 * (CALC_BTN_H + CALC_GAP),
        CALC_BTN_W,
        CALC_BTN_H,
    )
}

pub struct CalcApp {
    pub expr: String,
    pub result: String,
    pub error: bool,
    pub rev: u64,
}

impl CalcApp {
    pub fn new() -> Self {
        CalcApp { expr: String::new(), result: String::from("0"), error: false, rev: 1 }
    }

    pub fn press(&mut self, label: &str) {
        self.rev = self.rev.wrapping_add(1);
        match label {
            "" => {}
            "C" => self.clear(),
            "=" => self.evaluate(),
            "<" => {
                self.expr.pop();
            }
            tok => self.push_token(tok),
        }
    }

    fn clear(&mut self) {
        self.expr.clear();
        self.result = String::from("0");
        self.error = false;
    }

    fn push_token(&mut self, tok: &str) {
        if self.expr.len() < 48 {
            self.expr.push_str(tok);
            self.error = false;
        }
    }

    pub fn on_key(&mut self, ch: u8) {
        self.rev = self.rev.wrapping_add(1);
        match ch {
            b'0'..=b'9' | b'+' | b'-' | b'*' | b'/' | b'(' | b')' => {
                self.push_token(&(ch as char).to_string());
            }
            b'\n' | b'=' => self.evaluate(),
            b'c' | b'C' => self.clear(),
            0x08 | crate::keyboard::KEY_DELETE => {
                self.expr.pop();
            }
            _ => {}
        }
    }

    pub fn evaluate(&mut self) {
        self.rev = self.rev.wrapping_add(1);
        let expr = self.expr.trim().to_string();
        if expr.is_empty() {
            return;
        }
        match eval_expr(&expr) {
            Ok(v) => {
                self.result = v.to_string();
                self.error = false;
                let mut d = String::new();
                let _ = writeln!(d, "K: ui calc expr={} result={}", expr, v);
                debugcon(&d);
            }
            Err(e) => {
                self.result = String::from(e);
                self.error = true;
                let mut d = String::new();
                let _ = writeln!(d, "K: ui calc expr={} error={}", expr, e);
                debugcon(&d);
            }
        }
    }
}

struct CalcParser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> CalcParser<'a> {
    fn skip(&mut self) {
        while self.i < self.b.len() && self.b[self.i] == b' ' {
            self.i += 1;
        }
    }

    fn expr(&mut self) -> Result<i64, &'static str> {
        let mut v = self.term()?;
        loop {
            self.skip();
            if self.i >= self.b.len() {
                break;
            }
            match self.b[self.i] {
                b'+' => {
                    self.i += 1;
                    let r = self.term()?;
                    v = v.checked_add(r).ok_or("переполнение")?;
                }
                b'-' => {
                    self.i += 1;
                    let r = self.term()?;
                    v = v.checked_sub(r).ok_or("переполнение")?;
                }
                _ => break,
            }
        }
        Ok(v)
    }

    fn term(&mut self) -> Result<i64, &'static str> {
        let mut v = self.unary()?;
        loop {
            self.skip();
            if self.i >= self.b.len() {
                break;
            }
            match self.b[self.i] {
                b'*' => {
                    self.i += 1;
                    let r = self.unary()?;
                    v = v.checked_mul(r).ok_or("переполнение")?;
                }
                b'/' => {
                    self.i += 1;
                    let r = self.unary()?;
                    if r == 0 {
                        return Err("деление на 0");
                    }
                    v = v.checked_div(r).ok_or("переполнение")?;
                }
                _ => break,
            }
        }
        Ok(v)
    }

    fn unary(&mut self) -> Result<i64, &'static str> {
        self.skip();
        if self.i < self.b.len() && self.b[self.i] == b'-' {
            self.i += 1;
            return self.unary()?.checked_neg().ok_or("переполнение");
        }
        if self.i < self.b.len() && self.b[self.i] == b'+' {
            self.i += 1;
            return self.unary();
        }
        self.factor()
    }

    fn factor(&mut self) -> Result<i64, &'static str> {
        self.skip();
        if self.i >= self.b.len() {
            return Err("неполное выражение");
        }
        if self.b[self.i] == b'(' {
            self.i += 1;
            let v = self.expr()?;
            self.skip();
            if self.i >= self.b.len() || self.b[self.i] != b')' {
                return Err("нет закрывающей скобки");
            }
            self.i += 1;
            return Ok(v);
        }
        if !self.b[self.i].is_ascii_digit() {
            return Err("ошибка в выражении");
        }
        let start = self.i;
        let mut v: i64 = 0;
        while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
            let d = (self.b[self.i] - b'0') as i64;
            v = v.checked_mul(10).ok_or("переполнение")?;
            v = v.checked_add(d).ok_or("переполнение")?;
            self.i += 1;
        }
        if self.i == start {
            return Err("ошибка в выражении");
        }
        Ok(v)
    }
}

pub fn eval_expr(s: &str) -> Result<i64, &'static str> {
    let mut p = CalcParser { b: s.as_bytes(), i: 0 };
    let v = p.expr()?;
    p.skip();
    if p.i != p.b.len() {
        return Err("ошибка в выражении");
    }
    Ok(v)
}

// ---------- Геометрия панели, док-панели, меню приложений, «О системе» ----------

pub const DOCK_W: i32 = 456;
pub const DOCK_H: i32 = 56;

pub fn dock_panel(w: i32, h: i32) -> (i32, i32, i32, i32) {
    (w / 2 - DOCK_W / 2, h - DOCK_H - 4, DOCK_W, DOCK_H)
}

pub fn dock_cell(panel: (i32, i32, i32, i32), i: usize) -> (i32, i32, i32, i32) {
    (panel.0 + 12 + i as i32 * 72, panel.1 + 2, 72, 52)
}

pub fn launcher_panel(w: i32, h: i32) -> (i32, i32, i32, i32) {
    let pw = 620;
    let ph = 300;
    ((w - pw) / 2, (h - ph) / 2 - 20, pw, ph)
}

pub fn launcher_card(w: i32, h: i32, i: usize) -> (i32, i32, i32, i32) {
    let (px, py, _, _) = launcher_panel(w, h);
    (px + 20 + i as i32 * (108 + 10), py + 56, 108, 210)
}

pub const ABOUT_THEME_Y: i32 = 264;
pub const ABOUT_SWATCH_Y: i32 = 326;

pub fn about_theme_rect(cx: i32, cy: i32) -> (i32, i32, i32, i32) {
    (cx + 16, cy + ABOUT_THEME_Y, 200, 26)
}

pub fn about_swatch_rect(cx: i32, cy: i32, i: usize) -> (i32, i32, i32, i32) {
    (cx + 16 + i as i32 * 44, cy + ABOUT_SWATCH_Y, 32, 32)
}

pub const ACCENTS: [Accent; 4] = [Accent::Blue, Accent::Pink, Accent::Orange, Accent::Purple];

// ---------- Мастер первого запуска (OOBE) и кнопка «Демо» ----------

pub const OOBE_THEMES: [Theme; 3] = [Theme::Light, Theme::Dark, Theme::Contrast];

pub fn oobe_panel(w: i32, h: i32) -> (i32, i32, i32, i32) {
    let pw = 720.min(w - 80).max(520);
    let ph = 460.min(h - 80).max(360);
    ((w - pw) / 2, (h - ph) / 2, pw, ph)
}

pub fn oobe_back_rect(w: i32, h: i32) -> (i32, i32, i32, i32) {
    let p = oobe_panel(w, h);
    (p.0 + 40, p.1 + p.3 - 62, 120, 40)
}

pub fn oobe_next_rect(w: i32, h: i32) -> (i32, i32, i32, i32) {
    let p = oobe_panel(w, h);
    (p.0 + p.2 - 216, p.1 + p.3 - 62, 176, 40)
}

pub fn oobe_theme_rect(w: i32, h: i32, i: usize) -> (i32, i32, i32, i32) {
    let p = oobe_panel(w, h);
    let cw = 196;
    let gap = 20;
    let total = 3 * cw + 2 * gap;
    let x0 = p.0 + (p.2 - total) / 2;
    (x0 + i as i32 * (cw + gap), p.1 + 144, cw, 190)
}

pub fn oobe_choice_rect(w: i32, h: i32, i: usize) -> (i32, i32, i32, i32) {
    let p = oobe_panel(w, h);
    let cw = 250;
    let gap = 24;
    let total = 2 * cw + gap;
    let x0 = p.0 + (p.2 - total) / 2;
    (x0 + i as i32 * (cw + gap), p.1 + 150, cw, 136)
}

pub fn launcher_demo_rect(w: i32, h: i32) -> (i32, i32, i32, i32) {
    let p = launcher_panel(w, h);
    (p.0 + p.2 - 128, p.1 + 8, 108, 24)
}
