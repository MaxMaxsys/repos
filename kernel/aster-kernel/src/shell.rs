//! Интерактивная оболочка ядра: разбор строки, встроенные команды,
//! работа с файловой системой AsterFS и запуск программ с диска.

use crate::{fs, keyboard, mem, pit, sched, screen, util};
use alloc::format;
use alloc::string::String;
use aster_boot_info::BootInfo;
use aster_console::debugcon;
use aster_fs::Cred;
use core::fmt::Write as _;

const MAX_INPUT: usize = 72;
const CRED: Cred = Cred::ROOT;

pub fn run(info: &'static BootInfo) -> ! {
    let mut buf = [0u8; MAX_INPUT];
    let mut len = 0usize;
    screen::draw_input(&buf[..len]);
    loop {
        let Some(ch) = keyboard::pop() else {
            unsafe { core::arch::asm!("hlt") };
            continue;
        };
        match ch {
            b'\n' => {
                let cmd = core::str::from_utf8(&buf[..len]).unwrap_or("");
                let cmd_copy = String::from(cmd);
                len = 0;
                screen::draw_input(&buf[..len]);
                execute(&cmd_copy, info, &mut ScreenOut);
            }
            b'\x08' | keyboard::KEY_DELETE => {
                if len > 0 {
                    len -= 1;
                    while len > 0 && buf[len] & 0xC0 == 0x80 {
                        len -= 1;
                    }
                    screen::draw_input(&buf[..len]);
                }
            }
            keyboard::KEY_CLEAR => {
                len = 0;
                screen::clear_output();
                screen::draw_input(&buf[..len]);
            }
            b'\x20'..=b'\x7E' | 0x80..=0xFF => {
                if len < MAX_INPUT {
                    buf[len] = ch;
                    len += 1;
                    screen::draw_input(&buf[..len]);
                }
            }
            _ => {}
        }
    }
}

/// Приёмник строк вывода оболочки: экранный терминал ядра, графический
/// терминал оболочки или сборщик строк.
pub trait Out {
    fn line(&mut self, line: &str);
    fn clear(&mut self) {}
}

struct ScreenOut;

impl Out for ScreenOut {
    fn line(&mut self, line: &str) {
        screen::puts(line);
        screen::newline();
    }
    fn clear(&mut self) {
        screen::clear_output();
    }
}

fn emit(out: &mut dyn Out, line: &str) {
    out.line(line);
    let mut d = String::new();
    let _ = writeln!(d, "K: out {}", line);
    debugcon(&d);
}

fn init_image(info: &'static BootInfo) -> &'static [u8] {
    unsafe { core::slice::from_raw_parts(info.init_phys as *const u8, info.init_size as usize) }
}

fn split_arg2(arg: &str) -> Option<(&str, &str)> {
    let i = arg.find(' ')?;
    let a = arg[..i].trim();
    let b = arg[i + 1..].trim();
    if a.is_empty() || b.is_empty() {
        None
    } else {
        Some((a, b))
    }
}

/// Запустить пользовательскую оболочку aster-sh (ring 3) и привязать её
/// TTY к окну Терминала. Возвращает id задачи или текст ошибки.
pub fn start_user_shell() -> Result<u32, &'static str> {
    match fs::load_program("/bin/sh") {
        Ok(payload) => match sched::spawn_user("sh", &payload) {
            Some(id) => {
                crate::ui::attach_user_shell(id);
                let mut d = String::new();
                let _ = writeln!(d, "K: user shell spawned id={}", id);
                debugcon(&d);
                Ok(id)
            }
            None => Err("не удалось создать процесс ring 3"),
        },
        Err(_) => Err("/bin/sh не загружен"),
    }
}

