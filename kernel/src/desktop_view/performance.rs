//! One-minute histories measured inside the guest, sampled once per second.
use super::{Action, BUTTON_EDGE, Canvas, DIVIDER, Font, INK, MUTED, PAPER, Rect, WHITE};
use alloc::{format, string::String, vec::Vec};

const SECONDS: usize = 61;
const COUNT: usize = 4;
const PROCESS_TAB: Rect = Rect::new(134, 113, 135, 32);
const PERF_TAB: Rect = Rect::new(276, 113, 136, 32);
const INKS: [u32; COUNT] = [0x4845a0, 0x0e7164, 0x9c521e, 0x136e9c];

fn tabs(full: bool) -> (Rect, Rect) {
    if full {
        (Rect::new(22, 46, 137, 32), Rect::new(165, 46, 142, 32))
    } else {
        (PROCESS_TAB, PERF_TAB)
    }
}

fn metric_tab(index: usize, full: bool) -> Rect {
    if full {
        let w = (super::ui_width() - 44) / 4;
        Rect::new(22 + w * index, 94, w - 8, 45)
    } else {
        Rect::new(134 + 134 * index, 157, 126, 39)
    }
}

/// Monotonic guest elapsed time. Delivered scheduler interrupts can miss wall-clock
/// intervals under load and are only used for the CPU activity ratio.
pub(crate) fn now_millis() -> u64 {
    let counter = crate::arch::timer::counter();
    let frequency = crate::arch::timer::frequency().max(1);
    counter / frequency * 1000 + counter % frequency * 1000 / frequency
}

pub(crate) fn command(x: i32, y: i32, performance: bool, full: bool) -> Action {
    let (process, perf) = tabs(full);
    if process.contains(x, y) {
        return Action::TaskProcesses;
    }
    if perf.contains(x, y) {
        return Action::TaskPerformance;
    }
    if performance {
        for index in 0..COUNT {
            if metric_tab(index, full).contains(x, y) {
                return Action::TaskMetric(index);
            }
        }
    }
    Action::None
}

#[derive(Clone, Copy)]
struct Counters {
    millis: u64,
    busy: u32,
    idle: u32,
    ram: Option<(u64, u64)>,
    disk: Option<(u64, u64)>,
    network: Option<(u64, u64)>,
}

impl Counters {
    fn read(millis: u64) -> Self {
        let (busy, idle) = crate::sched::activity_samples();
        let ram = crate::memory::with_allocator(|allocator| {
            let total = allocator.frames();
            (
                (total - allocator.free_frames()) * crate::pmm::FRAME,
                total * crate::pmm::FRAME,
            )
        });
        Self {
            millis,
            busy,
            idle,
            ram,
            disk: crate::blk::traffic_bytes(),
            network: crate::net::observed_traffic(),
        }
    }
}

#[derive(Clone, Copy)]
struct Sample {
    second: u64,
    values: [Option<u32>; COUNT],
}

impl Sample {
    const EMPTY: Self = Self {
        second: u64::MAX,
        values: [None; COUNT],
    };
}

pub(crate) struct Performance {
    history: Vec<Sample>,
    previous: Option<Counters>,
    pub(super) metric: Option<usize>,
    pub(super) revision: u64,
}

impl Performance {
    pub const fn new() -> Self {
        Self {
            history: Vec::new(),
            previous: None,
            metric: None,
            revision: 0,
        }
    }

    pub fn update(&mut self, metric: Option<usize>) -> bool {
        if self.metric != metric {
            self.metric = metric;
            self.revision = self.revision.wrapping_add(1);
        }
        let millis = now_millis();
        if self
            .previous
            .is_some_and(|last| last.millis / 1000 == millis / 1000)
        {
            return false;
        }
        let now = Counters::read(millis);
        self.record(now);
        true
    }

