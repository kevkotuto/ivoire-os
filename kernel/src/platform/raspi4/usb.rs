//! BCM2711 DWC2 root port diagnostics and optional boot HID on QEMU Pi 4.
//! The Pi 4 B's USB-A ports use the separate VL805 PCIe controller.

use core::arch::asm;
use core::ptr::{addr_of_mut, read_volatile, write_volatile};

const BASE: usize = 0xfe98_0000;
const GAHBCFG: usize = 0x008;
const GUSBCFG: usize = 0x00c;
const GINTSTS: usize = 0x014;
const GSNPSID: usize = 0x040;
const GHWCFG2: usize = 0x048;
const HPRT: usize = 0x440;
const HCCHAR: usize = 0x500;
const HCSPLT: usize = 0x504;
const HCINT: usize = 0x508;
const HCTSIZ: usize = 0x510;
const HCDMA: usize = 0x514;

const HOST_MODE: u32 = 1;
const DMA_ENABLE: u32 = 1 << 5;
const PORT_POWER: u32 = 1 << 12;
const PORT_RESET: u32 = 1 << 8;
const PORT_ENABLED: u32 = 1 << 2;
const PORT_CONNECTED: u32 = 1;
const CHANNEL_ENABLE: u32 = 1 << 31;
const CHANNEL_DISABLE: u32 = 1 << 30;
const CHANNEL_INPUT: u32 = 1 << 15;
const LOW_SPEED_DEVICE: u32 = 1 << 17;
const TRANSFER_DONE: u32 = 1;
const CHANNEL_HALTED: u32 = 1 << 1;
const CHANNEL_EVENTS: u32 = 0x3fff;

const DEVICE_DESCRIPTOR: u8 = 1;
const CONFIG_DESCRIPTOR: u8 = 2;
const INTERFACE_DESCRIPTOR: u8 = 4;
#[cfg(feature = "pi4-bureau")]
const ENDPOINT_DESCRIPTOR: u8 = 5;
const PID_SETUP: u32 = 3;
const PID_DATA1: u32 = 2;

#[repr(align(4))]
struct DmaBuffer([u8; 64]);

// The boot core is the sole owner. A timed-out DMA transfer cannot access a reclaimed stack slot.
static mut DMA: DmaBuffer = DmaBuffer([0; 64]);

type Diagnostic<T> = Result<T, &'static str>;

fn read(register: usize) -> u32 {
    // Safety: used only for aligned registers inside the DWC2 MMIO window.
    unsafe { read_volatile((BASE + register) as *const u32) }
}

fn write(register: usize, value: u32) {
    // Safety: used only for aligned registers inside the DWC2 MMIO window.
    unsafe { write_volatile((BASE + register) as *mut u32, value) };
}

pub(super) fn counter() -> u64 {
    let ticks: u64;
    // Safety: this boot platform allows EL1 to read the physical counter.
    unsafe {
        asm!("isb", "mrs {ticks}, cntpct_el0", ticks = out(reg) ticks, options(nostack, preserves_flags))
    };
    ticks
}

pub(super) fn ticks_per_ms() -> Diagnostic<u64> {
    let frequency: u64;
    // Safety: CNTFRQ_EL0 is readable at EL1.
    unsafe {
        asm!("mrs {frequency}, cntfrq_el0", frequency = out(reg) frequency, options(nomem, nostack, preserves_flags))
    };
    let ticks = frequency / 1000;
    if ticks == 0 { Err("IVOIRE PI4 USB ECHEC HORLOGE") } else { Ok(ticks) }
}

struct Host {
    ticks_per_ms: u64,
    address: u32,
    packet_size: u32,
    speed_flag: u32,
}

impl Host {
    fn delay(&self, ms: u64, mut progress: impl FnMut()) {
        let start = counter();
        let duration = self.ticks_per_ms * ms;
        let frame = self.ticks_per_ms * 16;
        let mut next_frame = frame;
        loop {
            let elapsed = counter().wrapping_sub(start);
            if elapsed >= duration {
                break;
            }
            if elapsed >= next_frame {
                progress();
                next_frame = elapsed + frame;
            }
            core::hint::spin_loop();
        }
    }