pub fn execute(cmd: &str, info: &'static BootInfo, out: &mut dyn Out) {
    let mut dbg = String::new();
    let _ = writeln!(dbg, "K> {}", cmd);
    debugcon(&dbg);

    let cmd = cmd.trim();
    if cmd.is_empty() {
        return;
    }
    let (name, arg) = match cmd.find(' ') {
        Some(i) => (&cmd[..i], cmd[i + 1..].trim()),
        None => (cmd, ""),
    };

    match name {
        "help" => {
            emit(out, "команды: help, info, mem, ps, mouse, user, uptime, echo, test, clear, reboot, halt");
            emit(out, "  файлы AsterFS: ls [путь] · cat <файл> · write <файл> <текст> · mkdir <каталог>");
            emit(out, "  rm <путь> · stat <путь> · chmod <путь> <права> · df · run <программа>");
            emit(out, "  sh · пользовательская оболочка aster-sh (ring 3, /bin/sh)");
            emit(out, "  info · система и ФС · mem · память · ps · задачи · mouse · мышь · user · ring 3");
            emit(out, "  uptime · время · echo · текст · test · самопроверка · clear · reboot · halt");
            debugcon("K: help shown\n");
        }
        "info" => {
            emit(out, "Aster OS · ядро Aster Kernel 0.7 · этап 6 из 8 · Aster Shell 0.2");
            emit(out, &format!("процессор: x86_64 · long mode · {} Гц", pit::HZ));
            emit(out, &format!(
                "загрузчик: Aster Boot 0.2 · ядро @ 0x{:x} · {} Б · сумма 0x{:08x}",
                info.kernel_phys, info.kernel_size, info.kernel_checksum
            ));
            emit(out, &format!(
                "память: {} МБ доступно по E820 · stage2 {} Б @ 0x{:x}",
                info.total_memory_bytes / (1024 * 1024),
                info.stage2_size,
                info.stage2_phys
            ));
            emit(out, &format!(
                "прерывания: {} · таймер {} Гц",
                if crate::apic::active() {
                    "Local APIC + IOAPIC"
                } else {
                    "PIC 8259 + PIT"
                },
                pit::HZ
            ));
            emit(out, &format!(
                "экран: {}",
                match aster_console::fb::info() {
                    Some(i) => format!("VBE {}x{}x32 · фреймбуфер @ 0x{:x}", i.width, i.height, i.addr),
                    None => String::from("VGA текст 80x25 @ 0xb8000"),
                }
            ));
            emit(out, &format!(
                "мышь PS/2: {}",
                if crate::mouse::ready() { "готова · IRQ12" } else { "не найдена" }
            ));
            let fs_line = match fs::stats() {
                Some(st) => format!(
                    "AsterFS 1.0 @ LBA {}: {} блоков x 512 Б · занято {} · свободно {} · инодов {}",
                    aster_fs::FS_LBA,
                    st.total_blocks,
                    st.used_blocks,
                    st.free_blocks,
                    st.inode_count
                ),
                None => String::from("AsterFS: не смонтирована"),
            };
            emit(out, &format!("файловая система: {}", fs_line));
            emit(out, "программы: init от загрузчика · AsterEXE из AsterFS (/bin/hello, /bin/sh)");
            emit(out, "пользовательское пространство: файловые, spawn и TTY syscall-ы");
            debugcon("K: info shown\n");
        }
        "mem" => {
            cmd_mem(info, out);
            debugcon("K: mem shown\n");
        }
        "ps" => {
            cmd_ps(out);
            debugcon("K: ps shown\n");
        }
        "mouse" => {
            let m = crate::mouse::info();
            emit(out, &format!(
                "мышь PS/2: x={} y={} · кнопки {} · пакетов {} · сумма dx={} dy={}",
                m.x, m.y, m.buttons, m.packets, m.dx_total, m.dy_total
            ));
            debugcon("K: mouse shown\n");
        }
        "ls" => {
            let path = if arg.is_empty() { "/" } else { arg };
            match fs::with(|f| f.read_dir(path, CRED)) {
                Some(Ok(entries)) => {
                    emit(out, &format!("{}: {} записей", path, entries.len()));
                    for e in &entries {
                        let kind = if e.kind == aster_fs::KIND_DIR { "d" } else { "-" };
                        let ms = aster_fs::mode_string(e.mode);
                        let perms = core::str::from_utf8(&ms).unwrap_or("?");
                        emit(out, &format!(
                            "  {} {} {:>6} {:>3} {}",
                            kind, perms, e.size, e.ino, e.name
                        ));
                    }
                    debugcon(&format!(
                        "K: fs ls path={} entries={}\n",
                        path,
                        entries.len()
                    ));
                }
                Some(Err(e)) => {
                    emit(out, &format!("ls: {}: {}", path, e.message()));
                    debugcon(&format!("K: fs ls error path={} err={}\n", path, e.message()));
                }
                None => emit(out, "AsterFS не смонтирована"),
            }
        }
        "cat" => {
            if arg.is_empty() {
                emit(out, "использование: cat <файл>");
                return;
            }
            let path = arg;
            match fs::with(|f| f.read_file(path, CRED)) {
                Some(Ok(bytes)) => {
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    for line in text.lines() {
                        emit(out, line);
                    }
                    debugcon(&format!("K: fs cat path={} size={}\n", path, bytes.len()));
                }
                Some(Err(e)) => {
                    emit(out, &format!("cat: {}: {}", path, e.message()));
                    debugcon(&format!("K: fs cat error path={} err={}\n", path, e.message()));
                }
                None => emit(out, "AsterFS не смонтирована"),
            }
        }
        "write" => {
            let Some((path, text)) = split_arg2(arg) else {
                emit(out, "использование: write <файл> <текст>");
                return;
            };
            let data = text.as_bytes();
            match fs::with(|f| f.write_file(path, data, CRED)) {
                Some(Ok(())) => {
                    emit(out, &format!("записано {} Б в {}", data.len(), path));
                    debugcon(&format!(
                        "K: fs wrote path={} bytes={}\n",
                        path,
                        data.len()
                    ));
                }
                Some(Err(e)) => {
                    emit(out, &format!("write: {}: {}", path, e.message()));
                    debugcon(&format!("K: fs write error path={} err={}\n", path, e.message()));
                }
                None => emit(out, "AsterFS не смонтирована"),
            }
        }
        "mkdir" => {
            if arg.is_empty() {
                emit(out, "использование: mkdir <каталог>");
                return;
            }
            let path = arg;
            match fs::with(|f| f.mkdir(path, CRED, 0o755)) {
                Some(Ok(ino)) => {
                    emit(out, &format!("каталог создан: {} (инод {})", path, ino));
                    debugcon(&format!("K: fs mkdir path={} ino={}\n", path, ino));
                }
                Some(Err(e)) => {
                    emit(out, &format!("mkdir: {}: {}", path, e.message()));
                    debugcon(&format!("K: fs mkdir error path={} err={}\n", path, e.message()));
                }
                None => emit(out, "AsterFS не смонтирована"),
            }
        }
        "rm" => {
            if arg.is_empty() {
                emit(out, "использование: rm <путь>");
                return;
            }
            let path = arg;
            match fs::with(|f| f.unlink(path, CRED)) {
                Some(Ok(())) => {
                    emit(out, &format!("удалено: {}", path));
                    debugcon(&format!("K: fs rm path={}\n", path));
                }
                Some(Err(e)) => {
                    emit(out, &format!("rm: {}: {}", path, e.message()));
                    debugcon(&format!("K: fs rm error path={} err={}\n", path, e.message()));
                }
                None => emit(out, "AsterFS не смонтирована"),
            }
        }
        "stat" => {
            if arg.is_empty() {
                emit(out, "использование: stat <путь>");
                return;
            }
            let path = arg;
            match fs::with(|f| f.stat(path, CRED)) {
                Some(Ok((ino, inode))) => {
                    let ms = aster_fs::mode_string(inode.mode);
                    let perms = core::str::from_utf8(&ms).unwrap_or("?");
                    let kind = if inode.is_dir() { "каталог" } else { "файл" };
                    emit(out, &format!("{}: {}", path, kind));
                    emit(out, &format!(
                        "  режим {:04o} ({}) · uid {} · gid {} · инод {}",
                        inode.perms(),
                        perms,
                        inode.uid,
                        inode.gid,
                        ino
                    ));
                    emit(out, &format!(
                        "  размер {} Б · блоков данных {} · косвенный {}",
                        inode.size, inode.blocks, inode.indirect
                    ));
                    debugcon(&format!(
                        "K: fs stat path={} ino={} size={} mode={:04o} uid={} blocks={}\n",
                        path, ino, inode.size, inode.perms(), inode.uid, inode.blocks
                    ));
                }
                Some(Err(e)) => {
                    emit(out, &format!("stat: {}: {}", path, e.message()));
                    debugcon(&format!("K: fs stat error path={} err={}\n", path, e.message()));
                }
                None => emit(out, "AsterFS не смонтирована"),
            }
        }
        "chmod" => {
            let Some((path, mode_s)) = split_arg2(arg) else {
                emit(out, "использование: chmod <путь> <права в восьмеричном виде>");
                return;
            };
            let Ok(mode) = u16::from_str_radix(mode_s, 8) else {
                emit(out, &format!("chmod: неверные права: {}", mode_s));
                return;
            };
            match fs::with(|f| f.chmod(path, CRED, mode)) {
                Some(Ok(())) => {
                    emit(out, &format!("права {} -> {:04o}", path, mode & 0o777));
                    debugcon(&format!(
                        "K: fs chmod path={} mode={:04o}\n",
                        path,
                        mode & 0o777
                    ));
                }
                Some(Err(e)) => {
                    emit(out, &format!("chmod: {}: {}", path, e.message()));
                    debugcon(&format!("K: fs chmod error path={} err={}\n", path, e.message()));
                }
                None => emit(out, "AsterFS не смонтирована"),
            }
        }
        "df" => match fs::stats() {
            Some(st) => {
                emit(out, &format!(
                    "AsterFS 1.0: {} блоков x {} Б · занято {} · свободно {}",
                    st.total_blocks, st.block_size, st.used_blocks, st.free_blocks
                ));
                emit(out, &format!(
                    "данные с блока {} · инодов занято {} из {} (свободно {})",
                    st.data_start,
                    st.inode_count - st.free_inodes,
                    st.inode_count,
                    st.free_inodes
                ));
                debugcon(&format!(
                    "K: fs df total={} free={} free_inodes={}\n",
                    st.total_blocks, st.free_blocks, st.free_inodes
                ));
            }
            None => emit(out, "AsterFS не смонтирована"),
        },
        "run" => {
            if arg.is_empty() {
                emit(out, "использование: run <файл AsterEXE>");
                return;
            }
            let path = arg;
            match fs::load_program(path) {
                Ok(payload) => {
                    let base = path.rsplit('/').next().unwrap_or("prog");
                    let prefix = base.split('.').next().unwrap_or("prog");
                    match sched::spawn_user(prefix, &payload) {
                        Some(id) => {
                            emit(out, &format!("программа запущена: {}-{} ({} Б)", prefix, id, payload.len()));
                            debugcon(&format!(
                                "K: run path={} id={} size={}\n",
                                path,
                                id,
                                payload.len()
                            ));
                        }
                        None => {
                            emit(out, "не удалось создать процесс ring 3 (нет памяти?)");
                            debugcon("K: run spawn failed\n");
                        }
                    }
                }
                Err(e) => {
                    emit(out, &format!("run: {}: {}", path, e));
                    debugcon(&format!("K: run error path={} err={}\n", path, e));
                }
            }
        }
        "sh" => {
            if !crate::ui::active() {
                emit(out, "sh: пользовательская оболочка доступна в графическом режиме");
            } else if crate::ui::user_shell_running() {
                emit(out, "sh: пользовательская оболочка уже запущена");
            } else {
                match start_user_shell() {
                    Ok(_) => {}
                    Err(e) => emit(out, &format!("sh: {}", e)),
                }
            }
        }
        "user" => match sched::spawn_user("init", init_image(info)) {
            Some(id) => {
                emit(out, &format!(
                    "процесс ring 3 запущен: init-{} (затем ps покажет его как ring3)",
                    id
                ));
                debugcon(&format!("K: user spawned id={}\n", id));
            }
            None => {
                emit(out, "не удалось создать процесс ring 3 (нет памяти?)");
                debugcon("K: spawn user failed\n");
            }
        },
        "uptime" => {
            let t = pit::ticks();
            emit(out, &format!(
                "работаем {:02}:{:02}:{:02} · {} тиков по 10 мс",
                t / pit::HZ / 3600,
                (t / pit::HZ / 60) % 60,
                (t / pit::HZ) % 60,
                t
            ));
            debugcon("K: uptime shown\n");
        }
        "echo" => {
            emit(out, arg);
        }
        "test" => {
            if mem::self_test() {
                emit(out, "самопроверка памяти: Box, Vec, String, 1000 циклов, 256 КБ, кадры · ок");
                debugcon("K: heap test ok\n");
            } else {
                emit(out, "самопроверка памяти: ОШИБКА");
                debugcon("K: heap test FAIL\n");
            }
        }
        "clear" => {
            out.clear();
            debugcon("K: cleared\n");
        }
        "reboot" => {
            emit(out, "перезагрузка...");
            debugcon("K: reboot\n");
            unsafe {
                aster_console::outb(0x64, 0xFE);
                aster_console::outb(0xCF, 0x06);
            }
            util::halt();
        }
        "halt" => {
            debugcon("K: halted\n");
            util::halt();
        }
        _ => {
            emit(out, &format!("неизвестная команда: {} · справка: help", name));
            debugcon("K: unknown command\n");
        }
    }
}

