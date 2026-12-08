//! Zero-dependency, lock-free `SIGPROF` PC-sampler for discovering the exact hottest Wasm
//! functions at runtime (works without `perf` or elevated `perf_event_paranoid`).
//!
//! Activated when `CHARON_LLVM_PROFILE_OUT=<path>` is set; periodically writes `def_idx samples`
//! sorted by descending sample count so subsequent compilations (`CHARON_LLVM_HOT_PROFILE=<path>`)
//! place the true hottest functions in `.text.hot` at `-O3 -mcpu=native`.

use std::collections::HashSet;
use std::ffi::{CStr, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context as _, Result};

struct FuncRange {
    start: usize,
    end: usize,
    def_idx: u32,
}

struct SampleTable {
    ranges: Vec<FuncRange>,
    hits: Vec<AtomicU64>,
    total_samples: AtomicU64,
    wasm_samples: AtomicU64,
}

static SAMPLER: OnceLock<SampleTable> = OnceLock::new();

/// Read a hot-function profile file (`def_idx [samples]` per line, `#` comments ignored).
pub fn load_hot_profile(path: &Path) -> Result<HashSet<usize>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading hot profile {}", path.display()))?;
    let mut set = HashSet::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(first) = line.split_whitespace().next()
            && let Ok(idx) = first.parse::<usize>()
        {
            set.insert(idx);
        }
    }
    Ok(set)
}

/// Start `ITIMER_PROF` sampling for the loaded `.so` if `CHARON_LLVM_PROFILE_OUT` is set.
pub fn maybe_start_profiler(so_path: &Path, num_imports: usize, num_defined: usize) {
    let Ok(out_path) = std::env::var("CHARON_LLVM_PROFILE_OUT") else {
        return;
    };
    let out_path = PathBuf::from(out_path);
    match init_sampler(so_path, num_imports, num_defined, out_path) {
        Ok(n) => tracing::info!("charon-llvm: SIGPROF sampler active ({n} function ranges)"),
        Err(e) => tracing::warn!("charon-llvm: failed to start SIGPROF sampler: {e:#}"),
    }
}

fn init_sampler(
    so_path: &Path,
    num_imports: usize,
    num_defined: usize,
    out_path: PathBuf,
) -> Result<usize> {
    let base = find_so_load_base(so_path)
        .with_context(|| format!("dl_iterate_phdr could not find {}", so_path.display()))?;
    let mut ranges = parse_elf_func_ranges(so_path, base, num_imports)?;
    ranges.sort_unstable_by_key(|r| r.start);
    let count = ranges.len();
    let hits: Vec<AtomicU64> = (0..num_defined).map(|_| AtomicU64::new(0)).collect();
    let _ = SAMPLER.set(SampleTable {
        ranges,
        hits,
        total_samples: AtomicU64::new(0),
        wasm_samples: AtomicU64::new(0),
    });

    // Install async-signal-safe SIGPROF handler.
    // SAFETY: `sigprof_handler` only touches `SAMPLER` (OnceLock already initialized) with
    // lock-free reads and Relaxed atomic increments.
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = sigprof_handler as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
        libc::sigemptyset(&raw mut sa.sa_mask);
        if libc::sigaction(libc::SIGPROF, &raw const sa, std::ptr::null_mut()) != 0 {
            anyhow::bail!("sigaction(SIGPROF) failed");
        }
        let itv = libc::itimerval {
            it_interval: libc::timeval {
                tv_sec: 0,
                tv_usec: 1_000, // 1,000 Hz
            },
            it_value: libc::timeval {
                tv_sec: 0,
                tv_usec: 1_000,
            },
        };
        if libc::setitimer(libc::ITIMER_PROF, &raw const itv, std::ptr::null_mut()) != 0 {
            anyhow::bail!("setitimer(ITIMER_PROF) failed");
        }
    }

    // Periodically flush the profile so `_exit()` never loses data.
    std::thread::Builder::new()
        .name("llvm-prof-flush".into())
        .spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(5));
                let _ = flush_profile(&out_path);
            }
        })?;

    Ok(count)
}