    fn wait(&self, register: usize, mask: u32, ms: u64) -> bool {
        let start = counter();
        loop {
            if read(register) & mask == mask {
                return true;
            }
            if counter().wrapping_sub(start) >= self.ticks_per_ms * ms {
                return false;
            }
            core::hint::spin_loop();
        }
    }

    fn start_packet(&self, io: &[u8], input: bool, pid: u32, endpoint: u32, packet: u32) -> Diagnostic<u32> {
        if read(HCCHAR) & CHANNEL_ENABLE != 0 {
            return Err("IVOIRE PI4 USB CANAL OCCUPE");
        }
        // Safety: pointer creation does not borrow the DMA buffer. Access is volatile and sequenced around DMA.
        let dma = unsafe { addr_of_mut!(DMA.0).cast::<u8>() };
        let address = dma as usize;
        if address >= 0x4000_0000 || io.len() > packet as usize || packet > 64 {
            return Err("IVOIRE PI4 USB ECHEC DMA");
        }
        if !input {
            for (offset, &byte) in io.iter().enumerate() {
                // Safety: the requested length fits the aligned static DMA buffer.
                unsafe { write_volatile(dma.add(offset), byte) };
            }
        }
        // BCM2711 peripherals can use this uncached low-RAM bus alias. The guest runs with D-cache off.
        let bus_address = address as u32 | 0xc000_0000;
        let channel = (self.address << 22)
            | self.speed_flag
            | endpoint
            | if input { CHANNEL_INPUT } else { 0 }
            | packet;
        write(HCINT, CHANNEL_EVENTS);
        write(HCDMA, bus_address);
        write(HCTSIZ, (pid << 29) | (1 << 19) | io.len() as u32);
        // Safety: complete writes to the buffer and channel configuration before starting DMA.
        unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
        write(HCCHAR, channel | CHANNEL_ENABLE);
        Ok(channel)
    }

    fn transfer(&self, io: &mut [u8], input: bool, pid: u32) -> Diagnostic<usize> {
        let channel = self.start_packet(io, input, pid, 0, self.packet_size)?;
        if !self.wait(HCINT, CHANNEL_HALTED, 100) {
            write(HCCHAR, channel | CHANNEL_ENABLE | CHANNEL_DISABLE);
            return Err("IVOIRE PI4 USB ECHEC DELAI");
        }
        let status = read(HCINT);
        if status & TRANSFER_DONE == 0 {
            return Err("IVOIRE PI4 USB ECHEC TRANSFERT");
        }
        Self::packet_result(io, input)
    }

    fn packet_result(io: &mut [u8], input: bool) -> Diagnostic<usize> {
        let remaining = (read(HCTSIZ) & 0x7ffff) as usize;
        let actual = io
            .len()
            .checked_sub(remaining)
            .ok_or("IVOIRE PI4 USB ECHEC DMA")?;
        if input {
            // Safety: DMA has stopped. Read only the number of bytes it wrote.
            unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
            let dma = unsafe { addr_of_mut!(DMA.0).cast::<u8>() };
            for (offset, byte) in io[..actual].iter_mut().enumerate() {
                *byte = unsafe { read_volatile(dma.add(offset)) };
            }
        }
        Ok(actual)
    }

    fn control_out(&self, mut setup: [u8; 8]) -> Diagnostic<()> {
        self.transfer(&mut setup, false, PID_SETUP)?;
        self.transfer(&mut [], true, PID_DATA1)?;
        Ok(())
    }

