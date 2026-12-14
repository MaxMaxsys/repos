//! aster-sh — пользовательская командная оболочка Aster OS (ring 3).
//!
//! Работает с AsterFS, запускает программы и читает/пишет терминал только
//! через системные вызовы `int 0x80`:
//!   FS_READ, FS_WRITE, FS_LIST, FS_MKDIR, FS_UNLINK, SPAWN, TTY_READ, TTY_WRITE,
//!   TICKS, GETPID, YIELD, EXIT.

#![no_std]
#![no_main]

use aster_boot_info::syscall as nr;
use core::arch::{asm, naked_asm};

pub const KEY_UP: u8 = 0x11;
pub const KEY_DOWN: u8 = 0x12;
pub const KEY_TAB: u8 = b'\t';
pub const KEY_CLEAR: u8 = 0x0C;

const CMD_NAMES: [&[u8]; 17] = [
    b"help", b"ls", b"cat", b"write", b"mkdir", b"rm", b"run", b"echo", b"pid", b"ticks",
    b"uptime", b"pwd", b"cd", b"clear", b"history", b"exit", b"q",
];

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(103)
}

#[inline(always)]
fn sc(num: u64, a: u64, b: u64, c: u64) -> u64 {
    let ret: u64;
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") num => ret,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            options(nostack),
        );
    }
    ret
}

fn exit(code: u64) -> ! {
    sc(nr::EXIT, code, 0, 0);
    loop {
        unsafe { asm!("hlt") };
    }
}

fn tty_write(chunk: &[u8]) {
    let mut off = 0usize;
    while off < chunk.len() {
        let n = (chunk.len() - off).min(240);
        sc(nr::TTY_WRITE, chunk[off..].as_ptr() as u64, n as u64, 0);
        off += n;
    }
}

fn put(s: &str) {
    tty_write(s.as_bytes());
}

fn put_bytes(b: &[u8]) {
    tty_write(b);
}

fn put_num(v: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    let mut v = v;
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    tty_write(&buf[i..]);
}

fn err_text(code: i64) -> &'static str {
    match code {
        nr::ERR_PERM => "доступ запрещён",
        nr::ERR_NOENT => "не найдено",
        nr::ERR_IO => "ошибка ввода-вывода",
        nr::ERR_NOMEM => "нет памяти",
        nr::ERR_INVAL => "неверный аргумент",
        nr::ERR_NOSPC => "нет места",
        _ => "ошибка",
    }
}

fn print_err(op: &str, path: &[u8], code: i64) {
    put(op);
    put(": ");
    put_bytes(path);
    put(": ");
    put(err_text(code));
    put("\n");
}

fn trim(mut s: &[u8]) -> &[u8] {
    while let Some((&b, rest)) = s.split_first() {
        if b == b' ' || b == b'\t' {
            s = rest;
        } else {
            break;
        }
    }
    while let Some((&b, rest)) = s.split_last() {
        if b == b' ' || b == b'\t' {
            s = rest;
        } else {
            break;
        }
    }
    s
}

fn split_word(s: &[u8]) -> (&[u8], &[u8]) {
    match s.iter().position(|&b| b == b' ' || b == b'\t') {
        Some(i) => (&s[..i], trim(&s[i + 1..])),
        None => (s, &[]),
    }
}

/// Число символов UTF-8 в срезе (ведущие байты и ASCII).
fn char_count(s: &[u8]) -> usize {
    s.iter().filter(|&&b| b & 0xC0 != 0x80).count()
}

/// Добавить компоненты пути `rel` к абсолютному пути в `out`.
fn path_apply(out: &mut [u8; 64], len: &mut usize, rel: &[u8]) -> bool {
    for seg in rel.split(|&b| b == b'/') {
        if seg.is_empty() || seg == b"." {
            continue;
        }
        if seg == b".." {
            while *len > 0 && out[*len - 1] != b'/' {
                *len -= 1;
            }
            if *len > 0 {
                *len -= 1; // снять сам '/'
            }
            continue;
        }
        if *len + 1 + seg.len() >= out.len() {
            return false;
        }
        out[*len] = b'/';
        *len += 1;
        out[*len..*len + seg.len()].copy_from_slice(seg);
        *len += seg.len();
    }
    true
}

