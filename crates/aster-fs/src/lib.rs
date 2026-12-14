//! AsterFS — собственная файловая система Aster OS (версия формата 1).
//!
//! Раскладка тома (блок 512 байт):
//!   блок 0                 суперблок (магия ASTRFS01, геометрия, счётчики)
//!   блок 1                 битовая карта занятых блоков (1 бит = 1 блок)
//!   блоки 2..65            таблица инодов: 128 инодов по 256 байт
//!   блоки data_start..     данные файлов и каталогов
//!
//! Инод: тип и права (mode), владелец uid/gid, размер, 12 прямых
//! указателей на блоки + один косвенный (128 указателей). Максимальный
//! размер файла — 140 блоков (70 КиБ).
//! Каталог — это файл, состоящий из записей DirEntry по 64 байта
//! (8 записей на блок): номер инода, длина имени, тип, имя до 56 байт.
//!
//! Крейт не зависит от железа: работа с диском идёт через трейт
//! `BlockDevice`, который реализует драйвер ATA PIO в ядре.

#![no_std]

extern crate alloc;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

pub const BLOCK_SIZE: usize = 512;
pub const FS_MAGIC: [u8; 8] = *b"ASTRFS01";
pub const FS_VERSION: u32 = 1;
pub const INODE_SIZE: usize = 256;
pub const DIRENT_SIZE: usize = 64;
pub const NAME_MAX: usize = 56;
pub const INODE_COUNT: u32 = 128;
pub const ROOT_INODE: u32 = 1;
/// Где на диске лежит том AsterFS (LBA первого блока) и сколько в нём блоков.
pub const FS_LBA: u32 = 768;
pub const FS_BLOCKS: u32 = 1536;
pub const DIRECT_BLOCKS: usize = 12;
pub const INDIRECT_ENTRIES: usize = BLOCK_SIZE / 4;
pub const MAX_FILE_BLOCKS: usize = DIRECT_BLOCKS + INDIRECT_ENTRIES;

pub const S_IFMT: u16 = 0xF000;
pub const S_IFDIR: u16 = 0x4000;
pub const S_IFREG: u16 = 0x8000;

pub const KIND_FILE: u8 = 1;
pub const KIND_DIR: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsError {
    Io,
    BadMagic,
    Unsupported,
    Corrupt,
    NotFound,
    NotDir,
    IsDir,
    Exists,
    NoSpace,
    NoInodes,
    NameTooLong,
    InvalidName,
    NotEmpty,
    PermissionDenied,
    TooBig,
}

impl FsError {
    pub fn message(self) -> &'static str {
        match self {
            FsError::Io => "ошибка ввода-вывода",
            FsError::BadMagic => "неверная сигнатура AsterFS",
            FsError::Unsupported => "неподдерживаемая версия или геометрия",
            FsError::Corrupt => "повреждённая структура",
            FsError::NotFound => "не найдено",
            FsError::NotDir => "не каталог",
            FsError::IsDir => "это каталог",
            FsError::Exists => "уже существует",
            FsError::NoSpace => "нет свободных блоков",
            FsError::NoInodes => "нет свободных инодов",
            FsError::NameTooLong => "слишком длинное имя",
            FsError::InvalidName => "недопустимое имя",
            FsError::NotEmpty => "каталог не пуст",
            FsError::PermissionDenied => "доступ запрещён",
            FsError::TooBig => "файл слишком велик",
        }
    }
}

/// Блочное устройство (512-байтные блоки тома).
pub trait BlockDevice {
    fn read_block(&mut self, block: u32, dst: &mut [u8]) -> Result<(), FsError>;
    fn write_block(&mut self, block: u32, src: &[u8]) -> Result<(), FsError>;
    /// Сбросить кэши устройства на носитель.
    fn sync(&mut self) {}
}

/// Пользователь для проверки прав доступа.
#[derive(Clone, Copy)]
pub struct Cred {
    pub uid: u16,
    pub gid: u16,
}