    fn descriptor(&self, kind: u8, data: &mut [u8]) -> Diagnostic<usize> {
        let [length_low, length_high] = (data.len() as u16).to_le_bytes();
        let mut setup = [0x80, 6, 0, kind, 0, 0, length_low, length_high];
        self.transfer(&mut setup, false, PID_SETUP)?;
        let mut bytes = 0;
        let mut pid = PID_DATA1;
        for packet in data.chunks_mut(self.packet_size as usize) {
            let received = self.transfer(packet, true, pid)?;
            bytes += received;
            if received < packet.len() {
                break;
            }
            pid ^= PID_DATA1; // DATA1, DATA0, DATA1, ...
        }
        self.transfer(&mut [], false, PID_DATA1)?;
        Ok(bytes)
    }

    fn enumerate(&mut self, config: &mut [u8; 512]) -> Diagnostic<usize> {
        let mut device = [0; 18];
        if self.descriptor(DEVICE_DESCRIPTOR, &mut device[..8])? != 8
            || device[..2] != [18, DEVICE_DESCRIPTOR]
            || !matches!(device[7], 8 | 16 | 32 | 64)
        {
            return Err("IVOIRE PI4 USB ECHEC DESCRIPTEUR DEVICE");
        }
        self.packet_size = u32::from(device[7]);

        self.control_out([0, 5, 1, 0, 0, 0, 0, 0])?; // SET_ADDRESS(1), applied after status stage.
        self.delay(2, || {});
        self.address = 1;
        if self.descriptor(DEVICE_DESCRIPTOR, &mut device)? != device.len()
            || device[..2] != [18, DEVICE_DESCRIPTOR]
            || device[17] == 0
        {
            return Err("IVOIRE PI4 USB ECHEC DESCRIPTEUR DEVICE");
        }
        report_id(&device);

        if self.descriptor(CONFIG_DESCRIPTOR, &mut config[..9])? != 9
            || config[..2] != [9, CONFIG_DESCRIPTOR]
        {
            return Err("IVOIRE PI4 USB ECHEC DESCRIPTEUR CONFIG");
        }
        let total = usize::from(u16::from_le_bytes([config[2], config[3]]));
        if !(9..=config.len()).contains(&total)
            || self.descriptor(CONFIG_DESCRIPTOR, &mut config[..total])? != total
            || config[..2] != [9, CONFIG_DESCRIPTOR]
            || config[2..4] != (total as u16).to_le_bytes()
        {
            return Err("IVOIRE PI4 USB ECHEC DESCRIPTEUR CONFIG");
        }
        report_interfaces(&config[9..total])?;
        super::serial_line("IVOIRE PI4 USB ENUMERATION OK");
        Ok(total)
    }
}

fn report_id(descriptor: &[u8; 18]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut line = *b"IVOIRE PI4 USB ID 0000:0000";
    for (index, byte) in [descriptor[9], descriptor[8], descriptor[11], descriptor[10]]
        .into_iter()
        .enumerate()
    {
        let offset = 18 + index * 2 + usize::from(index >= 2);
        line[offset] = HEX[usize::from(byte >> 4)];
        line[offset + 1] = HEX[usize::from(byte & 0xf)];
    }
    if let Ok(message) = core::str::from_utf8(&line) {
        super::serial_line(message);
    }
}

fn report_interfaces(mut descriptors: &[u8]) -> Diagnostic<()> {
    let mut classes = [false; 3];
    while let Some(&length) = descriptors.first() {
        let length = usize::from(length);
        if !(2..=descriptors.len()).contains(&length) {
            return Err("IVOIRE PI4 USB ECHEC DESCRIPTEUR INTERFACE");
        }
        if descriptors[1] == INTERFACE_DESCRIPTOR {
            if length < 9 {
                return Err("IVOIRE PI4 USB ECHEC DESCRIPTEUR INTERFACE");
            }
            match (descriptors[5], descriptors[6], descriptors[7]) {
                (3, 1, 1) => classes[0] = true, // HID boot keyboard
                (3, 1, 2) => classes[1] = true, // HID boot mouse
                (8, _, _) => classes[2] = true, // USB mass storage
                _ => {}
            }
        }
        descriptors = &descriptors[length..];
    }
    if !classes.contains(&true) {
        super::serial_line("IVOIRE PI4 USB CLASSE AUTRE");
    }
    for (found, name) in classes.into_iter().zip([
        "IVOIRE PI4 USB CLASSE CLAVIER",
        "IVOIRE PI4 USB CLASSE SOURIS",
        "IVOIRE PI4 USB CLASSE STOCKAGE",
    ]) {
        if found {
            super::serial_line(name);
        }
    }
    Ok(())
}

