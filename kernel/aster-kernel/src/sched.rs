//! Вытесняющий планировщик задач (round-robin по тику таймера).
//!
//! Контекст задачи — её кадр прерывания `InterruptFrame` на стеке ядра:
//! переключение задачи = выбор следующего кадра и `iretq` в него из
//! `isr_common`. Планировщик вызывается из IRQ0 (вытеснение по кванту),
//! из системных вызовов yield/exit и при сбое пользовательской задачи.

use crate::gdt;
use crate::idt::InterruptFrame;
use crate::sync::IrqLock;
use crate::util::Fmt;
use crate::vm;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use aster_boot_info::{USER_BASE, USER_STACK_TOP};
use core::arch::global_asm;
use core::fmt::Write as _;

pub const KSTACK_SIZE: usize = 16 * 1024;
/// Квант времени задачи в тиках таймера (5 тиков при 250 Гц = 20 мс).
pub const QUANTUM_TICKS: u32 = 5;

// Точка входа нового потока ядра: RBX = адрес функции, RDI = аргумент.
// После возврата функции поток завершается через SYS_EXIT (int 0x80).
global_asm!(
    r#"
.code64
.section .text
.global kernel_thread_trampoline
kernel_thread_trampoline:
    and rsp, -16
    call rbx
    xor edi, edi
    xor eax, eax
    int 0x80
1:
    cli
    hlt
    jmp 1b
"#
);

unsafe extern "C" {
    fn kernel_thread_trampoline();
}

#[derive(Clone, Copy, PartialEq)]
pub enum TaskKind {
    Kernel,
    User,
}

#[derive(Clone, Copy, PartialEq)]
pub enum TaskState {
    Ready,
    Running,
    Zombie,
    Dead,
}

pub struct Task {
    pub id: u32,
    pub name: String,
    pub kind: TaskKind,
    pub state: TaskState,
    /// Указатель на сохранённый кадр прерывания (стек ядра задачи).
    pub saved_frame: u64,
    /// Стек ядра задачи (у задачи 0 пуст — используется загрузочный стек).
    pub kstack: Vec<u8>,
    pub kstack_top: u64,
    pub cr3: u64,
    /// Физические кадры адресного пространства user-задачи.
    pub frames: Vec<u64>,
    pub image_pages: usize,
    pub ticks: u64,
    pub switches: u64,
    pub exit_code: i64,
}

pub struct Scheduler {
    pub tasks: Vec<Task>,
    current: usize,
    next_id: u32,
    quantum_left: u32,
    active: bool,
    kernel_cr3: u64,
}

static SCHED: IrqLock<Scheduler> = IrqLock::new(Scheduler {
    tasks: Vec::new(),
    current: 0,
    next_id: 0,
    quantum_left: QUANTUM_TICKS,
    active: false,
    kernel_cr3: 0,
});

fn zero_frame() -> InterruptFrame {
    InterruptFrame {
        rax: 0, rbx: 0, rcx: 0, rdx: 0, rsi: 0, rdi: 0, rbp: 0,
        r8: 0, r9: 0, r10: 0, r11: 0, r12: 0, r13: 0, r14: 0, r15: 0,
        vector: 0, error: 0,
        rip: 0, cs: 0, rflags: 0x202, rsp: 0, ss: 0,
    }
}

fn alloc_kstack() -> Option<(Vec<u8>, u64, *mut InterruptFrame)> {
    let stack = alloc::vec![0u8; KSTACK_SIZE];
    let top = ((stack.as_ptr() as u64 + KSTACK_SIZE as u64) & !0xF) as u64;
    let frame_size = core::mem::size_of::<InterruptFrame>() as u64;
    if top < frame_size {
        return None;
    }
    let frame_ptr = (top - frame_size) as *mut InterruptFrame;
    Some((stack, top, frame_ptr))
}

impl Scheduler {
    /// Освободить ресурсы завершённых задач (кроме текущей — она ещё на своём стеке).
    fn reap(&mut self) {
        let cur = self.current;
        for i in 0..self.tasks.len() {
            if i == cur || self.tasks[i].state != TaskState::Zombie {
                continue;
            }
            let frames = core::mem::take(&mut self.tasks[i].frames);
            for f in frames {
                crate::mem::frame_free(f);
            }
            self.tasks[i].kstack = Vec::new();
            self.tasks[i].state = TaskState::Dead;
        }
    }