impl Cred {
    pub const ROOT: Cred = Cred { uid: 0, gid: 0 };
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Superblock {
    pub magic: [u8; 8],
    pub version: u32,
    pub block_size: u32,
    pub total_blocks: u32,
    pub inode_count: u32,
    pub data_start: u32,
    pub root_inode: u32,
    pub free_blocks: u32,
    pub free_inodes: u32,
    pub bitmap_start: u32,
    pub bitmap_blocks: u32,
    pub inode_start: u32,
    pub inode_blocks: u32,
    pub checksum: u32,
    pub label: [u8; 32],
    pub reserved: [u32; 105],
}

const _: () = assert!(core::mem::size_of::<Superblock>() == BLOCK_SIZE);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Inode {
    pub mode: u16,
    pub uid: u16,
    pub gid: u16,
    pub nlink: u16,
    pub size: u32,
    pub blocks: u32,
    pub flags: u32,
    pub direct: [u32; DIRECT_BLOCKS],
    pub indirect: u32,
    pub reserved: [u32; 46],
}

const _: () = assert!(core::mem::size_of::<Inode>() == INODE_SIZE);
const _: () = assert!(DIRECT_BLOCKS * 4 + 46 * 4 + 24 == INODE_SIZE);

impl Inode {
    pub const EMPTY: Inode = Inode {
        mode: 0,
        uid: 0,
        gid: 0,
        nlink: 0,
        size: 0,
        blocks: 0,
        flags: 0,
        direct: [0; DIRECT_BLOCKS],
        indirect: 0,
        reserved: [0; 46],
    };

    pub fn is_dir(&self) -> bool {
        self.mode & S_IFMT == S_IFDIR
    }

    pub fn is_file(&self) -> bool {
        self.mode & S_IFMT == S_IFREG
    }

    pub fn is_used(&self) -> bool {
        self.mode & S_IFMT != 0
    }

    pub fn perms(&self) -> u16 {
        self.mode & 0o777
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DirEntry {
    pub inode: u32,
    pub name_len: u8,
    pub kind: u8,
    pub reserved: u16,
    pub name: [u8; NAME_MAX],
}

const _: () = assert!(core::mem::size_of::<DirEntry>() == DIRENT_SIZE);

impl DirEntry {
    pub const EMPTY: DirEntry = DirEntry {
        inode: 0,
        name_len: 0,
        kind: 0,
        reserved: 0,
        name: [0; NAME_MAX],
    };

    fn from_bytes(b: &[u8]) -> DirEntry {
        let mut e = DirEntry::EMPTY;
        unsafe {
            core::ptr::copy_nonoverlapping(b.as_ptr(), &mut e as *mut DirEntry as *mut u8, DIRENT_SIZE);
        }
        e
    }

    fn as_bytes(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self as *const DirEntry as *const u8, DIRENT_SIZE) }
    }

    pub fn name_str(&self) -> &str {
        let len = (self.name_len as usize).min(NAME_MAX);
        core::str::from_utf8(&self.name[..len]).unwrap_or("?")
    }
}

/// Запись каталога с данными инода (для ls/stat).
pub struct DirEntryInfo {
    pub ino: u32,
    pub name: String,
    pub kind: u8,
    pub size: u32,
    pub mode: u16,
    pub uid: u16,
    pub gid: u16,
}

#[derive(Clone, Copy)]
pub struct FsStats {
    pub total_blocks: u32,
    pub free_blocks: u32,
    pub used_blocks: u32,
    pub inode_count: u32,
    pub free_inodes: u32,
    pub data_start: u32,
    pub block_size: u32,
}

pub struct AsterFs<D: BlockDevice> {
    dev: D,
    sb: Superblock,
    bitmap: Vec<u8>,
    inodes: Vec<Inode>,
}

fn checksum_words(words: &[u8]) -> u32 {
    let mut sum = 0u32;
    let mut i = 0;
    while i + 4 <= words.len() {
        let w = u32::from_le_bytes([words[i], words[i + 1], words[i + 2], words[i + 3]]);
        sum = sum.wrapping_add(w);
        i += 4;
    }
    sum
}

fn read_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn write_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn path_components(path: &str) -> Result<(), FsError> {
    if !path.starts_with('/') {
        return Err(FsError::InvalidName);
    }
    Ok(())
}

fn valid_name(name: &str) -> Result<(), FsError> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || name == "." || name == ".." {
        return Err(FsError::InvalidName);
    }
    if bytes.len() > NAME_MAX {
        return Err(FsError::NameTooLong);
    }
    if bytes.iter().any(|&b| b == 0 || b == b'/') {
        return Err(FsError::InvalidName);
    }
    Ok(())
}