fn validate_controller() -> Diagnostic<()> {
    if read(GSNPSID) >> 16 != 0x4f54 || (read(GHWCFG2) >> 3) & 3 != 2 {
        return Err("IVOIRE PI4 USB DWC2 INDISPONIBLE");
    }
    Ok(())
}

fn probe(progress: &mut dyn FnMut()) -> Diagnostic<Option<Host>> {
    validate_controller()?;
    let mut host = Host {
        ticks_per_ms: ticks_per_ms()?,
        address: 0,
        packet_size: 8,
        speed_flag: 0,
    };
    if read(GINTSTS) & HOST_MODE == 0 {
        write(GUSBCFG, (read(GUSBCFG) & !(1 << 30)) | (1 << 29));
        if !host.wait(GINTSTS, HOST_MODE, 100) {
            return Err("IVOIRE PI4 USB ECHEC MODE HOTE");
        }
    }
    write(HPRT, PORT_POWER);
    host.delay(100, &mut *progress); // Root-port connection debounce.
    progress();
    super::serial_line("IVOIRE PI4 USB DWC2 HOTE");
    if read(HPRT) & PORT_CONNECTED == 0 {
        super::serial_line("IVOIRE PI4 USB PORT ABSENT");
        return Ok(None);
    }
    super::serial_line("IVOIRE PI4 USB PORT PRESENT");
    write(HPRT, PORT_POWER | PORT_RESET);
    host.delay(50, &mut *progress);
    write(HPRT, PORT_POWER);
    if !host.wait(HPRT, PORT_CONNECTED | PORT_ENABLED, 100) {
        return Err("IVOIRE PI4 USB ECHEC RESET PORT");
    }
    host.delay(10, &mut *progress);
    progress();
    match (read(HPRT) >> 17) & 3 {
        0 => host.packet_size = 64,
        1 => {}
        2 => host.speed_flag = LOW_SPEED_DEVICE,
        _ => return Err("IVOIRE PI4 USB ECHEC VITESSE"),
    }
    write(GAHBCFG, DMA_ENABLE);
    write(HCSPLT, 0); // The diagnostic talks directly to the root device on endpoint zero.
    Ok(Some(host))
}

#[cfg(all(feature = "pi4-usb", not(feature = "pi4-bureau")))]
pub fn report() {
    let result = probe(&mut || {}).and_then(|host| {
        if let Some(mut host) = host {
            host.enumerate(&mut [0; 512])?;
        }
        Ok(())
    });
    if let Err(message) = result {
        super::serial_line(message);
    }
}

#[cfg(feature = "pi4-bureau")]
mod hid {
    use super::*;

    const FRAME_NUMBER: usize = 0x408;
    const CHANNEL_INTERRUPT: u32 = 3 << 18;
    const CHANNEL_ODD_FRAME: u32 = 1 << 29;
    const NAK: u32 = 1 << 4;
    const DATA_TOGGLE_ERROR: u32 = 1 << 10;
    const CHANNEL_ERRORS: u32 = (1 << 2) | (1 << 3) | (0b111 << 7) | DATA_TOGGLE_ERROR;
    const PACKET_TIMEOUT_MS: u64 = 100;
    const PORT_CONNECTION_CHANGED: u32 = 1 << 1;
    const PORT_POLL_MS: u64 = 100;

    pub const DISCONNECTED: &str = "IVOIRE PI4 USB HID DECONNECTE";

    const GIC_DIST_CTL: usize = 0xff84_1000;
    const GIC_DIST_ENABLE0: usize = 0xff84_1100;
    const GIC_CPU_CTL: usize = 0xff84_2000;
    const GIC_CPU_PRIORITY: usize = 0xff84_2004;
    const PHYSICAL_TIMER_PPI: u32 = 1 << 30;

