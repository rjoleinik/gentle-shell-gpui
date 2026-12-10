//! Linux: the GPU's utilization from the kernel's DRM devices
//! (`/sys/class/drm`) and from NVIDIA's `nvidia-smi`. The app reads the
//! files and runs the program (`platform::gpu`); this module reads their
//! text.
//!
//! - AMD (`amdgpu`): `device/gpu_busy_percent`, the driver's own percentage.
//! - Intel (`i915`, `xe`): no utilization file, so it is estimated from how
//!   long each GT spent idle in its power-saving state (RC6, `gtidle`)
//!   between two samples: busy = 100 × (1 − Δidle / Δwall). This overstates
//!   the load: a GT that is awake but has nothing to do counts as busy. With
//!   power saving off it would read 100% all the time. `i915` says whether
//!   RC6 is on (`rc6_enable`), and a GT with it off gives no value. `xe` has
//!   no such flag, so the app gives an `xe` GT a value only once its idle
//!   counter has moved this session; power saving switched off later in the
//!   session can still read 100%.
//! - NVIDIA (`nvidia`): one `nvidia-smi` line per GPU.
//!
//! Reading a card's value files (or running `nvidia-smi`) may count as
//! using the GPU, so an idle card with runtime power management on is left
//! alone long enough to suspend: see [`touch`].

use std::time::Duration;

/// Whether a `/sys/class/drm` entry is a card (`card0`), not one of its
/// connectors (`card0-HDMI-A-1`) or a render node (`renderD128`).
pub fn is_card(name: &str) -> bool {
    numbered(name, "card")
}

/// Whether `name` is `prefix` followed by one or more digits only
/// (`gt0`, `tile1`).
pub fn numbered(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// A card's kernel driver, by the name its `device/driver` link points to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Driver {
    Amdgpu,
    I915,
    Xe,
    Nvidia,
}

impl Driver {
    /// The driver called `name`; `None` for one this monitor can't read.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "amdgpu" => Some(Self::Amdgpu),
            "i915" => Some(Self::I915),
            "xe" => Some(Self::Xe),
            "nvidia" => Some(Self::Nvidia),
            _ => None,
        }
    }
}

/// Whether a card's `device/power/runtime_status` says it is asleep.
/// Reading its other files would wake it, so a suspended card counts as
/// idle and is left alone.
pub fn suspended(runtime_status: &str) -> bool {
    runtime_status.trim() == "suspended"
}

/// How much longer than a card's autosuspend delay an idle card is left
/// alone, so the kernel's timer (rounded up to a whole second on older
/// kernels) and the suspend itself have time to happen.
pub const QUIET_MARGIN: Duration = Duration::from_secs(1);

/// Whether to read a card's value files (or run `nvidia-smi` for it) now.
///
/// A mitigation inferred from kernel behavior, unproven on hardware: those
/// reads may refresh the device's last-busy time, so reading an awake card
/// every couple of seconds could keep it from ever reaching its autosuspend
/// delay. A card whose last reading (`last`) was idle (0), whose
/// `device/power/control` reads `auto` and whose
/// `device/power/autosuspend_delay_ms` is a delay of 0 or more is left
/// alone until more than that delay plus [`QUIET_MARGIN`] has passed since
/// it was last read (`since_touched`; `None` when it never was). Anything
/// else (a busy card or one with no reading yet, `control` `on`, a file
/// that can't be read, a negative delay, which means never) reads now.
pub fn touch(
    last: Option<i64>,
    control: Option<&str>,
    autosuspend_delay_ms: Option<&str>,
    since_touched: Option<Duration>,
) -> bool {
    if last != Some(0) || control.map(str::trim) != Some("auto") {
        return true;
    }
    let delay = autosuspend_delay_ms.and_then(|text| text.trim().parse::<i64>().ok());
    let Some(delay) = delay.and_then(|ms| u64::try_from(ms).ok()) else {
        return true;
    };
    since_touched.is_none_or(|since| since > Duration::from_millis(delay) + QUIET_MARGIN)
}

/// `amdgpu`'s `gpu_busy_percent`: a decimal integer and a newline.
pub fn amd_busy(text: &str) -> Option<i64> {
    text.trim().parse().ok()
}

/// `i915`'s `rc6_enable`, a hexadecimal mask: whether RC6 is on (any bit
/// set); `None` when it doesn't read as one.
pub fn rc6_enabled(text: &str) -> Option<bool> {
    let text = text.trim();
    let digits = text.strip_prefix("0x").unwrap_or(text);
    u64::from_str_radix(digits, 16).ok().map(|mask| mask != 0)
}