unsafe extern "C" fn sigprof_handler(
    _sig: c_int,
    _info: *mut libc::siginfo_t,
    ucontext: *mut c_void,
) {
    let Some(table) = SAMPLER.get() else {
        return;
    };
    table.total_samples.fetch_add(1, Ordering::Relaxed);
    if ucontext.is_null() {
        return;
    }
    let Some(rip) = (unsafe { sampled_pc(ucontext) }) else {
        return;
    };

    // Binary search for `r.start <= rip < r.end`.
    let ranges = &table.ranges;
    let idx = ranges.partition_point(|r| r.start <= rip);
    if idx > 0 {
        let r = &ranges[idx - 1];
        if rip < r.end {
            table.wasm_samples.fetch_add(1, Ordering::Relaxed);
            if let Some(slot) = table.hits.get(r.def_idx as usize) {
                slot.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// Program counter of the interrupted thread.
///
/// # Safety
/// `ucontext` must be the non-null `ucontext_t*` passed to a `SA_SIGINFO` handler.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
unsafe fn sampled_pc(ucontext: *mut c_void) -> Option<usize> {
    // SAFETY: Linux x86_64 `ucontext_t` layout from `libc`.
    let uc = unsafe { &*ucontext.cast::<libc::ucontext_t>() };
    Some(uc.uc_mcontext.gregs[libc::REG_RIP as usize] as usize)
}

/// The LLVM backend only targets x86-64 Linux; other targets never sample.
#[cfg(not(all(target_arch = "x86_64", target_os = "linux")))]
unsafe fn sampled_pc(_ucontext: *mut c_void) -> Option<usize> {
    None
}

fn flush_profile(out_path: &Path) -> Result<()> {
    let Some(table) = SAMPLER.get() else {
        return Ok(());
    };
    let mut rows: Vec<(usize, u64)> = table
        .hits
        .iter()
        .enumerate()
        .filter_map(|(i, a)| {
            let c = a.load(Ordering::Relaxed);
            (c > 0).then_some((i, c))
        })
        .collect();
    rows.sort_unstable_by_key(|r| std::cmp::Reverse(r.1));
    let total = table.total_samples.load(Ordering::Relaxed);
    let wasm = table.wasm_samples.load(Ordering::Relaxed);
    let mut out = format!(
        "# total_samples={total} wasm_samples={wasm} unique_funcs={}\n",
        rows.len()
    );
    for (def_idx, count) in rows {
        use std::fmt::Write as _;
        let _ = writeln!(out, "{def_idx} {count}");
    }
    let tmp = out_path.with_extension("tmp");
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, out_path)?;
    Ok(())
}

fn find_so_load_base(so_path: &Path) -> Option<usize> {
    struct Search {
        needle: String,
        found: Option<usize>,
    }
    unsafe extern "C" fn cb(
        info: *mut libc::dl_phdr_info,
        _size: libc::size_t,
        data: *mut c_void,
    ) -> c_int {
        let info = unsafe { &*info };
        let search = unsafe { &mut *data.cast::<Search>() };
        if !info.dlpi_name.is_null() {
            let name = unsafe { CStr::from_ptr(info.dlpi_name) }.to_string_lossy();
            if name.ends_with(&search.needle) {
                search.found = Some(info.dlpi_addr as usize);
                return 1;
            }
        }
        0
    }
    let needle = so_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_owned();
    let mut search = Search {
        needle,
        found: None,
    };
    unsafe {
        libc::dl_iterate_phdr(Some(cb), std::ptr::from_mut(&mut search).cast());
    }
    search.found
}

/// Minimal ELF64 `.symtab`/`.dynsym` reader to extract `[start, end)` for all `__cw_f{func_idx}`.
fn parse_elf_func_ranges(
    so_path: &Path,
    base: usize,
    num_imports: usize,
) -> Result<Vec<FuncRange>> {
    let data = std::fs::read(so_path)?;
    if data.len() < 64 || &data[0..4] != b"\x7fELF" || data[4] != 2 {
        anyhow::bail!("not a 64-bit ELF shared object");
    }
    let u16_at = |o: usize| u16::from_le_bytes(data[o..o + 2].try_into().unwrap_or_default());
    let u32_at = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap_or_default());
    let u64_at = |o: usize| u64::from_le_bytes(data[o..o + 8].try_into().unwrap_or_default());

    let e_shoff = u64_at(40) as usize;
    let e_shentsize = u16_at(58) as usize;
    let e_shnum = u16_at(60) as usize;

    // Prefer SHT_DYNSYM (11) or SHT_SYMTAB (2).
    let mut ranges = Vec::new();
    for sh_i in 0..e_shnum {
        let sh = e_shoff + sh_i * e_shentsize;
        let sh_type = u32_at(sh + 4);
        if sh_type != 11 {
            continue; // SHT_DYNSYM
        }
        let sh_offset = u64_at(sh + 24) as usize;
        let sh_size = u64_at(sh + 32) as usize;
        let sh_link = u32_at(sh + 40) as usize;
        let sh_entsize = (u64_at(sh + 56) as usize).max(24);

        let str_sh = e_shoff + sh_link * e_shentsize;
        let str_off = u64_at(str_sh + 24) as usize;
        let str_size = u64_at(str_sh + 32) as usize;
        let strtab = &data[str_off..str_off + str_size];

        let mut pos = sh_offset;
        let end = sh_offset + sh_size;
        while pos + 24 <= end {
            let st_name = u32_at(pos) as usize;
            let st_value = u64_at(pos + 8) as usize;
            let st_size = u64_at(pos + 16) as usize;
            pos += sh_entsize;
            if st_value == 0 || st_size == 0 || st_name >= strtab.len() {
                continue;
            }
            let tail = &strtab[st_name..];
            let nul = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
            if let Ok(name) = std::str::from_utf8(&tail[..nul])
                && let Some(rest) = name.strip_prefix("__cw_f")
                && let Ok(func_idx) = rest.parse::<usize>()
                && func_idx >= num_imports
            {
                let start = base.wrapping_add(st_value);
                ranges.push(FuncRange {
                    start,
                    end: start.wrapping_add(st_size),
                    def_idx: (func_idx - num_imports) as u32,
                });
            }
        }
    }
    Ok(ranges)
}