fn cmd_ps(out: &mut dyn Out) {
    emit(out, "задачи (round-robin, квант 20 мс):");
    emit(out, "  id имя        тип   состояние  тики перекл. код");
    for t in sched::snapshot() {
        emit(out, &format!(
            "  {:2} {:<10} {:<5} {:<10} {:4} {:6} {:>4}",
            t.id, t.name, t.kind, t.state, t.ticks, t.switches, t.exit_code
        ));
    }
}

fn cmd_mem(info: &'static BootInfo, out: &mut dyn Out) {
    let e820 = unsafe {
        core::slice::from_raw_parts(
            info.mem_map_addr as *const aster_boot_info::E820Entry,
            info.mem_map_count as usize,
        )
    };
    emit(out, &format!("карта E820: {} областей", e820.len()));
    for (i, e) in e820.iter().enumerate() {
        let name = match e.kind {
            aster_boot_info::E820Entry::KIND_USABLE => "доступно",
            aster_boot_info::E820Entry::KIND_RESERVED => "резерв  ",
            3 => "ACPI    ",
            4 => "NVS     ",
            5 => "сбойное ",
            _ => "прочее  ",
        };
        emit(out, &format!(
            "  {:2} 0x{:012x}..0x{:012x}  {}",
            i,
            e.base,
            e.base.saturating_add(e.length),
            name
        ));
    }
    let fs = mem::frame_stats();
    emit(out, &format!(
        "кадры 4 КиБ: всего {}, занято {}, свободно {}",
        fs.total, fs.used, fs.free
    ));
    let hs = mem::heap_stats();
    emit(out, &format!(
        "куча {} КиБ @ 0x{:x}: занято {} Б ({} блоков), свободно {} Б",
        hs.size / 1024,
        mem::HEAP_START,
        hs.used,
        hs.blocks,
        hs.free
    ));
}
