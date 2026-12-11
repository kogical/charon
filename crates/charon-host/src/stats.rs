//! Per-import hit counters and (optionally) wall-time histograms, so a run shows which imports
//! the engine actually uses and where host time goes.
//!
//! Counting is enabled by `--stats`; timing by `--import-timing` (which implies counting). Times
//! are inclusive wall time: an import that blocks (futex waits, fiber switches) or calls back into
//! wasm is charged for everything that happens until it returns.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use wasmtime::{ExternType, Module};

use crate::runtime::Runtime;

/// Histogram buckets per import: 4 sub-buckets per power of two of nanoseconds (≤ 19 % error).
const BUCKETS: usize = 256;

static NEXT_STATS_ID: AtomicU64 = AtomicU64::new(1);

/// Per-thread hit/timing/histogram counters. Only the owning thread writes to its own instance
/// (using `Relaxed` load+store — zero cross-core cache-line bouncing), while the main thread
/// sums across all registered instances when generating a report before `_exit`.
#[derive(Debug)]
struct ThreadStats {
    hits: Vec<AtomicU64>,
    total_ns: Vec<AtomicU64>,
    max_ns: Vec<AtomicU64>,
    hist: Vec<AtomicU64>,
}

impl ThreadStats {
    fn new(n: usize, timing: bool) -> Self {
        let zeros = |len: usize| (0..len).map(|_| AtomicU64::new(0)).collect::<Vec<_>>();
        let timed = if timing { n } else { 0 };
        Self {
            hits: zeros(n),
            total_ns: zeros(timed),
            max_ns: zeros(timed),
            hist: zeros(timed * BUCKETS),
        }
    }
}

thread_local! {
    static LOCAL_STATS: RefCell<Option<(u64, Arc<ThreadStats>)>> = const { RefCell::new(None) };
}

/// Hit counters for every function import, by name.
#[derive(Debug)]
pub struct ImportStats {
    id: u64,
    enabled: bool,
    timing: bool,
    names: Vec<String>,
    index: HashMap<String, usize>,
    /// Shared stub hit counters (stub calls are rare and need an exact "first hit" check).
    stub_hits: Vec<AtomicU64>,
    stubbed: Vec<AtomicBool>,
    /// Per-thread counter tables registered lazily on first hit/record.
    threads: Mutex<Vec<Arc<ThreadStats>>>,
}

/// Records one import call's duration when dropped (see [`ImportStats::timer`]).
#[derive(Debug)]
pub struct CallTimer {
    rt: &'static Runtime,
    idx: usize,
    start: Instant,
}

impl Drop for CallTimer {
    fn drop(&mut self) {
        let ns = u64::try_from(self.start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.rt.stats.record(self.idx, ns);
    }
}

/// One row of the timing report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportTiming {
    pub name: String,
    pub calls: u64,
    pub total_ns: u64,
    pub max_ns: u64,
    pub p50_ns: u64,
    pub p99_ns: u64,
    pub stub: bool,
}

fn bucket(ns: u64) -> usize {
    if ns < 4 {
        return ns as usize;
    }
    let log = 63 - u64::from(ns.leading_zeros());
    ((log - 1) * 4 + ((ns >> (log - 2)) & 3)) as usize
}

/// Upper bound (inclusive) of histogram bucket `b`, in nanoseconds.
fn bucket_upper(b: usize) -> u64 {
    if b < 4 {
        return b as u64;
    }
    let log = (b / 4) as u32 + 1;
    let sub = (b % 4) as u128;
    // The top bucket ends at u64::MAX; u128 keeps the shift from overflowing.
    u64::try_from(((4 + sub + 1) << (log - 2)) - 1).unwrap_or(u64::MAX)
}

impl ImportStats {
    pub(crate) fn new(module: &Module, enabled: bool, timing: bool) -> Self {
        let names: Vec<String> = module
            .imports()
            .filter(|i| matches!(i.ty(), ExternType::Func(_)))
            .map(|i| i.name().to_owned())
            .collect();
        Self::from_names(names, enabled, timing)
    }