impl<D: BlockDevice> AsterFs<D> {
    /// Смонтировать файловую систему: прочитать суперблок, битовую карту
    /// и таблицу инодов в память.
    pub fn mount(mut dev: D) -> Result<Self, FsError> {
        let mut buf = [0u8; BLOCK_SIZE];
        dev.read_block(0, &mut buf)?;
        let mut sb = Superblock {
            magic: [0; 8],
            version: 0,
            block_size: 0,
            total_blocks: 0,
            inode_count: 0,
            data_start: 0,
            root_inode: 0,
            free_blocks: 0,
            free_inodes: 0,
            bitmap_start: 0,
            bitmap_blocks: 0,
            inode_start: 0,
            inode_blocks: 0,
            checksum: 0,
            label: [0; 32],
            reserved: [0; 105],
        };
        unsafe {
            core::ptr::copy_nonoverlapping(buf.as_ptr(), &mut sb as *mut Superblock as *mut u8, BLOCK_SIZE);
        }
        if sb.magic != FS_MAGIC {
            return Err(FsError::BadMagic);
        }
        if sb.version != FS_VERSION || sb.block_size as usize != BLOCK_SIZE {
            return Err(FsError::Unsupported);
        }
        if checksum_words(&buf[..56]) != sb.checksum {
            return Err(FsError::Corrupt);
        }
        if sb.total_blocks < sb.data_start
            || sb.bitmap_blocks == 0
            || sb.inode_blocks == 0
            || sb.root_inode == 0
            || sb.root_inode >= sb.inode_count
            || sb.inode_count as usize * INODE_SIZE != sb.inode_blocks as usize * BLOCK_SIZE
            || sb.total_blocks as usize > sb.bitmap_blocks as usize * BLOCK_SIZE * 8
            || sb.data_start >= sb.total_blocks
            || sb.bitmap_start == 0
            || sb.inode_start == 0
        {
            return Err(FsError::Corrupt);
        }

        let mut bitmap = vec![0u8; sb.bitmap_blocks as usize * BLOCK_SIZE];
        for i in 0..sb.bitmap_blocks as usize {
            dev.read_block(sb.bitmap_start + i as u32, &mut bitmap[i * BLOCK_SIZE..(i + 1) * BLOCK_SIZE])?;
        }

        let mut inode_bytes = vec![0u8; sb.inode_blocks as usize * BLOCK_SIZE];
        for i in 0..sb.inode_blocks as usize {
            dev.read_block(sb.inode_start + i as u32, &mut inode_bytes[i * BLOCK_SIZE..(i + 1) * BLOCK_SIZE])?;
        }
        let mut inodes = Vec::with_capacity(sb.inode_count as usize);
        for i in 0..sb.inode_count as usize {
            let mut ino = Inode::EMPTY;
            unsafe {
                core::ptr::copy_nonoverlapping(
                    inode_bytes[i * INODE_SIZE..].as_ptr(),
                    &mut ino as *mut Inode as *mut u8,
                    INODE_SIZE,
                );
            }
            inodes.push(ino);
        }
        let root = inodes[sb.root_inode as usize];
        if !root.is_dir() {
            return Err(FsError::Corrupt);
        }
        Ok(AsterFs { dev, sb, bitmap, inodes })
    }

    pub fn stats(&self) -> FsStats {
        FsStats {
            total_blocks: self.sb.total_blocks,
            free_blocks: self.sb.free_blocks,
            used_blocks: self.sb.total_blocks.saturating_sub(self.sb.free_blocks),
            inode_count: self.sb.inode_count,
            free_inodes: self.sb.free_inodes,
            data_start: self.sb.data_start,
            block_size: self.sb.block_size,
        }
    }

    pub fn label(&self) -> &str {
        let end = self.sb.label.iter().position(|&b| b == 0).unwrap_or(self.sb.label.len());
        core::str::from_utf8(&self.sb.label[..end]).unwrap_or("AsterFS")
    }

    fn read_block(&mut self, block: u32, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), FsError> {
        if block >= self.sb.total_blocks {
            return Err(FsError::Corrupt);
        }
        self.dev.read_block(block, buf)?;
        Ok(())
    }

    fn write_block(&mut self, block: u32, buf: &[u8; BLOCK_SIZE]) -> Result<(), FsError> {
        if block >= self.sb.total_blocks {
            return Err(FsError::Corrupt);
        }
        self.dev.write_block(block, buf)
    }

    fn bit_get(&self, block: u32) -> bool {
        let i = block as usize;
        self.bitmap[i / 8] & (1 << (i % 8)) != 0
    }

