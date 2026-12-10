//! Linux: each GPU's utilization from its DRM card in sysfs (AMD's own
//! percentage, an estimate from idle residency for Intel) and from
//! `nvidia-smi` for NVIDIA. The text of each file and of the program's
//! output is read by `gentle_core::sysmon::linux`.
//!
//! The reader takes the cards' directory as a parameter and uses plain
//! `std::fs` and `std::process`, so its tests run on any Unix against a fake
//! tree; only [`Reader::system`] names the real `/sys/class/drm`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use gentle_core::sysmon::linux::{self as model, Driver, IdleCounter};

/// Where the kernel lists the DRM cards.
#[cfg(target_os = "linux")]
const DRM: &str = "/sys/class/drm";
/// One utilization percentage per GPU per line, nothing else.
const NVIDIA_SMI_ARGS: [&str; 2] = [
    "--query-gpu=utilization.gpu",
    "--format=csv,noheader,nounits",
];
/// How long `nvidia-smi` may take before it's stopped and the sample goes
/// without it. Generous: with persistence mode off it starts the driver
/// each time.
const NVIDIA_SMI_TIMEOUT: Duration = Duration::from_secs(3);
/// Failed `nvidia-smi` runs in a row (it can't start, it hangs, or it exits
/// with an error) after which it isn't run again this session. A leftover
/// install with no driver would otherwise start a failing process every
/// couple of seconds for as long as the app is open; a few tries still ride
/// out a one-off hiccup, and any successful run starts the count over.
const NVIDIA_SMI_GIVE_UP: u32 = 3;

/// A card's last reading and when its value files were last read (for
/// NVIDIA, when `nvidia-smi` last ran): what decides whether it's read now
/// ([`model::touch`]).
#[derive(Clone, Copy, Debug, Default)]
struct Seen {
    last: Option<i64>,
    touched: Option<Instant>,
}

/// The GPUs' readers and what the Intel estimate keeps between samples.
pub(super) struct Reader {
    /// The directory holding the `card<N>` entries.
    root: PathBuf,
    /// `nvidia-smi`, looked up once; `None` when it isn't installed.
    nvidia_smi: Option<PathBuf>,
    nvidia_smi_timeout: Duration,
    /// `nvidia-smi`'s failed runs in a row; at [`NVIDIA_SMI_GIVE_UP`] it
    /// isn't run again.
    nvidia_smi_failures: u32,
    /// Each Intel idle counter's last value and when it was read, by file.
    /// Only counters read in the last sample stay, so a GT that went to
    /// sleep (or away) starts over with no value.
    idle: HashMap<PathBuf, (u64, Instant)>,
    /// Idle counters with no enable flag beside them (`xe`) seen moving
    /// this session: proof that the GT's power saving works.
    moved: HashSet<PathBuf>,
    /// Each card read in the last sample (NVIDIA's aside), by its entry.
    seen: HashMap<PathBuf, Seen>,
    /// `nvidia-smi`'s values from its last run and when it ran.
    nvidia_values: Vec<i64>,
    nvidia_touched: Option<Instant>,
    /// Whether a card of a driver this can't read has been logged.
    unknown_logged: bool,
    /// Where the reader says, once, why a GPU is left out: standard error,
    /// replaced in tests.
    log: Box<dyn FnMut(&str) + Send>,
}

impl Reader {
    /// This machine's GPUs.
    #[cfg(target_os = "linux")]
    pub(super) fn system() -> Self {
        Self::new(PathBuf::from(DRM), pi_rpc::find_program("nvidia-smi"))
    }

    pub(super) fn new(root: PathBuf, nvidia_smi: Option<PathBuf>) -> Self {
        Self {
            root,
            nvidia_smi,
            nvidia_smi_timeout: NVIDIA_SMI_TIMEOUT,
            nvidia_smi_failures: 0,
            idle: HashMap::new(),
            moved: HashSet::new(),
            seen: HashMap::new(),
            nvidia_values: Vec::new(),
            nvidia_touched: None,
            unknown_logged: false,
            log: Box::new(|line| eprintln!("{line}")),
        }
    }

    /// Each GPU's utilization that can be read now, `now` being when.
    pub(super) fn read(&mut self, now: Instant) -> Vec<i64> {
        let mut values = Vec::new();
        let mut idle = HashMap::new();
        let mut seen = HashMap::new();
        let mut nvidia_cards = Vec::new();
        let mut nvidia_asleep = false;
        let mut unknown = Vec::new();
        for card in cards(&self.root) {
            let Some(name) = driver_name(&card) else {
                continue;
            };
            // A driver this can't read gives nothing, not even a 0.
            let Some(driver) = Driver::from_name(&name) else {
                let entry = card.file_name().unwrap_or_default().to_string_lossy();
                unknown.push(format!("{entry} ({name})"));
                continue;
            };
            let before = self.seen.get(&card).copied().unwrap_or_default();
            // Reading a runtime-suspended GPU's files wakes it, and a
            // sample every couple of seconds would keep a laptop's discrete
            // GPU awake: asleep is idle, and nothing else is read.
            if read(&card.join("device/power/runtime_status")).is_some_and(|s| model::suspended(&s))
            {
                values.push(0);
                nvidia_asleep |= driver == Driver::Nvidia;
                // Idle, but not read: a quiet window still counts from
                // the last read.
                seen.insert(
                    card,
                    Seen {
                        last: Some(0),
                        ..before
                    },
                );
                continue;
            }
            // Read below, all NVIDIA GPUs at once.
            if driver == Driver::Nvidia {
                nvidia_cards.push(card);
                continue;
            }
            // An idle card left alone so it can suspend keeps its last
            // value, and an Intel GT its baseline, so the estimate on the
            // next read spans the whole window.
            if !touch(&card, before, now) {
                values.extend(before.last);
                idle.extend(
                    (self.idle.iter())
                        .filter(|(counter, _)| counter.starts_with(&card))
                        .map(|(counter, read)| (counter.clone(), *read)),
                );
                seen.insert(card, before);
                continue;
            }
            let value = match driver {
                Driver::Amdgpu => {
                    read(&card.join("device/gpu_busy_percent")).and_then(|s| model::amd_busy(&s))
                }
                Driver::I915 | Driver::Xe => self.intel(&card, driver, now, &mut idle),
                Driver::Nvidia => None,
            };
            values.extend(value);
            let touched = Some(now);
            seen.insert(
                card,
                Seen {
                    last: value,
                    touched,
                },
            );
        }
        self.idle = idle;
        self.seen = seen;
        if !unknown.is_empty() && !self.unknown_logged {
            self.unknown_logged = true;
            (self.log)(&format!(
                "gentle-shell-gpui: system monitor: no GPU reader for {}; left out",
                unknown.join(", ")
            ));
        }
        if !nvidia_asleep {
            values.extend(self.nvidia(&nvidia_cards, now));
        }
        values
    }

