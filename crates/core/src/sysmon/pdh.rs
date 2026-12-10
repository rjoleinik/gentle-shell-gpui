//! Windows: the GPU's utilization from the `GPU Engine` performance counters
//! (PDH), the ones Task Manager shows. The app reads every instance of
//! `\GPU Engine(*)\Utilization Percentage` (`platform::gpu`) and hands the
//! instance names and values here.
//!
//! Each instance is one engine of one adapter as one process uses it,
//! named like `pid_1234_luid_0x00000000_0x0000D1B5_phys_0_eng_3_engtype_3D`.
//! Microsoft documents only that Task Manager shows "the busiest engine";
//! the name's shape and the sum across processes come from third-party code
//! that matches Task Manager, not from Microsoft.

use std::collections::BTreeMap;
use std::time::Duration;

/// The shortest time between two collections of the counters for a read
/// to give values: the rate is computed between them, and one over a few
/// milliseconds (the first read can follow the query's baseline that
/// closely) is noise.
pub const MIN_INTERVAL: Duration = Duration::from_secs(1);

/// Whether `since_collected`, the time since the previous collection, is
/// long enough for a read to give values. A read that isn't gives none and
/// doesn't collect, so the baseline stays.
/// `PDH_MORE_DATA`: the buffer is too small, which is the expected answer
/// to the call that only asks for the array's size.
pub const MORE_DATA: u32 = 0x8000_07D2;

/// Whether a PDH call's `status` is a failure worth saying why the GPU is
/// missing: anything but `ERROR_SUCCESS`, except [`MORE_DATA`] from the
/// call that only asks for the size (`sizing`).
pub fn failed(status: u32, sizing: bool) -> bool {
    status != 0 && !(sizing && status == MORE_DATA)
}

pub fn long_enough(since_collected: Duration) -> bool {
    since_collected >= MIN_INTERVAL
}

/// One physical GPU: the adapter's LUID (high and low parts) and its
/// physical index within a linked adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Adapter {
    pub luid: (u32, u32),
    pub phys: u32,
}

/// One engine (3D, copy, video decode, …) of one adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Engine {
    pub adapter: Adapter,
    pub index: u32,
}

/// The engine an instance name counts; `None` when the name doesn't have
/// the expected shape.
pub fn engine(instance: &str) -> Option<Engine> {
    let mut parts = instance.splitn(10, '_');
    // The part after `key`, when the next part is `key`.
    fn field<'a>(parts: &mut impl Iterator<Item = &'a str>, key: &str) -> Option<&'a str> {
        (parts.next()? == key).then(|| parts.next()).flatten()
    }
    field(&mut parts, "pid").and_then(decimal)?;
    let high = field(&mut parts, "luid").and_then(hex)?;
    let low = hex(parts.next()?)?;
    let phys = field(&mut parts, "phys").and_then(decimal)?;
    let index = field(&mut parts, "eng").and_then(decimal)?;
    // The engine's type (`3D`, `Copy`, `Video_Decode`, or nothing) only
    // names it; what's left must start with `engtype` and an underscore.
    let rest = parts.next()?;
    (rest == "engtype" || rest.starts_with("engtype_")).then_some(())?;
    Some(Engine {
        adapter: Adapter {
            luid: (high, low),
            phys,
        },
        index,
    })
}