    fn switch(s: &mut Scheduler, frame: *mut InterruptFrame) -> *mut InterruptFrame {
        s.reap();
        let cur = s.current;
        s.tasks[cur].saved_frame = frame as u64;
        if s.tasks[cur].state == TaskState::Running {
            s.tasks[cur].state = TaskState::Ready;
        }
        let n = s.tasks.len();
        let mut next_idx: Option<usize> = None;
        for step in 1..=n {
            let i = (cur + step) % n;
            if s.tasks[i].state == TaskState::Ready {
                next_idx = Some(i);
                break;
            }
        }
        let next = match next_idx {
            Some(i) => i,
            None => {
                if s.tasks[cur].state == TaskState::Ready {
                    cur
                } else {
                    // Готовых задач нет (не должно случаться: оболочка всегда готова).
                    return frame;
                }
            }
        };
        if next != cur {
            s.tasks[next].switches += 1;
        }
        s.tasks[next].state = TaskState::Running;
        s.current = next;
        s.quantum_left = QUANTUM_TICKS;
        vm::load_cr3(s.tasks[next].cr3);
        gdt::set_rsp0(s.tasks[next].kstack_top);
        s.tasks[next].saved_frame as *mut InterruptFrame
    }
}

/// Зарегистрировать текущий контекст ядра как задачу 0.
pub fn init(kernel_cr3: u64) {
    let mut s = SCHED.lock();
    s.tasks.clear();
    s.tasks.push(Task {
        id: 0,
        name: String::from("kernel"),
        kind: TaskKind::Kernel,
        state: TaskState::Running,
        saved_frame: 0,
        kstack: Vec::new(),
        kstack_top: 0x7C000,
        cr3: kernel_cr3,
        frames: Vec::new(),
        image_pages: 0,
        ticks: 0,
        switches: 0,
        exit_code: 0,
    });
    s.current = 0;
    s.next_id = 1;
    s.quantum_left = QUANTUM_TICKS;
    s.kernel_cr3 = kernel_cr3;
    s.active = true;
}

/// Создать поток ядра. `entry` — функция `extern "C" fn(u64) -> !`, `arg` — её аргумент.
pub fn spawn_kernel(name: &str, entry: u64, arg: u64) -> u32 {
    let mut s = SCHED.lock();
    let (stack, top, frame_ptr) = alloc_kstack().expect("kstack");
    let mut f = zero_frame();
    f.rbx = entry;
    f.rdi = arg;
    f.rip = kernel_thread_trampoline as *const () as u64;
    f.cs = gdt::KERNEL_CODE as u64;
    f.ss = gdt::KERNEL_DATA as u64;
    f.rsp = top;
    unsafe {
        frame_ptr.write(f);
    }
    let id = s.next_id;
    s.next_id += 1;
    let cr3 = s.kernel_cr3;
    s.tasks.push(Task {
        id,
        name: String::from(name),
        kind: TaskKind::Kernel,
        state: TaskState::Ready,
        saved_frame: frame_ptr as u64,
        kstack: stack,
        kstack_top: top,
        cr3,
        frames: Vec::new(),
        image_pages: 0,
        ticks: 0,
        switches: 0,
        exit_code: 0,
    });
    id
}

/// Создать пользовательскую задачу ring 3 из образа программы.
pub fn spawn_user(name_prefix: &str, image: &[u8]) -> Option<u32> {
    // Таблицы страниц создаём до захвата блокировки планировщика.
    let user_vm = vm::create_user_tables(image)?;
    let mut s = SCHED.lock();
    let (stack, top, frame_ptr) = alloc_kstack()?;
    let mut f = zero_frame();
    f.rip = USER_BASE;
    f.cs = gdt::USER_CODE as u64 | 3; // 0x23
    f.rflags = 0x202;
    f.rsp = USER_STACK_TOP;
    f.ss = gdt::USER_DATA as u64 | 3; // 0x1B
    unsafe {
        frame_ptr.write(f);
    }
    let id = s.next_id;
    s.next_id += 1;
    s.tasks.push(Task {
        id,
        name: format!("{}-{}", name_prefix, id),
        kind: TaskKind::User,
        state: TaskState::Ready,
        saved_frame: frame_ptr as u64,
        kstack: stack,
        kstack_top: top,
        cr3: user_vm.pml4,
        frames: user_vm.frames,
        image_pages: user_vm.image_pages,
        ticks: 0,
        switches: 0,
        exit_code: 0,
    });
    Some(id)
}

