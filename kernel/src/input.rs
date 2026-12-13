//! Local console only: bounded drains of modern virtio-input event queues.
use alloc::vec::Vec;
use core::sync::atomic::{
    AtomicU8, AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

use crate::drivers::gicv2 as gic;
use crate::input_console::{Console, pointer_height, pointer_width};
use crate::sched_core::NONE;
use crate::virtio::{self, Dma};
use crate::virtq::{self, Buffer, GuestMem, VirtQueue, mmio};
use crate::{arch, sched, uart};

#[cfg(feature = "desktop-session")]
#[path = "multitouch.rs"]
mod multitouch;

const EVENT_QUEUE: u32 = 0;
const STATUS_QUEUE: u32 = 1;
const EVENT_COUNT: u16 = 64;
const STATUS_COUNT: u16 = 8;
const STATUS_RING_OFFSET: u64 = 2048;
const EVENTS_OFFSET: u64 = 2560;
const EVENT_BYTES: u32 = 8;
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
const DEVICE_NEEDS_RESET: u32 = 64;
const INTERRUPT_USED_BUFFER: u32 = 1;
const FALLBACK_TICKS: u64 = 1;
// Even with all routes available, a slow watchdog catches devices that stop notifying.
const IRQ_WATCHDOG_TICKS: u64 = 100;
const _: () = {
    let Some(event) = virtq::layout(EVENT_COUNT) else {
        panic!("input event queue")
    };
    let Some(status) = virtq::layout(STATUS_COUNT) else {
        panic!("input status queue")
    };
    assert!(event.total <= STATUS_RING_OFFSET);
    assert!(STATUS_RING_OFFSET + status.total <= EVENTS_OFFSET);
    assert!(EVENTS_OFFSET + EVENT_COUNT as u64 * EVENT_BYTES as u64 <= crate::sysabi::PAGE);
};

struct Input {
    base: u64,
    slot: usize,
    frame: u64,
    events: VirtQueue<{ EVENT_COUNT as usize }>,
    absolute: Option<virtio::InputAbsAxes>,
    #[cfg(feature = "desktop-session")]
    touch: Option<alloc::boxed::Box<multitouch::Touch>>,
    // Reports may straddle snapshots of the used ring. Keep the incomplete
    // portion on this device until every event through SYN_REPORT arrives.
    report: [u64; EVENT_COUNT as usize],
    report_len: usize,
    report_lost: bool,
    interrupt_driven: bool,
}

struct IrqRoute {
    id: AtomicU32,
    base: AtomicU64,
}

// The virt platform declares at most 32 MMIO transport slots. A route remains valid
// after a failed device stops notifications, so a pending level IRQ can still be acknowledged.
static IRQ_ROUTES: [IrqRoute; 32] = [const {
    IrqRoute {
        id: AtomicU32::new(gic::SPURIOUS),
        base: AtomicU64::new(0),
    }
}; 32];
static IRQ_TARGET: AtomicU8 = AtomicU8::new(NONE);
// IRQ sequence number both closes the sleep race and can be inspected without writing to the console.
#[unsafe(no_mangle)]
static LOCAL_INPUT_IRQ_EPOCH: AtomicU32 = AtomicU32::new(0);
// Counters for inspecting batching via QMP without adding logging per event.
#[unsafe(no_mangle)]
static LOCAL_INPUT_REPORTS: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "desktop")]
#[unsafe(no_mangle)]
static LOCAL_INPUT_RENDER_BATCHES: AtomicU32 = AtomicU32::new(0);

fn ack_pending(base: u64) -> u32 {
    let status = virtio::reg_read(base, mmio::INTERRUPT_STATUS);
    if status != 0 {
        virtio::reg_write(base, mmio::INTERRUPT_ACK, status);
        Dma.fence();
    }
    status
}

/// Acknowledge the transport before GIC EOI, including notifications that do not carry input.
pub(crate) fn acknowledge_irq(id: u32) -> Option<bool> {
    let route = IRQ_ROUTES.iter().find(|route| route.id.load(Acquire) == id)?;
    Some(ack_pending(route.base.load(Relaxed)) & INTERRUPT_USED_BUFFER != 0)
}

