//! The title bar's system monitor: this computer's CPU, GPU and RAM in use
//! now, as whole percentages. The app samples the machine (`sysinfo`; for
//! the GPU, IOKit on macOS, performance counters on Windows, sysfs and
//! `nvidia-smi` on Linux) and hands the raw numbers here; this module turns
//! them into percentages and into the chip's text. [`pdh`] and [`linux`]
//! read the Windows and Linux sources.

pub mod linux;
pub mod pdh;

/// Between two segments of the chip.
pub const SEPARATOR: &str = " · ";
/// A value not known yet: CPU before its second sample, RAM with no total.
pub const PENDING: &str = "–";

/// The machine's usage now; `None` where it isn't known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    pub cpu: Option<u8>,
    pub gpu: Option<u8>,
    pub ram: Option<u8>,
}

/// What a segment of the chip measures, in the chip's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metric {
    Cpu,
    Gpu,
    Ram,
}

/// A percentage as a whole number from 0 to 100; `None` for NaN.
pub fn clamp_percent(value: f64) -> Option<u8> {
    (!value.is_nan()).then(|| value.round().clamp(0., 100.) as u8)
}

/// The CPU in use after `refreshes` samples, `usage` the last one's. CPU
/// usage is the change between two samples, so the first has no value.
pub fn cpu_percent(refreshes: u32, usage: f64) -> Option<u8> {
    if refreshes < 2 {
        return None;
    }
    clamp_percent(usage)
}

/// `used` of `total` as a percentage; `None` when there is no total.
pub fn used_percent(used: u64, total: u64) -> Option<u8> {
    if total == 0 {
        return None;
    }
    clamp_percent(used as f64 / total as f64 * 100.)
}

/// The GPU in use from each accelerator's reported utilization: the
/// busiest one, so a second idle GPU doesn't hide the working one. `None`
/// when none reported.
pub fn gpu_percent(values: impl IntoIterator<Item = i64>) -> Option<u8> {
    values
        .into_iter()
        .max()
        .and_then(|value| clamp_percent(value as f64))
}

/// The segments the chip shows: CPU and RAM always (pending until known),
/// GPU only where it can be read.
pub fn segments(reading: &Reading) -> Vec<(Metric, Option<u8>)> {
    let mut shown = vec![(Metric::Cpu, reading.cpu)];
    if let Some(gpu) = reading.gpu {
        shown.push((Metric::Gpu, Some(gpu)));
    }
    shown.push((Metric::Ram, reading.ram));
    shown
}

/// One segment's text: its label and its value padded to four characters
/// (`100%`), so in a monospaced font the chip keeps its width as values
/// change.
pub fn segment_text(label: &str, value: Option<u8>) -> String {
    match value {
        Some(value) => format!("{label} {value:>3}%"),
        None => format!("{label} {PENDING:>4}"),
    }
}