    /// The NVIDIA GPUs' utilization from `nvidia-smi`, `cards` being their
    /// DRM entries, none of them asleep.
    ///
    /// `nvidia-smi` wakes every NVIDIA GPU it queries, so the caller doesn't
    /// run it while one sleeps (that one already counts as idle); such a
    /// skipped sample counts neither as a failure nor as a success. Known
    /// limit: a sleeping NVIDIA GPU is only seen through its DRM `card*`
    /// entry, which exists only with `nvidia-drm` loaded. Without it there
    /// is no such entry, `nvidia-smi` runs every sample and may wake the
    /// GPU. (No PCI scan here on purpose.) It doesn't run either while
    /// every NVIDIA card is idle and may still suspend ([`touch`]): they
    /// keep the last run's values, and such a sample counts neither way.
    fn nvidia(&mut self, cards: &[PathBuf], now: Instant) -> Vec<i64> {
        if self.nvidia_smi_failures >= NVIDIA_SMI_GIVE_UP {
            return Vec::new();
        }
        let Some(program) = &self.nvidia_smi else {
            return Vec::new();
        };
        let seen = Seen {
            last: self.nvidia_values.iter().max().copied(),
            touched: self.nvidia_touched,
        };
        if !cards.is_empty() && cards.iter().all(|card| !touch(card, seen, now)) {
            return self.nvidia_values.clone();
        }
        self.nvidia_touched = Some(now);
        match run(program, &NVIDIA_SMI_ARGS, self.nvidia_smi_timeout) {
            // A run that printed no number (`N/A`) still worked.
            Some(stdout) => {
                self.nvidia_smi_failures = 0;
                self.nvidia_values = model::nvidia_smi(&stdout);
            }
            None => {
                self.nvidia_values.clear();
                self.nvidia_smi_failures += 1;
                if self.nvidia_smi_failures == NVIDIA_SMI_GIVE_UP {
                    (self.log)(&format!(
                        "gentle-shell-gpui: system monitor: nvidia-smi failed \
                         {NVIDIA_SMI_GIVE_UP} times in a row and won't run again; \
                         NVIDIA GPUs are left out until the app restarts"
                    ));
                }
            }
        }
        self.nvidia_values.clone()
    }

    /// An Intel card's estimated utilization: its busiest GT's, from how
    /// long each GT was idle since the previous sample. An estimate that
    /// overstates the load (a GT awake with nothing to do counts as busy);
    /// `None` on a GT's first sample and where its idle state can't be
    /// trusted. Each counter read goes into `idle` for the next sample.
    fn intel(
        &mut self,
        card: &Path,
        driver: Driver,
        now: Instant,
        idle: &mut HashMap<PathBuf, (u64, Instant)>,
    ) -> Option<i64> {
        let mut busiest = None;
        for (counter, kind, rc6_enable) in idle_counters(card, driver) {
            // With RC6 off the GT never counts as idle and would read 100%.
            if let Some(rc6_enable) = &rc6_enable
                && read(rc6_enable).and_then(|s| model::rc6_enabled(&s)) != Some(true)
            {
                continue;
            }
            let Some(value) = read(&counter).and_then(|s| kind.value(&s)) else {
                continue;
            };
            let previous = self.idle.get(&counter).copied();
            let mut busy = previous.and_then(|(before, at)| {
                let wall = now.saturating_duration_since(at).as_secs_f64() * 1000.;
                kind.busy(before, value, wall)
            });
            // With no enable flag to read (`xe`), power saving switched off
            // would read 100% forever. So such a GT gives a value only once
            // its idle counter has been seen to move this session (a GT
            // with power saving off never moves it). The trade-off: a GT
            // truly 100% busy from the first sample shows no value until it
            // idles once, and one whose power saving is switched off later
            // in the session can read 100%.
            if rc6_enable.is_none() {
                if previous.is_some_and(|(before, _)| value > before) {
                    self.moved.insert(counter.clone());
                }
                if !self.moved.contains(&counter) {
                    busy = None;
                }
            }
            idle.insert(counter, (value, now));
            busiest = busiest.max(busy);
        }
        busiest
    }
}

/// The idle-residency files of an Intel card's GTs: each file, how it
/// counts and, for `i915`, the `rc6_enable` beside it.
fn idle_counters(card: &Path, driver: Driver) -> Vec<(PathBuf, IdleCounter, Option<PathBuf>)> {
    match driver {
        Driver::I915 => {
            let gts = numbered(&card.join("gt"), "gt");
            // Older kernels have one counter for the whole card.
            let dirs = if gts.is_empty() {
                vec![card.join("power")]
            } else {
                gts
            };
            dirs.into_iter()
                .map(|dir| {
                    let enable = dir.join("rc6_enable");
                    (
                        dir.join("rc6_residency_ms"),
                        IdleCounter::Wrapping32,
                        Some(enable),
                    )
                })
                .collect()
        }
        Driver::Xe => numbered(&card.join("device"), "tile")
            .into_iter()
            .flat_map(|tile| numbered(&tile, "gt"))
            .map(|gt| {
                (
                    gt.join("gtidle/idle_residency_ms"),
                    IdleCounter::Counting64,
                    None,
                )
            })
            .collect(),
        Driver::Amdgpu | Driver::Nvidia => Vec::new(),
    }
}

/// The `card<N>` entries under `root`, in name order.
fn cards(root: &Path) -> Vec<PathBuf> {
    numbered(root, "card")
}

/// The entries of `dir` named `prefix` and digits, in name order; none when
/// `dir` can't be read.
fn numbered(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| model::numbered(&entry.file_name().to_string_lossy(), prefix))
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

/// The name of the card's driver, from where its `device/driver` link
/// points.
fn driver_name(card: &Path) -> Option<String> {
    let target = std::fs::read_link(card.join("device/driver")).ok()?;
    Some(target.file_name()?.to_string_lossy().into_owned())
}