    pub enum Event {
        Key { usage: u8, down: bool, modifiers: u8 },
        Mouse { dx: i8, dy: i8, buttons: u8, pressed: u8 },
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Keyboard,
        Mouse,
    }

    struct Endpoint {
        kind: Kind,
        interface: u8,
        number: u8,
        packet: u32,
        interval_ms: u64,
    }

    // Supports the default alternate setting of a single-interface root device only.
    fn endpoint(config: &[u8], high_speed: bool) -> Diagnostic<Option<Endpoint>> {
        if config[4] != 1 || config[5] == 0 {
            return Ok(None);
        }
        let mut tail = &config[9..];
        let mut interface = None;
        let mut selected = None;
        while !tail.is_empty() {
            let length = usize::from(tail[0]);
            if !(2..=tail.len()).contains(&length) {
                return Err("IVOIRE PI4 USB HID DESCRIPTEUR INVALIDE");
            }
            let item = &tail[..length];
            if item[1] == INTERFACE_DESCRIPTOR {
                interface = if item.len() >= 9 && item[3] == 0 && item[5..7] == [3, 1] {
                    match item[7] {
                        1 => Some((Kind::Keyboard, item[2])),
                        2 => Some((Kind::Mouse, item[2])),
                        _ => None,
                    }
                } else {
                    None
                };
            } else if let Some((kind, interface)) = interface {
                if item[1] == ENDPOINT_DESCRIPTOR && item.len() >= 7 && item[2] & 0xf0 == 0x80 && item[3] & 3 == 3 {
                    let number = item[2] & 15;
                    let packet = u32::from(u16::from_le_bytes([item[4], item[5]]));
                    let minimum = if kind == Kind::Keyboard { 8 } else { 3 };
                    let interval = u32::from(item[6]);
                    if number == 0 || !(minimum..=64).contains(&packet) || interval == 0
                        || (high_speed && interval > 16) || selected.is_some()
                    {
                        return Err("IVOIRE PI4 USB HID ENDPOINT INVALIDE");
                    }
                    let interval_ms = if high_speed { (1u64 << (interval - 1)).div_ceil(8) } else { u64::from(interval) };
                    selected = Some(Endpoint { kind, interface, number, packet, interval_ms });
                }
            }
            tail = &tail[length..];
        }
        Ok(selected)
    }

    pub struct BootHid {
        host: Host,
        endpoint: Endpoint,
        last_poll: u64,
        in_flight: Option<u32>,
        next_pid: u32,
        previous_keys: [u8; 6],
        previous_modifiers: u8,
        previous_buttons: u8,
    }

    pub fn attached() -> bool {
        read(HPRT) & PORT_CONNECTED != 0
    }

    /// Wait for a new connection. A device already rejected during enumeration must be removed
    /// or replaced before another reset. The sticky connection-change bit also records a fast
    /// disconnect/reconnect pair that happened between the periodic samples.
    pub fn wait_for_attach(require_change: bool) -> Diagnostic<()> {
        validate_controller()?;
        let ticks = ticks_per_ms()?;
        timer_wake_enable();
        if require_change && attached() {
            write(HPRT, (read(HPRT) & PORT_POWER) | PORT_CONNECTION_CHANGED);
            while read(HPRT) & (PORT_CONNECTED | PORT_CONNECTION_CHANGED) == PORT_CONNECTED {
                wait_timer(ticks * PORT_POLL_MS);
            }
        }
        while !attached() {
            wait_timer(ticks * PORT_POLL_MS);
        }
        Ok(())
    }