pub(crate) fn on_irq(frame: &mut arch::Frame) {
    LOCAL_INPUT_IRQ_EPOCH.fetch_add(1, Relaxed);
    let target = IRQ_TARGET.load(Relaxed);
    if target != NONE {
        // The scheduler dispatches immediately only if the current CPU was idle.
        sched::wake_sleeper_from_irq(frame, target);
    }
}

fn mark_failed(base: u64) {
    let status = virtio::reg_read(base, mmio::STATUS);
    virtio::reg_write(base, mmio::STATUS, status | mmio::STATUS_FAILED);
}

fn ready(base: u64) -> bool {
    let status = virtio::reg_read(base, mmio::STATUS);
    status & mmio::STATUS_DRIVER_OK != 0 && status & (DEVICE_NEEDS_RESET | mmio::STATUS_FAILED) == 0
}

impl Input {
    fn attach(base: u64, device: &virtio::Device) -> Result<Self, ()> {
        let slot = device.slot();
        let absolute = device.input_abs_axes();
        #[cfg(feature = "desktop-session")]
        let touch = device.input_touch_axes().map(|axes| alloc::boxed::Box::new(multitouch::Touch::new(axes)));
        virtio::begin(base, 0)?;
        let frame = virtio::alloc_zeroed_frame().ok_or(())?;
        let status_ring = frame + STATUS_RING_OFFSET;
        let events = VirtQueue::new(&mut Dma, frame, EVENT_COUNT).ok_or(())?;
        let status =
            VirtQueue::<{ STATUS_COUNT as usize }>::new(&mut Dma, status_ring, STATUS_COUNT)
                .ok_or(())?;
        Dma.write_u16(frame + events.layout().avail, virtio::AVAIL_NO_INTERRUPT);
        Dma.write_u16(
            status_ring + status.layout().avail,
            virtio::AVAIL_NO_INTERRUPT,
        );
        virtio::setup_queue(base, EVENT_QUEUE, EVENT_COUNT, frame, &events.layout())?;
        // The status queue is initialized but receives no LED or other output requests.
        virtio::setup_queue(
            base,
            STATUS_QUEUE,
            STATUS_COUNT,
            status_ring,
            &status.layout(),
        )?;
        let mut input = Self {
            base,
            slot,
            frame,
            events,
            absolute,
            #[cfg(feature = "desktop-session")]
            touch,
            report: [0; EVENT_COUNT as usize],
            report_len: 0,
            report_lost: false,
            interrupt_driven: false,
        };
        for head in 0..EVENT_COUNT {
            input.repost(head)?;
        }
        Dma.fence();
        virtio::finish(base);
        if !ready(base) {
            return Err(());
        }
        virtio::reg_write(base, mmio::QUEUE_NOTIFY, EVENT_QUEUE);
        Ok(input)
    }

    /// The boot core configures routes with IRQs masked, before enabling ring notifications.
    fn enable_irq(&mut self) {
        let Some((id, edge)) = virtio::spi_for_mmio(self.base) else { return; };
        ack_pending(self.base);
        if gic::enable_spi(id, edge) {
            let route = &IRQ_ROUTES[self.slot];
            route.base.store(self.base, Relaxed);
            route.id.store(id, Release);
            Dma.write_u16(self.frame + self.events.layout().avail, 0);
            Dma.fence();
            self.interrupt_driven = true;
        }
    }

    fn event_address(&self, head: u16) -> u64 {
        self.frame + EVENTS_OFFSET + u64::from(head) * u64::from(EVENT_BYTES)
    }

    fn repost(&mut self, head: u16) -> Result<(), ()> {
        let buffer = Buffer { address: self.event_address(head), length: EVENT_BYTES, device_writes: true };
        // Completion returns its only descriptor to the head of the free list.
        if self.events.push(&mut Dma, &[buffer]).map_err(|_| ())? != head {
            return Err(());
        }
        Ok(())
    }

    fn receive(&mut self, console: &mut Console, event: u64) -> bool {
        let kind = event as u16;
        let code = (event >> 16) as u16;
        match (kind, code) {
            (EV_SYN, SYN_REPORT) => {
                let valid = !self.report_lost && self.report_len != 0;
                if self.report_lost {
                    // There is no host key-state query here. Drop the damaged
                    // report and release this device's potentially stuck modifiers.
                    #[cfg(feature = "desktop-session")]
                    if let Some(touch) = &mut self.touch { touch.reset(); }
                    console.disconnect(self.slot);
                } else {
                    self.deliver_report(console);
                }
                self.report_len = 0;
                self.report_lost = false;
                valid
            }
            (EV_SYN, SYN_DROPPED) => {
                self.report_lost = true;
                false
            }
            (EV_KEY | EV_REL | EV_ABS, _) if !self.report_lost => {
                if let Some(slot) = self.report.get_mut(self.report_len) {
                    *slot = event;
                    self.report_len += 1;
                } else {
                    self.report_lost = true;
                }
                false
            }
            _ => false,
        }
    }

