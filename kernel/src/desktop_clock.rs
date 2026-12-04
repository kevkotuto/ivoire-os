//! UTC wall time for the QEMU virt desktop. Sample the PL031 once at boot.
use crate::{
    arch, dtb,
    fdt::{Event, Fdt},
    vmm,
};
use core::sync::atomic::{AtomicU64, Ordering};

static ORIGIN: AtomicU64 = AtomicU64::new(0);
static COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn init() {
    const RTC: u64 = 0x0901_0000;
    const WINDOW: u64 = vmm::WINDOW_BASE + 0x1000_5000;
    let Some(tree) = dtb::blob().and_then(|b| Fdt::parse(b).ok()) else {
        return;
    };
    let (mut compatible, mut address, mut enabled, mut found) = (false, false, true, false);
    let result = tree.walk(|event| {
        match event {
            Event::Begin { depth: 1, .. } => (compatible, address, enabled) = (false, false, true),
            Event::Prop {
                depth: 1,
                name: "compatible",
                value,
            } => compatible = value.split(|b| *b == 0).any(|v| v == b"arm,pl031"),
            Event::Prop {
                depth: 1,
                name: "reg",
                value,
            } => {
                address = value.len() == 16
                    && value[..8] == RTC.to_be_bytes()
                    && value[8..] == 4096u64.to_be_bytes()
            }
            Event::Prop {
                depth: 1,
                name: "status",
                value,
            } => enabled = matches!(value, b"ok\0" | b"okay\0"),
            Event::End { depth: 1 } => found |= compatible && address && enabled,
            _ => {}
        }
        Ok(())
    });
    if result.is_err() || !found || vmm::map(WINDOW, RTC, arch::pagetable::Perm::Device).is_err() {
        return;
    }
    // Safety: the DT-verified PL031 is mapped as Device; DR is its read-only seconds register.
    let seconds = unsafe { core::ptr::read_volatile(WINDOW as *const u32) };
    COUNTER.store(arch::timer::counter(), Ordering::Relaxed);
    ORIGIN.store(u64::from(seconds) + 1, Ordering::Release);
    let _ = vmm::unmap(WINDOW);
}

pub fn minute() -> Option<u64> {
    let start = ORIGIN.load(Ordering::Acquire).checked_sub(1)?;
    let elapsed = arch::timer::counter().wrapping_sub(COUNTER.load(Ordering::Relaxed));
    Some((start + elapsed / arch::timer::frequency().max(1)) / 60)
}

/// The PL031 range ends in 2106. At most 136 iterations, only when painting the date.
fn civil_date(minute: u64) -> (usize, usize, u64) {
    let mut days = minute / 1440;
    let weekday = (days as usize + 3) % 7;
    let mut year = 1970;
    let leap = |y: u64| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    loop {
        let length = 365 + u64::from(leap(year));
        if days < length {
            break;
        }
        days -= length;
        year += 1;
    }
    let mut month = 0;
    for length in [
        31,
        28 + u64::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    (weekday, month, days + 1)
}

pub fn short_stamp(minute: u64, english: bool) -> alloc::string::String {
    let (_, month, day) = civil_date(minute);
    let (first, second) = if english {
        (month as u64 + 1, day)
    } else {
        (day, month as u64 + 1)
    };
    alloc::format!(
        "{first:02}/{second:02}  {:02}:{:02}",
        minute / 60 % 24,
        minute % 60
    )
}

pub fn labels(minute: u64, english: bool) -> (alloc::string::String, alloc::string::String) {
    let (weekday, month, day) = civil_date(minute);
    let date = if english {
        let weekdays = [
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
            "Sunday",
        ];
        let months = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        alloc::format!("{}, {} {}", weekdays[weekday], months[month], day)
    } else {
        let weekdays = [
            "Lundi", "Mardi", "Mercredi", "Jeudi", "Vendredi", "Samedi", "Dimanche",
        ];
        let months = [
            "janvier",
            "février",
            "mars",
            "avril",
            "mai",
            "juin",
            "juillet",
            "août",
            "septembre",
            "octobre",
            "novembre",
            "décembre",
        ];
        alloc::format!("{} {} {}", weekdays[weekday], day, months[month])
    };
    (
        alloc::format!("{:02}:{:02}", minute / 60 % 24, minute % 60),
        date,
    )
}