    fn bit_set(&mut self, block: u32, used: bool) {
        let i = block as usize;
        if used {
            self.bitmap[i / 8] |= 1 << (i % 8);
        } else {
            self.bitmap[i / 8] &= !(1 << (i % 8));
        }
    }

    fn alloc_block(&mut self) -> Result<u32, FsError> {
        for b in self.sb.data_start..self.sb.total_blocks {
            if !self.bit_get(b) {
                self.bit_set(b, true);
                self.sb.free_blocks = self.sb.free_blocks.saturating_sub(1);
                return Ok(b);
            }
        }
        Err(FsError::NoSpace)
    }

    fn free_block(&mut self, block: u32) {
        if block >= self.sb.data_start && block < self.sb.total_blocks && self.bit_get(block) {
            self.bit_set(block, false);
            self.sb.free_blocks += 1;
        }
    }

    fn get_inode(&self, ino: u32) -> Result<Inode, FsError> {
        if ino == 0 || ino >= self.sb.inode_count {
            return Err(FsError::Corrupt);
        }
        let i = self.inodes[ino as usize];
        if !i.is_used() {
            return Err(FsError::NotFound);
        }
        Ok(i)
    }

    fn put_inode(&mut self, ino: u32, inode: Inode) -> Result<(), FsError> {
        if ino == 0 || ino >= self.sb.inode_count {
            return Err(FsError::Corrupt);
        }
        self.inodes[ino as usize] = inode;
        let per_block = BLOCK_SIZE / INODE_SIZE; // 2
        let first = (ino as usize / per_block) * per_block;
        let mut buf = [0u8; BLOCK_SIZE];
        for k in 0..per_block {
            let cur = self.inodes[first + k];
            unsafe {
                core::ptr::copy_nonoverlapping(
                    &cur as *const Inode as *const u8,
                    buf[k * INODE_SIZE..].as_mut_ptr(),
                    INODE_SIZE,
                );
            }
        }
        let block = self.sb.inode_start + (ino as usize / per_block) as u32;
        self.write_block(block, &buf)
    }

    fn alloc_inode(&mut self) -> Result<u32, FsError> {
        for ino in 1..self.sb.inode_count {
            if !self.inodes[ino as usize].is_used() {
                self.sb.free_inodes = self.sb.free_inodes.saturating_sub(1);
                return Ok(ino);
            }
        }
        Err(FsError::NoInodes)
    }

    fn flush_bitmap(&mut self) -> Result<(), FsError> {
        let bs = BLOCK_SIZE;
        for i in 0..self.sb.bitmap_blocks as usize {
            let mut buf = [0u8; BLOCK_SIZE];
            let src = &self.bitmap[i * bs..(i + 1) * bs];
            buf.copy_from_slice(src);
            self.write_block(self.sb.bitmap_start + i as u32, &buf)?;
        }
        Ok(())
    }

    fn flush_super(&mut self) -> Result<(), FsError> {
        let mut buf = [0u8; BLOCK_SIZE];
        unsafe {
            core::ptr::copy_nonoverlapping(&self.sb as *const Superblock as *const u8, buf.as_mut_ptr(), BLOCK_SIZE);
        }
        let sum = checksum_words(&buf[..56]);
        self.sb.checksum = sum;
        write_u32(&mut buf, 56, sum);
        self.write_block(0, &buf)
    }

    fn commit(&mut self) -> Result<(), FsError> {
        self.flush_bitmap()?;
        self.flush_super()?;
        self.dev.sync();
        Ok(())
    }

    /// Найти физический блок по логическому номеру в иноде.
    fn inode_block(&mut self, inode: &Inode, logical: u32) -> Result<Option<u32>, FsError> {
        let l = logical as usize;
        if l < DIRECT_BLOCKS {
            let b = inode.direct[l];
            return Ok(if b == 0 { None } else { Some(b) });
        }
        let idx = l - DIRECT_BLOCKS;
        if idx >= INDIRECT_ENTRIES || inode.indirect == 0 {
            return Ok(None);
        }
        let mut buf = [0u8; BLOCK_SIZE];
        self.read_block(inode.indirect, &mut buf)?;
        let b = read_u32(&buf, idx * 4);
        Ok(if b == 0 { None } else { Some(b) })
    }