/// Превратить путь (абсолютный или относительный) в нормализованный абсолютный.
fn resolve(cwd: &[u8], path: &[u8], out: &mut [u8; 64]) -> Option<usize> {
    let mut len = 0usize;
    if !path.starts_with(b"/") {
        if !path_apply(out, &mut len, cwd) {
            return None;
        }
    }
    if !path_apply(out, &mut len, path) {
        return None;
    }
    if len == 0 {
        out[0] = b'/';
        len = 1;
    }
    Some(len)
}

fn to_cstr(path: &[u8], buf: &mut [u8; 64]) -> Option<u64> {
    if path.is_empty() || path.len() >= buf.len() {
        return None;
    }
    buf[..path.len()].copy_from_slice(path);
    buf[path.len()] = 0;
    Some(buf.as_ptr() as u64)
}

const HIST_MAX: usize = 12;
const LINE_MAX: usize = 128;

struct Shell {
    line: [u8; LINE_MAX],
    len: usize,
    cwd: [u8; 64],
    cwd_len: usize,
    hist: [[u8; LINE_MAX]; HIST_MAX],
    hist_len: [usize; HIST_MAX],
    hist_count: usize,
    hist_pos: Option<usize>,
    draft: [u8; LINE_MAX],
    draft_len: usize,
}

impl Shell {
    fn new() -> Self {
        let mut cwd = [0u8; 64];
        cwd[0] = b'/';
        Shell {
            line: [0u8; LINE_MAX],
            len: 0,
            cwd,
            cwd_len: 1,
            hist: [[0u8; LINE_MAX]; HIST_MAX],
            hist_len: [0usize; HIST_MAX],
            hist_count: 0,
            hist_pos: None,
            draft: [0u8; LINE_MAX],
            draft_len: 0,
        }
    }

    fn prompt(&self) {
        put("sh");
        if self.cwd_len > 1 {
            put_bytes(&self.cwd[..self.cwd_len]);
        }
        put("> ");
    }

    fn redraw(&mut self, new_line: &[u8]) {
        let old_chars = char_count(&self.line[..self.len]);
        for _ in 0..old_chars {
            tty_write(&[0x08]);
        }
        let n = new_line.len().min(LINE_MAX);
        self.line[..n].copy_from_slice(&new_line[..n]);
        self.len = n;
        tty_write(&self.line[..self.len]);
    }

    fn push_history(&mut self, line: &[u8]) {
        let t = trim(line);
        if t.is_empty() {
            return;
        }
        if self.hist_count > 0 {
            let last = (self.hist_count - 1) % HIST_MAX;
            if &self.hist[last][..self.hist_len[last]] == t {
                return;
            }
        }
        let slot = if self.hist_count == HIST_MAX {
            self.hist.copy_within(1..HIST_MAX, 0);
            self.hist_len.copy_within(1..HIST_MAX, 0);
            HIST_MAX - 1
        } else {
            let s = self.hist_count;
            self.hist_count += 1;
            s
        };
        let n = t.len().min(LINE_MAX);
        self.hist[slot][..n].copy_from_slice(&t[..n]);
        self.hist_len[slot] = n;
    }

    fn hist_entry(&self, idx: usize) -> ([u8; LINE_MAX], usize) {
        let slot = idx % HIST_MAX;
        let mut buf = [0u8; LINE_MAX];
        let n = self.hist_len[slot];
        buf[..n].copy_from_slice(&self.hist[slot][..n]);
        (buf, n)
    }

    fn hist_up(&mut self) {
        if self.hist_count == 0 {
            return;
        }
        let idx = match self.hist_pos {
            Some(i) => i.saturating_sub(1),
            None => {
                self.draft[..self.len].copy_from_slice(&self.line[..self.len]);
                self.draft_len = self.len;
                self.hist_count - 1
            }
        };
        self.hist_pos = Some(idx);
        let (buf, n) = self.hist_entry(idx);
        self.redraw(&buf[..n]);
    }

