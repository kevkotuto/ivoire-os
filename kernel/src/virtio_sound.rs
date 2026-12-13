//! VirtIO 1.2 §5.14, output stream zero. The desktop input task alone calls
//! play, poll and stop. No IRQ handler touches the rings or the file snapshot.
//! The 16 periods absorb redraws without waiting for playback on the UI thread.

use crate::{
    arch::timer,
    desktop_files,
    memory::{self, DirectMap},
    platform::phys_to_virt,
    pmm::{FRAME, FrameMem},
    vfs,
    virtio::{self, Dma},
    virtq::{Buffer, GuestMem, VirtQueue, mmio},
};
use alloc::vec::Vec;

const INFO: u32 = 0x100;
const PARAMS: u32 = 0x101;
const PREPARE: u32 = 0x102;
const RELEASE: u32 = 0x103;
const START: u32 = 0x104;
const STOP: u32 = 0x105;
const OK: u32 = 0x8000;
const PERIOD: usize = 4096;
const COUNT: usize = 16;
const UNUSED: u16 = u16::MAX;
const REQUEST: u64 = 2816;
const REPLY: u64 = 2880;
const STREAM: u64 = 2944;
const STATUS: u64 = 2952;
const _: () = {
    let Some(short) = crate::virtq::layout(8) else {
        panic!()
    };
    let Some(tx) = crate::virtq::layout(64) else {
        panic!()
    };
    assert!(short.total <= 256 && tx.total <= 2048);
    assert!(STATUS + 8 * COUNT as u64 <= FRAME && FRAME == PERIOD as u64 && 3 * COUNT <= 64);
};

struct Wave {
    bytes: Vec<u8>,
    offset: usize,
    format: u32,
    silence: u8,
}

impl Wave {
    fn parse(mut bytes: Vec<u8>) -> Option<Self> {
        let word = |pos: usize| {
            Some(u32::from_le_bytes(
                bytes.get(pos..pos + 4)?.try_into().ok()?,
            ))
        };
        if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" {
            return None;
        }
        let end = (word(4)? as usize).checked_add(8)?;
        if end > bytes.len() {
            return None;
        }
        let mut position = 12;
        let mut fmt = None;
        let mut data = None;
        while position + 8 <= end {
            let id = &bytes[position..position + 4];
            let size = word(position + 4)? as usize;
            position += 8;
            let next = position.checked_add(size)?;
            if next > end {
                return None;
            }
            match id {
                b"fmt " if size >= 16 && fmt.is_none() => fmt = Some(position),
                b"data" if data.is_none() => data = Some((position, next)),
                b"fmt " | b"data" => return None,
                _ => {}
            }
            position = next + (size & 1);
        }
        let fmt = fmt?;
        let (offset, limit) = data?;
        let spec = word(fmt)?;
        let channels = spec >> 16;
        let rate = word(fmt + 4)?;
        let align_bits = word(fmt + 12)?;
        let bits = align_bits >> 16;
        let align = channels * (bits / 8);
        if spec & 0xffff != 1
            || !matches!(channels, 1 | 2)
            || !matches!(bits, 8 | 16)
            || align_bits & 0xffff != align
            || offset == limit
            || (limit - offset) % align as usize != 0
        {
            return None;
        }
        let index = [5512, 8000, 11025, 16000, 22050, 32000, 44100, 48000]
            .iter()
            .position(|&r| r == rate)?;
        if word(fmt + 8)? != rate * align {
            return None;
        }
        bytes.truncate(limit);
        let (format, silence) = if bits == 8 { (4, 128) } else { (5, 0) };
        Some(Self {
            bytes,
            offset,
            format: channels | (format << 8) | ((index as u32) << 16),
            silence,
        })
    }
}

struct Driver {
    base: u64,
    mem: u64,
    control: VirtQueue<8>,
    tx: VirtQueue<64>,
    heads: [u16; COUNT],
    wave: Option<Wave>,
    progress: u64,
    paused: bool,
}

fn queue<const N: usize>(base: u64, index: u32, address: u64) -> Result<VirtQueue<N>, ()> {
    let q = VirtQueue::new(&mut Dma, address, N as u16).ok_or(())?;
    Dma.write_u16(address + q.layout().avail, virtio::AVAIL_NO_INTERRUPT);
    virtio::setup_queue(base, index, N as u16, address, &q.layout())?;
    Ok(q)
}

