//! Драйвер ATA PIO (LBA28, опрос статуса) для чтения и записи секторов
//! файловой системы AsterFS на ведущем устройстве primary IDE-канала.

use aster_console::{inb, inw, outb, outw};
use aster_fs::{BlockDevice, FsError, BLOCK_SIZE, FS_BLOCKS, FS_LBA};

const BASE: u16 = 0x1F0;
const CTRL: u16 = 0x3F6;

fn delay_400ns() {
    unsafe {
        for _ in 0..4 {
            let _ = inb(CTRL);
        }
    }
}

fn wait_not_busy() -> bool {
    for _ in 0..2_000_000 {
        let st = unsafe { inb(BASE + 7) };
        if st == 0xFF {
            return false;
        }
        if st & 0x80 == 0 {
            return true;
        }
    }
    false
}

fn wait_drq() -> Result<(), ()> {
    for _ in 0..4_000_000 {
        let st = unsafe { inb(BASE + 7) };
        if st & 0x80 != 0 {
            continue;
        }
        if st & 0x21 != 0 {
            return Err(());
        }
        if st & 0x08 != 0 {
            return Ok(());
        }
    }
    Err(())
}

fn check_err() -> Result<(), ()> {
    let st = unsafe { inb(BASE + 7) };
    if st & 0x01 != 0 {
        Err(())
    } else {
        Ok(())
    }
}

fn read_sectors(mut lba: u32, mut count: u32, dst: &mut [u8]) -> Result<(), ()> {
    if dst.len() < count as usize * 512 {
        return Err(());
    }
    if !wait_not_busy() {
        return Err(());
    }
    let mut off = 0usize;
    unsafe {
        while count > 0 {
            let chunk = count.min(128) as u8;
            outb(BASE + 6, 0xE0 | ((lba >> 24) & 0x0F) as u8);
            delay_400ns();
            outb(BASE + 2, chunk);
            outb(BASE + 3, (lba & 0xFF) as u8);
            outb(BASE + 4, ((lba >> 8) & 0xFF) as u8);
            outb(BASE + 5, ((lba >> 16) & 0xFF) as u8);
            outb(BASE + 7, 0x20);
            for _ in 0..chunk {
                wait_drq()?;
                for _ in 0..256 {
                    let w = inw(BASE);
                    dst[off] = (w & 0xFF) as u8;
                    dst[off + 1] = (w >> 8) as u8;
                    off += 2;
                }
                delay_400ns();
            }
            lba += chunk as u32;
            count -= chunk as u32;
        }
    }
    Ok(())
}

fn write_sectors(mut lba: u32, mut count: u32, src: &[u8]) -> Result<(), ()> {
    if src.len() < count as usize * 512 {
        return Err(());
    }
    if !wait_not_busy() {
        return Err(());
    }
    let mut off = 0usize;
    unsafe {
        while count > 0 {
            let chunk = count.min(128) as u8;
            outb(BASE + 6, 0xE0 | ((lba >> 24) & 0x0F) as u8);
            delay_400ns();
            outb(BASE + 2, chunk);
            outb(BASE + 3, (lba & 0xFF) as u8);
            outb(BASE + 4, ((lba >> 8) & 0xFF) as u8);
            outb(BASE + 5, ((lba >> 16) & 0xFF) as u8);
            outb(BASE + 7, 0x30); // WRITE SECTORS
            for _ in 0..chunk {
                wait_drq()?;
                for _ in 0..256 {
                    let w = u16::from_le_bytes([src[off], src[off + 1]]);
                    outw(BASE, w);
                    off += 2;
                }
                delay_400ns();
            }
            lba += chunk as u32;
            count -= chunk as u32;
        }
        delay_400ns();
        if !wait_not_busy() {
            return Err(());
        }
        check_err()?;
    }
    Ok(())
}

fn flush_cache() -> Result<(), ()> {
    unsafe {
        outb(BASE + 6, 0xE0);
        delay_400ns();
        outb(BASE + 7, 0xE7); // FLUSH CACHE
        delay_400ns();
    }
    if !wait_not_busy() {
        return Err(());
    }
    check_err()
}

/// Блочное устройство AsterFS поверх ATA PIO.
pub struct AtaDevice;

impl BlockDevice for AtaDevice {
    fn read_block(&mut self, block: u32, dst: &mut [u8]) -> Result<(), FsError> {
        if dst.len() < BLOCK_SIZE || block >= FS_BLOCKS {
            return Err(FsError::Io);
        }
        read_sectors(FS_LBA + block, 1, dst).map_err(|_| FsError::Io)
    }

    fn write_block(&mut self, block: u32, src: &[u8]) -> Result<(), FsError> {
        if src.len() < BLOCK_SIZE || block >= FS_BLOCKS {
            return Err(FsError::Io);
        }
        write_sectors(FS_LBA + block, 1, src).map_err(|_| FsError::Io)
    }

    fn sync(&mut self) {
        let _ = flush_cache();
    }
}