    fn deliver_report(&mut self, console: &mut Console) {
        let events = &self.report[..self.report_len];
        #[cfg(feature = "desktop-session")]
        let suppress = self.touch.as_mut().is_some_and(|touch| {
            let (suppress, target) = touch.report(events);
            if let Some(right) = target { console.swipe_space(right); }
            suppress
        });
        #[cfg(not(feature = "desktop-session"))]
        let suppress = false;
        if let Some(axes) = self.absolute.filter(|_| !suppress) {
            // ABS values and buttons describe one synchronized tablet sample.
            // Cocoa can send the button first, followed by the coordinates.
            // Apply both axes before hit testing the ordered button events.
            for &entry in events.iter().filter(|&&entry| entry as u16 == EV_ABS) {
                let code = (entry >> 16) as u16;
                let value = (entry >> 32) as i32;
                let logical = match code {
                    0 => absolute_position(axes.x, value, pointer_width()),
                    1 => absolute_position(axes.y, value, pointer_height()),
                    _ => continue,
                };
                console.event(self.slot, EV_ABS, code, logical);
            }
        }
        for &entry in events {
            let kind = entry as u16;
            if kind != EV_ABS {
                console.event(self.slot, kind, (entry >> 16) as u16, (entry >> 32) as i32);
            }
        }
        #[cfg(feature="desktop-session")]
        if events.iter().any(|&event|matches!(event as u16,EV_ABS|EV_REL)) {
            console.pointer_sample();
        }
    }

    /// Drain one batch. A full batch leaves the worker runnable for another pass.
    fn poll(&mut self, console: &mut Console) -> Result<(bool, u32), ()> {
        if !ready(self.base) {
            return Err(());
        }
        let count = self.events.checked_used_count(&Dma).ok_or(())?;
        let mut completions = [(0u16, 0u64); EVENT_COUNT as usize];
        let batch = &mut completions[..usize::from(count)];
        for completion in &mut *batch {
            let (head, written) = self.events.pop_used(&mut Dma).ok_or(())?;
            if written != EVENT_BYTES {
                return Err(());
            }
            let event = u64::from_le(Dma.read_u64(self.event_address(head)));
            *completion = (head, event);
        }
        // Keep all completed descriptors free until the snapshot is validated so a repeated
        // head cannot complete twice. Republish in LIFO order because pop_used builds a free list.
        for &(head, _) in batch.iter().rev() {
            self.repost(head)?;
        }
        if !batch.is_empty() {
            virtio::reg_write(self.base, mmio::QUEUE_NOTIFY, EVENT_QUEUE);
        }
        let reports = batch
            .iter()
            .filter(|&&(_, event)| self.receive(console, event))
            .count();
        if !self.interrupt_driven {
            ack_pending(self.base);
        }
        Ok((count == EVENT_COUNT, reports as u32))
    }

    fn fail(&self) {
        // Leave the DMA page reserved if the device failed with buffers in flight.
        Dma.write_u16(self.frame + self.events.layout().avail, virtio::AVAIL_NO_INTERRUPT);
        Dma.fence();
        mark_failed(self.base);
    }
}

fn absolute_position(axis: virtio::InputAxisRange, value: i32, screen_size: i32) -> i32 {
    // Use wide arithmetic for negative signed minima and large advertised spans.
    let span = i64::from(axis.max) - i64::from(axis.min);
    let offset = i64::from(value.clamp(axis.min, axis.max)) - i64::from(axis.min);
    ((offset * i64::from(screen_size - 1) + span / 2) / span) as i32
}

pub fn start() {
    let present = virtio::devices().is_some_and(|mut devices| devices.any(|device| device.input_base().is_some()));
    if present && sched::spawn_detached(run, 0).is_err() {
        uart::text("CONSOLE_ENTREE_INDISPONIBLE\n");
    }
}

