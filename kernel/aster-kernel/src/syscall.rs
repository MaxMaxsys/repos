//! Системные вызовы Aster через `int 0x80` (RAX — номер, RDI/RSI — аргументы).
//! Вывод пользователя (`SYS_WRITE`) буферизуется построчно: программа может
//! писать части строки, а в debugcon и на экран строка попадает целиком.

use crate::fs;
use crate::idt::InterruptFrame;
use crate::pit;
use crate::sched;
use crate::screen;
use crate::sync::IrqLock;
use crate::vm;
use alloc::string::String;
use aster_boot_info::syscall as nr;
use aster_console::debugcon;
use aster_fs::{Cred, FsError};
use core::fmt::Write as _;

const MAX_WRITE: u64 = 256;
const MAX_LINE: usize = 200;

struct UserOut {
    owner: u32,
    owner_name: String,
    line: String,
}

static USER_OUT: IrqLock<UserOut> = IrqLock::new(UserOut {
    owner: 0,
    owner_name: String::new(),
    line: String::new(),
});

impl UserOut {
    fn flush(&mut self) {
        if self.line.is_empty() {
            return;
        }
        debugcon(&self.line);
        debugcon("\n");
        let mut msg = String::new();
        let _ = write!(msg, "[{}] {}", self.owner_name, self.line);
        if crate::ui::active() {
            crate::ui::push_output(&msg);
        } else {
            screen::puts(&msg);
            screen::newline();
        }
        self.line.clear();
    }

    fn switch_owner(&mut self, id: u32, name: &str) {
        self.flush();
        self.owner = id;
        self.owner_name.clear();
        self.owner_name.push_str(name);
    }
}

/// Дописать строку от имени задачи (вызывается из sys_write).
fn push_user_text(id: u32, name: &str, text: &str) {
    let mut out = USER_OUT.lock();
    if out.owner != id {
        out.switch_owner(id, name);
    }
    for ch in text.chars() {
        match ch {
            '\n' => out.flush(),
            '\r' => {}
            c => {
                out.line.push(c);
                if out.line.len() >= MAX_LINE {
                    out.flush();
                }
            }
        }
    }
}

/// Сбросить недописанную строку задачи (при её завершении).
pub fn flush_task(id: u32) {
    let mut out = USER_OUT.lock();
    if out.owner == id {
        out.flush();
    }
}

pub fn dispatch(frame: &mut InterruptFrame) -> *mut InterruptFrame {
    let num = frame.rax;
    let a = frame.rdi;
    let b = frame.rsi;
    let c = frame.rdx;
    match num {
        nr::EXIT => {
            flush_task(sched::current_id());
            return sched::exit_current(frame, a as i64);
        }
        nr::YIELD => {
            frame.rax = 0;
            return sched::yield_now(frame);
        }
        nr::WRITE => frame.rax = sys_write(a, b),
        nr::TICKS => frame.rax = pit::ticks(),
        nr::GETPID => frame.rax = sched::current_id() as u64,
        nr::FS_READ => frame.rax = sys_fs_read(a, b, c),
        nr::FS_WRITE => frame.rax = sys_fs_write(a, b, c),
        nr::FS_LIST => frame.rax = sys_fs_list(a, b, c),
        nr::FS_MKDIR => frame.rax = sys_fs_mkdir(a),
        nr::FS_UNLINK => frame.rax = sys_fs_unlink(a),
        nr::SPAWN => frame.rax = sys_spawn(a),
        nr::TTY_READ => frame.rax = crate::ui::tty_pop_in().map(|ch| ch as u64).unwrap_or(0),
        nr::TTY_WRITE => frame.rax = sys_tty_write(a, b),
        _ => frame.rax = u64::MAX,
    }
    frame
}

fn neg(code: i64) -> u64 {
    code as u64
}

fn fs_err_code(e: FsError) -> i64 {
    match e {
        FsError::PermissionDenied => nr::ERR_PERM,
        FsError::NotFound => nr::ERR_NOENT,
        FsError::NoSpace | FsError::NoInodes => nr::ERR_NOSPC,
        FsError::Io => nr::ERR_IO,
        _ => nr::ERR_INVAL,
    }
}

/// Скопировать C-строку из памяти текущей задачи.
fn read_user_cstr(ptr: u64, image_pages: usize) -> Result<String, i64> {
    if ptr == 0 {
        return Err(nr::ERR_INVAL);
    }
    let mut bytes = alloc::vec::Vec::new();
    for i in 0..120u64 {
        if !vm::user_range_valid(ptr + i, 1, image_pages) {
            return Err(nr::ERR_INVAL);
        }
        let byte = unsafe { core::ptr::read_volatile((ptr + i) as *const u8) };
        if byte == 0 {
            return String::from_utf8(bytes).map_err(|_| nr::ERR_INVAL);
        }
        bytes.push(byte);
    }
    Err(nr::ERR_INVAL)
}

fn copy_to_user(ptr: u64, data: &[u8], image_pages: usize) -> Result<(), i64> {
    if !data.is_empty() && !vm::user_range_valid(ptr, data.len() as u64, image_pages) {
        return Err(nr::ERR_INVAL);
    }
    unsafe {
        core::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
    }
    Ok(())
}

fn sys_fs_read(path_ptr: u64, buf_ptr: u64, max_len: u64) -> u64 {
    let Some((_id, _name, pages)) = sched::current_user() else {
        return neg(nr::ERR_PERM);
    };
    let path = match read_user_cstr(path_ptr, pages) {
        Ok(p) => p,
        Err(e) => return neg(e),
    };
    if max_len == 0 || !vm::user_range_valid(buf_ptr, max_len, pages) {
        return neg(nr::ERR_INVAL);
    }
    let data = match fs::with(|f| f.read_file(&path, Cred::ROOT)) {
        Some(Ok(d)) => d,
        Some(Err(e)) => return neg(fs_err_code(e)),
        None => return neg(nr::ERR_IO),
    };
    let n = data.len().min(max_len as usize);
    if let Err(e) = copy_to_user(buf_ptr, &data[..n], pages) {
        return neg(e);
    }
    n as u64
}

