//! The title bar's system monitor: a chip beside the notification bell with
//! this computer's CPU, GPU and RAM in use now, refreshed every couple of
//! seconds. One sampler serves every window: it reads the machine off the
//! UI thread (`sysinfo` for CPU and RAM, `platform::gpu` for the GPU) and
//! only the chip redraws when the numbers change. The percentages and the
//! chip's text are `gentle_core::sysmon`.

use std::time::Duration;

use gentle_core::sysmon::{self as model, Metric, Reading};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;
use sysinfo::System;

use crate::platform::gpu::Gpu;
use crate::shared::{language, ui};

/// How often the machine is read.
const INTERVAL: Duration = Duration::from_secs(2);

/// The last reading; the chip is its view.
pub struct Monitor {
    reading: Reading,
}

/// The app's one monitor and the task that keeps it current.
struct Sysmon {
    monitor: Entity<Monitor>,
    _sampler: Task<()>,
}

impl Global for Sysmon {}

/// Start sampling, once for the whole app; later calls do nothing.
pub fn start(cx: &mut App) {
    if cx.has_global::<Sysmon>() {
        return;
    }
    let monitor = cx.new(|_| Monitor {
        reading: Reading::default(),
    });
    let weak = monitor.downgrade();
    let sampler = cx.spawn(async move |cx| {
        // Built off the UI thread too: the GPU reader may look up a program
        // (Linux, possibly through the login shell) or open the system's
        // counters (Windows) when it starts.
        let mut sampler = cx
            .background_executor()
            .spawn(async move { Sampler::new() })
            .await;
        loop {
            let (back, reading) = cx
                .background_executor()
                .spawn(async move {
                    let reading = sampler.sample();
                    (sampler, reading)
                })
                .await;
            sampler = back;
            let shown = weak.update(cx, |monitor, cx| monitor.show(reading, cx));
            if shown.is_err() {
                return;
            }
            cx.background_executor().timer(INTERVAL).await;
        }
    });
    cx.set_global(Sysmon {
        monitor,
        _sampler: sampler,
    });
}

/// The chip, for the title bar; `None` before [`start`].
pub fn chip(cx: &App) -> Option<AnyView> {
    Some(cx.try_global::<Sysmon>()?.monitor.clone().into())
}

/// Show `reading` as if the sampler had just read it.
#[cfg(test)]
pub(crate) fn show(reading: Reading, cx: &mut App) {
    let monitor = cx.global::<Sysmon>().monitor.clone();
    monitor.update(cx, |monitor, cx| monitor.show(reading, cx));
}

impl Monitor {
    fn show(&mut self, reading: Reading, cx: &mut Context<Self>) {
        if self.reading != reading {
            self.reading = reading;
            cx.notify();
        }
    }
}

impl Render for Monitor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (cpu, gpu, ram) = (
            language::text(cx, "sysmon.cpu"),
            language::text(cx, "sysmon.gpu"),
            language::text(cx, "sysmon.ram"),
        );
        let text = model::chip_text(&self.reading, |metric| match metric {
            Metric::Cpu => cpu.as_str(),
            Metric::Gpu => gpu.as_str(),
            Metric::Ram => ram.as_str(),
        });
        let tip: SharedString = language::text(cx, "sysmon.tip").into();
        div()
            .id("sysmon-chip")
            .debug_selector(|| "sysmon-chip".into())
            .flex_none()
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            // Monospaced, so the chip keeps its width as the values change.
            .child(
                ui::chip(text, ui::muted())
                    .font_family(ui::mono())
                    .whitespace_nowrap(),
            )
    }
}

/// The machine's counters, kept between samples: CPU usage is the change
/// since the previous refresh, and some GPU readers compare with their
/// previous sample too.
struct Sampler {
    system: System,
    refreshes: u32,
    gpu: Gpu,
}

impl Sampler {
    fn new() -> Self {
        Self {
            system: System::new(),
            refreshes: 0,
            gpu: Gpu::new(),
        }
    }

    fn sample(&mut self) -> Reading {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.refreshes = self.refreshes.saturating_add(1);
        Reading {
            cpu: model::cpu_percent(self.refreshes, f64::from(self.system.global_cpu_usage())),
            gpu: model::gpu_percent(self.gpu.read()),
            ram: model::used_percent(self.system.used_memory(), self.system.total_memory()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Sampler;

    /// The real machine through the real sampler: RAM from the first
    /// sample, CPU only from the second (its usage is the change between
    /// two refreshes).
    #[test]
    fn the_first_sample_has_ram_and_no_cpu_and_the_second_has_both() {
        let mut sampler = Sampler::new();
        let first = sampler.sample();
        assert_eq!(first.cpu, None);
        assert!(first.ram.is_some_and(|ram| ram <= 100), "{first:?}");
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        let second = sampler.sample();
        assert!(second.cpu.is_some_and(|cpu| cpu <= 100), "{second:?}");
        assert!(second.ram.is_some_and(|ram| ram <= 100), "{second:?}");
    }
}
