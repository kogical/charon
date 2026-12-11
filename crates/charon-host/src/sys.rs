//! Basic runtime imports: logging, time, environment, randomness, WASI bits, aborts.

use std::sync::OnceLock;
use std::time::Instant;

use crate::backend::HostCx;
use wasmtime::bail;

use crate::imp;
use crate::imports::Reg;
use crate::runtime::{Unwind, call_indirect_typed};

/// Cached clock origin and linear memory base for the zero-overhead LLVM timer fast path
/// (used when `--stats` and `--import-timing` are disabled; avoids TLS `HostCx` lookup on
/// ~225,000 calls/sec to `emscripten_get_now` and `clock_time_get`).
struct FastClock {
    epoch_ms_at_start: f64,
    started: Instant,
    mem_base: usize,
    mem_len: usize,
}

static FAST_CLOCK: OnceLock<FastClock> = OnceLock::new();

pub(crate) fn init_fast_clock(epoch_ms_at_start: f64, started: Instant, mem: crate::mem::Mem) {
    let _ = FAST_CLOCK.set(FastClock {
        epoch_ms_at_start,
        started,
        mem_base: mem.raw_base() as usize,
        mem_len: mem.len(),
    });
}

pub(crate) unsafe extern "C-unwind" fn fast_emscripten_get_now() -> f64 {
    if let Some(fc) = FAST_CLOCK.get() {
        return fc.epoch_ms_at_start + fc.started.elapsed().as_secs_f64() * 1000.0;
    }
    0.0
}

pub(crate) unsafe extern "C-unwind" fn fast_clock_time_get(clk: i32, _prec: i64, out: u32) -> i32 {
    if !(0..=3).contains(&clk) {
        return 28;
    }
    if let Some(fc) = FAST_CLOCK.get() {
        let mut ms = fc.epoch_ms_at_start + fc.started.elapsed().as_secs_f64() * 1000.0;
        if clk == 0 {
            ms = ms.floor();
        }
        let ns = (ms * 1e6).round() as u64;
        let off = out as usize;
        if off.checked_add(8).is_some_and(|e| e <= fc.mem_len) {
            // SAFETY: bounds checked against shared linear memory (`mem_base..mem_base+mem_len`).
            unsafe {
                std::ptr::write_unaligned((fc.mem_base + off) as *mut u64, ns);
            }
            return 0;
        }
    }
    28
}

/// Severity of an engine log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// Engine log output, as `tracing` events with target `engine` and the engine thread's name.
/// `STYX` benchmark lines are also copied to the `--timeline`.
pub fn log_line(c: &HostCx<'_>, level: Level, msg: &str) {
    let thread = c.data().name.as_str();
    for line in msg.trim_end_matches(['\n', '\r']).split('\n') {
        crate::timeline::engine_log(line);
        match level {
            Level::Info => tracing::info!(target: "engine", thread, "{line}"),
            Level::Warn => tracing::warn!(target: "engine", thread, "{line}"),
            Level::Error => tracing::error!(target: "engine", thread, "{line}"),
        }
    }
}

fn env_strings() -> Vec<String> {
    vec![
        "USER=web_user".into(),
        "LOGNAME=web_user".into(),
        "PATH=/".into(),
        "PWD=/".into(),
        "HOME=/home/web_user".into(),
        "LANG=en_US.UTF-8".into(),
        "_=./this.program".into(),
    ]
}

/// Days since 1970-01-01 → (year, month 0-11, day 1-31). Howard Hinnant's `civil_from_days`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m - 1, d)
}

