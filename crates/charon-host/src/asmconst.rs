//! `EM_ASM` blocks (`emscripten_asm_const_*`).
//!
//! The engine passes a code address; the glue keys its `ASM_CONSTS` table by it. Release builds
//! keep the JS source only in that table, so at startup we extract it from `WebClient.js`
//! (`charon_webclient::parse_asm_consts`). Addresses change every build, so we match on the source
//! text and hand-port the blocks that matter. Unknown blocks log once and return 0.

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use wasmtime::Caller;

use crate::imp;
use crate::imports::Reg;
use crate::mem::Mem;
use crate::runtime::{Ctx, Runtime};
use crate::sys::{Level, log_line};

/// An `EM_ASM` argument.
#[derive(Debug, Clone, Copy)]
enum Arg {
    I32(i32),
    I64(i64),
    F64(f64),
}

impl Arg {
    fn as_i64(self) -> i64 {
        match self {
            Self::I32(v) => i64::from(v),
            Self::I64(v) => v,
            Self::F64(v) => v as i64,
        }
    }
}

/// The glue's `readEmAsmArgs`: `p` pointer, `i` i32, `j` i64, anything else f64; non-`i`/`p`
/// arguments are 8-byte aligned.
fn read_args(mem: Mem, sig: u32, mut buf: u32) -> wasmtime::Result<Vec<Arg>> {
    let mut out = Vec::new();
    let mut s = sig;
    loop {
        let ch = mem.u8(s)?;
        if ch == 0 {
            return Ok(out);
        }
        s += 1;
        let wide = ch != b'i' && ch != b'p';
        if wide && !buf.is_multiple_of(8) {
            buf += 4;
        }
        out.push(match ch {
            b'p' | b'i' => Arg::I32(mem.i32(buf)?),
            b'j' => Arg::I64(mem.u64(buf)? as i64),
            _ => Arg::F64(mem.f64(buf)?),
        });
        buf += if wide { 8 } else { 4 };
    }
}

static SEEN: Mutex<Option<HashSet<u32>>> = Mutex::new(None);

fn first_time(code: u32) -> bool {
    let mut g = Runtime::lock(&SEEN);
    g.get_or_insert_with(HashSet::new).insert(code)
}

fn str_arg(mem: Mem, a: Option<&Arg>) -> String {
    a.map_or_else(String::new, |a| {
        mem.cstr(a.as_i64() as u32).unwrap_or_default()
    })
}