    pub(crate) fn summary(&self,en:bool)->String {
        let second=now_millis()/1000;
        let metric=|i|self.value(second,i).map_or_else(||"…".into(),|v|quantity(v,i,en));
        format!("CPU {}    {} {}    ·    q  {}",metric(0),name(1,en),metric(1),if en{"Quit"}else{"Quitter"})
    }

    fn record(&mut self, now: Counters) {
        let second = now.millis / 1000;
        let mut values = [None; COUNT];
        if let Some((used, _)) = now.ram {
            values[1] = u32::try_from(used).ok();
        }
        if let Some(last) = self.previous
            && second.checked_sub(last.millis / 1000) == Some(1)
        {
            let elapsed = now.millis - last.millis;
            let busy = u64::from(now.busy.wrapping_sub(last.busy));
            let total = busy + u64::from(now.idle.wrapping_sub(last.idle));
            if total != 0 {
                values[0] = Some(((busy * 100 + total / 2) / total) as u32);
            }
            let rate = |a: Option<(u64, u64)>, b: Option<(u64, u64)>| {
                let (ar, aw) = a?;
                let (br, bw) = b?;
                let delta = br.checked_sub(ar)?.checked_add(bw.checked_sub(aw)?)?;
                Some((delta.saturating_mul(1000) / elapsed).min(u64::from(u32::MAX)) as u32)
            };
            values[2] = rate(last.disk, now.disk);
            values[3] = rate(last.network, now.network);
        }
        if self.history.is_empty() {
            self.history.resize(SECONDS, Sample::EMPTY);
        }
        self.history[second as usize % SECONDS] = Sample { second, values };
        self.previous = Some(now);
        self.revision = self.revision.wrapping_add(1);
    }

    fn value(&self, second: u64, metric: usize) -> Option<u32> {
        let sample = self.history[second as usize % SECONDS];
        if sample.second == second {
            sample.values[metric]
        } else {
            None
        }
    }

    fn peak(&self, second: u64, metric: usize) -> u32 {
        match metric {
            0 => 100,
            1 => self
                .previous
                .and_then(|last| last.ram)
                .map_or(1, |(_, total)| total.min(u64::from(u32::MAX)) as u32)
                .max(1),
            _ => (second.saturating_sub(60)..=second)
                .filter_map(|sec| self.value(sec, metric))
                .max()
                .unwrap_or(0)
                .max(1),
        }
    }
}

fn name(index: usize, en: bool) -> &'static str {
    if en {
        ["CPU", "Memory", "Disk", "Network"][index]
    } else {
        ["CPU", "Mémoire", "Disque", "Réseau"][index]
    }
}

fn quantity(n: u32, metric: usize, en: bool) -> String {
    let unit = if en {
        ["B", "KiB", "MiB"]
    } else {
        ["o", "Kio", "Mio"]
    };
    let bytes = |bytes: u32| {
        let (scale, suffix) = if bytes >= 1 << 20 {
            (1 << 20, unit[2])
        } else if bytes >= 1024 {
            (1024, unit[1])
        } else {
            (1, unit[0])
        };
        if scale == 1 {
            format!("{bytes} {suffix}")
        } else {
            format!(
                "{}.{:01} {suffix}",
                bytes / scale,
                u64::from(bytes % scale) * 10 / u64::from(scale)
            )
        }
    };
    match metric {
        0 => format!("{n} %"),
        1 => bytes(n),
        2 => format!("{}/s", bytes(n)),
        _ if en => format!("{n} frames/s"),
        _ => format!("{n} tr/s"),
    }
}