/// The chip's whole text, each metric named by `label`.
pub fn chip_text<'a>(reading: &Reading, label: impl Fn(Metric) -> &'a str) -> String {
    segments(reading)
        .into_iter()
        .map(|(metric, value)| segment_text(label(metric), value))
        .collect::<Vec<_>>()
        .join(SEPARATOR)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(metric: Metric) -> &'static str {
        match metric {
            Metric::Cpu => "CPU",
            Metric::Gpu => "GPU",
            Metric::Ram => "RAM",
        }
    }

    #[test]
    fn percentages_are_whole_and_stay_between_0_and_100() {
        assert_eq!(clamp_percent(0.), Some(0));
        assert_eq!(clamp_percent(100.), Some(100));
        assert_eq!(clamp_percent(12.4), Some(12));
        assert_eq!(clamp_percent(12.5), Some(13));
        assert_eq!(clamp_percent(100.4), Some(100));
        assert_eq!(clamp_percent(250.), Some(100));
        assert_eq!(clamp_percent(-3.), Some(0));
        assert_eq!(clamp_percent(f64::INFINITY), Some(100));
        assert_eq!(clamp_percent(f64::NAN), None);
    }

    #[test]
    fn the_first_cpu_sample_has_no_value() {
        assert_eq!(cpu_percent(0, 0.), None);
        assert_eq!(cpu_percent(1, 37.), None);
        assert_eq!(cpu_percent(2, 37.), Some(37));
        assert_eq!(cpu_percent(2, 0.), Some(0));
        assert_eq!(cpu_percent(3, 100.), Some(100));
        assert_eq!(cpu_percent(3, 140.), Some(100));
    }

    #[test]
    fn ram_is_used_over_total_memory() {
        assert_eq!(used_percent(0, 16), Some(0));
        assert_eq!(used_percent(4, 16), Some(25));
        assert_eq!(used_percent(16, 16), Some(100));
        assert_eq!(used_percent(20, 16), Some(100));
        assert_eq!(used_percent(1, 3), Some(33));
        assert_eq!(used_percent(2, 3), Some(67));
        assert_eq!(used_percent(0, 0), None);
        assert_eq!(used_percent(5, 0), None);
        // Large totals don't overflow.
        assert_eq!(used_percent(u64::MAX / 2, u64::MAX), Some(50));
    }

    #[test]
    fn the_gpu_is_its_busiest_accelerator() {
        assert_eq!(gpu_percent([25]), Some(25));
        assert_eq!(gpu_percent([0]), Some(0));
        assert_eq!(gpu_percent([100]), Some(100));
        assert_eq!(gpu_percent([3, 61, 0]), Some(61));
        assert_eq!(gpu_percent([140]), Some(100));
        assert_eq!(gpu_percent([-5]), Some(0));
        assert_eq!(gpu_percent([]), None);
    }

    #[test]
    fn cpu_and_ram_always_show_and_gpu_only_when_read() {
        let all = Reading {
            cpu: Some(12),
            gpu: Some(25),
            ram: Some(61),
        };
        assert_eq!(
            segments(&all),
            [
                (Metric::Cpu, Some(12)),
                (Metric::Gpu, Some(25)),
                (Metric::Ram, Some(61))
            ]
        );
        let no_gpu = Reading { gpu: None, ..all };
        assert_eq!(
            segments(&no_gpu),
            [(Metric::Cpu, Some(12)), (Metric::Ram, Some(61))]
        );
        assert_eq!(
            segments(&Reading::default()),
            [(Metric::Cpu, None), (Metric::Ram, None)]
        );
    }

    #[test]
    fn a_segment_keeps_its_width_from_0_to_100() {
        assert_eq!(segment_text("CPU", Some(0)), "CPU   0%");
        assert_eq!(segment_text("CPU", Some(7)), "CPU   7%");
        assert_eq!(segment_text("CPU", Some(42)), "CPU  42%");
        assert_eq!(segment_text("CPU", Some(100)), "CPU 100%");
        assert_eq!(segment_text("CPU", None), "CPU    –");
        let widths: Vec<usize> = [Some(0), Some(42), Some(100), None]
            .into_iter()
            .map(|value| segment_text("RAM", value).chars().count())
            .collect();
        assert_eq!(widths, [8, 8, 8, 8]);
    }

    #[test]
    fn the_chip_reads_cpu_gpu_ram_in_that_order() {
        let all = Reading {
            cpu: Some(12),
            gpu: Some(25),
            ram: Some(61),
        };
        assert_eq!(chip_text(&all, label), "CPU  12% · GPU  25% · RAM  61%");
        assert_eq!(
            chip_text(&Reading { gpu: None, ..all }, label),
            "CPU  12% · RAM  61%"
        );
        // Before the second CPU sample.
        assert_eq!(
            chip_text(&Reading { cpu: None, ..all }, label),
            "CPU    – · GPU  25% · RAM  61%"
        );
        assert_eq!(
            chip_text(
                &Reading {
                    cpu: Some(100),
                    gpu: Some(0),
                    ram: Some(100)
                },
                label
            ),
            "CPU 100% · GPU   0% · RAM 100%"
        );
        // The labels come from the caller (the interface language).
        assert_eq!(
            chip_text(&Reading::default(), |m| match m {
                Metric::Cpu => "Proc",
                Metric::Gpu => "Gráf",
                Metric::Ram => "Mem",
            }),
            "Proc    – · Mem    –"
        );
    }
}