impl Driver {
    fn init() -> Result<Self, ()> {
        let base = virtio::find(virtio::DEVICE_SOUND).ok_or(())?;
        if virtio::reg_read(base, mmio::CONFIG + 4) == 0 {
            return Err(());
        }
        virtio::begin(base, 0)?;
        // Permanent, separate DMA pages. Even a timed-out device must never
        // acquire access to memory subsequently reused by another subsystem.
        let pages = 1 + COUNT as u64;
        let mem = memory::with_allocator(|frames| frames.alloc_contiguous(pages, &DirectMap))
            .ok_or(())?
            .map_err(|_| ())?;
        for i in 0..pages {
            DirectMap.fill(mem + i * FRAME, 0);
        }
        let control = queue::<8>(base, 0, mem)?;
        // No events negotiated, and no capture buffers offered to the device.
        queue::<8>(base, 1, mem + 256)?;
        let tx = queue::<64>(base, 2, mem + 512)?;
        queue::<8>(base, 3, mem + 2560)?;
        virtio::finish(base);
        Ok(Self {
            base,
            mem,
            control,
            tx,
            heads: [UNUSED; COUNT],
            wave: None,
            progress: 0,
            paused: false,
        })
    }

    fn ack(&self) {
        let pending = virtio::reg_read(self.base, mmio::INTERRUPT_STATUS);
        if pending != 0 {
            virtio::reg_write(self.base, mmio::INTERRUPT_ACK, pending);
        }
    }

    // A single small control transaction is outstanding at a time. No audio
    // duration or input-dependent length enters this bounded handshake.
    fn command(&mut self, words: &[u32]) -> Result<(), ()> {
        let request = self.mem + REQUEST;
        let reply = self.mem + REPLY;
        let length = if words[0] == INFO { 36 } else { 4 };
        for (i, &word) in words.iter().enumerate() {
            Dma.write_u32(request + 4 * i as u64, word);
        }
        Dma.write_u32(reply, 0);
        let head = self
            .control
            .push(
                &mut Dma,
                &[
                    Buffer {
                        address: request,
                        length: 4 * words.len() as u32,
                        device_writes: false,
                    },
                    Buffer {
                        address: reply,
                        length,
                        device_writes: true,
                    },
                ],
            )
            .map_err(|_| ())?;
        virtio::reg_write(self.base, mmio::QUEUE_NOTIFY, 0);
        let start = timer::counter();
        let timeout = timer::frequency() / 4;
        while timer::counter().wrapping_sub(start) < timeout {
            if let Some(done) = self.control.pop_used(&mut Dma) {
                self.ack();
                return (done == (head, length) && Dma.read_u32(reply) == OK)
                    .then_some(())
                    .ok_or(());
            }
            core::hint::spin_loop();
        }
        Err(())
    }

    fn start(&mut self, wave: Wave) -> Result<(), ()> {
        self.command(&[INFO, 0, 1, 32])?;
        let reply = self.mem + REPLY;
        let range = Dma.read_u32(reply + 28);
        let mode = wave.format;
        if range & 255 != 0
            || mode & 255 < (range >> 8) & 255
            || mode & 255 > (range >> 16) & 255
            || Dma.read_u32(reply + 12) & (1 << ((mode >> 8) & 255)) == 0
            || Dma.read_u32(reply + 20) & (1 << (mode >> 16)) == 0
        {
            return Err(());
        }
        self.command(&[PARAMS, 0, (PERIOD * COUNT) as u32, PERIOD as u32, 0, mode])?;
        self.command(&[PREPARE, 0])?;
        self.wave = Some(wave);
        self.progress = timer::counter();
        self.fill()?;
        self.command(&[START, 0])?;
        crate::uart::text("IVOS_AUDIO_PLAY\n");
        Ok(())
    }

    fn fill(&mut self) -> Result<(), ()> {
        let wave = self.wave.as_mut().ok_or(())?;
        let mut submitted = false;
        for (i, head) in self.heads.iter_mut().enumerate() {
            if wave.offset == wave.bytes.len() {
                break;
            }
            if *head != UNUSED {
                continue;
            }
            let data = self.mem + FRAME * (1 + i as u64);
            let reply = self.mem + STATUS + 8 * i as u64;
            let n = (wave.bytes.len() - wave.offset).min(PERIOD);
            // Safety: this period has no outstanding descriptor. The source is
            // a private heap snapshot and cannot overlap permanent DMA frames.
            unsafe {
                let ptr = phys_to_virt(data) as *mut u8;
                core::ptr::copy_nonoverlapping(wave.bytes.as_ptr().add(wave.offset), ptr, n);
                core::ptr::write_bytes(ptr.add(n), wave.silence, PERIOD - n);
            }
            Dma.write_u32(reply, 0);
            *head = self
                .tx
                .push(
                    &mut Dma,
                    &[
                        Buffer {
                            address: self.mem + STREAM,
                            length: 4,
                            device_writes: false,
                        },
                        Buffer {
                            address: data,
                            length: PERIOD as u32,
                            device_writes: false,
                        },
                        Buffer {
                            address: reply,
                            length: 8,
                            device_writes: true,
                        },
                    ],
                )
                .map_err(|_| ())?;
            wave.offset += n;
            submitted = true;
        }
        if submitted {
            virtio::reg_write(self.base, mmio::QUEUE_NOTIFY, 2);
        }
        Ok(())
    }