    fn hist_down(&mut self) {
        let Some(i) = self.hist_pos else { return };
        if i + 1 < self.hist_count {
            self.hist_pos = Some(i + 1);
            let (buf, n) = self.hist_entry(i + 1);
            self.redraw(&buf[..n]);
        } else {
            self.hist_pos = None;
            let draft = self.draft.clone();
            let dl = self.draft_len;
            self.redraw(&draft[..dl]);
        }
    }

    fn complete(&mut self) {
        if self.len == 0 {
            return;
        }
        let has_space = self.line[..self.len].iter().any(|&b| b == b' ');
        if !has_space {
            self.complete_command();
        } else {
            self.complete_path();
        }
    }

    fn complete_command(&mut self) {
        let n = self.len;
        let mut prefix = [0u8; LINE_MAX];
        prefix[..n].copy_from_slice(&self.line[..n]);
        let prefix = &prefix[..n];
        let mut count = 0usize;
        let mut common: Option<&[u8]> = None;
        let mut names: [&[u8]; 17] = [b""; 17];
        for cmd in CMD_NAMES.iter() {
            if cmd.starts_with(prefix) {
                names[count] = cmd;
                count += 1;
                common = Some(match common {
                    None => *cmd,
                    Some(c) => {
                        let mut i = 0usize;
                        while i < c.len() && i < cmd.len() && c[i] == cmd[i] {
                            i += 1;
                        }
                        &c[..i]
                    }
                });
            }
        }
        if count == 0 {
            return;
        }
        let Some(com) = common else { return };
        if count == 1 {
            let mut buf = self.line;
            let ext_len = com.len() - n;
            if n + ext_len + 1 <= LINE_MAX {
                buf[n..n + ext_len].copy_from_slice(&com[n..]);
                buf[n + ext_len] = b' ';
                self.redraw(&buf[..n + ext_len + 1]);
            }
            return;
        }
        let ext_len = com.len() - n;
        if ext_len > 0 {
            let mut buf = self.line;
            if n + ext_len <= LINE_MAX {
                buf[n..n + ext_len].copy_from_slice(&com[n..]);
                self.redraw(&buf[..n + ext_len]);
            }
            return;
        }
        // Несколько вариантов с общим префиксом — показать список.
        put("\n");
        for i in 0..count {
            put_bytes(names[i]);
            put("  ");
        }
        put("\n");
        self.prompt();
        let line = self.line;
        let n = self.len;
        put_bytes(&line[..n]);
    }