extern "C" fn run(_: usize) {
    #[cfg(feature="desktop-session")]
    sched::register_service(crate::sched_core::Service::Input);
    let Some(devices) = virtio::devices() else {
        return;
    };
    let mut inputs = Vec::new();
    for device in devices {
        let Some(base) = device.input_base() else {
            continue;
        };
        if inputs.try_reserve(1).is_err() {
            break;
        }
        match Input::attach(base, &device) {
            Ok(input) => inputs.push(input),
            Err(()) => mark_failed(base),
        }
    }
    if inputs.is_empty() {
        uart::text("CONSOLE_ENTREE_INDISPONIBLE\n");
        return;
    }
    if !cfg!(feature = "no-irq") && sched::ticks_running() {
        let saved = arch::irq_save();
        IRQ_TARGET.store(sched::current(), Relaxed);
        for input in &mut inputs {
            input.enable_irq();
        }
        arch::irq_restore(saved);
    }
    let mut console = Console::new();
    uart::text("CONSOLE_ENTREE_PRETE\n");
    #[cfg(feature = "desktop-session")]
    let mut displayed_minute = crate::desktop_clock::minute();
    #[cfg(feature = "desktop-session")]
    let mut monitor_second = u64::MAX;
    while !inputs.is_empty() {
        let epoch = LOCAL_INPUT_IRQ_EPOCH.load(Relaxed);
        let mut more = false;
        let mut needs_poll = false;
        let mut reports = 0;
        inputs.retain_mut(|input| match input.poll(&mut console) {
            Ok((full_batch, complete_reports)) => {
                more |= full_batch;
                reports += complete_reports;
                needs_poll |= !input.interrupt_driven;
                true
            }
            Err(()) => {
                input.fail();
                console.disconnect(input.slot);
                false
            }
        });
        #[cfg(feature = "desktop-session")]
        {
            let minute = crate::desktop_clock::minute();
            let now_ms=crate::desktop_view::performance::now_millis();
            let second=now_ms / 1000;
            let due=if second!=monitor_second {
                crate::desktop_task_snapshot::publish(now_ms);
                console.sample_monitor()
            } else {false};
            let changed=console.poll_command() || due || minute!=displayed_minute;
            if reports==0 && (changed || console.chrome_animating()) && (changed || !console.transition_tick()){ console.present_input(); }
            monitor_second = second;
            displayed_minute = minute;
        }
        if reports != 0 {
            #[cfg(feature = "desktop")]
            {
                console.present_input();
                LOCAL_INPUT_RENDER_BATCHES.fetch_add(1, Relaxed);
            }
            LOCAL_INPUT_REPORTS.fetch_add(reports, Relaxed);
        }
        if inputs.is_empty() {
            break;
        }
        #[cfg(feature = "desktop-session")]
        let audio_active = crate::virtio_sound::poll();
        // Do the expensive work with IRQs enabled. Then compare the IRQ sequence and commit the
        // sleep with IRQs masked so an IRQ racing the previous drain cannot leave a full queue asleep.
        let saved = arch::irq_save();
        let rerun = more || LOCAL_INPUT_IRQ_EPOCH.load(Relaxed) != epoch;
        let delay = if needs_poll { FALLBACK_TICKS } else { IRQ_WATCHDOG_TICKS };
        #[cfg(feature = "desktop-session")]
        let delay = if console.monitor_is_open() {
            // Wake on whole sample seconds so rendering time does not accumulate as drift.
            delay.min((1000 - crate::desktop_view::performance::now_millis() % 1000).div_ceil(10))
        } else { delay };
        #[cfg(feature = "desktop-session")]
        let delay = if console.command_running() { delay.min(2) } else { delay };
        #[cfg(feature = "desktop-session")]
        let delay = if console.chrome_animating() { delay.min(1) } else { console.dock_delay().map_or(delay, |ticks| delay.min(ticks)) };
        #[cfg(feature = "desktop-session")]
        let delay = if audio_active { delay.min(1) } else { delay };
        let alive = rerun || sched::sleep_ticks(delay);
        arch::irq_restore(saved);
        if !alive {
            break;
        }
        if more {
            sched::yield_now();
        }
    }
    IRQ_TARGET.store(NONE, Relaxed);
    for input in inputs {
        input.fail();
    }
}