    pub(crate) fn from_names(names: Vec<String>, enabled: bool, timing: bool) -> Self {
        let index = names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), i))
            .collect();
        let n = names.len();
        Self {
            id: NEXT_STATS_ID.fetch_add(1, Ordering::Relaxed),
            enabled: enabled || timing,
            timing,
            index,
            stub_hits: (0..n).map(|_| AtomicU64::new(0)).collect(),
            stubbed: (0..n).map(|_| AtomicBool::new(false)).collect(),
            threads: Mutex::new(Vec::new()),
            names,
        }
    }

    #[inline]
    fn with_local(&self, f: impl FnOnce(&ThreadStats)) {
        LOCAL_STATS.with(|cell| {
            let mut slot = cell.borrow_mut();
            let entry = match &*slot {
                Some((id, stats)) if *id == self.id => stats,
                _ => {
                    let stats = Arc::new(ThreadStats::new(self.names.len(), self.timing));
                    self.threads
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(Arc::clone(&stats));
                    &slot.insert((self.id, stats)).1
                }
            };
            f(entry);
        });
    }

    /// Whether per-import hit counting is active.
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Whether per-import timing is active.
    #[must_use]
    pub fn timing(&self) -> bool {
        self.timing
    }

    /// Index of import `name`.
    #[must_use]
    pub fn index(&self, name: &str) -> Option<usize> {
        self.index.get(name).copied()
    }

    /// Record a call when stats collection is enabled.
    #[inline]
    pub fn hit(&self, idx: usize) {
        if !self.enabled {
            return;
        }
        self.with_local(|ts| {
            let cur = ts.hits[idx].load(Ordering::Relaxed);
            ts.hits[idx].store(cur + 1, Ordering::Relaxed);
        });
    }

    /// Start timing a call to import `idx` when timing is enabled. The returned guard records
    /// the duration when dropped, so early returns and `?` are charged correctly.
    #[inline]
    pub fn timer(&self, rt: &'static Runtime, idx: usize) -> Option<CallTimer> {
        self.timing.then(|| CallTimer {
            rt,
            idx,
            start: Instant::now(),
        })
    }

    fn record(&self, idx: usize, ns: u64) {
        if !self.timing {
            return;
        }
        let b = bucket(ns).min(BUCKETS - 1);
        self.with_local(|ts| {
            let tot = ts.total_ns[idx].load(Ordering::Relaxed);
            ts.total_ns[idx].store(tot.saturating_add(ns), Ordering::Relaxed);
            let max = ts.max_ns[idx].load(Ordering::Relaxed);
            if ns > max {
                ts.max_ns[idx].store(ns, Ordering::Relaxed);
            }
            let h = ts.hist[idx * BUCKETS + b].load(Ordering::Relaxed);
            ts.hist[idx * BUCKETS + b].store(h + 1, Ordering::Relaxed);
        });
    }

    /// Always record a stub call so the first call logs a warning even when stats are off.
    pub fn hit_stub(&self, idx: usize) -> bool {
        self.stubbed[idx].store(true, Ordering::Relaxed);
        self.stub_hits[idx].fetch_add(1, Ordering::Relaxed) == 0
    }

    /// Name of import `idx`.
    #[must_use]
    pub fn name(&self, idx: usize) -> &str {
        &self.names[idx]
    }

    fn percentile(hist: &[u64; BUCKETS], q: f64) -> u64 {
        let total: u64 = hist.iter().sum();
        if total == 0 {
            return 0;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "rank within a call count"
        )]
        let rank = ((total as f64) * q).ceil().max(1.0) as u64;
        let mut seen = 0;
        for (b, &c) in hist.iter().enumerate() {
            seen += c;
            if seen >= rank {
                return bucket_upper(b);
            }
        }
        bucket_upper(BUCKETS - 1)
    }

    /// Timing rows for every import called at least once, most total time first.
    /// Empty unless timing is enabled.
    #[must_use]
    pub fn timings(&self) -> Vec<ImportTiming> {
        if !self.timing {
            return Vec::new();
        }
        let threads = self
            .threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mut rows: Vec<ImportTiming> = (0..self.names.len())
            .filter_map(|i| {
                let mut calls = self.stub_hits[i].load(Ordering::Relaxed);
                let mut total_ns = 0u64;
                let mut max_ns = 0u64;
                let mut hist = [0u64; BUCKETS];
                for ts in &threads {
                    calls += ts.hits[i].load(Ordering::Relaxed);
                    total_ns = total_ns.saturating_add(ts.total_ns[i].load(Ordering::Relaxed));
                    max_ns = max_ns.max(ts.max_ns[i].load(Ordering::Relaxed));
                    let row = &ts.hist[i * BUCKETS..(i + 1) * BUCKETS];
                    for (dst, src) in hist.iter_mut().zip(row) {
                        *dst += src.load(Ordering::Relaxed);
                    }
                }
                (calls > 0).then(|| ImportTiming {
                    name: self.names[i].clone(),
                    calls,
                    total_ns,
                    max_ns,
                    // Bucket upper bounds can overshoot the true maximum.
                    p50_ns: Self::percentile(&hist, 0.50).min(max_ns),
                    p99_ns: Self::percentile(&hist, 0.99).min(max_ns),
                    stub: self.stubbed[i].load(Ordering::Relaxed),
                })
            })
            .collect();
        rows.sort_by(|a, b| b.total_ns.cmp(&a.total_ns).then(a.name.cmp(&b.name)));
        rows
    }

    /// [`Self::timings`] as JSON (for `--timeline`).
    #[must_use]
    pub fn timings_json(&self) -> serde_json::Value {
        self.timings()
            .into_iter()
            .map(|t| {
                serde_json::json!({
                    "name": t.name,
                    "calls": t.calls,
                    "total_ns": t.total_ns,
                    "max_ns": t.max_ns,
                    "p50_ns": t.p50_ns,
                    "p99_ns": t.p99_ns,
                    "stub": t.stub,
                })
            })
            .collect()
    }

    /// Table of every import hit at least once: by total time when timing, else by calls.
    #[must_use]
    pub fn report(&self) -> String {
        if self.timing {
            return self.timing_report();
        }
        let threads = self
            .threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mut rows: Vec<(u64, &str, bool)> = self
            .names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let calls: u64 = self.stub_hits[i].load(Ordering::Relaxed)
                    + threads
                        .iter()
                        .map(|ts| ts.hits[i].load(Ordering::Relaxed))
                        .sum::<u64>();
                (calls, n.as_str(), self.stubbed[i].load(Ordering::Relaxed))
            })
            .filter(|r| r.0 > 0)
            .collect();
        rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
        let mut s = String::from("import hits (stub = not implemented):\n");
        for (n, name, stub) in rows {
            let _ = writeln!(s, "{n:>12}  {name}{}", if stub { "  [stub]" } else { "" });
        }
        s
    }

    fn timing_report(&self) -> String {
        #[expect(clippy::cast_precision_loss, reason = "display only")]
        let us = |ns: u64| ns as f64 / 1000.0;
        let mut s = String::from(
            "import timing (inclusive wall time; p50/p99 ±19 %):\n\
             \x20      calls    total ms     avg µs     p50 µs     p99 µs     max µs  import\n",
        );
        for t in self.timings() {
            let _ = writeln!(
                s,
                "{:>12} {:>11.1} {:>10.2} {:>10.2} {:>10.2} {:>10.1}  {}{}",
                t.calls,
                us(t.total_ns) / 1000.0,
                us(t.total_ns / t.calls.max(1)),
                us(t.p50_ns),
                us(t.p99_ns),
                us(t.max_ns),
                t.name,
                if t.stub { "  [stub]" } else { "" }
            );
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    proptest::proptest! {
        /// Every value lands in the one bucket whose range holds it, and buckets keep order.
        #[test]
        fn buckets_bound_their_values(a: u64, b: u64) {
            for ns in [a, b, a >> (b % 64)] {
                let i = bucket(ns);
                proptest::prop_assert!(i < BUCKETS);
                proptest::prop_assert!(bucket_upper(i) >= ns, "upper bound below {}", ns);
                if i > 0 {
                    proptest::prop_assert!(bucket_upper(i - 1) < ns, "{} belongs earlier", ns);
                }
            }
            if a <= b {
                proptest::prop_assert!(bucket(a) <= bucket(b));
            }
        }
    }

    #[test]
    fn extreme_buckets() {
        assert_eq!(bucket_upper(bucket(u64::MAX)), u64::MAX);
        for ns in 0..64 {
            assert!(bucket_upper(bucket(ns)) >= ns);
        }
    }

    #[test]
    fn timing_reports_percentiles_by_total_time() {
        let stats = ImportStats::from_names(vec!["a".into(), "b".into()], false, true);
        for _ in 0..99 {
            stats.hit(0);
            stats.record(0, 1_000);
        }
        stats.hit(0);
        stats.record(0, 1_000_000);
        stats.hit(1);
        stats.record(1, 10);
        let rows = stats.timings();
        assert_eq!(rows[0].name, "a");
        assert_eq!(rows[0].calls, 100);
        assert_eq!(rows[0].max_ns, 1_000_000);
        assert!((1_000..1_200).contains(&rows[0].p50_ns));
        assert!((1_000..1_200).contains(&rows[0].p99_ns));
        assert_eq!(rows[1].calls, 1);
    }
}