/// Тик таймера: учёт и вытеснение по истечении кванта.
pub fn on_timer(frame: *mut InterruptFrame) -> *mut InterruptFrame {
    let mut s = SCHED.lock();
    if !s.active {
        return frame;
    }
    let cur = s.current;
    s.tasks[cur].ticks += 1;
    if s.quantum_left > 0 {
        s.quantum_left -= 1;
    }
    if s.quantum_left == 0 {
        Scheduler::switch(&mut s, frame)
    } else {
        frame
    }
}

/// Добровольно уступить процессор.
pub fn yield_now(frame: *mut InterruptFrame) -> *mut InterruptFrame {
    let mut s = SCHED.lock();
    if !s.active {
        return frame;
    }
    Scheduler::switch(&mut s, frame)
}

/// Завершить текущую задачу с кодом возврата.
pub fn exit_current(frame: *mut InterruptFrame, code: i64) -> *mut InterruptFrame {
    let mut s = SCHED.lock();
    let cur = s.current;
    s.tasks[cur].state = TaskState::Zombie;
    s.tasks[cur].exit_code = code;
    {
        let mut f = Fmt::new();
        let _ = writeln!(
            f,
            "K: task exited id={} name={} code={}",
            s.tasks[cur].id, s.tasks[cur].name, code
        );
        aster_console::debugcon(f.as_str());
    }
    Scheduler::switch(&mut s, frame)
}

/// Сбой (исключение CPU) в пользовательской задаче: снять задачу и
/// передать процессор следующей.
pub fn user_fault(frame: *mut InterruptFrame, vector: u64, error: u64) -> *mut InterruptFrame {
    crate::syscall::flush_task(current_id());
    let cr2: u64;
    unsafe { core::arch::asm!("mov {}, cr2", out(reg) cr2, options(nostack)) };
    let mut s = SCHED.lock();
    let cur = s.current;
    s.tasks[cur].state = TaskState::Zombie;
    s.tasks[cur].exit_code = -(vector as i64);
    let mut log = Fmt::new();
    let _ = writeln!(
        log,
        "K: user fault handled task={} vector={} error=0x{:x} rip=0x{:016x} cr2=0x{:016x} cpl=3 -> killed",
        s.tasks[cur].name, vector, error, frame_rip(frame), cr2
    );
    aster_console::debugcon(log.as_str());
    let mut msg = String::new();
    let _ = write!(
        msg,
        "[ядро] задача {} снята: исключение {} при обращении к 0x{:x}",
        s.tasks[cur].name, vector, cr2
    );
    if crate::ui::active() {
        crate::ui::push_output(&msg);
    } else {
        crate::screen::puts(&msg);
        crate::screen::newline();
    }
    Scheduler::switch(&mut s, frame)
}

fn frame_rip(frame: *mut InterruptFrame) -> u64 {
    unsafe { (*frame).rip }
}

/// Жива ли задача с данным id (не Zombie и не Dead).
pub fn task_alive(id: u32) -> bool {
    let s = SCHED.lock();
    s.tasks
        .iter()
        .any(|t| t.id == id && t.state != TaskState::Zombie && t.state != TaskState::Dead)
}

/// Идентификатор текущей задачи.
pub fn current_id() -> u32 {
    let s = SCHED.lock();
    s.tasks[s.current].id
}

/// Информация о текущей пользовательской задаче (id, имя, число страниц образа).
pub fn current_user() -> Option<(u32, String, usize)> {
    let s = SCHED.lock();
    let t = &s.tasks[s.current];
    if t.kind == TaskKind::User {
        Some((t.id, t.name.clone(), t.image_pages))
    } else {
        None
    }
}

pub struct TaskInfo {
    pub id: u32,
    pub name: String,
    pub kind: &'static str,
    pub state: &'static str,
    pub ticks: u64,
    pub switches: u64,
    pub exit_code: i64,
}

pub fn snapshot() -> Vec<TaskInfo> {
    let s = SCHED.lock();
    s.tasks
        .iter()
        .map(|t| TaskInfo {
            id: t.id,
            name: t.name.clone(),
            kind: match t.kind {
                TaskKind::Kernel => "ядро",
                TaskKind::User => "ring3",
            },
            state: match t.state {
                TaskState::Ready => "готова",
                TaskState::Running => "выполн.",
                TaskState::Zombie => "заверш.",
                TaskState::Dead => "снята",
            },
            ticks: t.ticks,
            switches: t.switches,
            exit_code: t.exit_code,
        })
        .collect()
}
