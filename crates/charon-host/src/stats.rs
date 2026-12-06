//! Per-import hit counters and (optionally) wall-time histograms, so a run shows which imports
//! the engine actually uses and where host time goes.
//!
//! Counting is enabled by `--stats`; timing by `--import-timing` (which implies counting). Times
//! are inclusive wall time: an import that blocks (futex waits, fiber switches) or calls back into
//! wasm is charged for everything that happens until it returns.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use wasmtime::{ExternType, Module};

use crate::runtime::Runtime;

/// Histogram buckets per import: 4 sub-buckets per power of two of nanoseconds (≤ 19 % error).
const BUCKETS: usize = 256;

/// Hit counters for every function import, by name.
#[derive(Debug)]
pub struct ImportStats {
    enabled: bool,
    timing: bool,
    names: Vec<String>,
    index: HashMap<String, usize>,
    hits: Vec<AtomicU64>,
    stubbed: Vec<AtomicBool>,
    /// Total nanoseconds per import (empty unless timing).
    total_ns: Vec<AtomicU64>,
    /// Longest single call per import (empty unless timing).
    max_ns: Vec<AtomicU64>,
    /// `names.len() * BUCKETS` log-linear histogram counters (empty unless timing).
    hist: Vec<AtomicU64>,
}

/// Records one import call's duration when dropped (see [`ImportStats::timer`]).
#[derive(Debug)]
pub struct CallTimer {
    rt: Arc<Runtime>,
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
    let sub = (b % 4) as u64;
    ((4 + sub + 1) << (log - 2)) - 1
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

    fn from_names(names: Vec<String>, enabled: bool, timing: bool) -> Self {
        let index = names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), i))
            .collect();
        let zeros = |n: usize| (0..n).map(|_| AtomicU64::new(0)).collect::<Vec<_>>();
        let n = names.len();
        let timed = if timing { n } else { 0 };
        Self {
            enabled: enabled || timing,
            timing,
            index,
            hits: zeros(n),
            stubbed: (0..n).map(|_| AtomicBool::new(false)).collect(),
            total_ns: zeros(timed),
            max_ns: zeros(timed),
            hist: zeros(timed * BUCKETS),
            names,
        }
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

    /// Record a call when stats collection is enabled; returns `true` on the first one.
    #[inline]
    pub fn hit(&self, idx: usize) -> bool {
        if !self.enabled {
            return false;
        }
        self.hits[idx].fetch_add(1, Ordering::Relaxed) == 0
    }

    /// Start timing a call to import `idx` when timing is enabled. The returned guard records
    /// the duration when dropped, so early returns and `?` are charged correctly.
    #[inline]
    pub fn timer(&self, rt: &Arc<Runtime>, idx: usize) -> Option<CallTimer> {
        self.timing.then(|| CallTimer {
            rt: Arc::clone(rt),
            idx,
            start: Instant::now(),
        })
    }

    fn record(&self, idx: usize, ns: u64) {
        if !self.timing {
            return;
        }
        self.total_ns[idx].fetch_add(ns, Ordering::Relaxed);
        self.max_ns[idx].fetch_max(ns, Ordering::Relaxed);
        self.hist[idx * BUCKETS + bucket(ns).min(BUCKETS - 1)].fetch_add(1, Ordering::Relaxed);
    }

    /// Always record a stub call so the first call logs a warning even when stats are off.
    pub fn hit_stub(&self, idx: usize) -> bool {
        self.stubbed[idx].store(true, Ordering::Relaxed);
        self.hits[idx].fetch_add(1, Ordering::Relaxed) == 0
    }

    /// Name of import `idx`.
    #[must_use]
    pub fn name(&self, idx: usize) -> &str {
        &self.names[idx]
    }

    fn percentile(&self, idx: usize, q: f64) -> u64 {
        let row = &self.hist[idx * BUCKETS..(idx + 1) * BUCKETS];
        let total: u64 = row.iter().map(|c| c.load(Ordering::Relaxed)).sum();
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
        for (b, c) in row.iter().enumerate() {
            seen += c.load(Ordering::Relaxed);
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
        let mut rows: Vec<ImportTiming> = (0..self.names.len())
            .filter_map(|i| {
                let calls = self.hits[i].load(Ordering::Relaxed);
                let max_ns = self.max_ns[i].load(Ordering::Relaxed);
                (calls > 0).then(|| ImportTiming {
                    name: self.names[i].clone(),
                    calls,
                    total_ns: self.total_ns[i].load(Ordering::Relaxed),
                    max_ns,
                    // Bucket upper bounds can overshoot the true maximum.
                    p50_ns: self.percentile(i, 0.50).min(max_ns),
                    p99_ns: self.percentile(i, 0.99).min(max_ns),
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
        let mut rows: Vec<(u64, &str, bool)> = self
            .names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                (
                    self.hits[i].load(Ordering::Relaxed),
                    n.as_str(),
                    self.stubbed[i].load(Ordering::Relaxed),
                )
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

    #[test]
    fn buckets_are_monotonic_and_bound_their_values() {
        let mut last = 0;
        for ns in (0..10_000u64).chain([1 << 20, (1 << 30) + 7, u64::MAX / 3]) {
            let b = bucket(ns);
            assert!(b >= last || ns >= 10_000, "bucket went backwards at {ns}");
            assert!(bucket_upper(b) >= ns, "upper bound below {ns}");
            if b > 0 {
                assert!(
                    bucket_upper(b - 1) < ns,
                    "{ns} belongs in an earlier bucket"
                );
            }
            if ns < 10_000 {
                last = b;
            }
        }
        assert!(bucket(u64::MAX) < BUCKETS);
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
