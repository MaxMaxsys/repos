//! Общие структуры протокола загрузки Aster Boot (v0.1).
//!
//! Загрузчик stage2 заполняет `BootInfo` по физическому адресу `BOOT_INFO_ADDR`
//! и передаёт указатель на него ядру в регистре RDI.

#![no_std]

/// Магия BootInfo: байты `ASTR` как little-endian u32.
pub const BOOT_INFO_MAGIC: u32 = u32::from_le_bytes(*b"ASTR");
/// Версия протокола (v3: добавлены параметры фреймбуфера VBE).
pub const BOOT_INFO_VERSION: u32 = 3;
/// Физический адрес, по которому загрузчик оставляет BootInfo.
pub const BOOT_INFO_ADDR: u64 = 0x6000;
/// Физический адрес буфера карты памяти E820 (заполняет стаб в реальном режиме).
pub const E820_ADDR: u64 = 0x5000;
/// Размер одной записи E820.
pub const E820_ENTRY_SIZE: u32 = 24;
/// Магия заголовка ядра (первый сектор образа ядра).
pub const KERNEL_HDR_MAGIC: [u8; 8] = *b"ASTRKRNL";
/// Версия заголовка ядра.
pub const KERNEL_HDR_VERSION: u32 = 1;
/// Куда загрузчик кладёт ядро.
pub const KERNEL_LOAD_ADDR: u64 = 0x100000;

/// Магия заголовка пользовательского модуля init.
pub const INIT_MODULE_MAGIC: [u8; 8] = *b"ASTRINIT";
/// Версия заголовка модуля init.
pub const INIT_MODULE_VERSION: u32 = 1;
/// Куда загрузчик кладёт модуль init (физически, ниже окна пользователя).
pub const INIT_LOAD_ADDR: u64 = 0x300000;

/// Виртуальный базовый адрес пользовательского окна (2 МиБ, выровнено).
pub const USER_BASE: u64 = 0x200000;
/// Размер пользовательского окна (один 2-МиБ слот таблицы страниц).
pub const USER_WINDOW_SIZE: u64 = 0x200000;
/// Верх пользовательского стека (стек растёт вниз от него).
pub const USER_STACK_TOP: u64 = 0x300000;
/// Размер пользовательского стека в страницах 4 КиБ.
pub const USER_STACK_PAGES: usize = 16;

/// Магия исполняемого файла AsterFS (плоский бинарник с заголовком ExeHeader).
pub const EXE_MAGIC: [u8; 8] = *b"ASTREXE\0";
/// Версия заголовка исполняемого файла.
pub const EXE_VERSION: u32 = 1;
/// Размер заголовка ExeHeader в байтах.
pub const EXE_HEADER_SIZE: u32 = 40;

/// Номера системных вызовов Aster (int 0x80: RAX=номер, RDI/RSI=аргументы).
pub mod syscall {
    // Базовые вызовы (этап 2)
    pub const EXIT: u64 = 0;
    pub const YIELD: u64 = 1;
    pub const WRITE: u64 = 2;
    pub const TICKS: u64 = 3;
    pub const GETPID: u64 = 4;
    // Файловая система AsterFS (этап 6): RDI, RSI, RDX — аргументы
    /// Прочитать файл: (путь C-строка, буфер, макс. байт) -> прочитано/ошибка
    pub const FS_READ: u64 = 5;
    /// Записать файл: (путь, данные, длина) -> записано/ошибка
    pub const FS_WRITE: u64 = 6;
    /// Список каталога текстом: (путь, буфер, макс. байт) -> длина/ошибка
    pub const FS_LIST: u64 = 7;
    /// Создать каталог: (путь) -> 0/ошибка
    pub const FS_MKDIR: u64 = 8;
    /// Удалить файл или пустой каталог: (путь) -> 0/ошибка
    pub const FS_UNLINK: u64 = 9;
    /// Запустить программу AsterEXE из AsterFS: (путь) -> pid/ошибка
    pub const SPAWN: u64 = 10;
    /// Прочитать символ из терминала оболочки (0 — нет ввода)
    pub const TTY_READ: u64 = 11;
    /// Написать байты в терминал оболочки: (данные, длина) -> длина/ошибка
    pub const TTY_WRITE: u64 = 12;

    // Коды ошибок (отрицательные i64, возвращаются как u64)
    pub const ERR_PERM: i64 = -1;
    pub const ERR_NOENT: i64 = -2;
    pub const ERR_IO: i64 = -5;
    pub const ERR_NOMEM: i64 = -12;
    pub const ERR_INVAL: i64 = -22;
    pub const ERR_NOSPC: i64 = -28;
}