    fn ensure_block(&mut self, ino: u32, logical: u32) -> Result<u32, FsError> {
        if logical as usize >= MAX_FILE_BLOCKS {
            return Err(FsError::TooBig);
        }
        let mut inode = self.get_inode(ino)?;
        if let Some(b) = self.inode_block(&inode, logical)? {
            return Ok(b);
        }
        let zero = [0u8; BLOCK_SIZE];
        let l = logical as usize;
        if l < DIRECT_BLOCKS {
            let b = self.alloc_block()?;
            self.write_block(b, &zero)?;
            inode.direct[l] = b;
            inode.blocks += 1;
            self.put_inode(ino, inode)?;
            return Ok(b);
        }
        let idx = l - DIRECT_BLOCKS;
        if inode.indirect == 0 {
            let ib = self.alloc_block()?;
            self.write_block(ib, &zero)?;
            inode.indirect = ib;
            self.put_inode(ino, inode)?;
        }
        let mut ibuf = [0u8; BLOCK_SIZE];
        self.read_block(inode.indirect, &mut ibuf)?;
        let existing = read_u32(&ibuf, idx * 4);
        if existing != 0 {
            return Ok(existing);
        }
        let b = self.alloc_block()?;
        self.write_block(b, &zero)?;
        write_u32(&mut ibuf, idx * 4, b);
        self.write_block(inode.indirect, &ibuf)?;
        inode.blocks += 1;
        self.put_inode(ino, inode)?;
        Ok(b)
    }

    /// Освободить все блоки данных инода (прямые и косвенные).
    fn free_inode_blocks(&mut self, inode: &mut Inode) -> Result<(), FsError> {
        for i in 0..DIRECT_BLOCKS {
            if inode.direct[i] != 0 {
                let b = inode.direct[i];
                inode.direct[i] = 0;
                self.free_block(b);
            }
        }
        if inode.indirect != 0 {
            let mut buf = [0u8; BLOCK_SIZE];
            if self.read_block(inode.indirect, &mut buf).is_ok() {
                for i in 0..INDIRECT_ENTRIES {
                    let b = read_u32(&buf, i * 4);
                    if b != 0 {
                        self.free_block(b);
                    }
                }
            }
            let ib = inode.indirect;
            inode.indirect = 0;
            self.free_block(ib);
        }
        inode.blocks = 0;
        inode.size = 0;
        Ok(())
    }

    fn make_entry(name: &str, ino: u32, kind: u8) -> Result<DirEntry, FsError> {
        valid_name(name)?;
        let mut e = DirEntry::EMPTY;
        e.inode = ino;
        e.kind = kind;
        let bytes = name.as_bytes();
        e.name_len = bytes.len() as u8;
        e.name[..bytes.len()].copy_from_slice(bytes);
        Ok(e)
    }

    /// Прочитать все занятые записи каталога.
    fn dir_entries_raw(&mut self, dir_ino: u32) -> Result<Vec<DirEntry>, FsError> {
        let inode = self.get_inode(dir_ino)?;
        if !inode.is_dir() {
            return Err(FsError::NotDir);
        }
        let nblocks = inode.size.div_ceil(BLOCK_SIZE as u32);
        let mut out = Vec::new();
        for i in 0..nblocks {
            let Some(b) = self.inode_block(&inode, i)? else {
                continue;
            };
            let mut buf = [0u8; BLOCK_SIZE];
            self.read_block(b, &mut buf)?;
            for slot in 0..BLOCK_SIZE / DIRENT_SIZE {
                let e = DirEntry::from_bytes(&buf[slot * DIRENT_SIZE..(slot + 1) * DIRENT_SIZE]);
                if e.inode != 0 && e.name_len as usize <= NAME_MAX {
                    out.push(e);
                }
            }
        }
        Ok(out)
    }

    fn dir_find(&mut self, dir_ino: u32, name: &str) -> Result<Option<u32>, FsError> {
        let inode = self.get_inode(dir_ino)?;
        if !inode.is_dir() {
            return Err(FsError::NotDir);
        }
        for e in self.dir_entries_raw(dir_ino)? {
            if e.name_str() == name {
                return Ok(Some(e.inode));
            }
        }
        Ok(None)
    }