/// Whether to read `card`'s value files now, given what was `seen` of it.
/// Its power files are only read for a card whose last reading was idle;
/// `runtime_status` is checked every sample anyway. See [`model::touch`]
/// (a mitigation inferred from kernel behavior, unproven on hardware).
fn touch(card: &Path, seen: Seen, now: Instant) -> bool {
    if seen.last != Some(0) {
        return true;
    }
    let power = card.join("device/power");
    model::touch(
        seen.last,
        read(&power.join("control")).as_deref(),
        read(&power.join("autosuspend_delay_ms")).as_deref(),
        seen.touched.map(|at| now.saturating_duration_since(at)),
    )
}

/// A sysfs file's text; `None` when it's missing or its read fails (a
/// failed sensor read is an I/O error).
fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// `program`'s standard output when it exits successfully within
/// `timeout`; otherwise it's stopped and there is none. The sampler calls
/// this from its one task, so two never run at once. The output (a line
/// per GPU) is far smaller than a pipe's buffer, so it's read after the
/// exit.
fn run(program: &Path, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = pi_rpc::command(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(25));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    /// A fake `/sys/class/drm` in a fresh temp directory, removed on drop.
    struct Tree(PathBuf);

    impl Tree {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            loop {
                let path = std::env::temp_dir().join(format!(
                    "gentle-gpu-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("{e}"),
                }
            }
        }

        fn root(&self) -> PathBuf {
            self.0.join("drm")
        }

        /// A card entry whose `device/driver` links to a driver called
        /// `driver` (as sysfs does, to a directory that needn't exist here).
        fn card(&self, name: &str, driver: &str) {
            let device = self.root().join(name).join("device");
            fs::create_dir_all(&device).unwrap();
            symlink(
                format!("../../../bus/pci/drivers/{driver}"),
                device.join("driver"),
            )
            .unwrap();
        }

        /// `text` at `path` under the fake root.
        fn file(&self, path: &str, text: &str) {
            let path = self.root().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        /// A stand-in `nvidia-smi` running `script` (a shell script body).
        fn program(&self, script: &str) -> PathBuf {
            let path = self.0.join("nvidia-smi");
            let probe = format!("[ -n \"${PROBE}\" ] && exit 0");
            fs::write(&path, format!("#!/bin/sh\n{probe}\n{script}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            // Another test's thread may fork while this file is open for
            // writing; its child holds the write descriptor until it execs,
            // and running the script meanwhile fails with ETXTBSY. Every
            // such child forked before the write closed, so once one run
            // starts no child holds it any more: probe (the script exits
            // at once, logging nothing) until a run starts.
            loop {
                match std::process::Command::new(&path).env(PROBE, "1").status() {
                    Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    probed => break assert!(probed.unwrap().success()),
                }
            }
            path
        }

        /// A stand-in `nvidia-smi` that notes each run in a log, then runs
        /// `script`.
        fn counted_program(&self, script: &str) -> PathBuf {
            let log = self.0.join("runs");
            self.program(&format!("echo run >> '{}'\n{script}", log.display()))
        }

        /// How many times the counted program ran.
        fn runs(&self) -> usize {
            fs::read_to_string(self.0.join("runs")).map_or(0, |log| log.lines().count())
        }

        fn reader(&self, nvidia_smi: Option<PathBuf>) -> Reader {
            Reader::new(self.root(), nvidia_smi)
        }

        /// A reader whose log lines go into the returned list.
        fn logged_reader(
            &self,
            nvidia_smi: Option<PathBuf>,
        ) -> (Reader, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
            let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut reader = self.reader(nvidia_smi);
            let sink = lines.clone();
            reader.log = Box::new(move |line| sink.lock().unwrap().push(line.to_string()));
            (reader, lines)
        }

        /// A card's runtime power management: its `control` and its
        /// `autosuspend_delay_ms`, each left out when `None`.
        fn power(&self, card: &str, control: Option<&str>, delay: Option<&str>) {
            for (name, text) in [("control", control), ("autosuspend_delay_ms", delay)] {
                if let Some(text) = text {
                    self.file(&format!("{card}/device/power/{name}"), &format!("{text}\n"));
                }
            }
        }

        /// A FIFO in place of the file at `path`: opening it with no writer
        /// blocks, so a reader that touched it wouldn't return.
        fn fifo(&self, path: &str) {
            let path = self.root().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let _ = fs::remove_file(&path);
            let made = std::process::Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap();
            assert!(made.success());
        }
    }

    /// `reader.read(now)` on another thread; the reader and the values, or
    /// `None` when it doesn't return within 5 s (it opened a FIFO).
    fn read_off_thread(mut reader: Reader, now: Instant) -> Option<(Reader, Vec<i64>)> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let values = reader.read(now);
            let _ = tx.send((reader, values));
        });
        rx.recv_timeout(5 * SECOND).ok()
    }

    /// An autosuspend delay of 5 s and the quiet window it gives.
    const DELAY: &str = "5000";
    const WINDOW: Duration = Duration::from_millis(5_000)
        .checked_add(model::QUIET_MARGIN)
        .unwrap();
    const MS: Duration = Duration::from_millis(1);

    impl Drop for Tree {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    const SECOND: Duration = Duration::from_secs(1);
    /// Set only by the probe in [`Tree::program`].
    const PROBE: &str = "GENTLE_FAKE_NVIDIA_SMI_PROBE";

    #[test]
    fn amd_reports_its_busy_percentage_per_card() {
        let tree = Tree::new();
        tree.card("card0", "amdgpu");
        tree.file("card0/device/gpu_busy_percent", "37\n");
        tree.card("card1", "amdgpu");
        tree.file("card1/device/gpu_busy_percent", "100\n");
        tree.card("card2", "amdgpu");
        tree.file("card2/device/gpu_busy_percent", "0\n");
        let mut values = tree.reader(None).read(Instant::now());
        values.sort();
        assert_eq!(values, [0, 37, 100]);
    }

    #[test]
    fn only_cards_with_a_known_driver_are_read() {
        let tree = Tree::new();
        tree.card("card0", "amdgpu");
        tree.file("card0/device/gpu_busy_percent", "12\n");
        // A connector, a render node and a card of an unknown driver look
        // alike but give nothing.
        for name in ["card0-HDMI-A-1", "renderD128"] {
            tree.card(name, "amdgpu");
            tree.file(&format!("{name}/device/gpu_busy_percent"), "99\n");
        }
        tree.card("card1", "nouveau");
        tree.file("card1/device/gpu_busy_percent", "88\n");
        // A card with no driver link, and one whose sensor read failed.
        tree.file("card2/device/gpu_busy_percent", "77\n");
        tree.card("card3", "amdgpu");
        assert_eq!(tree.reader(None).read(Instant::now()), [12]);
    }

    #[test]
    fn nothing_to_read_gives_no_value() {
        let tree = Tree::new();
        assert_eq!(tree.reader(None).read(Instant::now()), Vec::<i64>::new());
        fs::create_dir_all(tree.root()).unwrap();
        assert_eq!(tree.reader(None).read(Instant::now()), Vec::<i64>::new());
    }

    #[test]
    fn a_suspended_card_is_idle_and_left_asleep() {
        let tree = Tree::new();
        tree.card("card0", "amdgpu");
        tree.file("card0/device/gpu_busy_percent", "90\n");
        tree.file("card0/device/power/runtime_status", "suspended\n");
        assert_eq!(tree.reader(None).read(Instant::now()), [0]);
        tree.file("card0/device/power/runtime_status", "active\n");
        assert_eq!(tree.reader(None).read(Instant::now()), [90]);
    }

    #[test]
    fn intel_is_estimated_from_idle_time_from_the_second_sample() {
        let tree = Tree::new();
        tree.card("card0", "i915");
        tree.file("card0/gt/gt0/rc6_enable", "1\n");
        tree.file("card0/gt/gt0/rc6_residency_ms", "10000\n");
        tree.file("card0/gt/gt1/rc6_enable", "1\n");
        tree.file("card0/gt/gt1/rc6_residency_ms", "50000\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        // The first sample of a GT has nothing to compare with.
        assert_eq!(reader.read(start), Vec::<i64>::new());
        // GT0 idle 1.5 s of 2 (25% busy), GT1 idle 0.5 s (75%): the card is
        // its busiest GT.
        tree.file("card0/gt/gt0/rc6_residency_ms", "11500\n");
        tree.file("card0/gt/gt1/rc6_residency_ms", "50500\n");
        assert_eq!(reader.read(start + 2 * SECOND), [75]);
        // Idle the whole time, then not at all.
        tree.file("card0/gt/gt0/rc6_residency_ms", "13500\n");
        tree.file("card0/gt/gt1/rc6_residency_ms", "52500\n");
        assert_eq!(reader.read(start + 4 * SECOND), [0]);
        assert_eq!(reader.read(start + 6 * SECOND), [100]);
    }

    #[test]
    fn intels_rc6_counter_wraps_around() {
        let tree = Tree::new();
        tree.card("card0", "i915");
        tree.file("card0/gt/gt0/rc6_enable", "1\n");
        tree.file("card0/gt/gt0/rc6_residency_ms", "4294966796\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), Vec::<i64>::new());
        // 500 ms idle before the wrap and 1 000 after, over 2 s.
        tree.file("card0/gt/gt0/rc6_residency_ms", "1000\n");
        assert_eq!(reader.read(start + 2 * SECOND), [25]);
    }

    #[test]
    fn intel_with_rc6_disabled_gives_no_value() {
        let tree = Tree::new();
        tree.card("card0", "i915");
        tree.file("card0/gt/gt0/rc6_enable", "0\n");
        tree.file("card0/gt/gt0/rc6_residency_ms", "0\n");
        // A GT whose `rc6_enable` can't be read gives no value either.
        tree.file("card0/gt/gt1/rc6_residency_ms", "0\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), Vec::<i64>::new());
        assert_eq!(reader.read(start + 2 * SECOND), Vec::<i64>::new());
    }

    #[test]
    fn older_intel_kernels_count_rc6_for_the_whole_card() {
        let tree = Tree::new();
        tree.card("card0", "i915");
        tree.file("card0/power/rc6_enable", "0x1\n");
        tree.file("card0/power/rc6_residency_ms", "1000\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), Vec::<i64>::new());
        tree.file("card0/power/rc6_residency_ms", "2000\n");
        assert_eq!(reader.read(start + 2 * SECOND), [50]);
    }

    #[test]
    fn intel_xe_counts_every_gt_of_every_tile() {
        let tree = Tree::new();
        tree.card("card1", "xe");
        tree.file("card1/device/tile0/gt0/gtidle/idle_residency_ms", "100\n");
        tree.file("card1/device/tile0/gt1/gtidle/idle_residency_ms", "100\n");
        tree.file("card1/device/tile1/gt2/gtidle/idle_residency_ms", "100\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), Vec::<i64>::new());
        tree.file("card1/device/tile0/gt0/gtidle/idle_residency_ms", "2100\n");
        tree.file("card1/device/tile0/gt1/gtidle/idle_residency_ms", "1100\n");
        tree.file("card1/device/tile1/gt2/gtidle/idle_residency_ms", "1700\n");
        assert_eq!(reader.read(start + 2 * SECOND), [50]);
    }

    #[test]
    fn an_intel_gpu_that_slept_starts_over() {
        let tree = Tree::new();
        tree.card("card0", "i915");
        tree.file("card0/gt/gt0/rc6_enable", "1\n");
        tree.file("card0/gt/gt0/rc6_residency_ms", "1000\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), Vec::<i64>::new());
        tree.file("card0/device/power/runtime_status", "suspended\n");
        assert_eq!(reader.read(start + 2 * SECOND), [0]);
        // Awake again: the counter before the sleep is no baseline.
        tree.file("card0/device/power/runtime_status", "active\n");
        tree.file("card0/gt/gt0/rc6_residency_ms", "1000\n");
        assert_eq!(reader.read(start + 4 * SECOND), Vec::<i64>::new());
        tree.file("card0/gt/gt0/rc6_residency_ms", "2000\n");
        assert_eq!(reader.read(start + 6 * SECOND), [50]);
    }

    #[test]
    fn nvidia_comes_from_nvidia_smi() {
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        tree.card("card1", "amdgpu");
        tree.file("card1/device/gpu_busy_percent", "5\n");
        let program = tree.program(
            r#"[ "$*" = "--query-gpu=utilization.gpu --format=csv,noheader,nounits" ] || exit 2
echo 42
echo '[N/A]'"#,
        );
        let mut values = tree.reader(Some(program)).read(Instant::now());
        values.sort();
        assert_eq!(values, [5, 42]);
    }

    #[test]
    fn nvidia_smi_failing_or_silent_gives_no_value() {
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        for script in ["echo 42; exit 1", "", "echo N/A", "exit 0"] {
            let program = tree.program(script);
            assert_eq!(
                tree.reader(Some(program)).read(Instant::now()),
                Vec::<i64>::new(),
                "{script:?}"
            );
        }
        let missing = tree.0.join("missing-nvidia-smi");
        assert_eq!(
            tree.reader(Some(missing)).read(Instant::now()),
            Vec::<i64>::new()
        );
    }

    #[test]
    fn nvidia_smi_that_hangs_is_stopped() {
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        let program = tree.program("sleep 5; echo 42");
        let mut reader = tree.reader(Some(program));
        reader.nvidia_smi_timeout = Duration::from_millis(200);
        let started = Instant::now();
        assert_eq!(reader.read(Instant::now()), Vec::<i64>::new());
        assert!(started.elapsed() < 3 * SECOND, "{:?}", started.elapsed());
    }

    #[test]
    fn nvidia_smi_that_keeps_failing_is_given_up() {
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        let program = tree.counted_program("echo 42; exit 1");
        let mut reader = tree.reader(Some(program));
        for _ in 0..NVIDIA_SMI_GIVE_UP + 3 {
            assert_eq!(reader.read(Instant::now()), Vec::<i64>::new());
        }
        assert_eq!(tree.runs(), NVIDIA_SMI_GIVE_UP as usize);
    }

    #[test]
    fn a_successful_run_starts_the_failures_over() {
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        let ok = tree.0.join("ok");
        let program = tree.counted_program(&format!(
            "[ -f '{}' ] && {{ echo 42; exit 0; }}\nexit 1",
            ok.display()
        ));
        let mut reader = tree.reader(Some(program));
        // Two failures, then a success.
        assert_eq!(reader.read(Instant::now()), Vec::<i64>::new());
        assert_eq!(reader.read(Instant::now()), Vec::<i64>::new());
        fs::write(&ok, "").unwrap();
        assert_eq!(reader.read(Instant::now()), [42]);
        assert_eq!(tree.runs(), 3);
        // Failures count from zero again: three more runs, then none.
        fs::remove_file(&ok).unwrap();
        for _ in 0..NVIDIA_SMI_GIVE_UP + 2 {
            assert_eq!(reader.read(Instant::now()), Vec::<i64>::new());
        }
        assert_eq!(tree.runs(), 3 + NVIDIA_SMI_GIVE_UP as usize);
    }

    #[test]
    fn nvidia_smi_with_no_number_still_ran_fine() {
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        let program = tree.counted_program("echo '[N/A]'");
        let mut reader = tree.reader(Some(program));
        let samples = NVIDIA_SMI_GIVE_UP + 3;
        for _ in 0..samples {
            assert_eq!(reader.read(Instant::now()), Vec::<i64>::new());
        }
        assert_eq!(tree.runs(), samples as usize);
    }

    #[test]
    fn nvidia_smi_that_cannot_start_or_keeps_hanging_is_given_up() {
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        // Each hang counts as a failure.
        let program = tree.counted_program("sleep 5");
        let mut reader = tree.reader(Some(program));
        reader.nvidia_smi_timeout = Duration::from_millis(500);
        for _ in 0..NVIDIA_SMI_GIVE_UP + 2 {
            assert_eq!(reader.read(Instant::now()), Vec::<i64>::new());
        }
        assert_eq!(tree.runs(), NVIDIA_SMI_GIVE_UP as usize);
        // A program that can't be started: given up after as many tries,
        // after which a working one in its place isn't run.
        let missing = tree.0.join("missing-nvidia-smi");
        let mut reader = tree.reader(Some(missing.clone()));
        for _ in 0..NVIDIA_SMI_GIVE_UP {
            assert_eq!(reader.read(Instant::now()), Vec::<i64>::new());
        }
        fs::rename(tree.counted_program("echo 42"), &missing).unwrap();
        assert_eq!(reader.read(Instant::now()), Vec::<i64>::new());
        assert_eq!(tree.runs(), NVIDIA_SMI_GIVE_UP as usize);
    }

    #[test]
    fn a_sample_skipped_while_nvidia_sleeps_counts_neither_way() {
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        let program = tree.counted_program("exit 1");
        let mut reader = tree.reader(Some(program));
        assert_eq!(reader.read(Instant::now()), Vec::<i64>::new());
        assert_eq!(reader.read(Instant::now()), Vec::<i64>::new());
        tree.file("card0/device/power/runtime_status", "suspended\n");
        for _ in 0..NVIDIA_SMI_GIVE_UP + 2 {
            assert_eq!(reader.read(Instant::now()), [0]);
        }
        assert_eq!(tree.runs(), 2);
        // Awake again: one more failure reaches the limit, then none.
        tree.file("card0/device/power/runtime_status", "active\n");
        for _ in 0..3 {
            assert_eq!(reader.read(Instant::now()), Vec::<i64>::new());
        }
        assert_eq!(tree.runs(), NVIDIA_SMI_GIVE_UP as usize);
    }

    #[test]
    fn a_suspended_nvidia_gpu_is_not_woken_by_nvidia_smi() {
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        tree.file("card0/device/power/runtime_status", "suspended\n");
        let ran = tree.0.join("ran");
        let program = tree.program(&format!("touch '{}'; echo 42", ran.display()));
        assert_eq!(tree.reader(Some(program)).read(Instant::now()), [0]);
        assert!(!ran.exists(), "nvidia-smi ran while the GPU slept");
    }

    #[test]
    fn an_xe_gt_whose_idle_counter_never_moves_gives_no_value() {
        // Power saving off: the GT is never idle in it, so its counter
        // stays put and the estimate would always read 100%.
        let tree = Tree::new();
        tree.card("card0", "xe");
        tree.file("card0/device/tile0/gt0/gtidle/idle_residency_ms", "4000\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        for sample in 0..6 {
            assert_eq!(
                reader.read(start + sample * 2 * SECOND),
                Vec::<i64>::new(),
                "sample {sample}"
            );
        }
    }

    #[test]
    fn an_xe_gt_gives_values_once_its_idle_counter_has_moved() {
        let tree = Tree::new();
        tree.card("card0", "xe");
        let file = "card0/device/tile0/gt0/gtidle/idle_residency_ms";
        tree.file(file, "4000\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        // Busy from the start: no sign yet that power saving is on.
        assert_eq!(reader.read(start), Vec::<i64>::new());
        assert_eq!(reader.read(start + 2 * SECOND), Vec::<i64>::new());
        // The sample that sees it move gives the value: idle 0.5 s of 2.
        tree.file(file, "4500\n");
        assert_eq!(reader.read(start + 4 * SECOND), [75]);
        // From then on a still counter is a GT busy the whole time.
        assert_eq!(reader.read(start + 6 * SECOND), [100]);
        tree.file(file, "6500\n");
        assert_eq!(reader.read(start + 8 * SECOND), [0]);
    }

    #[test]
    fn each_xe_gt_must_move_its_own_counter() {
        let tree = Tree::new();
        tree.card("card0", "xe");
        tree.file("card0/device/tile0/gt0/gtidle/idle_residency_ms", "0\n");
        tree.file("card0/device/tile0/gt1/gtidle/idle_residency_ms", "0\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), Vec::<i64>::new());
        // GT0 moved (idle 1.5 s of 2: 25%); GT1, still, would read 100%
        // but hasn't shown its power saving works, so it doesn't count.
        tree.file("card0/device/tile0/gt0/gtidle/idle_residency_ms", "1500\n");
        assert_eq!(reader.read(start + 2 * SECOND), [25]);
    }

    #[test]
    fn a_hung_nvidia_smi_is_killed_and_reaped() {
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        let pidfile = tree.0.join("pid");
        let program = tree.program(&format!("echo $$ > '{}'\nexec sleep 30", pidfile.display()));
        let mut reader = tree.reader(Some(program));
        reader.nvidia_smi_timeout = Duration::from_millis(300);
        let started = Instant::now();
        assert_eq!(reader.read(Instant::now()), Vec::<i64>::new());
        assert!(started.elapsed() < 2 * SECOND, "{:?}", started.elapsed());
        let pid = fs::read_to_string(&pidfile).unwrap().trim().to_string();
        // Killed and reaped: no process, not even a zombie, has that pid.
        let exists = std::process::Command::new("kill")
            .args(["-0", &pid])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(!exists, "nvidia-smi {pid} still exists after the timeout");
    }

    #[test]
    fn a_suspended_cards_value_files_are_never_opened() {
        // FIFOs at the value files: opening one with no writer blocks, so a
        // reader that touched them wouldn't return.
        let tree = Tree::new();
        for (card, driver) in [("card0", "amdgpu"), ("card1", "i915"), ("card2", "xe")] {
            tree.card(card, driver);
            tree.file(
                &format!("{card}/device/power/runtime_status"),
                "suspended\n",
            );
        }
        for path in [
            "card0/device/gpu_busy_percent",
            "card1/gt/gt0/rc6_enable",
            "card1/gt/gt0/rc6_residency_ms",
            "card2/device/tile0/gt0/gtidle/idle_residency_ms",
        ] {
            let path = tree.root().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let made = std::process::Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap();
            assert!(made.success());
        }
        let root = tree.root();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(Reader::new(root, None).read(Instant::now()));
        });
        assert_eq!(rx.recv_timeout(5 * SECOND).ok(), Some(vec![0, 0, 0]));
    }

    #[test]
    fn an_intel_gt_that_goes_away_starts_over() {
        let tree = Tree::new();
        tree.card("card0", "i915");
        for gt in ["gt0", "gt1"] {
            tree.file(&format!("card0/gt/{gt}/rc6_enable"), "1\n");
            tree.file(&format!("card0/gt/{gt}/rc6_residency_ms"), "1000\n");
        }
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), Vec::<i64>::new());
        fs::remove_file(tree.root().join("card0/gt/gt1/rc6_residency_ms")).unwrap();
        tree.file("card0/gt/gt0/rc6_residency_ms", "2000\n");
        assert_eq!(reader.read(start + 2 * SECOND), [50]);
        // GT1 is back: its old baseline (1000, 4 s ago: 87%) isn't used.
        tree.file("card0/gt/gt1/rc6_residency_ms", "1500\n");
        tree.file("card0/gt/gt0/rc6_residency_ms", "3000\n");
        assert_eq!(reader.read(start + 4 * SECOND), [50]);
        tree.file("card0/gt/gt1/rc6_residency_ms", "3500\n");
        tree.file("card0/gt/gt0/rc6_residency_ms", "3500\n");
        assert_eq!(reader.read(start + 6 * SECOND), [75]);
    }

    #[test]
    fn an_xe_counter_that_goes_back_gives_no_value_then_recovers() {
        let tree = Tree::new();
        tree.card("card0", "xe");
        let file = "card0/device/tile0/gt0/gtidle/idle_residency_ms";
        tree.file(file, "1000\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), Vec::<i64>::new());
        tree.file(file, "500\n");
        assert_eq!(reader.read(start + 2 * SECOND), Vec::<i64>::new());
        // Moving forward from the new value also shows power saving works.
        tree.file(file, "1500\n");
        assert_eq!(reader.read(start + 4 * SECOND), [50]);
    }

    #[test]
    fn an_idle_card_is_left_alone_until_its_autosuspend_delay_has_passed() {
        let tree = Tree::new();
        tree.card("card0", "amdgpu");
        tree.power("card0", Some("auto"), Some(DELAY));
        tree.file("card0/device/gpu_busy_percent", "0\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), [0]);
        // Busy now, but within the window it keeps its last value.
        tree.file("card0/device/gpu_busy_percent", "40\n");
        for at in [2 * SECOND, 4 * SECOND, WINDOW] {
            assert_eq!(reader.read(start + at), [0], "{at:?}");
        }
        // Just past the window it's read again, and while busy every sample.
        let back = start + WINDOW + MS;
        assert_eq!(reader.read(back), [40]);
        tree.file("card0/device/gpu_busy_percent", "0\n");
        assert_eq!(reader.read(back + 2 * SECOND), [0]);
        // Idle again: a new window from that read.
        tree.file("card0/device/gpu_busy_percent", "55\n");
        assert_eq!(reader.read(back + 2 * SECOND + WINDOW), [0]);
        assert_eq!(reader.read(back + 2 * SECOND + WINDOW + MS), [55]);
    }

    #[test]
    fn an_idle_cards_value_files_are_never_opened_in_its_quiet_window() {
        let tree = Tree::new();
        tree.card("card0", "amdgpu");
        tree.file("card0/device/gpu_busy_percent", "5\n");
        tree.card("card1", "i915");
        tree.file("card1/gt/gt0/rc6_enable", "1\n");
        tree.file("card1/gt/gt0/rc6_residency_ms", "1000\n");
        for card in ["card0", "card1"] {
            tree.power(card, Some("auto"), Some(DELAY));
        }
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), [5]);
        // Both idle from here (the Intel GT the whole 2 s): both read 0,
        // and both were last read now.
        tree.file("card0/device/gpu_busy_percent", "0\n");
        tree.file("card1/gt/gt0/rc6_residency_ms", "3000\n");
        let idle = start + 2 * SECOND;
        assert_eq!(reader.read(idle), [0, 0]);
        for path in [
            "card0/device/gpu_busy_percent",
            "card1/gt/gt0/rc6_enable",
            "card1/gt/gt0/rc6_residency_ms",
        ] {
            tree.fifo(path);
        }
        let mut reader = Some(reader);
        for at in [2 * SECOND, 4 * SECOND, WINDOW] {
            let (back, values) = read_off_thread(reader.take().unwrap(), idle + at)
                .expect("a value file was opened");
            assert_eq!(values, [0, 0], "{at:?}");
            reader = Some(back);
        }
    }

    #[test]
    fn intels_estimate_spans_the_whole_quiet_window() {
        let tree = Tree::new();
        tree.card("card0", "i915");
        tree.power("card0", Some("auto"), Some(DELAY));
        tree.file("card0/gt/gt0/rc6_enable", "1\n");
        tree.file("card0/gt/gt0/rc6_residency_ms", "1000\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), Vec::<i64>::new());
        tree.file("card0/gt/gt0/rc6_residency_ms", "3000\n");
        let idle = start + 2 * SECOND;
        assert_eq!(reader.read(idle), [0]);
        assert_eq!(reader.read(idle + 2 * SECOND), [0]);
        // Read again 8 s after the last read, idle 4 s of them: 50%.
        tree.file("card0/gt/gt0/rc6_residency_ms", "7000\n");
        let back = idle + 8 * SECOND;
        assert_eq!(reader.read(back), [50]);
        // Busy: read every sample again (not idle at all for 2 s).
        assert_eq!(reader.read(back + 2 * SECOND), [100]);
    }

    #[test]
    fn cards_without_a_usable_autosuspend_are_read_every_sample() {
        // `control` on, a negative delay (never), and power files that
        // can't be read.
        for (control, delay) in [
            (Some("on"), Some(DELAY)),
            (Some("auto"), Some("-1")),
            (Some("auto"), None),
            (None, Some(DELAY)),
        ] {
            let tree = Tree::new();
            tree.card("card0", "amdgpu");
            tree.power("card0", control, delay);
            tree.file("card0/device/gpu_busy_percent", "0\n");
            let mut reader = tree.reader(None);
            let start = Instant::now();
            assert_eq!(reader.read(start), [0]);
            tree.file("card0/device/gpu_busy_percent", "40\n");
            assert_eq!(
                reader.read(start + 2 * SECOND),
                [40],
                "{control:?} {delay:?}"
            );
        }
    }

    #[test]
    fn a_card_that_suspends_in_its_quiet_window_is_seen_at_once() {
        let tree = Tree::new();
        tree.card("card0", "i915");
        tree.power("card0", Some("auto"), Some(DELAY));
        tree.file("card0/gt/gt0/rc6_enable", "1\n");
        tree.file("card0/gt/gt0/rc6_residency_ms", "1000\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), Vec::<i64>::new());
        tree.file("card0/gt/gt0/rc6_residency_ms", "3000\n");
        let idle = start + 2 * SECOND;
        assert_eq!(reader.read(idle), [0]);
        tree.file("card0/device/power/runtime_status", "suspended\n");
        assert_eq!(reader.read(idle + 2 * SECOND), [0]);
        // Awake again: still in the window, then read, and the counter
        // from before the sleep is no baseline.
        tree.file("card0/device/power/runtime_status", "active\n");
        tree.file("card0/gt/gt0/rc6_residency_ms", "4000\n");
        assert_eq!(reader.read(idle + WINDOW), [0]);
        assert_eq!(reader.read(idle + WINDOW + MS), Vec::<i64>::new());
        tree.file("card0/gt/gt0/rc6_residency_ms", "5000\n");
        assert_eq!(reader.read(idle + WINDOW + MS + 2 * SECOND), [50]);
    }

    #[test]
    fn nvidia_smi_does_not_run_in_an_idle_nvidia_cards_quiet_window() {
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        tree.power("card0", Some("auto"), Some(DELAY));
        let busy = tree.0.join("busy");
        let program = tree.counted_program(&format!(
            "[ -f '{}' ] && {{ echo 30; exit 0; }}\necho 0",
            busy.display()
        ));
        let mut reader = tree.reader(Some(program));
        let start = Instant::now();
        assert_eq!(reader.read(start), [0]);
        for at in [2 * SECOND, 4 * SECOND, WINDOW] {
            assert_eq!(reader.read(start + at), [0], "{at:?}");
        }
        assert_eq!(tree.runs(), 1);
        fs::write(&busy, "").unwrap();
        let back = start + WINDOW + MS;
        assert_eq!(reader.read(back), [30]);
        assert_eq!(reader.read(back + 2 * SECOND), [30]);
        assert_eq!(tree.runs(), 3);
        fs::remove_file(&busy).unwrap();
        assert_eq!(reader.read(back + 4 * SECOND), [0]);
        assert_eq!(reader.read(back + 6 * SECOND), [0]);
        assert_eq!(tree.runs(), 4);
    }

    #[test]
    fn nvidia_smi_runs_every_sample_unless_every_nvidia_card_can_rest() {
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        tree.power("card0", Some("auto"), Some(DELAY));
        tree.card("card1", "nvidia");
        tree.power("card1", Some("on"), Some(DELAY));
        let program = tree.counted_program("echo 0; echo 0");
        let mut reader = tree.reader(Some(program));
        let start = Instant::now();
        for sample in 0..4 {
            assert_eq!(reader.read(start + sample * 2 * SECOND), [0, 0]);
        }
        assert_eq!(tree.runs(), 4);
    }

    #[test]
    fn nvidia_smi_given_up_is_logged_once() {
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        let program = tree.counted_program("exit 1");
        let (mut reader, lines) = tree.logged_reader(Some(program));
        for _ in 1..NVIDIA_SMI_GIVE_UP {
            reader.read(Instant::now());
        }
        assert_eq!(*lines.lock().unwrap(), Vec::<String>::new());
        for _ in 0..3 {
            reader.read(Instant::now());
        }
        assert_eq!(
            *lines.lock().unwrap(),
            [
                "gentle-shell-gpui: system monitor: nvidia-smi failed 3 times in a row and won't run again; NVIDIA GPUs are left out until the app restarts"
            ]
        );
    }

    #[test]
    fn a_card_of_an_unknown_driver_is_logged_once() {
        let tree = Tree::new();
        tree.card("card0", "amdgpu");
        tree.file("card0/device/gpu_busy_percent", "12\n");
        tree.card("card1", "nouveau");
        tree.card("card2", "virtio_gpu");
        let (mut reader, lines) = tree.logged_reader(None);
        for _ in 0..3 {
            assert_eq!(reader.read(Instant::now()), [12]);
        }
        assert_eq!(
            *lines.lock().unwrap(),
            [
                "gentle-shell-gpui: system monitor: no GPU reader for card1 (nouveau), card2 (virtio_gpu); left out"
            ]
        );
    }

    #[test]
    fn readable_gpus_log_nothing() {
        let tree = Tree::new();
        tree.card("card0", "amdgpu");
        tree.file("card0/device/gpu_busy_percent", "12\n");
        tree.card("card1", "nvidia");
        let program = tree.program("echo 7");
        let (mut reader, lines) = tree.logged_reader(Some(program));
        for _ in 0..NVIDIA_SMI_GIVE_UP + 1 {
            assert_eq!(reader.read(Instant::now()), [12, 7]);
        }
        assert_eq!(*lines.lock().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn an_idle_card_is_read_again_at_the_third_sample_when_ticks_run_late() {
        // The sampler waits its 2 s after each sample, so ticks are a
        // little over 2 s apart: the third is past the 6 s window.
        let tree = Tree::new();
        tree.card("card0", "amdgpu");
        tree.power("card0", Some("auto"), Some(DELAY));
        tree.file("card0/device/gpu_busy_percent", "0\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), [0]);
        tree.file("card0/device/gpu_busy_percent", "40\n");
        let tick = 2 * SECOND + 10 * MS;
        assert_eq!(reader.read(start + tick), [0]);
        assert_eq!(reader.read(start + 2 * tick), [0]);
        assert_eq!(reader.read(start + 3 * tick), [40]);
    }

    #[test]
    fn suspended_samples_do_not_extend_the_quiet_window() {
        let tree = Tree::new();
        tree.card("card0", "amdgpu");
        tree.power("card0", Some("auto"), Some(DELAY));
        tree.file("card0/device/gpu_busy_percent", "0\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), [0]);
        tree.file("card0/device/power/runtime_status", "suspended\n");
        tree.fifo("card0/device/gpu_busy_percent");
        let mut reader = Some(reader);
        for at in [2 * SECOND, 4 * SECOND, WINDOW + MS, 60 * SECOND] {
            let (back, values) = read_off_thread(reader.take().unwrap(), start + at)
                .expect("a value file was opened");
            assert_eq!(values, [0], "{at:?}");
            reader = Some(back);
        }
        let mut reader = reader.unwrap();
        fs::remove_file(tree.root().join("card0/device/gpu_busy_percent")).unwrap();
        tree.file("card0/device/gpu_busy_percent", "33\n");
        tree.file("card0/device/power/runtime_status", "active\n");
        assert_eq!(reader.read(start + 62 * SECOND), [33]);
    }

    #[test]
    fn a_card_with_a_long_autosuspend_delay_shows_its_load_only_after_it() {
        let tree = Tree::new();
        tree.card("card0", "amdgpu");
        tree.power("card0", Some("auto"), Some("3600000"));
        tree.file("card0/device/gpu_busy_percent", "0\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), [0]);
        tree.file("card0/device/gpu_busy_percent", "40\n");
        let hour = Duration::from_secs(3600) + model::QUIET_MARGIN;
        for at in [2 * SECOND, Duration::from_secs(1800), hour] {
            assert_eq!(reader.read(start + at), [0], "{at:?}");
        }
        assert_eq!(reader.read(start + hour + MS), [40]);
    }

    #[test]
    fn a_quiet_card_beside_a_busy_nvidia_one_lets_nvidia_smi_run() {
        let tree = Tree::new();
        tree.card("card0", "amdgpu");
        tree.power("card0", Some("auto"), Some(DELAY));
        tree.file("card0/device/gpu_busy_percent", "0\n");
        tree.card("card1", "nvidia");
        tree.power("card1", Some("auto"), Some(DELAY));
        let program = tree.counted_program("echo 20");
        let mut reader = tree.reader(Some(program));
        let start = Instant::now();
        for sample in 0..4 {
            assert_eq!(
                reader.read(start + sample * 2 * SECOND),
                [0, 20],
                "{sample}"
            );
        }
        assert_eq!(tree.runs(), 4);
    }

    #[test]
    fn nvidia_quiet_then_failing_is_given_up_and_logged_once() {
        // Quiet skips count neither way; the give-up comes after the
        // window and is logged once.
        let tree = Tree::new();
        tree.card("card0", "nvidia");
        tree.power("card0", Some("auto"), Some(DELAY));
        let bad = tree.0.join("bad");
        let program =
            tree.counted_program(&format!("[ -f '{}' ] && exit 1\necho 0", bad.display()));
        let (mut reader, lines) = tree.logged_reader(Some(program));
        let start = Instant::now();
        assert_eq!(reader.read(start), [0]);
        fs::write(&bad, "").unwrap();
        for at in [2 * SECOND, 4 * SECOND, WINDOW] {
            assert_eq!(reader.read(start + at), [0], "{at:?}");
        }
        assert_eq!(tree.runs(), 1);
        for i in 0..6u32 {
            assert_eq!(
                reader.read(start + WINDOW + MS + i * 2 * SECOND),
                Vec::<i64>::new()
            );
        }
        assert_eq!(tree.runs(), 1 + NVIDIA_SMI_GIVE_UP as usize);
        assert_eq!(lines.lock().unwrap().len(), 1);
    }

    #[test]
    fn unknown_drivers_are_logged_once_per_session() {
        // One that appears later isn't logged again.
        let tree = Tree::new();
        tree.card("card0", "nouveau");
        let (mut reader, lines) = tree.logged_reader(None);
        reader.read(Instant::now());
        tree.card("card1", "virtio_gpu");
        reader.read(Instant::now());
        reader.read(Instant::now());
        assert_eq!(lines.lock().unwrap().len(), 1);
    }

    #[test]
    fn intel_with_no_elapsed_time_gives_no_value() {
        let tree = Tree::new();
        tree.card("card0", "i915");
        tree.file("card0/gt/gt0/rc6_enable", "1\n");
        tree.file("card0/gt/gt0/rc6_residency_ms", "1000\n");
        let mut reader = tree.reader(None);
        let start = Instant::now();
        assert_eq!(reader.read(start), Vec::<i64>::new());
        tree.file("card0/gt/gt0/rc6_residency_ms", "1500\n");
        assert_eq!(reader.read(start), Vec::<i64>::new());
    }
}