impl Canvas {
    pub(super) fn task_icon(&self, x: usize, y: usize, size: usize) {
        self.dock_shape(Rect::new(x, y, size, size), size / 4, 0x46428d, 0x514c99);
        let pos = |n| (n * size + 16usize) / 32usize;
        for (dx, height) in [(5, 7), (10, 12), (15, 17)] {
            self.fill(
                Rect::new(
                    x + pos(dx),
                    y + pos(26 - height),
                    pos(3).max(1),
                    pos(height),
                ),
                0xc4b8ff,
            );
        }
        for (start, end) in [
            ((15, 18), (19, 14)),
            ((19, 14), (22, 16)),
            ((22, 16), (27, 8)),
        ] {
            let steps = usize::max(end.0 - start.0, usize::abs_diff(start.1, end.1));
            for i in 0..=steps {
                let dx = (start.0 * (steps - i) + end.0 * i) / steps;
                let dy = (start.1 * (steps - i) + end.1 * i) / steps;
                self.fill(
                    Rect::new(x + pos(dx), y + pos(dy), pos(2).max(1), pos(2).max(1)),
                    0x83e3c9,
                );
            }
        }
        self.fill(
            Rect::new(x + pos(26), y + pos(7), pos(3).max(1), pos(3).max(1)),
            0xf5fff9,
        );
    }

    pub(super) fn task_tabs(&self, en: bool, active: bool, full: bool) {
        let (process, perf) = tabs(full);
        for (rect, text, selected) in [
            (process, if en { "Processes" } else { "Processus" }, !active),
            (
                perf,
                if en { "Performance" } else { "Performances" },
                active,
            ),
        ] {
            let fill = if selected { 0xe1def7 } else { PAPER };
            self.rounded_control(rect, if selected { 0xa8a0d5 } else { BUTTON_EDGE }, fill);
            self.label(
                rect.x + 12,
                rect.y + 22,
                text,
                Font::Body,
                if selected { INKS[0] } else { MUTED },
            );
        }
    }

    pub(super) fn full_tasks(
        &self,
        p: &Performance,
        rows: &[crate::desktop_tools::Process],
        total: usize,
        en: bool,
    ) {
        self.fill(Rect::new(0, 0, super::ui_width(), super::ui_height()), PAPER);
        self.task_tabs(en, p.metric.is_some(), true);
        if let Some(metric) = p.metric {
            self.task_graph(p, metric, en, true);
            return;
        }
        let count = format!(
            "{total} {}",
            if en {
                "active tasks"
            } else {
                "tâches"
            }
        );
        self.label(super::ui_width() - 258, 68, &count, Font::Body, MUTED);
        self.fill(Rect::new(22, 92, super::ui_width() - 44, 31), 0xe8ebf5);
        self.label(36, 113, "PID", Font::Caption, MUTED);
        self.label(
            super::ui_width() / 3,
            113,
            if en { "State" } else { "État" },
            Font::Caption,
            MUTED,
        );
        let service_x=super::ui_width()/2;
        self.label(service_x,113,if en{"Service · wakeups"}else{"Service · réveils"},Font::Caption,MUTED);
        for (i, row) in rows.iter().enumerate() {
            self.text(service_x,144+i*27,row.service.chars(),Font::Caption,super::ui_width()-32,INK);
            let y = 126 + i * 27;
            self.label(36, y + 18, &format!("{}", row.pid), Font::Body, INK);
            self.label(super::ui_width() / 3, y + 18, row.state, Font::Body, INK);
            self.fill(Rect::new(22, y + 26, super::ui_width() - 44, 1), DIVIDER);
        }
    }

