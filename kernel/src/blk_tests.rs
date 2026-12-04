//! Self-tests of the virtio-blk driver against the disk the harness attaches (`tools/arm64.py`: 2048 sectors, sector `s` byte `j`
//! = `(s * 131 + j * 7) & 0xff`, snapshot mode so writes never reach the file).
use crate::blk::{self, BlkError, SECTOR};
use crate::memory;

const SECTORS: u64 = 2048;

fn pattern(sector: u64, byte: usize) -> u8 {
    ((sector * 131 + byte as u64 * 7) & 0xff) as u8
}

fn matches_pattern(first: u64, bytes: &[u8]) -> bool {
    bytes.iter().enumerate().all(|(i, &b)| b == pattern(first + (i / SECTOR) as u64, i % SECTOR))
}

pub fn blk_probe() -> bool {
    blk::sectors() == Ok(SECTORS) && blk::free_descriptors() == Ok(16)
}

pub fn blk_read_pattern() -> bool {
    let mut one = [0u8; SECTOR];
    let mut eight = [0u8; 8 * SECTOR];
    let mut ok = true;
    for sector in [0, 1, 7, 100, SECTORS - 1] {
        ok &= blk::read(sector, &mut one) == Ok(()) && matches_pattern(sector, &one);
    }
    for sector in [0, 3, 8, SECTORS - 8] {
        ok &= blk::read(sector, &mut eight) == Ok(()) && matches_pattern(sector, &eight);
    }
    let mut two = [0u8; 2 * SECTOR];
    ok &= blk::read(5, &mut two) == Ok(()) && matches_pattern(5, &two);
    ok
}

pub fn blk_write_readback() -> bool {
    let mut ok = true;
    let mut data = [0u8; 3 * SECTOR];
    for (i, byte) in data.iter_mut().enumerate() {
        *byte = (i * 13 + 5) as u8 ^ 0xa5;
    }
    ok &= blk::write(300, &data) == Ok(()) && blk::flush() == Ok(());
    let mut back = [0u8; 3 * SECTOR];
    ok &= blk::read(300, &mut back) == Ok(()) && back == data;
    // the neighbours are untouched
    let mut before = [0u8; SECTOR];
    let mut after = [0u8; SECTOR];
    ok &= blk::read(299, &mut before) == Ok(()) && matches_pattern(299, &before);
    ok &= blk::read(303, &mut after) == Ok(()) && matches_pattern(303, &after);
    // overwrite one sector in the middle, the others keep the first write
    let patch = [0x5au8; SECTOR];
    ok &= blk::write(301, &patch) == Ok(());
    ok &= blk::read(300, &mut back) == Ok(()) && back[..SECTOR] == data[..SECTOR] && back[SECTOR..2 * SECTOR] == patch && back[2 * SECTOR..] == data[2 * SECTOR..];
    // the very last sector is reachable for writing
    ok &= blk::write(SECTORS - 1, &patch) == Ok(()) && blk::read(SECTORS - 1, &mut before) == Ok(()) && before == patch;
    ok
}

pub fn blk_range_errors() -> bool {
    let mut buffer = [0u8; 2 * SECTOR];
    let mut ok = true;
    ok &= blk::read(SECTORS, &mut buffer[..SECTOR]) == Err(BlkError::Range);
    ok &= blk::read(SECTORS - 1, &mut buffer) == Err(BlkError::Range); // runs one sector past the end
    ok &= blk::read(u64::MAX, &mut buffer[..SECTOR]) == Err(BlkError::Range);
    ok &= blk::read(u64::MAX - 1, &mut buffer) == Err(BlkError::Range); // sector + count overflows
    ok &= blk::read(0, &mut buffer[..0]) == Err(BlkError::Range);
    ok &= blk::read(0, &mut buffer[..SECTOR + 1]) == Err(BlkError::Range);
    let mut big = [0u8; 9 * SECTOR];
    ok &= blk::read(0, &mut big) == Err(BlkError::Range);
    ok &= blk::write(SECTORS, &buffer[..SECTOR]) == Err(BlkError::Range);
    ok &= blk::write(0, &buffer[..100]) == Err(BlkError::Range);
    // a refused write changed nothing, and the queue is intact
    let mut last = [0u8; SECTOR];
    ok &= blk::read(SECTORS - 1, &mut last) == Ok(()) && (last == [0x5a; SECTOR] || matches_pattern(SECTORS - 1, &last));
    ok && blk::free_descriptors() == Ok(16)
}

pub fn blk_no_leak() -> bool {
    let frames = memory::with_allocator(|g| g.free_frames());
    let mut sector = [0u8; SECTOR];
    for i in 0..2000u64 {
        if blk::read(i % 200, &mut sector) != Ok(()) || !matches_pattern(i % 200, &sector) {
            return false;
        }
        if i % 500 == 0 && blk::flush() != Ok(()) {
            return false;
        }
    }
    memory::with_allocator(|g| g.free_frames()) == frames && blk::free_descriptors() == Ok(16)
}

/// The device refuses a request the driver did not filter; the driver reports the device's status and the queue stays usable.
pub fn blk_device_error() -> bool {
    let mut buffer = [0u8; SECTOR];
    let refused = blk::read_unchecked(SECTORS, &mut buffer);
    let far = blk::read_unchecked(u64::MAX / 2, &mut buffer);
    let mut after = [0u8; SECTOR];
    matches!(refused, Err(BlkError::Device(code)) if code != 0)
        && matches!(far, Err(BlkError::Device(code)) if code != 0)
        && blk::read(9, &mut after) == Ok(())
        && matches_pattern(9, &after)
        && blk::free_descriptors() == Ok(16)
}

/// Two disks: the data disk (device 0, 1 MiB of pattern) and the file-system disk (device 1, 8 MiB, blank).
pub fn blk_two_devices() -> bool {
    let mut sector = [0u8; SECTOR];
    blk::sectors_of(0) == Ok(SECTORS) && blk::sectors_of(1) == Ok(16384) && blk::sectors_of(2) == Err(BlkError::NoDevice)
        && blk::read_from(1, 0, &mut sector) == Ok(()) && sector == [0u8; SECTOR]
        && blk::read_from(1, 16384, &mut sector) == Err(BlkError::Range)
}