    fn dir_add(&mut self, dir_ino: u32, name: &str, child_ino: u32, kind: u8) -> Result<(), FsError> {
        let entry = Self::make_entry(name, child_ino, kind)?;
        let mut inode = self.get_inode(dir_ino)?;
        if !inode.is_dir() {
            return Err(FsError::NotDir);
        }
        let nblocks = inode.size.div_ceil(BLOCK_SIZE as u32);
        let mut buf = [0u8; BLOCK_SIZE];
        let per_block = BLOCK_SIZE / DIRENT_SIZE;
        for i in 0..nblocks {
            let Some(b) = self.inode_block(&inode, i)? else {
                continue;
            };
            self.read_block(b, &mut buf)?;
            for slot in 0..per_block {
                let off = slot * DIRENT_SIZE;
                if read_u32(&buf, off) == 0 {
                    buf[off..off + DIRENT_SIZE].copy_from_slice(entry.as_bytes());
                    self.write_block(b, &buf)?;
                    return Ok(());
                }
            }
        }
        // Нет свободного места — добавляем новый блок каталога.
        let logical = inode.size / BLOCK_SIZE as u32;
        let b = self.ensure_block(dir_ino, logical)?;
        inode = self.get_inode(dir_ino)?;
        inode.size = (logical + 1) * BLOCK_SIZE as u32;
        self.put_inode(dir_ino, inode)?;
        let mut nb = [0u8; BLOCK_SIZE];
        nb[..DIRENT_SIZE].copy_from_slice(entry.as_bytes());
        self.write_block(b, &nb)?;
        Ok(())
    }

    fn dir_remove(&mut self, dir_ino: u32, name: &str) -> Result<u32, FsError> {
        let inode = self.get_inode(dir_ino)?;
        if !inode.is_dir() {
            return Err(FsError::NotDir);
        }
        let nblocks = inode.size.div_ceil(BLOCK_SIZE as u32);
        let mut buf = [0u8; BLOCK_SIZE];
        for i in 0..nblocks {
            let Some(b) = self.inode_block(&inode, i)? else {
                continue;
            };
            self.read_block(b, &mut buf)?;
            for slot in 0..BLOCK_SIZE / DIRENT_SIZE {
                let off = slot * DIRENT_SIZE;
                let e = DirEntry::from_bytes(&buf[off..off + DIRENT_SIZE]);
                if e.inode != 0 && e.name_str() == name {
                    let child = e.inode;
                    for byte in &mut buf[off..off + DIRENT_SIZE] {
                        *byte = 0;
                    }
                    self.write_block(b, &buf)?;
                    return Ok(child);
                }
            }
        }
        Err(FsError::NotFound)
    }

    fn check_perm(inode: &Inode, cred: Cred, want: u16) -> Result<(), FsError> {
        let bits = if cred.uid == 0 {
            7
        } else if cred.uid == inode.uid {
            (inode.mode >> 6) & 7
        } else if cred.gid == inode.gid {
            (inode.mode >> 3) & 7
        } else {
            inode.mode & 7
        };
        if bits & want == want {
            Ok(())
        } else {
            Err(FsError::PermissionDenied)
        }
    }

    /// Разобрать путь и вернуть (инод, родительский инод, имя) для
    /// последнего компонента. Для корня родитель = 0.
    fn resolve_parent(&mut self, path: &str, cred: Cred) -> Result<(u32, u32, String), FsError> {
        path_components(path)?;
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() {
            return Err(FsError::InvalidName);
        }
        let (parent_path, name) = match trimmed.rfind('/') {
            Some(0) => ("/", &trimmed[1..]),
            Some(i) => (&trimmed[..i], &trimmed[i + 1..]),
            None => return Err(FsError::InvalidName),
        };
        valid_name(name)?;
        let parent = self.lookup(parent_path, cred)?;
        let pinode = self.get_inode(parent)?;
        if !pinode.is_dir() {
            return Err(FsError::NotDir);
        }
        Ok((parent, parent, String::from(name)))
    }

    /// Найти инод по абсолютному пути.
    pub fn lookup(&mut self, path: &str, cred: Cred) -> Result<u32, FsError> {
        path_components(path)?;
        let root = self.sb.root_inode;
        let mut cur = root;
        let mut stack: Vec<u32> = Vec::new();
        for comp in path.split('/') {
            if comp.is_empty() || comp == "." {
                continue;
            }
            if comp == ".." {
                cur = stack.pop().unwrap_or(root);
                continue;
            }
            if comp.len() > NAME_MAX {
                return Err(FsError::NameTooLong);
            }
            let inode = self.get_inode(cur)?;
            if !inode.is_dir() {
                return Err(FsError::NotDir);
            }
            Self::check_perm(&inode, cred, 1)?;
            match self.dir_find(cur, comp)? {
                Some(child) => {
                    stack.push(cur);
                    cur = child;
                }
                None => return Err(FsError::NotFound),
            }
        }
        Ok(cur)
    }

