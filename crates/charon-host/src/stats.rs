//! Per-import hit counters, so a run shows which imports the engine actually uses.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

use wasmtime::{ExternType, Module};

/// Hit counters for every function import, by name.
#[derive(Debug)]
pub struct ImportStats {
    enabled: bool,
    names: Vec<String>,
    index: HashMap<String, usize>,
    hits: Vec<AtomicU64>,
    stubbed: Vec<std::sync::atomic::AtomicBool>,
}

impl ImportStats {
    pub(crate) fn new(module: &Module, enabled: bool) -> Self {
        let names: Vec<String> = module
            .imports()
            .filter(|i| matches!(i.ty(), ExternType::Func(_)))
            .map(|i| i.name().to_owned())
            .collect();
        let index = names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), i))
            .collect();
        let hits = names.iter().map(|_| AtomicU64::new(0)).collect();
        let stubbed = names
            .iter()
            .map(|_| std::sync::atomic::AtomicBool::new(false))
            .collect();
        Self {
            enabled,
            names,
            index,
            hits,
            stubbed,
        }
    }

    /// Whether per-import hit counting is active.
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.enabled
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

    /// Table of every import hit at least once, most-called first.
    #[must_use]
    pub fn report(&self) -> String {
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
}