    fn reclaim(&mut self) -> Result<(), ()> {
        for _ in 0..self.tx.checked_used_count(&Dma).ok_or(())? {
            let (head, len) = self.tx.pop_used(&mut Dma).ok_or(())?;
            let i = self.heads.iter().position(|&slot| slot == head).ok_or(())?;
            if len != 8 || Dma.read_u32(self.mem + STATUS + 8 * i as u64) != OK {
                return Err(());
            }
            self.heads[i] = UNUSED;
            self.progress = timer::counter();
        }
        self.ack();
        Ok(())
    }

    fn finish(&mut self) -> Result<(), ()> {
        if !self.paused {
            self.command(&[STOP, 0])?;
        }
        self.paused = false;
        self.command(&[RELEASE, 0])?;
        self.reclaim()?;
        if self.tx.in_flight() != 0 {
            return Err(());
        }
        self.wave = None;
        for i in 1..=COUNT {
            DirectMap.fill(self.mem + i as u64 * FRAME, 0);
        }
        Ok(())
    }

    fn pump(&mut self) -> Result<(), ()> {
        self.reclaim()?;
        self.fill()?;
        let elapsed = timer::counter().wrapping_sub(self.progress);
        if self.tx.in_flight() == 0 {
            // Allow the final host buffer to drain after the last TX completion.
            if elapsed >= timer::frequency() / 5 {
                self.finish()?;
                crate::uart::text("IVOS_AUDIO_DONE\n");
            }
        } else if elapsed > timer::frequency() * 3 {
            return Err(());
        }
        Ok(())
    }
}

static mut DEVICE: Option<Result<Driver, ()>> = None;

// All entry points below are called synchronously from the single input task.
// The callback is private and cannot yield, recurse or retain a driver reference.
fn access(init: bool, op: impl FnOnce(&mut Driver) -> Result<(), ()>) -> bool {
    // Safety: single task ownership. Device DMA addresses never point at DEVICE.
    let slot = unsafe { &mut *core::ptr::addr_of_mut!(DEVICE) };
    if init && slot.is_none() {
        *slot = Some(Driver::init());
    }
    let Some(Ok(d)) = slot.as_mut() else {
        return false;
    };
    if !init && d.wave.is_none() {
        return false;
    }
    if op(d).is_err() {
        virtio::reg_write(d.base, mmio::STATUS, 0);
        *slot = Some(Err(()));
        crate::uart::text("IVOS_AUDIO_ERROR\n");
        return false;
    }
    d.wave.is_some()
}

pub(crate) fn stop() {
    access(false, |d| {
        d.finish()?;
        crate::uart::text("IVOS_AUDIO_STOP\n");
        Ok(())
    });
}

pub(crate) fn play(path: &[u8]) -> bool {
    stop();
    let ext = path.rsplit(|&b| b == b'.').next().unwrap_or_default();
    if !ext.eq_ignore_ascii_case(b"wav") && !ext.eq_ignore_ascii_case(b"wave") {
        return false;
    }
    let Ok(node) = desktop_files::personal_node(path) else {
        return false;
    };
    let Ok(bytes) = vfs::read_whole(node) else {
        return false;
    };
    let Some(wave) = Wave::parse(bytes) else {
        return false;
    };
    access(true, |d| d.start(wave))
}

/// Stopping the PCM stream without releasing it keeps the queued periods
/// owned by the device. Resume the same stream without rewinding the file.
pub(crate) fn toggle() -> bool {
    access(false, |d| {
        d.command(&[if d.paused { START } else { STOP }, 0])?;
        d.paused = !d.paused;
        d.progress = timer::counter();
        Ok(())
    })
}

/// Zero means idle, one means playing, two means paused.
pub(crate) fn state() -> u8 {
    let mut playing = 0;
    access(false, |d| {
        playing = if d.paused { 2 } else { 1 };
        Ok(())
    });
    playing
}

/// True while the input worker should wake every scheduler tick to refill TX.
pub(crate) fn poll() -> bool {
    state() == 1 && access(false, Driver::pump)
}