    pub(super) fn task_graph(&self, p: &Performance, metric: usize, en: bool, full: bool) {
        let Some(last) = p.previous else { return };
        let second = last.millis / 1000;
        let ink = INKS[metric];
        for (index, &color) in INKS.iter().enumerate() {
            let rect = metric_tab(index, full);
            self.fill(rect, if index == metric { 0xeceaf7 } else { WHITE });
            self.fill(
                Rect::new(rect.x, rect.y + rect.h - 2, rect.w, 2),
                if index == metric { color } else { DIVIDER },
            );
            self.label(
                rect.x + 10,
                rect.y + 16,
                name(index, en),
                Font::Caption,
                MUTED,
            );
            let current = p.value(second, index).map(|v| quantity(v, index, en));
            self.label(
                rect.x + 10,
                rect.y + 33,
                current.as_deref().unwrap_or("—"),
                Font::Caption,
                color,
            );
        }
        let chart = if full {
            Rect::new(26, 203, super::ui_width() - 52, super::ui_height() - 287)
        } else {
            Rect::new(144, 235, 510, 88)
        };
        let right = chart.x + chart.w;
        self.label(chart.x, chart.y - 12, name(metric, en), Font::Heading, INK);
        let peak = p.peak(second, metric);
        let limit = format!(
            "{} {}",
            if en { "Scale" } else { "Échelle" },
            quantity(peak, metric, en)
        );
        self.label(right - 204, chart.y - 13, &limit, Font::Caption, MUTED);
        self.fill(chart, WHITE);
        for n in 0..=4 {
            let y = chart.y + n * (chart.h - 1) / 4;
            self.fill(Rect::new(chart.x, y, chart.w, 1), DIVIDER);
        }
        if full {
            for (i, age) in ["−45 s", "−30 s", "−15 s"].into_iter().enumerate() {
                let x = chart.x + (i + 1) * (chart.w - 1) / 4;
                self.fill(Rect::new(x, chart.y, 1, chart.h), DIVIDER);
                self.label(x - 16, chart.y + chart.h + 21, age, Font::Caption, MUTED);
            }
        }
        let mut previous: Option<(usize, usize)> = None;
        for age in (0..SECONDS).rev() {
            let slot = SECONDS - 1 - age;
            let value = second
                .checked_sub(age as u64)
                .and_then(|sec| p.value(sec, metric));
            let point = value.map(|v| {
                (
                    chart.x + slot * (chart.w - 1) / 60,
                    chart.y + chart.h
                        - 1
                        - (u64::from(v.min(peak)) * (chart.h - 2) as u64 / u64::from(peak))
                            as usize,
                )
            });
            if let Some((x, y)) = point {
                if let Some((px, py)) = previous {
                    let mut last_y = py;
                    for cx in px + 1..=x {
                        let cy = ((py * (x - cx)) + (y * (cx - px))) / (x - px);
                        self.fill(
                            Rect::new(cx, cy.min(last_y), 1, cy.abs_diff(last_y) + 2),
                            ink,
                        );
                        last_y = cy;
                    }
                } else {
                    self.fill(Rect::new(x, y, 2, 2), ink);
                }
            }
            previous = point;
        }
        self.label(
            chart.x,
            chart.y + chart.h + 21,
            "−60 s",
            Font::Caption,
            MUTED,
        );
        self.label(
            right - 95,
            chart.y + chart.h + 21,
            if en { "Now" } else { "Maintenant" },
            Font::Caption,
            MUTED,
        );
        let detail = match metric {
            0 if en => String::from("Active scheduler samples / total samples"),
            0 => String::from("Échantillons actifs de l’ordonnanceur / total"),
            1 => {
                if let Some((used, total)) = last.ram {
                    format!(
                        "{} / {} {}",
                        quantity(used as u32, 1, en),
                        quantity(total as u32, 1, en),
                        if en { "tracked" } else { "suivis" }
                    )
                } else {
                    String::new()
                }
            }
            2 if en => String::from("Completed reads + writes · all block devices"),
            2 => String::from("Lectures + écritures terminées · tous les disques"),
            _ if en => String::from("Ethernet frames received + sent per second"),
            _ => String::from("Trames Ethernet reçues + émises par seconde"),
        };
        self.text(
            chart.x,
            chart.y + chart.h + 48,
            detail.chars(),
            Font::Caption,
            right,
            MUTED,
        );
        self.label(
            chart.x,
            chart.y + chart.h + 69,
            if en {
                "GPU telemetry unavailable"
            } else {
                "GPU · mesure indisponible"
            },
            Font::Caption,
            MUTED,
        );
    }
}