    impl BootHid {
        pub fn open(progress: &mut dyn FnMut()) -> Diagnostic<Option<Self>> {
            let Some(mut host) = probe(progress)? else { return Ok(None); };
            let mut config = [0; 512];
            let len = host.enumerate(&mut config)?;
            progress();
            let high_speed = (read(HPRT) >> 17) & 3 == 0;
            let Some(endpoint) = endpoint(&config[..len], high_speed)? else { return Ok(None); };
            host.control_out([0, 9, config[5], 0, 0, 0, 0, 0])?; // SET_CONFIGURATION(bConfigurationValue)
            host.control_out([0x21, 0x0b, 0, 0, endpoint.interface, 0, 0, 0])?; // SET_PROTOCOL(boot)
            timer_wake_enable();
            let last_poll = counter().wrapping_sub(host.ticks_per_ms * endpoint.interval_ms);
            super::super::serial_line(match endpoint.kind {
                Kind::Keyboard => "IVOIRE PI4 USB HID CLAVIER PRET",
                Kind::Mouse => "IVOIRE PI4 USB HID SOURIS PRETE",
            });
            Ok(Some(Self {
                host, endpoint, last_poll, in_flight: None, next_pid: 0,
                previous_keys: [0; 6], previous_modifiers: 0, previous_buttons: 0,
            }))
        }

        pub fn poll(&mut self, mut deliver: impl FnMut(Event)) -> Diagnostic<()> {
            let now = counter();
            if read(HPRT) & (PORT_CONNECTED | PORT_ENABLED) != PORT_CONNECTED | PORT_ENABLED {
                self.abort();
                return Err(DISCONNECTED);
            }
            if self.in_flight.is_some() {
                let status = read(HCINT);
                if status & CHANNEL_HALTED == 0 {
                    if now.wrapping_sub(self.last_poll) >= self.host.ticks_per_ms * PACKET_TIMEOUT_MS {
                        self.abort();
                        return Err("IVOIRE PI4 USB HID ECHEC DELAI");
                    }
                    return Ok(());
                }
                self.in_flight = None;
                if status & CHANNEL_ERRORS != 0 {
                    return Err("IVOIRE PI4 USB HID ECHEC TRANSFERT");
                }
                if status & TRANSFER_DONE != 0 && status & NAK == 0 {
                    let mut packet = [0; 64];
                    let len = Host::packet_result(&mut packet[..self.endpoint.packet as usize], true)?;
                    self.next_pid ^= PID_DATA1; // DATA0/DATA1 changes only after an acknowledged packet.
                    self.deliver(&packet[..len], &mut deliver);
                } else if status & NAK == 0 {
                    return Err("IVOIRE PI4 USB HID ECHEC TRANSFERT");
                }
            }
            if now.wrapping_sub(self.last_poll) >= self.host.ticks_per_ms * self.endpoint.interval_ms {
                let odd = if read(FRAME_NUMBER) & 1 == 0 { CHANNEL_ODD_FRAME } else { 0 };
                let channel = CHANNEL_INTERRUPT | (u32::from(self.endpoint.number) << 11) | odd;
                self.in_flight = Some(self.host.start_packet(
                    &[0; 64][..self.endpoint.packet as usize], true, self.next_pid, channel, self.endpoint.packet,
                )?);
                self.last_poll = now;
            }
            Ok(())
        }

        fn abort(&mut self) {
            if let Some(channel) = self.in_flight.take() {
                if read(HCINT) & CHANNEL_HALTED == 0 {
                    write(HCCHAR, channel | CHANNEL_ENABLE | CHANNEL_DISABLE);
                }
            }
        }

        pub fn stop(mut self, mut deliver: impl FnMut(Event)) -> Diagnostic<()> {
            self.abort();
            for usage in self.previous_keys.into_iter().filter(|usage| *usage != 0) {
                deliver(Event::Key { usage, down: false, modifiers: 0 });
            }
            for bit in 0..8 {
                if self.previous_modifiers & (1 << bit) != 0 {
                    deliver(Event::Key { usage: 0xe0 + bit, down: false, modifiers: 0 });
                }
            }
            if self.previous_buttons != 0 {
                deliver(Event::Mouse { dx: 0, dy: 0, buttons: 0, pressed: 0 });
            }
            let start = counter();
            while read(HCCHAR) & CHANNEL_ENABLE != 0 {
                if counter().wrapping_sub(start) >= self.host.ticks_per_ms * PACKET_TIMEOUT_MS {
                    return Err("IVOIRE PI4 USB HID CANAL NON ARRETE");
                }
                self.wait_tick();
            }
            Ok(())
        }