fn days_from_civil(y: i64, m0: i64, d: i64) -> i64 {
    let (y, m) = (y + m0.div_euclid(12), m0.rem_euclid(12) + 1);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

/// Fill a `struct tm` for UTC time `t`. We run the engine in UTC (no local timezone).
fn write_tm(mem: crate::mem::Mem, t: i64, tm: u32) -> wasmtime::Result<()> {
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let yday = days - days_from_civil(y, 0, 1);
    let wday = (days + 4).rem_euclid(7);
    let fields = [
        secs % 60,
        (secs / 60) % 60,
        secs / 3600,
        i64::from(d),
        i64::from(m),
        y - 1900,
        wday,
        yday,
        0,
        0,
    ];
    for (i, v) in fields.iter().enumerate() {
        mem.set_i32(tm + 4 * i as u32, *v as i32)?;
    }
    let _ = is_leap;
    Ok(())
}

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    imp!(r, "emscripten_outn", |c, p: u32, n: u32| {
        let s = c.data().rt.mem.str_n(p, n as usize)?;
        log_line(&c, Level::Info, &s);
        Ok(())
    });
    imp!(r, "emscripten_errn", |c, p: u32, n: u32| {
        let s = c.data().rt.mem.str_n(p, n as usize)?;
        log_line(&c, Level::Warn, &s);
        Ok(())
    });
    imp!(r, "emscripten_console_log", |c, p: u32| {
        let s = c.data().rt.mem.cstr(p)?;
        log_line(&c, Level::Info, &s);
        Ok(())
    });
    imp!(r, "emscripten_console_warn", |c, p: u32| {
        let s = c.data().rt.mem.cstr(p)?;
        log_line(&c, Level::Warn, &s);
        Ok(())
    });
    imp!(r, "emscripten_console_error", |c, p: u32| {
        let s = c.data().rt.mem.cstr(p)?;
        log_line(&c, Level::Error, &s);
        Ok(())
    });
    imp!(r, "_emscripten_log_formatted", |c, flags: i32, p: u32| {
        let s = c.data().rt.mem.cstr(p)?;
        let lvl = if flags & 4 != 0 {
            Level::Error
        } else if flags & 2 != 0 {
            Level::Warn
        } else {
            Level::Info
        };
        log_line(&c, lvl, &s);
        Ok(())
    });
    imp!(
        r,
        "__assert_fail",
        |c, cond: u32, file: u32, line: i32, func: u32| {
            let mem = c.data().rt.mem;
            let msg = format!(
                "Assertion failed: {}, at: {},{line},{}",
                mem.cstr(cond)?,
                mem.cstr(file)?,
                mem.cstr(func)?
            );
            log_line(&c, Level::Error, &msg);
            bail!("Aborted({msg})")
        }
    );
    imp!(r, "_abort_js", |c| {
        log_line(&c, Level::Error, "Aborted()");
        bail!("Aborted()")
    });
    imp!(r, "__call_sighandler", |c, fp: u32, sig: i32| {
        call_indirect_typed::<i32, ()>(&mut c, fp, sig)
    });

    // Time.
    imp!(r, "emscripten_get_now", |c| -> f64 {
        Ok(c.data().rt.now_ms())
    });
    imp!(r, "emscripten_date_now", |c| -> f64 {
        Ok(c.data().rt.now_ms().floor())
    });
    imp!(r, "js_web_client_ms_since_navigation", |c| -> f64 {
        Ok(c.data().rt.perf_now())
    });
    imp!(r, "clock_time_get", |c,
                               clk: i32,
                               _prec: i64,
                               out: u32|
     -> i32 {
        if !(0..=3).contains(&clk) {
            return Ok(28);
        }
        let ms = if clk == 0 {
            c.data().rt.now_ms().floor()
        } else {
            c.data().rt.now_ms()
        };
        c.data().rt.mem.set_u64(out, (ms * 1e6).round() as u64)?;
        Ok(0)
    });
    imp!(r, "_tzset_js", |c,
                          tz: u32,
                          dl: u32,
                          std_name: u32,
                          dst_name: u32| {
        let mem = c.data().rt.mem;
        mem.set_u32(tz, 0)?;
        mem.set_i32(dl, 0)?;
        mem.write_cstr(std_name, "UTC-0000", 17)?;
        mem.write_cstr(dst_name, "UTC-0000", 17)?;
        Ok(())
    });
    imp!(r, "_gmtime_js", |c, t: i64, tm: u32| -> i32 {
        write_tm(c.data().rt.mem, t, tm)?;
        Ok(0)
    });
    imp!(r, "_localtime_js", |c, t: i64, tm: u32| -> i32 {
        write_tm(c.data().rt.mem, t, tm)?;
        Ok(0)
    });
    imp!(r, "_mktime_js", |c, tm: u32| -> i64 {
        let mem = c.data().rt.mem;
        let f = |i: u32| mem.i32(tm + 4 * i).map(i64::from);
        let (sec, min, hour, mday, mon, year) = (f(0)?, f(1)?, f(2)?, f(3)?, f(4)?, f(5)?);
        let days = days_from_civil(year + 1900, mon, mday);
        let t = days * 86_400 + hour * 3600 + min * 60 + sec;
        write_tm(mem, t, tm)?;
        Ok(t)
    });

    // Environment and WASI.
    imp!(r, "environ_sizes_get", |c, count: u32, size: u32| -> i32 {
        let env = env_strings();
        let mem = c.data().rt.mem;
        mem.set_u32(count, env.len() as u32)?;
        mem.set_u32(size, env.iter().map(|s| s.len() as u32 + 1).sum())?;
        Ok(0)
    });
    imp!(r, "environ_get", |c, ptrs: u32, buf: u32| -> i32 {
        let mem = c.data().rt.mem;
        let mut off = 0u32;
        for (i, s) in env_strings().iter().enumerate() {
            mem.set_u32(ptrs + 4 * i as u32, buf + off)?;
            mem.write_bytes(buf + off, s.as_bytes())?;
            mem.set_u8(buf + off + s.len() as u32, 0)?;
            off += s.len() as u32 + 1;
        }
        Ok(0)
    });
    imp!(r, "random_get", |c, p: u32, n: u32| -> i32 {
        let mut buf = vec![0u8; n as usize];
        getrandom::fill(&mut buf).map_err(|e| wasmtime::format_err!("getrandom: {e}"))?;
        c.data().rt.mem.write_bytes(p, &buf)?;
        Ok(0)
    });
    imp!(r, "fd_pread", |_c,
                         _fd: i32,
                         _iov: u32,
                         _n: u32,
                         _off: i64,
                         _nread: u32|
     -> i32 { Ok(52) });
    imp!(r, "_msync_js", |_c,
                          _a: u32,
                          _l: u32,
                          _p: i32,
                          _f: i32,
                          _fd: i32,
                          _o: i64|
     -> i32 { Ok(-52) });
    imp!(r, "proc_exit", |c, code: i32| {
        tracing::info!("[{}] proc_exit({code})", c.data().name);
        Err(Unwind::Exit(code).into())
    });
    imp!(r, "exit", |c, code: i32| {
        tracing::info!("[{}] exit({code})", c.data().name);
        Err(Unwind::Exit(code).into())
    });
    imp!(r, "__syscall_getegid32", |_c| -> i32 { Ok(0) });
    imp!(r, "__syscall_geteuid32", |_c| -> i32 { Ok(0) });
    imp!(r, "__syscall_getgid32", |_c| -> i32 { Ok(0) });
    imp!(r, "__syscall_getuid32", |_c| -> i32 { Ok(0) });

    // Heap.
    imp!(r, "emscripten_get_heap_max", |c| -> i32 {
        Ok(c.data().rt.mem.len().min(u32::MAX as usize) as u32 as i32)
    });
    imp!(r, "emscripten_resize_heap", |_c, _n: u32| -> i32 { Ok(0) });

    // Stack traces / crash reporting: nothing to report to.
    imp!(r, "emscripten_stack_snapshot", |_c| -> i32 { Ok(0) });
    imp!(r, "emscripten_stack_unwind_buffer", |_c,
                                               _a: u32,
                                               _b: u32,
                                               _n: i32|
     -> i32 { Ok(0) });
    imp!(r, "emscripten_pc_get_function", |_c, _pc: u32| -> i32 {
        Ok(0)
    });
    imp!(r, "HaveOffsetConverter", |_c| -> i32 { Ok(0) });
    imp!(r, "RBX_setFullWasmStackTrace", |_c| -> f64 { Ok(-1.0) });
    imp!(r, "RBX_restoreWasmStackTraceLimit", |_c, _v: f64| {
        Ok(())
    });
    imp!(r, "set_crash_attribute", |_c, _k: u32, _v: u32| { Ok(()) });
    imp!(r, "clear_crash_attribute", |_c, _k: u32| { Ok(()) });
    imp!(
        r,
        "report_crash",
        |c, ty: u32, msg: u32, stack: u32, _lang: u32, _thread: u32| {
            let mem = c.data().rt.mem;
            let (ty, msg, stack) = (mem.cstr(ty)?, mem.cstr(msg)?, mem.cstr(stack)?);
            log_line(&c, Level::Error, &format!("{ty}: {msg}\n{stack}"));
            Ok(())
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for d in [-1000, 0, 1, 59, 365, 10_957, 20_000, 20_427] {
            let (y, m, dd) = civil_from_days(d);
            assert_eq!(days_from_civil(y, i64::from(m), i64::from(dd)), d);
        }
        assert_eq!(civil_from_days(20_427), (2025, 11, 5)); // 2025-12-05
    }

    proptest::proptest! {
        /// Within ±1 million years, every day maps to a valid date and back, and consecutive days
        /// are consecutive dates.
        #[test]
        fn civil_dates_are_a_bijection(d in -365_000_000i64..365_000_000) {
            let (y, m, dd) = civil_from_days(d);
            proptest::prop_assert!(m < 12 && dd >= 1);
            let month_len = [31, if is_leap(y) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
            proptest::prop_assert!(dd <= month_len[m as usize]);
            proptest::prop_assert_eq!(days_from_civil(y, i64::from(m), i64::from(dd)), d);

            let next = civil_from_days(d + 1);
            let expected = if dd < month_len[m as usize] {
                (y, m, dd + 1)
            } else if m < 11 {
                (y, m + 1, 1)
            } else {
                (y + 1, 0, 1)
            };
            proptest::prop_assert_eq!(next, expected);
        }
    }
}