/// How an Intel idle-residency file counts, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleCounter {
    /// `i915`'s `rc6_residency_ms`: a `u32` that wraps around.
    Wrapping32,
    /// `xe`'s `idle_residency_ms`: a `u64` that only grows.
    Counting64,
}

impl IdleCounter {
    /// The counter's value in `text`; `None` when it doesn't read as one
    /// (for [`IdleCounter::Wrapping32`], also when it doesn't fit 32 bits).
    pub fn value(self, text: &str) -> Option<u64> {
        let text = text.trim();
        // `parse` takes a leading `+`; the kernel never prints one.
        if !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        match self {
            Self::Wrapping32 => text.parse::<u32>().ok().map(u64::from),
            Self::Counting64 => text.parse().ok(),
        }
    }

    /// The estimated busy percentage between two readings `wall_ms`
    /// milliseconds apart: 100 × (1 − Δidle / Δwall), clamped to 0–100.
    /// `None` without elapsed time or when a counting counter went back.
    pub fn busy(self, before: u64, after: u64, wall_ms: f64) -> Option<i64> {
        if wall_ms.is_nan() || wall_ms <= 0. {
            return None;
        }
        let idle = match self {
            Self::Wrapping32 => u64::from((after as u32).wrapping_sub(before as u32)),
            Self::Counting64 => after.checked_sub(before)?,
        };
        super::clamp_percent(100. * (1. - idle as f64 / wall_ms)).map(i64::from)
    }
}