/// Информация о системе, которую загрузчик передаёт ядру.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct BootInfo {
    /// `BOOT_INFO_MAGIC`
    pub magic: u32,
    /// `BOOT_INFO_VERSION`
    pub version: u32,
    /// Физический адрес, по которому загружено ядро.
    pub kernel_phys: u64,
    /// Размер образа ядра в байтах.
    pub kernel_size: u64,
    /// Точка входа ядра (абсолютный физический адрес).
    pub kernel_entry: u64,
    /// Контрольная сумма образа ядра (сумма байтов по модулю 2^32).
    pub kernel_checksum: u32,
    /// Адрес массива записей E820.
    pub mem_map_addr: u64,
    /// Количество записей E820.
    pub mem_map_count: u32,
    /// Размер записи E820 (24).
    pub mem_map_entry_size: u32,
    /// Суммарный объём доступной памяти (тип 1) в байтах.
    pub total_memory_bytes: u64,
    /// Номер загрузочного диска BIOS (0x80 — первый жёсткий диск).
    pub boot_drive: u64,
    /// Физический адрес stage2.
    pub stage2_phys: u64,
    /// Размер stage2 в байтах.
    pub stage2_size: u64,
    /// Адрес текстового буфера VGA (0xB8000).
    pub vga_text_addr: u64,
    /// Число колонок текстового режима.
    pub screen_cols: u32,
    /// Число строк текстового режима.
    pub screen_rows: u32,
    /// Физический адрес загруженного модуля init (0x300000).
    pub init_phys: u64,
    /// Размер образа init в байтах.
    pub init_size: u64,
    /// Контрольная сумма образа init.
    pub init_checksum: u32,
    /// Физический адрес линейного фреймбуфера VBE (0 — текстовый VGA).
    pub fb_addr: u64,
    /// Байт в строке фреймбуфера (pitch).
    pub fb_pitch: u32,
    /// Ширина фреймбуфера в пикселях (0 — текстовый режим).
    pub fb_width: u32,
    /// Высота фреймбуфера в пикселях.
    pub fb_height: u32,
    /// Бит на пиксель (32).
    pub fb_bpp: u32,
}

impl BootInfo {
    /// Проверяет магию и версию протокола.
    pub fn is_valid(&self) -> bool {
        self.magic == BOOT_INFO_MAGIC && self.version == BOOT_INFO_VERSION
    }
}

/// Одна запись карты памяти E820 (формат BIOS INT 15h, EAX=0xE820).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct E820Entry {
    pub base: u64,
    pub length: u64,
    pub kind: u32,
    pub acpi_ext: u32,
}

impl E820Entry {
    /// Тип «доступная память».
    pub const KIND_USABLE: u32 = 1;
    /// Тип «память зарезервирована».
    pub const KIND_RESERVED: u32 = 2;

    pub fn is_usable(&self) -> bool {
        self.kind == Self::KIND_USABLE && self.length > 0
    }
}

/// Заголовок образа ядра (лежит в отдельном секторе перед ядром).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KernelHeader {
    pub magic: [u8; 8],
    pub version: u32,
    /// Смещение точки входа от `load_addr`.
    pub entry_offset: u32,
    /// Физический адрес загрузки.
    pub load_addr: u64,
    /// Размер образа в байтах.
    pub size: u64,
    /// Сумма всех байтов образа по модулю 2^32.
    pub checksum: u32,
    /// Флаги (пока 0).
    pub flags: u32,
}

impl KernelHeader {
    pub fn is_valid(&self) -> bool {
        self.magic == KERNEL_HDR_MAGIC && self.version == KERNEL_HDR_VERSION
    }
    pub fn is_init_module(&self) -> bool {
        self.magic == INIT_MODULE_MAGIC && self.version == INIT_MODULE_VERSION
    }
}

/// Заголовок пользовательской программы, хранящейся в AsterFS.
/// Сразу за заголовком идут `size` байт плоского образа, собранного под
/// `load_addr` (точка входа — первый байт образа).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ExeHeader {
    pub magic: [u8; 8],
    pub version: u32,
    pub header_size: u32,
    pub load_addr: u64,
    pub size: u64,
    pub checksum: u32,
    pub flags: u32,
}

impl ExeHeader {
    pub fn is_valid(&self) -> bool {
        self.magic == EXE_MAGIC
            && self.version == EXE_VERSION
            && self.header_size == EXE_HEADER_SIZE
    }
}