    fn complete_path(&mut self) {
        let line = self.line;
        let len = self.len;
        let ws = line[..len]
            .iter()
            .rposition(|&b| b == b' ')
            .map(|i| i + 1)
            .unwrap_or(0);
        let word = &line[ws..len];
        if word.is_empty() {
            return;
        }
        let (dir_input, prefix) = match word.iter().rposition(|&b| b == b'/') {
            Some(0) => (&b"/"[..], &word[1..]),
            Some(i) => (&word[..i], &word[i + 1..]),
            None => (&b"."[..], word),
        };
        let mut dir_abs = [0u8; 64];
        let Some(dlen) = resolve(&self.cwd[..self.cwd_len], dir_input, &mut dir_abs) else {
            return;
        };
        let mut cstr = [0u8; 64];
        let Some(pt) = to_cstr(&dir_abs[..dlen], &mut cstr) else {
            return;
        };
        let mut list = [0u8; 1024];
        let r = sc(nr::FS_LIST, pt, list.as_mut_ptr() as u64, list.len() as u64) as i64;
        if r < 0 {
            return;
        }
        let data = &list[..r as usize];
        let mut count = 0usize;
        let mut names = [[0u8; 57]; 24];
        let mut nlen = [0usize; 24];
        let mut ndir = [false; 24];
        let mut cmatch = [0u8; 57];
        let mut cmatch_len = 0usize;
        let mut cmatch_set = false;
        for raw in data.split(|&b| b == b'\n') {
            if raw.len() <= 24 {
                continue;
            }
            let is_dir = raw[0] == b'd';
            let name = &raw[24..];
            if !name.starts_with(prefix) {
                continue;
            }
            if count < names.len() {
                let n = name.len().min(56);
                names[count][..n].copy_from_slice(&name[..n]);
                nlen[count] = n;
                ndir[count] = is_dir;
                count += 1;
            }
            if !cmatch_set {
                let n = name.len().min(57);
                cmatch[..n].copy_from_slice(&name[..n]);
                cmatch_len = n;
                cmatch_set = true;
            } else {
                let mut i = 0usize;
                while i < cmatch_len && i < name.len() && cmatch[i] == name[i] {
                    i += 1;
                }
                cmatch_len = i;
            }
        }
        if count == 0 {
            return;
        }
        // Дописать общее продолжение имени (и '/' для единственного каталога).
        let mut add = [0u8; 57];
        let mut add_len = 0usize;
        let extra = &cmatch[prefix.len()..cmatch_len];
        add[..extra.len()].copy_from_slice(extra);
        add_len += extra.len();
        let mut complete_single = false;
        if count == 1 {
            complete_single = true;
            if ndir[0] && add_len < add.len() {
                add[add_len] = b'/';
                add_len += 1;
            }
        }
        if add_len > 0 && self.len + add_len <= LINE_MAX {
            let mut buf = self.line;
            let n = self.len;
            buf[n..n + add_len].copy_from_slice(&add[..add_len]);
            self.redraw(&buf[..n + add_len]);
            return;
        }
        if count > 1 {
            put("\n");
            for i in 0..count {
                put_bytes(&names[i][..nlen[i]]);
                if ndir[i] {
                    put("/");
                }
                put("  ");
            }
            put("\n");
            self.prompt();
            let l = self.line;
            let n = self.len;
            put_bytes(&l[..n]);
        } else if !complete_single {
            put("\n");
        }
    }