        fn deliver(&mut self, packet: &[u8], callback: &mut impl FnMut(Event)) {
            match self.endpoint.kind {
                Kind::Keyboard if packet.len() == 8 && packet[1] == 0 => {
                    let modifiers = packet[0];
                    let keys: [u8; 6] = packet[2..].try_into().unwrap_or_default();
                    if keys.iter().any(|key| (1..=3).contains(key)) {
                        return; // A rollover/error report is not a state transition.
                    }
                    for usage in self.previous_keys.into_iter().filter(|key| *key != 0 && !keys.contains(key)) {
                        callback(Event::Key { usage, down: false, modifiers });
                    }
                    for bit in 0..8 {
                        if (self.previous_modifiers ^ modifiers) & (1 << bit) != 0 {
                            callback(Event::Key { usage: 0xe0 + bit, down: modifiers & (1 << bit) != 0, modifiers });
                        }
                    }
                    for (index, &usage) in keys.iter().enumerate() {
                        if usage != 0 && usage < 0xe0 && !self.previous_keys.contains(&usage) && !keys[..index].contains(&usage) {
                            callback(Event::Key { usage, down: true, modifiers });
                        }
                    }
                    self.previous_keys = keys;
                    self.previous_modifiers = modifiers;
                }
                // QEMU's mouse may append a wheel byte even in boot mode. The boot prefix is stable.
                Kind::Mouse if matches!(packet.len(), 3 | 4) => {
                    let buttons = packet[0] & 7;
                    let pressed = buttons & !self.previous_buttons;
                    let (dx, dy) = (packet[1] as i8, packet[2] as i8);
                    if dx != 0 || dy != 0 || self.previous_buttons != buttons {
                        callback(Event::Mouse { dx, dy, buttons, pressed });
                    }
                    self.previous_buttons = buttons;
                }
                _ => {}
            }
        }

        /// Wait for the physical timer PPI with IRQ masked. WFI wakes on the pending IRQ;
        /// disabling the timer deasserts the level before the desktop handles the next poll.
        pub fn wait_tick(&self) {
            wait_timer(self.host.ticks_per_ms);
        }
    }

    fn wait_timer(ticks: u64) {
        let start = counter();
        // Safety: EL1 controls the physical timer and the Pi profile keeps PSTATE.I masked.
        unsafe {
            asm!("msr cntp_tval_el0, {ticks}", "msr cntp_ctl_el0, {enable}", "isb",
                 ticks = in(reg) ticks, enable = in(reg) 1u64, options(nostack, preserves_flags));
            while counter().wrapping_sub(start) < ticks {
                asm!("wfi", options(nomem, nostack, preserves_flags));
            }
            asm!("msr cntp_ctl_el0, xzr", "isb", options(nostack, preserves_flags));
        }
    }

    fn timer_wake_enable() {
        // Safety: fixed BCM2711 GIC-400 addresses. IRQs remain masked and only the timer PPI
        // needs to be enabled. No acknowledgement is needed for a deasserted level interrupt.
        unsafe {
            write_volatile(GIC_DIST_ENABLE0 as *mut u32, PHYSICAL_TIMER_PPI);
            write_volatile(GIC_CPU_PRIORITY as *mut u32, 0xff);
            write_volatile(GIC_CPU_CTL as *mut u32, read_volatile(GIC_CPU_CTL as *const u32) | 1);
            write_volatile(GIC_DIST_CTL as *mut u32, read_volatile(GIC_DIST_CTL as *const u32) | 1);
            asm!("dsb sy", "isb", options(nostack, preserves_flags));
        }
    }
}

#[cfg(feature = "pi4-bureau")]
pub use hid::{BootHid, DISCONNECTED, Event, attached, wait_for_attach};