/// Digits only, as a `u32`.
fn decimal(text: &str) -> Option<u32> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// `0x` and hex digits only, as a `u32`.
fn hex(text: &str) -> Option<u32> {
    let digits = text.strip_prefix("0x")?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

/// Whether a counter item's status (`CStatus`) says its value can be used:
/// `PDH_CSTATUS_VALID_DATA` (0) or `PDH_CSTATUS_NEW_DATA` (1).
pub fn value_valid(status: u32) -> bool {
    status == 0 || status == 1
}

/// Each adapter's utilization from the counter's instances, in adapter
/// order: every engine summed across processes, then the adapter's busiest
/// engine, as a whole percentage from 0 to 100. Instances whose name
/// doesn't parse and NaN values are skipped.
pub fn adapters<'a>(items: impl IntoIterator<Item = (&'a str, f64)>) -> Vec<i64> {
    let mut engines: BTreeMap<Engine, f64> = BTreeMap::new();
    for (name, value) in items {
        if value.is_nan() {
            continue;
        }
        if let Some(engine) = engine(name) {
            *engines.entry(engine).or_default() += value;
        }
    }
    let mut busiest: BTreeMap<Adapter, f64> = BTreeMap::new();
    for (engine, value) in engines {
        let slot = busiest.entry(engine.adapter).or_insert(value);
        *slot = slot.max(value);
    }
    busiest
        .into_values()
        .filter_map(|value| super::clamp_percent(value).map(i64::from))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: (u32, u32) = (0, 0xD1B5);

    #[test]
    fn only_error_statuses_are_failures() {
        // PDH_NO_DATA, PDH_INVALID_HANDLE, PDH_INVALID_DATA.
        for status in [0x8000_07D5, 0xC000_0BBC, 0xC000_0BC6] {
            assert!(failed(status, false), "{status:#X}");
            assert!(failed(status, true), "{status:#X}");
        }
        assert!(!failed(0, false));
        assert!(!failed(0, true));
        // Too small is expected only from the call asking for the size.
        assert!(!failed(MORE_DATA, true));
        assert!(failed(MORE_DATA, false));
    }

    #[test]
    fn a_read_needs_about_a_second_since_the_previous_collection() {
        let ms = Duration::from_millis;
        assert!(!long_enough(ms(0)));
        assert!(!long_enough(ms(3)));
        assert!(!long_enough(ms(999)));
        assert!(long_enough(ms(1_000)));
        assert!(long_enough(ms(2_000)));
    }

    #[test]
    fn an_instance_name_is_one_engine_of_one_adapter() {
        assert_eq!(
            engine("pid_1234_luid_0x00000000_0x0000D1B5_phys_0_eng_3_engtype_3D"),
            Some(Engine {
                adapter: Adapter { luid: A, phys: 0 },
                index: 3
            })
        );
        // Hex digits in either case; an engine type with underscores or
        // none at all.
        assert_eq!(
            engine("pid_7_luid_0x0000000A_0x0001ab40_phys_1_eng_12_engtype_Video_Decode"),
            Some(Engine {
                adapter: Adapter {
                    luid: (0xA, 0x1_AB40),
                    phys: 1
                },
                index: 12
            })
        );
        assert_eq!(
            engine("pid_0_luid_0x00000000_0x0000D1B5_phys_0_eng_0_engtype_"),
            Some(Engine {
                adapter: Adapter { luid: A, phys: 0 },
                index: 0
            })
        );
    }

    #[test]
    fn a_name_of_another_shape_counts_no_engine() {
        for name in [
            "",
            "_Total",
            "pid_1234",
            "pid_x_luid_0x00000000_0x0000D1B5_phys_0_eng_3_engtype_3D",
            "pid_1_luid_00000000_0x0000D1B5_phys_0_eng_3_engtype_3D",
            "pid_1_luid_0x0000000G_0x0000D1B5_phys_0_eng_3_engtype_3D",
            "pid_1_luid_0x1_00000000_0x0000D1B5_phys_0_eng_3_engtype_3D",
            "pid_1_luid_0x00000000_0x0000D1B5_phys__eng_3_engtype_3D",
            "pid_1_luid_0x00000000_0x0000D1B5_phys_0_eng_-3_engtype_3D",
            "pid_1_luid_0x00000000_0x0000D1B5_phys_0_eng_3",
            "pid_1_luid_0x00000000_0x0000D1B5_phys_0_eng_3_type_3D",
            "pid_1_luid_0x00000000_0x0000D1B5_phys_0_eng_3_engtypeX",
            "pid_1_luid_0x100000000_0x0000D1B5_phys_0_eng_3_engtype_3D",
        ] {
            assert_eq!(engine(name), None, "{name:?}");
        }
    }

    #[test]
    fn only_valid_and_new_data_count() {
        assert!(value_valid(0));
        assert!(value_valid(1));
        assert!(!value_valid(2));
        // PDH_CSTATUS_NO_INSTANCE, PDH_CSTATUS_INVALID_DATA.
        assert!(!value_valid(0x8000_07D1));
        assert!(!value_valid(0xC000_0BBA));
    }

    #[test]
    fn an_adapter_is_its_busiest_engine_summed_across_processes() {
        let name = |pid: u32, eng: u32| {
            format!("pid_{pid}_luid_0x00000000_0x0000D1B5_phys_0_eng_{eng}_engtype_3D")
        };
        let (p1e0, p2e0, p1e1) = (name(1, 0), name(2, 0), name(1, 1));
        // Engine 0: 30 + 25 across two processes beats engine 1's 40.
        assert_eq!(
            adapters([
                (p1e0.as_str(), 30.),
                (p2e0.as_str(), 25.),
                (p1e1.as_str(), 40.)
            ]),
            [55]
        );
        assert_eq!(adapters([(p1e0.as_str(), 0.)]), [0]);
        assert_eq!(adapters([(p1e0.as_str(), 100.)]), [100]);
        assert_eq!(adapters([(p1e0.as_str(), 12.4)]), [12]);
        // A sum over 100 is clamped, and so is a negative value.
        assert_eq!(
            adapters([(p1e0.as_str(), 70.), (p2e0.as_str(), 60.)]),
            [100]
        );
        assert_eq!(adapters([(p1e0.as_str(), -4.)]), [0]);
    }

    #[test]
    fn each_adapter_reports_on_its_own() {
        let a = "pid_1_luid_0x00000000_0x0000D1B5_phys_0_eng_0_engtype_3D";
        let a_phys1 = "pid_1_luid_0x00000000_0x0000D1B5_phys_1_eng_0_engtype_3D";
        let b = "pid_1_luid_0x00000000_0x00012A40_phys_0_eng_0_engtype_3D";
        let b_copy = "pid_9_luid_0x00000000_0x00012A40_phys_0_eng_4_engtype_Copy";
        // In adapter order (LUID, then physical index), whatever the order read.
        assert_eq!(
            adapters([(b, 5.), (a_phys1, 80.), (b_copy, 7.), (a, 20.)]),
            [20, 80, 7]
        );
    }

    #[test]
    fn unparsable_names_and_nan_values_are_skipped() {
        let a = "pid_1_luid_0x00000000_0x0000D1B5_phys_0_eng_0_engtype_3D";
        assert_eq!(adapters([("_Total", 90.), (a, 10.)]), [10]);
        assert_eq!(adapters([(a, f64::NAN)]), Vec::<i64>::new());
        assert_eq!(adapters([(a, f64::NAN), (a, 15.)]), [15]);
        assert_eq!(adapters([("garbage", 50.)]), Vec::<i64>::new());
        assert_eq!(adapters([]), Vec::<i64>::new());
    }

    #[test]
    fn an_adapter_is_its_busiest_engine_not_the_sum_of_its_engines() {
        let e0 = "pid_1_luid_0x00000000_0x0000D1B5_phys_0_eng_0_engtype_3D";
        let e1 = "pid_1_luid_0x00000000_0x0000D1B5_phys_0_eng_1_engtype_Copy";
        assert_eq!(adapters([(e0, 40.), (e1, 40.)]), [40]);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let a = "pid_1_luid_0x00000000_0x0000D1B5_phys_0_eng_0_engtype_3D";
        assert_eq!(adapters([(a, 250.)]), [100]);
        assert_eq!(adapters([(a, f64::INFINITY)]), [100]);
        assert_eq!(adapters([(a, f64::NEG_INFINITY)]), [0]);
        assert_eq!(adapters([(a, 99.5)]), [100]);
        assert_eq!(adapters([(a, 0.49)]), [0]);
    }

    #[test]
    fn numbers_written_another_way_count_no_engine() {
        for name in [
            "pid_1_luid_0X00000000_0x0000D1B5_phys_0_eng_0_engtype_3D",
            " pid_1_luid_0x00000000_0x0000D1B5_phys_0_eng_0_engtype_3D",
            "pid_+1_luid_0x00000000_0x0000D1B5_phys_0_eng_0_engtype_3D",
            "pid_1_luid_0x_0x0000D1B5_phys_0_eng_0_engtype_3D",
            "pid_4294967296_luid_0x00000000_0x0000D1B5_phys_0_eng_0_engtype_3D",
        ] {
            assert_eq!(engine(name), None, "{name:?}");
        }
        assert!(
            engine("pid_1_luid_0x00000000_0x0000D1B5_phys_0_eng_0_engtype_Video_Codec_0").is_some()
        );
    }
}