    fn run_line(&mut self, io: &mut [u8; 1024]) {
        let line_copy = self.line;
        let line = trim(&line_copy[..self.len]);
        if line.is_empty() {
            return;
        }
        let (name, rest) = split_word(line);
        match name {
            b"help" => {
                put("команды aster-sh (ring 3):\n");
                put("  help · справка\n");
                put("  ls [путь] · список каталога AsterFS\n");
                put("  cat <файл> · прочитать файл\n");
                put("  write <файл> <текст> · записать файл\n");
                put("  mkdir <каталог> · создать каталог\n");
                put("  rm <путь> · удалить файл или пустой каталог\n");
                put("  cd <каталог> · перейти в каталог · pwd · текущий путь\n");
                put("  run <программа> · запустить AsterEXE (syscall SPAWN)\n");
                put("  echo <текст> · вывести текст · clear · очистить экран\n");
                put("  history · история команд · Up/Down · Tab · дополнение\n");
                put("  pid · ticks · uptime · сведения о процессе\n");
                put("  exit · вернуться в терминал ядра\n");
            }
            b"ls" => {
                let input = if rest.is_empty() { &b"."[..] } else { rest };
                let mut abs = [0u8; 64];
                let Some(al) = resolve(&self.cwd[..self.cwd_len], input, &mut abs) else {
                    print_err("ls", input, nr::ERR_INVAL);
                    return;
                };
                let mut pt_buf = [0u8; 64];
                let Some(pt) = to_cstr(&abs[..al], &mut pt_buf) else {
                    print_err("ls", input, nr::ERR_INVAL);
                    return;
                };
                let r = sc(nr::FS_LIST, pt, io.as_mut_ptr() as u64, io.len() as u64) as i64;
                if r < 0 {
                    print_err("ls", input, r);
                } else {
                    put_bytes(&io[..r as usize]);
                }
            }
            b"cat" => {
                if rest.is_empty() {
                    put("использование: cat <файл>\n");
                    return;
                }
                let mut abs = [0u8; 64];
                let Some(al) = resolve(&self.cwd[..self.cwd_len], rest, &mut abs) else {
                    print_err("cat", rest, nr::ERR_INVAL);
                    return;
                };
                let mut pt_buf = [0u8; 64];
                let Some(pt) = to_cstr(&abs[..al], &mut pt_buf) else {
                    print_err("cat", rest, nr::ERR_INVAL);
                    return;
                };
                let r = sc(nr::FS_READ, pt, io.as_mut_ptr() as u64, io.len() as u64) as i64;
                if r < 0 {
                    print_err("cat", rest, r);
                } else if r > 0 {
                    put_bytes(&io[..r as usize]);
                    if io[(r as usize) - 1] != b'\n' {
                        put("\n");
                    }
                }
            }
            b"write" => {
                let (path, text) = split_word(rest);
                if path.is_empty() || text.is_empty() {
                    put("использование: write <файл> <текст>\n");
                    return;
                }
                let mut abs = [0u8; 64];
                let Some(al) = resolve(&self.cwd[..self.cwd_len], path, &mut abs) else {
                    print_err("write", path, nr::ERR_INVAL);
                    return;
                };
                let mut pt_buf = [0u8; 64];
                let Some(pt) = to_cstr(&abs[..al], &mut pt_buf) else {
                    print_err("write", path, nr::ERR_INVAL);
                    return;
                };
                let r = sc(
                    nr::FS_WRITE,
                    pt,
                    text.as_ptr() as u64,
                    text.len() as u64,
                ) as i64;
                if r < 0 {
                    print_err("write", path, r);
                } else {
                    put("записано ");
                    put_num(r as u64);
                    put(" Б в ");
                    put_bytes(path);
                    put("\n");
                }
            }
            b"mkdir" => {
                if rest.is_empty() {
                    put("использование: mkdir <каталог>\n");
                    return;
                }
                let mut abs = [0u8; 64];
                let Some(al) = resolve(&self.cwd[..self.cwd_len], rest, &mut abs) else {
                    print_err("mkdir", rest, nr::ERR_INVAL);
                    return;
                };
                let mut pt_buf = [0u8; 64];
                let Some(pt) = to_cstr(&abs[..al], &mut pt_buf) else {
                    print_err("mkdir", rest, nr::ERR_INVAL);
                    return;
                };
                let r = sc(nr::FS_MKDIR, pt, 0, 0) as i64;
                if r < 0 {
                    print_err("mkdir", rest, r);
                } else {
                    put("каталог создан: ");
                    put_bytes(rest);
                    put("\n");
                }
            }
            b"rm" => {
                if rest.is_empty() {
                    put("использование: rm <путь>\n");
                    return;
                }
                let mut abs = [0u8; 64];
                let Some(al) = resolve(&self.cwd[..self.cwd_len], rest, &mut abs) else {
                    print_err("rm", rest, nr::ERR_INVAL);
                    return;
                };
                let mut pt_buf = [0u8; 64];
                let Some(pt) = to_cstr(&abs[..al], &mut pt_buf) else {
                    print_err("rm", rest, nr::ERR_INVAL);
                    return;
                };
                let r = sc(nr::FS_UNLINK, pt, 0, 0) as i64;
                if r < 0 {
                    print_err("rm", rest, r);
                } else {
                    put("удалено: ");
                    put_bytes(rest);
                    put("\n");
                }
            }
            b"cd" => {
                let input = if rest.is_empty() { &b"/"[..] } else { rest };
                let mut abs = [0u8; 64];
                let Some(al) = resolve(&self.cwd[..self.cwd_len], input, &mut abs) else {
                    print_err("cd", input, nr::ERR_INVAL);
                    return;
                };
                let mut pt_buf = [0u8; 64];
                let Some(pt) = to_cstr(&abs[..al], &mut pt_buf) else {
                    print_err("cd", input, nr::ERR_INVAL);
                    return;
                };
                let r = sc(nr::FS_LIST, pt, io.as_mut_ptr() as u64, io.len() as u64) as i64;
                if r < 0 {
                    print_err("cd", input, r);
                    return;
                }
                self.cwd[..al].copy_from_slice(&abs[..al]);
                self.cwd_len = al;
            }
            b"pwd" => {
                put_bytes(&self.cwd[..self.cwd_len]);
                put("\n");
            }
            b"clear" => {
                tty_write(&[KEY_CLEAR]);
            }
            b"history" => {
                for i in 0..self.hist_count {
                    let (buf, n) = self.hist_entry(i);
                    put("  ");
                    put_num((i + 1) as u64);
                    put("  ");
                    put_bytes(&buf[..n]);
                    put("\n");
                }
            }
            b"run" => {
                if rest.is_empty() {
                    put("использование: run <программа AsterEXE>\n");
                    return;
                }
                let mut abs = [0u8; 64];
                let Some(al) = resolve(&self.cwd[..self.cwd_len], rest, &mut abs) else {
                    print_err("run", rest, nr::ERR_INVAL);
                    return;
                };
                let mut pt_buf = [0u8; 64];
                let Some(pt) = to_cstr(&abs[..al], &mut pt_buf) else {
                    print_err("run", rest, nr::ERR_INVAL);
                    return;
                };
                let r = sc(nr::SPAWN, pt, 0, 0) as i64;
                if r < 0 {
                    print_err("run", rest, r);
                } else {
                    put("запущен pid=");
                    put_num(r as u64);
                    put("\n");
                }
            }
            b"echo" => {
                put_bytes(rest);
                put("\n");
            }
            b"pid" => {
                put("pid=");
                put_num(sc(nr::GETPID, 0, 0, 0));
                put("\n");
            }
            b"ticks" => {
                put("тиков=");
                put_num(sc(nr::TICKS, 0, 0, 0));
                put("\n");
            }
            b"uptime" => {
                let t = sc(nr::TICKS, 0, 0, 0);
                put("работаем ");
                // Частота таймера ядра — 250 Гц.
                put_num(t / 250);
                put(" с · тиков ");
                put_num(t);
                put("\n");
            }
            b"exit" | b"q" => {
                put("до свидания\n");
                exit(0);
            }
            _ => {
                put("неизвестная команда: ");
                put_bytes(name);
                put(" · справка: help\n");
            }
        }
    }
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    naked_asm!(
        "and rsp, -16",
        "call user_main",
        "xor edi, edi",
        "xor eax, eax",
        "int 0x80",
        "2:",
        "cli",
        "hlt",
        "jmp 2b",
    );
}