/// `nvidia-smi --query-gpu=utilization.gpu --format=csv,noheader,nounits`'s
/// output: one percentage per GPU per line. A line that isn't a number
/// (`N/A`, `[N/A]`, `[Not Supported]`) gives no value.
pub fn nvidia_smi(stdout: &str) -> Vec<i64> {
    stdout
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_are_card_and_digits_only() {
        assert!(is_card("card0"));
        assert!(is_card("card12"));
        for name in [
            "card",
            "card0-HDMI-A-1",
            "card1-eDP-1",
            "renderD128",
            "version",
            "card0a",
            "xcard0",
            "card+1",
            "",
        ] {
            assert!(!is_card(name), "{name:?}");
        }
        assert!(numbered("gt0", "gt"));
        assert!(numbered("tile3", "tile"));
        assert!(!numbered("gt", "gt"));
        assert!(!numbered("gtidle", "gt"));
    }

    #[test]
    fn only_known_drivers_are_read() {
        assert_eq!(Driver::from_name("amdgpu"), Some(Driver::Amdgpu));
        assert_eq!(Driver::from_name("i915"), Some(Driver::I915));
        assert_eq!(Driver::from_name("xe"), Some(Driver::Xe));
        assert_eq!(Driver::from_name("nvidia"), Some(Driver::Nvidia));
        for name in ["nouveau", "radeon", "virtio_gpu", "simpledrm", "AMDGPU", ""] {
            assert_eq!(Driver::from_name(name), None, "{name:?}");
        }
    }

    #[test]
    fn a_suspended_card_says_so() {
        assert!(suspended("suspended\n"));
        assert!(suspended("suspended"));
        for status in [
            "active\n",
            "suspending\n",
            "resuming\n",
            "unsupported\n",
            "",
        ] {
            assert!(!suspended(status), "{status:?}");
        }
    }

    #[test]
    fn an_idle_card_with_autosuspend_is_left_alone_past_its_delay() {
        let ms = Duration::from_millis;
        let window = ms(5_000) + QUIET_MARGIN;
        let quiet = |since| touch(Some(0), Some("auto\n"), Some("5000\n"), Some(since));
        assert!(!quiet(ms(0)));
        assert!(!quiet(ms(2_000)));
        // Exactly at the delay, and at the delay plus the margin: still left
        // alone; just past them: read.
        assert!(!quiet(ms(5_000)));
        assert!(!quiet(window));
        assert!(quiet(window + ms(1)));
        assert!(quiet(ms(60_000)));
        // Never read yet: read now.
        assert!(touch(Some(0), Some("auto"), Some("5000"), None));
        // A delay of 0 leaves only the margin.
        assert!(!touch(Some(0), Some("auto"), Some("0"), Some(QUIET_MARGIN)));
        assert!(touch(Some(0), Some("auto"), Some("0"), Some(ms(2_000))));
    }

    #[test]
    fn huge_values_and_surrounding_whitespace_are_fine() {
        assert!(touch(
            Some(0),
            Some("auto"),
            Some("9223372036854775807"),
            Some(Duration::MAX)
        ));
        assert!(!touch(
            Some(0),
            Some(" auto \n"),
            Some(" +5000 \n"),
            Some(Duration::from_secs(6))
        ));
    }

    #[test]
    fn every_other_card_is_read_every_sample() {
        let soon = Some(Duration::from_millis(2_000));
        // Busy, or no reading yet.
        assert!(touch(Some(1), Some("auto"), Some("5000"), soon));
        assert!(touch(Some(100), Some("auto"), Some("5000"), soon));
        assert!(touch(None, Some("auto"), Some("5000"), soon));
        // Runtime power management off, or its state unreadable.
        for control in [Some("on\n"), Some(""), Some("Auto"), None] {
            assert!(touch(Some(0), control, Some("5000"), soon), "{control:?}");
        }
        // A negative delay (never autosuspends) or one that can't be read.
        for delay in [Some("-1\n"), Some("-5000"), Some(""), Some("5s"), None] {
            assert!(touch(Some(0), Some("auto"), delay, soon), "{delay:?}");
        }
    }

    #[test]
    fn amd_reports_its_own_percentage() {
        assert_eq!(amd_busy("0\n"), Some(0));
        assert_eq!(amd_busy("37\n"), Some(37));
        assert_eq!(amd_busy("100\n"), Some(100));
        assert_eq!(amd_busy(" 5 \n"), Some(5));
        for text in ["", "\n", "N/A\n", "37%\n", "3 7\n"] {
            assert_eq!(amd_busy(text), None, "{text:?}");
        }
    }

    #[test]
    fn rc6_is_on_when_any_bit_of_its_mask_is_set() {
        assert_eq!(rc6_enabled("0\n"), Some(false));
        assert_eq!(rc6_enabled("0x0\n"), Some(false));
        assert_eq!(rc6_enabled("1\n"), Some(true));
        assert_eq!(rc6_enabled("7\n"), Some(true));
        assert_eq!(rc6_enabled("0x1\n"), Some(true));
        assert_eq!(rc6_enabled("f\n"), Some(true));
        assert_eq!(rc6_enabled(""), None);
        assert_eq!(rc6_enabled("on\n"), None);
    }

    #[test]
    fn idle_counters_read_as_milliseconds() {
        use IdleCounter::*;
        assert_eq!(Wrapping32.value("0\n"), Some(0));
        assert_eq!(Wrapping32.value("4294967295\n"), Some(u64::from(u32::MAX)));
        assert_eq!(Wrapping32.value("4294967296\n"), None);
        assert_eq!(Counting64.value("4294967296\n"), Some(1 << 32));
        assert_eq!(Counting64.value("18446744073709551615\n"), Some(u64::MAX));
        for counter in [Wrapping32, Counting64] {
            assert_eq!(counter.value(""), None);
            assert_eq!(counter.value("-1\n"), None);
            assert_eq!(counter.value("12ms\n"), None);
        }
    }

    #[test]
    fn busy_is_the_share_of_wall_time_not_idle() {
        use IdleCounter::*;
        for counter in [Wrapping32, Counting64] {
            // Idle the whole time, and not idle at all.
            assert_eq!(counter.busy(1_000, 3_000, 2_000.), Some(0));
            assert_eq!(counter.busy(1_000, 1_000, 2_000.), Some(100));
            assert_eq!(counter.busy(1_000, 2_500, 2_000.), Some(25));
            // Idle a little longer than the wall time measured: clamped.
            assert_eq!(counter.busy(1_000, 3_050, 2_000.), Some(0));
            // No time passed.
            assert_eq!(counter.busy(1_000, 1_000, 0.), None);
            assert_eq!(counter.busy(1_000, 1_000, -5.), None);
            assert_eq!(counter.busy(1_000, 1_000, f64::NAN), None);
        }
    }

    #[test]
    fn a_wrapping_counter_counts_across_its_wrap() {
        // 500 ms idle before the wrap and 1 000 after, over 2 s: 25% busy.
        let before = u64::from(u32::MAX) - 499;
        assert_eq!(
            IdleCounter::Wrapping32.busy(before, 1_000, 2_000.),
            Some(25)
        );
        // A counting counter that goes back (a reset) gives no value.
        assert_eq!(IdleCounter::Counting64.busy(before, 1_000, 2_000.), None);
    }

    #[test]
    fn nvidia_smi_prints_one_gpu_per_line() {
        assert_eq!(nvidia_smi("37\n"), [37]);
        assert_eq!(nvidia_smi("0\n100\n"), [0, 100]);
        assert_eq!(nvidia_smi(" 12 \r\n5\n"), [12, 5]);
        // Unsupported or garbled lines give no value; the rest still count.
        assert_eq!(nvidia_smi("[N/A]\n42\n"), [42]);
        for stdout in [
            "",
            "\n",
            "N/A\n",
            "[N/A]\n",
            "[Not Supported]\n",
            "No devices were found\n",
        ] {
            assert_eq!(nvidia_smi(stdout), Vec::<i64>::new(), "{stdout:?}");
        }
    }
}
