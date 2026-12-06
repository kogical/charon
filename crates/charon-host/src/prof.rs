//! Profiling hooks shared by the host.
//!
//! Spans for profilers use `tracing` target [`TARGET`] at `TRACE` level, so they cost one cached
//! callsite check unless a subscriber asks for them (`charon-player --tracy` does). Frame marks go
//! to Tracy when the `tracy` feature is built and a Tracy client is running.

use std::str::FromStr;

/// `tracing` target of profiler spans (`RUST_LOG=charon::prof=trace` enables them).
pub const TARGET: &str = "charon::prof";

/// Mark the end of a presented frame for Tracy's frame view.
#[inline]
pub fn frame_mark() {
    #[cfg(feature = "tracy")]
    if let Some(client) = tracy_client::Client::running() {
        client.frame_mark();
    }
}

/// Which wasmtime profiling agent describes JIT code to external profilers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WasmProfiler {
    /// No agent.
    #[default]
    None,
    /// `/tmp/perf-<pid>.map` symbol map, read by `perf` and `samply`.
    PerfMap,
    /// `jit-<pid>.dump` for `perf inject --jit` (needs the `jitdump` feature).
    JitDump,
}

impl FromStr for WasmProfiler {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "none" => Ok(Self::None),
            "perfmap" => Ok(Self::PerfMap),
            "jitdump" => Ok(Self::JitDump),
            _ => Err(format!(
                "unknown wasm profiler {s:?} (none, perfmap, jitdump)"
            )),
        }
    }
}

impl WasmProfiler {
    pub(crate) fn strategy(self) -> wasmtime::ProfilingStrategy {
        match self {
            Self::None => wasmtime::ProfilingStrategy::None,
            Self::PerfMap => wasmtime::ProfilingStrategy::PerfMap,
            Self::JitDump => wasmtime::ProfilingStrategy::JitDump,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_profiler_parses() {
        assert_eq!("perfmap".parse(), Ok(WasmProfiler::PerfMap));
        assert_eq!("jitdump".parse(), Ok(WasmProfiler::JitDump));
        assert!("vtune".parse::<WasmProfiler>().is_err());
    }
}