#[unsafe(no_mangle)]
pub extern "C" fn user_main() -> ! {
    let mut sh = Shell::new();
    let mut io = [0u8; 1024];

    put("aster-sh 0.2 · пользовательская оболочка (ring 3)\n");
    put("pid=");
    put_num(sc(nr::GETPID, 0, 0, 0));
    put(" · введите help для списка команд\n");
    sh.prompt();

    loop {
        let ch = sc(nr::TTY_READ, 0, 0, 0) as u8;
        if ch == 0 {
            sc(nr::YIELD, 0, 0, 0);
            continue;
        }
        match ch {
            b'\n' => {
                put("\n");
                sh.push_history_before_run();
                sh.run_line(&mut io);
                sh.len = 0;
                sh.hist_pos = None;
                sh.prompt();
            }
            0x08 => {
                if sh.len > 0 {
                    sh.len -= 1;
                    while sh.len > 0 && sh.line[sh.len] & 0xC0 == 0x80 {
                        sh.len -= 1;
                    }
                    // Эхо стирания: терминал оболочки удаляет последний символ.
                    tty_write(&[0x08]);
                }
            }
            KEY_CLEAR => {
                tty_write(&[KEY_CLEAR]);
            }
            0x7F => {}
            KEY_TAB => {
                sh.complete();
            }
            KEY_UP => {
                sh.hist_up();
            }
            KEY_DOWN => {
                sh.hist_down();
            }
            0x20..=0xFF => {
                if sh.len < sh.line.len() {
                    sh.line[sh.len] = ch;
                    sh.len += 1;
                    tty_write(&[ch]);
                }
            }
            _ => {}
        }
    }
}

impl Shell {
    fn push_history_before_run(&mut self) {
        let line = self.line;
        let len = self.len;
        self.push_history(&line[..len]);
    }
}
