//! Файловая система AsterFS в ядре: монтирование тома с диска (ATA PIO),
//! доступ к файлам и каталогам, загрузка пользовательских программ (AsterEXE).

use crate::ata::AtaDevice;
use crate::sync::IrqLock;
use alloc::string::String;
use alloc::vec::Vec;
use aster_boot_info::{EXE_HEADER_SIZE, EXE_MAGIC, EXE_VERSION, ExeHeader, USER_BASE};
use aster_fs::{AsterFs, Cred, FsError, FsStats};

pub type KernelFs = AsterFs<AtaDevice>;

static FS: IrqLock<Option<KernelFs>> = IrqLock::new(None);

/// Смонтировать AsterFS с диска. Возвращает метку тома и статистику.
pub fn init() -> Result<(String, FsStats), FsError> {
    let fs = KernelFs::mount(AtaDevice)?;
    let stats = fs.stats();
    let label = String::from(fs.label());
    *FS.lock() = Some(fs);
    Ok((label, stats))
}

/// Выполнить операцию над смонтированной ФС (прерывания на это время
/// запрещены блокировкой, чтобы ввод-вывод не прерывался).
pub fn with<R>(f: impl FnOnce(&mut KernelFs) -> R) -> Option<R> {
    let mut guard = FS.lock();
    guard.as_mut().map(f)
}

pub fn stats() -> Option<FsStats> {
    with(|fs| fs.stats())
}

/// Прочитать и проверить исполняемый файл AsterEXE из AsterFS.
/// Возвращает плоский образ программы (без заголовка).
pub fn load_program(path: &str) -> Result<Vec<u8>, String> {
    let data = with(|fs| fs.read_file(path, Cred::ROOT))
        .ok_or_else(|| String::from("AsterFS не смонтирована"))?
        .map_err(|e| String::from(e.message()))?;
    if data.len() < EXE_HEADER_SIZE as usize {
        return Err(String::from("файл слишком мал для AsterEXE"));
    }
    let mut hdr = ExeHeader {
        magic: [0; 8],
        version: 0,
        header_size: 0,
        load_addr: 0,
        size: 0,
        checksum: 0,
        flags: 0,
    };
    unsafe {
        core::ptr::copy_nonoverlapping(
            data.as_ptr(),
            &mut hdr as *mut ExeHeader as *mut u8,
            EXE_HEADER_SIZE as usize,
        );
    }
    if hdr.magic != EXE_MAGIC || hdr.version != EXE_VERSION || hdr.header_size != EXE_HEADER_SIZE {
        return Err(String::from("неверный заголовок AsterEXE"));
    }
    if hdr.load_addr != USER_BASE {
        return Err(String::from("адрес загрузки программы не совпадает с USER_BASE"));
    }
    let payload = &data[EXE_HEADER_SIZE as usize..];
    if payload.len() as u64 != hdr.size {
        return Err(String::from("размер программы не совпадает с заголовком"));
    }
    let mut sum = 0u32;
    for &b in payload {
        sum = sum.wrapping_add(b as u32);
    }
    if sum != hdr.checksum {
        return Err(String::from("контрольная сумма программы не совпала"));
    }
    Ok(payload.to_vec())
}

/// Самопроверка прав доступа AsterFS: посторонний (uid 2000) читает
/// общедоступный /readme.txt (0644), но не может его перезаписать; если
/// /secret.txt всё ещё имеет исходные права 0600 владельца uid 1000, то
/// владелец читает его, а посторонний получает отказ.
pub fn perm_selftest() -> bool {
    let owner = Cred { uid: 1000, gid: 1000 };
    let other = Cred { uid: 2000, gid: 2000 };
    let public_read = with(|fs| fs.read_file("/readme.txt", other)).map(|r| r.is_ok()).unwrap_or(false);
    let deny_write = with(|fs| fs.write_file("/readme.txt", b"x", other))
        .map(|r| r == Err(FsError::PermissionDenied))
        .unwrap_or(false);
    let secret_default = with(|fs| fs.stat("/secret.txt", Cred::ROOT))
        .map(|r| matches!(r, Ok((_, ino)) if ino.perms() == 0o600 && ino.uid == 1000))
        .unwrap_or(false);
    let secret_ok = if secret_default {
        let owner_ok = with(|fs| fs.read_file("/secret.txt", owner)).map(|r| r.is_ok()).unwrap_or(false);
        let other_denied = with(|fs| fs.read_file("/secret.txt", other))
            .map(|r| r == Err(FsError::PermissionDenied))
            .unwrap_or(false);
        owner_ok && other_denied
    } else {
        true
    };
    public_read && deny_write && secret_ok
}
