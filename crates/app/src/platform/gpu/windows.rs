//! Windows: every GPU's utilization from the `GPU Engine` performance
//! counters (PDH), the numbers Task Manager shows. Turning the counter's
//! instances into one value per GPU is `gentle_core::sysmon::pdh`.

use std::time::Instant;

use gentle_core::sysmon::pdh;
use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW,
};
use windows::core::{PCWSTR, w};

/// `ERROR_SUCCESS`, what every PDH call returns when it worked.
const OK: u32 = 0;

/// The open counter query; `None` when it couldn't be opened (no such
/// counters on this system), and then nothing is ever read.
pub(super) struct Reader(Option<Query>);

impl Reader {
    pub(super) fn open() -> Self {
        let query = Query::open();
        if let Err(failed) = &query {
            // Once: the reader is opened once and never retried.
            eprintln!("gentle-shell-gpui: system monitor: {failed}; the GPU is left out");
        }
        Self(query.ok())
    }

    pub(super) fn read(&mut self) -> Vec<i64> {
        let now = Instant::now();
        (self.0.as_mut())
            .and_then(|query| query.read(now))
            .unwrap_or_default()
    }
}

/// A PDH query holding one counter: every instance of
/// `\GPU Engine(*)\Utilization Percentage`.
struct Query {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    /// When the counters were last collected: the start of the next rate.
    collected: Instant,
    /// Whether a failed read has been logged: once per session.
    logged: bool,
}

// The pure check's copy of the status matches the bindings'.
const _: () = assert!(pdh::MORE_DATA == PDH_MORE_DATA);

// SAFETY: PDH handles aren't tied to the thread that opened them, and the
// query is only used by its owner (the sampler), one call at a time.
unsafe impl Send for Query {}

impl Query {
    /// The open query, or what failed (for the log).
    fn open() -> Result<Self, String> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: no data source (the live system) and a writable handle.
        let opened = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        if opened != OK {
            return Err(format!("PdhOpenQueryW failed (0x{opened:08X})"));
        }
        // From here `Drop` closes the query, whatever fails next.
        let mut this = Self {
            query,
            counter: PDH_HCOUNTER::default(),
            collected: Instant::now(),
            logged: false,
        };
        // The English name, so the path works on a localized Windows.
        // Microsoft's page for PdhAddEnglishCounterW says wildcards in the
        // path "will not be expanded", yet its own counter-array example
        // adds one wildcard counter and reads every instance with
        // PdhGetFormattedCounterArrayW, which is what this does (and what
        // widely used third-party monitors do with this same counter). That
        // remark is about PdhExpandWildCardPath-style expansion into one
        // counter per instance, which isn't needed here. If a system did
        // refuse it, the add or the array read fails and the GPU is left
        // out: no value, never a wrong one.
        // SAFETY: a live query, a NUL-terminated path and a writable handle.
        let added = unsafe {
            PdhAddEnglishCounterW(
                this.query,
                w!(r"\GPU Engine(*)\Utilization Percentage"),
                0,
                &mut this.counter,
            )
        };
        if added != OK {
            return Err(format!(
                "PdhAddEnglishCounterW for GPU Engine failed (0x{added:08X})"
            ));
        }
        // A rate needs two samples: this first one only sets the baseline.
        // A `read` gives values only once `pdh::MIN_INTERVAL` has passed
        // since it, so the first value comes from the second sample.
        // SAFETY: a live query.
        unsafe { PdhCollectQueryData(this.query) };
        this.collected = Instant::now();
        Ok(this)
    }

    /// Each GPU's utilization since the previous sample; `None` when the
    /// sample or its values couldn't be read, or when too little time has
    /// passed since the previous collection for a rate worth showing (then
    /// nothing is collected, so that one stays the baseline).
    fn read(&mut self, now: Instant) -> Option<Vec<i64>> {
        if !pdh::long_enough(now.saturating_duration_since(self.collected)) {
            return None;
        }
        // SAFETY: a live query.
        let collected = unsafe { PdhCollectQueryData(self.query) };
        if self.failed("PdhCollectQueryData", collected, false) {
            return None;
        }
        self.collected = now;
        // First ask how big the array is, then read it into a buffer of
        // that size. A size from a call that failed for being too small is
        // never reused.
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: a live counter, writable size and count, and no buffer.
        let sized = unsafe {
            PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, None)
        };
        // `ERROR_SUCCESS` here, or no size, means no items: no value, and
        // nothing to log.
        if self.failed("PdhGetFormattedCounterArrayW", sized, true)
            || sized != PDH_MORE_DATA
            || size == 0
        {
            return None;
        }
        // `u64`s, so the items (pointers and doubles) are aligned.
        let mut buffer = vec![0u64; (size as usize).div_ceil(size_of::<u64>())];
        let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // SAFETY: `buffer` holds at least `size` writable, aligned bytes.
        let filled = unsafe {
            PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                Some(items),
            )
        };
        if self.failed("PdhGetFormattedCounterArrayW", filled, false) {
            return None;
        }
        // SAFETY: PDH wrote `count` items at the start of `buffer`; their
        // names point into the rest of it, which outlives this slice.
        let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
        let mut values = Vec::with_capacity(items.len());
        for item in items {
            if !pdh::value_valid(item.FmtValue.CStatus) {
                continue;
            }
            // SAFETY: a NUL-terminated name PDH wrote into `buffer`.
            let Ok(name) = (unsafe { item.szName.to_string() }) else {
                continue;
            };
            // SAFETY: asked for PDH_FMT_DOUBLE, so the double is set.
            let value = unsafe { item.FmtValue.Anonymous.doubleValue };
            values.push((name, value));
        }
        Some(pdh::adapters(
            values.iter().map(|(name, value)| (name.as_str(), *value)),
        ))
    }
}

impl Query {
    /// Whether `call` returned a failing `status` ([`pdh::failed`]); the
    /// first such failure this session is logged, never another. Not run
    /// on this project's macOS hosts: cross-compiled only.
    fn failed(&mut self, call: &str, status: u32, sizing: bool) -> bool {
        let failed = pdh::failed(status, sizing);
        if failed && !self.logged {
            self.logged = true;
            eprintln!(
                "gentle-shell-gpui: system monitor: {call} failed (0x{status:08X}); \
                 no GPU value while it fails, and later failures aren't logged"
            );
        }
        failed
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: the live query, closed once (with its counter).
        unsafe { PdhCloseQuery(self.query) };
    }
}