    pub fn stat(&mut self, path: &str, cred: Cred) -> Result<(u32, Inode), FsError> {
        let ino = self.lookup(path, cred)?;
        let inode = self.get_inode(ino)?;
        Ok((ino, inode))
    }

    pub fn read_dir(&mut self, path: &str, cred: Cred) -> Result<Vec<DirEntryInfo>, FsError> {
        let ino = self.lookup(path, cred)?;
        let dir = self.get_inode(ino)?;
        if !dir.is_dir() {
            return Err(FsError::NotDir);
        }
        Self::check_perm(&dir, cred, 4)?;
        let raw = self.dir_entries_raw(ino)?;
        let mut out = Vec::new();
        for e in raw {
            let child = self.inodes[e.inode as usize];
            if !child.is_used() {
                continue;
            }
            out.push(DirEntryInfo {
                ino: e.inode,
                name: String::from(e.name_str()),
                kind: e.kind,
                size: child.size,
                mode: child.mode,
                uid: child.uid,
                gid: child.gid,
            });
        }
        Ok(out)
    }

    pub fn read_file(&mut self, path: &str, cred: Cred) -> Result<Vec<u8>, FsError> {
        let ino = self.lookup(path, cred)?;
        let inode = self.get_inode(ino)?;
        if inode.is_dir() {
            return Err(FsError::IsDir);
        }
        Self::check_perm(&inode, cred, 4)?;
        self.read_inode_data(ino, &inode)
    }

    fn read_inode_data(&mut self, _ino: u32, inode: &Inode) -> Result<Vec<u8>, FsError> {
        let size = inode.size as usize;
        if size as u64 > (MAX_FILE_BLOCKS * BLOCK_SIZE) as u64 {
            return Err(FsError::Corrupt);
        }
        let mut out = vec![0u8; size];
        let nblocks = size.div_ceil(BLOCK_SIZE);
        let mut buf = [0u8; BLOCK_SIZE];
        for i in 0..nblocks {
            let Some(b) = self.inode_block(inode, i as u32)? else {
                return Err(FsError::Corrupt);
            };
            self.read_block(b, &mut buf)?;
            let start = i * BLOCK_SIZE;
            let len = (size - start).min(BLOCK_SIZE);
            out[start..start + len].copy_from_slice(&buf[..len]);
        }
        Ok(out)
    }

    /// Записать файл: перезаписать существующий (права не меняются) или
    /// создать новый с правом 0644 от имени пользователя из `cred`.
    pub fn write_file(&mut self, path: &str, data: &[u8], cred: Cred) -> Result<(), FsError> {
        let nblocks = data.len().div_ceil(BLOCK_SIZE);
        if nblocks > MAX_FILE_BLOCKS {
            return Err(FsError::TooBig);
        }
        let (parent, name) = {
            let (p, _, n) = self.resolve_parent(path, cred)?;
            (p, n)
        };
        let pinode = self.get_inode(parent)?;
        Self::check_perm(&pinode, cred, 2 | 1)?;
        let existing = self.dir_find(parent, &name)?;
        let ino = match existing {
            Some(ino) => {
                let inode = self.get_inode(ino)?;
                if inode.is_dir() {
                    return Err(FsError::IsDir);
                }
                Self::check_perm(&inode, cred, 2)?;
                // Очистить старое содержимое.
                let mut old = inode;
                self.free_inode_blocks(&mut old)?;
                self.put_inode(ino, old)?;
                ino
            }
            None => {
                let ino = self.alloc_inode()?;
                let inode = Inode {
                    mode: S_IFREG | 0o644,
                    uid: cred.uid,
                    gid: cred.gid,
                    nlink: 1,
                    size: 0,
                    blocks: 0,
                    flags: 0,
                    direct: [0; DIRECT_BLOCKS],
                    indirect: 0,
                    reserved: [0; 46],
                };
                self.put_inode(ino, inode)?;
                if let Err(e) = self.dir_add(parent, &name, ino, KIND_FILE) {
                    let mut empty = Inode::EMPTY;
                    empty.mode = 0;
                    let _ = self.put_inode(ino, empty);
                    self.sb.free_inodes += 1;
                    return Err(e);
                }
                ino
            }
        };

        // Записать данные по блокам.
        let mut buf = [0u8; BLOCK_SIZE];
        for i in 0..nblocks {
            let b = self.ensure_block(ino, i as u32)?;
            let start = i * BLOCK_SIZE;
            let len = (data.len() - start).min(BLOCK_SIZE);
            for byte in &mut buf {
                *byte = 0;
            }
            buf[..len].copy_from_slice(&data[start..start + len]);
            self.write_block(b, &buf)?;
        }
        let mut inode = self.get_inode(ino)?;
        inode.size = data.len() as u32;
        self.put_inode(ino, inode)?;
        self.commit()
    }