/// Run one block; returns its numeric result.
fn run(c: &mut Caller<'_, Ctx>, code: u32, sig: u32, buf: u32) -> wasmtime::Result<f64> {
    let mem = c.data().rt.mem;
    let src = match c.data().rt.config.asm_consts.get(&code) {
        Some(s) => s.clone(),
        None => mem.cstr(code).unwrap_or_default(),
    };
    let args = read_args(mem, sig, buf)?;
    let first = first_time(code);
    let has = |s: &str| src.contains(s);

    if has("__resolveGameExit") {
        let reason = if has("native_exit") {
            "native_exit".to_owned()
        } else if has("\"leave\"") || has("'leave'") {
            "leave".to_owned()
        } else if has("join_failed") {
            format!(
                "join_failed (status {})",
                args.first().map_or(0, |a| a.as_i64())
            )
        } else if has("teleport_failed") {
            format!(
                "teleport_failed (status {})",
                args.first().map_or(0, |a| a.as_i64())
            )
        } else if has("crash") {
            format!(
                "crash: {}: {}",
                str_arg(mem, args.first()),
                str_arg(mem, args.get(1))
            )
        } else {
            str_arg(mem, args.first())
        };
        log_line(c, Level::Info, &format!("[game-exit] {reason}"));
        let rt = &c.data().rt;
        rt.exiting.store(true, Ordering::SeqCst);
        rt.main_queue.terminate();
        return Ok(0.0);
    }
    if has("__onEngineLoadingStatus") {
        let kind = if args.first().map_or(0, |a| a.as_i64()) != 0 {
            "failure"
        } else {
            "status"
        };
        let msg = str_arg(mem, args.get(2));
        log_line(c, Level::Info, &format!("[loading] {kind}: {msg}"));
        return Ok(0.0);
    }
    if has("__onDefaultLoadingScreenRemoved") {
        log_line(
            c,
            Level::Info,
            "[loading] default loading screen removed (first frame rendered)",
        );
        return Ok(0.0);
    }
    if has("__onExperienceJoined") {
        log_line(c, Level::Info, "[loading] experience joined");
        return Ok(0.0);
    }
    if has("__onExperienceLeft") {
        log_line(c, Level::Info, "[loading] experience left");
        return Ok(0.0);
    }
    if has("[WASM-TIMING]") {
        log_line(
            c,
            Level::Info,
            &format!(
                "[WASM-TIMING] main() entered: +{:.1}ms",
                c.data().rt.perf_now()
            ),
        );
        return Ok(0.0);
    }
    if has("__wasmPreInitTime") {
        return Ok(0.0);
    }
    if has("performance.now()") {
        return Ok(c.data().rt.perf_now());
    }
    if has("navigator.webdriver") {
        return Ok(0.0);
    }
    if has("getRandomValue") && has("getRandomValues") {
        return Ok(0.0); // installs Module.getRandomValue; we answer the call below natively
    }
    if has("getRandomValue()") {
        let mut b = [0u8; 4];
        getrandom::fill(&mut b).map_err(|e| wasmtime::format_err!("getrandom: {e}"))?;
        return Ok(f64::from(u32::from_le_bytes(b)));
    }
    if has("preinitializedWebGPUDevice") {
        // `.lost.then(...)` arms the device-lost flag; `.rbxDeviceLost?1:0` polls it. Our device
        // is never lost (wgpu reports problems through the uncaptured-error handler).
        if has(".lost.then") || has("rbxDeviceLost") {
            return Ok(0.0);
        }
        // "Is there a pre-initialised WebGPU device?"
        return Ok(if c.data().rt.gpu.available() {
            1.0
        } else {
            0.0
        });
    }
    if has("saveIxpSettings") {
        let len = args.get(1).map_or(0, |a| a.as_i64()) as usize;
        let s = mem.str_n(args.first().map_or(0, |a| a.as_i64() as u32), len)?;
        if let Some(path) = &c.data().rt.config.ixp_cache {
            let _ = std::fs::write(path, s);
        }
        return Ok(0.0);
    }
    if has("[wasm-cors]") {
        log_line(
            c,
            Level::Warn,
            &format!(
                "[wasm-cors] non-allowlisted request header: {}",
                str_arg(mem, args.first())
            ),
        );
        return Ok(0.0);
    }
    if has("requestFullscreen") || has("exitFullscreen") {
        c.data().rt.input.request_fullscreen_toggle();
        return Ok(0.0);
    }
    if has("wasmOffsetConverter") {
        return Ok(0.0);
    }
    // Audio: FMOD AudioWorklet fastpath (`audio.rs`).
    if has("[FMOD] DSP buffer size override") {
        return Ok(0.0);
    }
    if has("contextForCheck") {
        return Ok(f64::from(c.data().rt.audio.probe_worklet()));
    }
    if has("infocontext") {
        return Ok(f64::from(c.data().rt.audio.sample_rate()));
    }
    if has("mContext.destination.maxChannelCount") {
        return Ok(f64::from(c.data().rt.audio.init_context()));
    }
    if has("FMOD_JS_MixerFastpathFunction") {
        return Ok(f64::from(c.data().rt.audio.init_worklet()));
    }
    if has("mContext.audioWorklet.addModule(mUrl)") {
        let rt = c.data().rt.clone();
        rt.audio.load_module(&rt);
        return Ok(0.0);
    }
    if has("mSharedArrayBuffers") {
        let ch = args.first().map_or(2, |a| a.as_i64() as u32);
        return Ok(f64::from(c.data().rt.audio.setup_shared(ch)));
    }
    if has("mFastpathPayload") && has("dataOffset") {
        let data_off = args.first().map_or(0, |a| a.as_i64() as u32);
        let sync_off = args.get(1).map_or(0, |a| a.as_i64() as u32);
        let ch = args.get(2).map_or(2, |a| a.as_i64() as u32);
        let frames = args.get(3).map_or(1024, |a| a.as_i64() as u32);
        let rt = c.data().rt.clone();
        rt.audio.set_fastpath(&rt, data_off, sync_off, ch, frames);
        return Ok(0.0);
    }
    if has("mWorkletNode.connect(mContext.destination)") {
        let rt = c.data().rt.clone();
        rt.audio.connect(&rt);
        return Ok(0.0);
    }
    if has("mContext.close()") {
        c.data().rt.audio.close();
        return Ok(0.0);
    }
    if has("mWorkletNode.disconnect()") {
        c.data().rt.audio.disconnect();
        return Ok(0.0);
    }
    if has("mContext.suspend()") {
        c.data().rt.audio.suspend();
        return Ok(0.0);
    }
    if has("mContext.resume()") {
        let rt = c.data().rt.clone();
        return Ok(f64::from(rt.audio.resume(&rt)));
    }
    if has("waitForAudioWorklet") {
        return Ok(0.0);
    }
    // Legacy ScriptProcessor fallback (unused when AudioWorklet succeeds).
    if has("AudioContext")
        || has("mContext")
        || has("context.")
        || has("_as_script_node")
        || has("mWorkletNode")
        || has("[FMOD]")
    {
        if first {
            tracing::debug!(
                "audio EM_ASM ignored: {}",
                src.chars().take(80).collect::<String>()
            );
        }
        return Ok(0.0);
    }
    if first {
        let short: String = src.chars().take(160).collect();
        tracing::warn!("[{}] unhandled EM_ASM at {code}: {short}", c.data().name);
    }
    Ok(0.0)
}

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    imp!(r, "emscripten_asm_const_int", |c,
                                         code: u32,
                                         sig: u32,
                                         buf: u32|
     -> i32 {
        Ok(run(&mut c, code, sig, buf)? as i64 as i32)
    });
    imp!(r, "emscripten_asm_const_double", |c,
                                            code: u32,
                                            sig: u32,
                                            buf: u32|
     -> f64 {
        run(&mut c, code, sig, buf)
    });
    imp!(
        r,
        "emscripten_asm_const_int_sync_on_main_thread",
        |c, code: u32, sig: u32, buf: u32| -> i32 {
            Ok(run(&mut c, code, sig, buf)? as i64 as i32)
        }
    );
    imp!(
        r,
        "emscripten_asm_const_async_on_main_thread",
        |c, code: u32, sig: u32, buf: u32| {
            run(&mut c, code, sig, buf)?;
            Ok(())
        }
    );
    Ok(())
}
