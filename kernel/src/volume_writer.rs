//! Exclusive export to the optional third virtio disk. Called under the kernel lock.
use crate::blk::{self, LAB_VOLUME, SECTOR};
use crate::caps::{Handle, Object, rights};
use crate::process::{Process, cap_error, with_current};
use crate::{sysabi, uaccess};
use core::sync::atomic::{AtomicU8, Ordering::SeqCst};

const FREE: u8 = 0;
const OPEN: u8 = 1;
const MODIFIED: u8 = 2;
const FINISHED: u8 = 3;
static STATE: AtomicU8 = AtomicU8::new(FREE);

pub(super) fn busy() -> bool {
    STATE.load(SeqCst) != FREE
}

pub(crate) fn release() {
    // An incomplete operation may have changed allocation metadata. Reopen only
    // after remounting and checking the image, including when the writer died.
    if STATE.swap(FREE, SeqCst) == MODIFIED {
        super::VOLUME_EJECTED.store(true, SeqCst);
    }
}

pub(super) fn holds_writer(process: &Process, raw: u64) -> bool {
    sysabi::handle(raw)
        .is_some_and(|h| process.caps.require(Handle(h), rights::WRITE) == Ok(Object::VolumeWriter))
}

pub(super) fn control(raw: u64, operation: u64) -> u64 {
    super::done(with_current(|process| {
        let h = sysabi::handle(raw).ok_or(sysabi::EBADF)?;
        let object = process
            .caps
            .require(Handle(h), rights::WRITE)
            .map_err(|e| 0u64.wrapping_sub(cap_error(e)))?;
        match (operation, object) {
            (0, Object::Volume) => {
                super::lab_volume_size()?;
                if !cfg!(feature = "lab-volume-write") || !blk::durable_writes(LAB_VOLUME) {
                    return Err(sysabi::EPERM);
                }
                if busy() {
                    return Err(sysabi::EAGAIN);
                }
                let writer = process
                    .caps
                    .insert(Object::VolumeWriter, rights::READ | rights::WRITE)
                    .map_err(|e| 0u64.wrapping_sub(cap_error(e)))?;
                STATE.store(OPEN, SeqCst);
                Ok(u64::from(writer.0))
            }
            (1, Object::VolumeWriter) if matches!(STATE.load(SeqCst), OPEN | MODIFIED) => {
                flush()?;
                STATE.store(FINISHED, SeqCst);
                Ok(0)
            }
            _ => Err(sysabi::EINVAL),
        }
    }))
}

pub(super) fn write_sector(process: &Process, ptr: u64, len: u64, offset: u64) -> Result<u64, u64> {
    let size = super::lab_volume_size()?;
    if !matches!(STATE.load(SeqCst), OPEN | MODIFIED)
        || len != SECTOR as u64
        || offset % len != 0
        || offset.checked_add(len).is_none_or(|end| end > size)
    {
        return Err(sysabi::EINVAL);
    }
    let mut sector = [0u8; SECTOR];
    uaccess::copy_from_user(&process.space, ptr, &mut sector).map_err(|_| sysabi::EFAULT)?;
    STATE.store(MODIFIED, SeqCst);
    blk::write_to(LAB_VOLUME, offset / len, &sector).map_err(|_| sysabi::EIO)?;
    Ok(len)
}

pub(super) fn flush() -> Result<u64, u64> {
    blk::flush_of(LAB_VOLUME).map_err(|_| sysabi::EIO)?;
    Ok(0)
}