    pub fn mkdir(&mut self, path: &str, cred: Cred, mode: u16) -> Result<u32, FsError> {
        let (parent, name) = {
            let (p, _, n) = self.resolve_parent(path, cred)?;
            (p, n)
        };
        let pinode = self.get_inode(parent)?;
        Self::check_perm(&pinode, cred, 2 | 1)?;
        if self.dir_find(parent, &name)?.is_some() {
            return Err(FsError::Exists);
        }
        let ino = self.alloc_inode()?;
        let inode = Inode {
            mode: S_IFDIR | (mode & 0o777),
            uid: cred.uid,
            gid: cred.gid,
            nlink: 1,
            size: 0,
            blocks: 0,
            flags: 0,
            direct: [0; DIRECT_BLOCKS],
            indirect: 0,
            reserved: [0; 46],
        };
        self.put_inode(ino, inode)?;
        if let Err(e) = self.dir_add(parent, &name, ino, KIND_DIR) {
            let empty = Inode::EMPTY;
            let _ = self.put_inode(ino, empty);
            self.sb.free_inodes += 1;
            return Err(e);
        }
        self.commit()?;
        Ok(ino)
    }

    pub fn unlink(&mut self, path: &str, cred: Cred) -> Result<(), FsError> {
        let trimmed = path.trim_end_matches('/');
        if trimmed == "" || trimmed == "/" {
            return Err(FsError::PermissionDenied);
        }
        let (parent, name) = {
            let (p, _, n) = self.resolve_parent(path, cred)?;
            (p, n)
        };
        let pinode = self.get_inode(parent)?;
        Self::check_perm(&pinode, cred, 2 | 1)?;
        let ino = self.dir_find(parent, &name)?.ok_or(FsError::NotFound)?;
        let mut inode = self.get_inode(ino)?;
        if inode.is_dir() && !self.dir_entries_raw(ino)?.is_empty() {
            return Err(FsError::NotEmpty);
        }
        self.dir_remove(parent, &name)?;
        self.free_inode_blocks(&mut inode)?;
        if inode.is_dir() {
            inode.mode = 0;
        }
        inode.nlink = inode.nlink.saturating_sub(1);
        if inode.nlink == 0 {
            let empty = Inode::EMPTY;
            self.put_inode(ino, empty)?;
            self.sb.free_inodes += 1;
        } else {
            self.put_inode(ino, inode)?;
        }
        self.commit()
    }

    pub fn chmod(&mut self, path: &str, cred: Cred, mode: u16) -> Result<(), FsError> {
        let ino = self.lookup(path, cred)?;
        let mut inode = self.get_inode(ino)?;
        if cred.uid != 0 && cred.uid != inode.uid {
            return Err(FsError::PermissionDenied);
        }
        inode.mode = (inode.mode & S_IFMT) | (mode & 0o777);
        self.put_inode(ino, inode)?;
        self.commit()
    }
}

/// Текстовое представление mode: `-rwxr-xr-x` или `drwxr-xr-x`.
pub fn mode_string(mode: u16) -> [u8; 10] {
    let mut out = [b'-'; 10];
    out[0] = if mode & S_IFMT == S_IFDIR { b'd' } else { b'-' };
    let classes = [(mode >> 6) & 7, (mode >> 3) & 7, mode & 7];
    let letters = [b'r', b'w', b'x'];
    for (ci, bits) in classes.iter().enumerate() {
        for (bi, letter) in letters.iter().enumerate() {
            if bits & (4 >> bi) != 0 {
                out[1 + ci * 3 + bi] = *letter;
            }
        }
    }
    out
}