fn sys_fs_write(path_ptr: u64, data_ptr: u64, len: u64) -> u64 {
    let Some((_id, _name, pages)) = sched::current_user() else {
        return neg(nr::ERR_PERM);
    };
    let path = match read_user_cstr(path_ptr, pages) {
        Ok(p) => p,
        Err(e) => return neg(e),
    };
    if len > 8192 || (len > 0 && !vm::user_range_valid(data_ptr, len, pages)) {
        return neg(nr::ERR_INVAL);
    }
    let data = if len == 0 {
        &[][..]
    } else {
        unsafe { core::slice::from_raw_parts(data_ptr as *const u8, len as usize) }
    };
    match fs::with(|f| f.write_file(&path, data, Cred::ROOT)) {
        Some(Ok(())) => len,
        Some(Err(e)) => neg(fs_err_code(e)),
        None => neg(nr::ERR_IO),
    }
}

fn sys_fs_list(path_ptr: u64, buf_ptr: u64, max_len: u64) -> u64 {
    let Some((_id, _name, pages)) = sched::current_user() else {
        return neg(nr::ERR_PERM);
    };
    let path = match read_user_cstr(path_ptr, pages) {
        Ok(p) => p,
        Err(e) => return neg(e),
    };
    if max_len == 0 || !vm::user_range_valid(buf_ptr, max_len, pages) {
        return neg(nr::ERR_INVAL);
    }
    let entries = match fs::with(|f| f.read_dir(&path, Cred::ROOT)) {
        Some(Ok(e)) => e,
        Some(Err(e)) => return neg(fs_err_code(e)),
        None => return neg(nr::ERR_IO),
    };
    let mut out = String::new();
    for e in &entries {
        let ms = aster_fs::mode_string(e.mode);
        let perms = core::str::from_utf8(&ms).unwrap_or("?");
        let kind = if e.kind == aster_fs::KIND_DIR { "d" } else { "-" };
        let _ = writeln!(out, "{} {} {:>6} {:>3} {}", kind, perms, e.size, e.ino, e.name);
    }
    if out.len() > max_len as usize {
        return neg(nr::ERR_NOSPC);
    }
    if let Err(e) = copy_to_user(buf_ptr, out.as_bytes(), pages) {
        return neg(e);
    }
    out.len() as u64
}

fn sys_fs_mkdir(path_ptr: u64) -> u64 {
    let Some((_id, _name, pages)) = sched::current_user() else {
        return neg(nr::ERR_PERM);
    };
    let path = match read_user_cstr(path_ptr, pages) {
        Ok(p) => p,
        Err(e) => return neg(e),
    };
    match fs::with(|f| f.mkdir(&path, Cred::ROOT, 0o755)) {
        Some(Ok(_ino)) => 0,
        Some(Err(e)) => neg(fs_err_code(e)),
        None => neg(nr::ERR_IO),
    }
}

fn sys_fs_unlink(path_ptr: u64) -> u64 {
    let Some((_id, _name, pages)) = sched::current_user() else {
        return neg(nr::ERR_PERM);
    };
    let path = match read_user_cstr(path_ptr, pages) {
        Ok(p) => p,
        Err(e) => return neg(e),
    };
    match fs::with(|f| f.unlink(&path, Cred::ROOT)) {
        Some(Ok(())) => 0,
        Some(Err(e)) => neg(fs_err_code(e)),
        None => neg(nr::ERR_IO),
    }
}

fn sys_spawn(path_ptr: u64) -> u64 {
    let Some((_id, _name, pages)) = sched::current_user() else {
        return neg(nr::ERR_PERM);
    };
    let path = match read_user_cstr(path_ptr, pages) {
        Ok(p) => p,
        Err(e) => return neg(e),
    };
    let payload = match fs::load_program(&path) {
        Ok(p) => p,
        Err(msg) => {
            let mut d = String::new();
            let _ = writeln!(d, "K: spawn error path={} err={}", path, msg);
            debugcon(&d);
            return neg(nr::ERR_NOENT);
        }
    };
    let base = path.rsplit('/').next().unwrap_or("prog");
    let prefix = base.split('.').next().unwrap_or("prog");
    match sched::spawn_user(prefix, &payload) {
        Some(id) => {
            let mut d = String::new();
            let _ = writeln!(d, "K: spawn path={} id={}", path, id);
            debugcon(&d);
            id as u64
        }
        None => neg(nr::ERR_NOMEM),
    }
}

fn sys_tty_write(ptr: u64, len: u64) -> u64 {
    let Some((_id, _name, pages)) = sched::current_user() else {
        return neg(nr::ERR_PERM);
    };
    if len > 256 || (len > 0 && !vm::user_range_valid(ptr, len, pages)) {
        return neg(nr::ERR_INVAL);
    }
    if len > 0 {
        let data = unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) };
        crate::ui::tty_push_out(data);
    }
    len
}

fn sys_write(ptr: u64, len: u64) -> u64 {
    let Some((id, name, image_pages)) = sched::current_user() else {
        return u64::MAX;
    };
    if len == 0 {
        return 0;
    }
    if len > MAX_WRITE || !vm::user_range_valid(ptr, len, image_pages) {
        return u64::MAX;
    }
    let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let text = core::str::from_utf8(bytes).unwrap_or("<не UTF-8>");
    push_user_text(id, &name, text);
    len
}
