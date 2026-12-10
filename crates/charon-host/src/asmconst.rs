//! `EM_ASM` blocks (`emscripten_asm_const_*`).
//!
//! The engine passes a code address; the glue keys its `ASM_CONSTS` table by it. Release builds
//! keep the JS source only in that table, so at startup we extract it from `WebClient.js`
//! (`charon_webclient::parse_asm_consts`). Addresses change every build, so we match on the source
//! text and hand-port the blocks that matter. Unknown blocks log once and return 0.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use crate::backend::HostCx;
use crate::gpu::FastMap;
use crate::imp;
use crate::imports::Reg;
use crate::mem::Mem;
use crate::runtime::Runtime;
use crate::sys::{Level, log_line};

/// Pre-classified `EM_ASM` block kind, resolved once at `Runtime::new` instead of scanning the
/// JS source string on every call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AsmConstKind {
    GameExitNative,
    GameExitLeave,
    GameExitJoinFailed,
    GameExitTeleportFailed,
    GameExitCrash,
    GameExitOther,
    EngineLoadingStatus,
    DefaultLoadingScreenRemoved,
    ExperienceJoined,
    ExperienceLeft,
    WasmTiming,
    PerformanceNow,
    GetRandomValue,
    PreinitializedWebGpuAvailable,
    SaveIxpSettings,
    WasmCors,
    ToggleFullscreen,
    AudioProbeWorklet,
    AudioSampleRate,
    AudioInitContext,
    AudioInitWorklet,
    AudioLoadModule,
    AudioSetupShared,
    AudioSetFastpath,
    AudioConnect,
    AudioClose,
    AudioDisconnect,
    AudioSuspend,
    AudioResume,
    Noop,
    AudioIgnored,
    Unknown,
}

fn classify_src(src: &str) -> AsmConstKind {
    let has = |s: &str| src.contains(s);
    if has("__resolveGameExit") {
        if has("native_exit") {
            AsmConstKind::GameExitNative
        } else if has("\"leave\"") || has("'leave'") {
            AsmConstKind::GameExitLeave
        } else if has("join_failed") {
            AsmConstKind::GameExitJoinFailed
        } else if has("teleport_failed") {
            AsmConstKind::GameExitTeleportFailed
        } else if has("crash") {
            AsmConstKind::GameExitCrash
        } else {
            AsmConstKind::GameExitOther
        }
    } else if has("__onEngineLoadingStatus") {
        AsmConstKind::EngineLoadingStatus
    } else if has("__onDefaultLoadingScreenRemoved") {
        AsmConstKind::DefaultLoadingScreenRemoved
    } else if has("__onExperienceJoined") {
        AsmConstKind::ExperienceJoined
    } else if has("__onExperienceLeft") {
        AsmConstKind::ExperienceLeft
    } else if has("[WASM-TIMING]") {
        AsmConstKind::WasmTiming
    } else if has("__wasmPreInitTime")
        || has("navigator.webdriver")
        || (has("getRandomValue") && has("getRandomValues"))
        || has("wasmOffsetConverter")
        || has("[FMOD] DSP buffer size override")
    {
        AsmConstKind::Noop
    } else if has("performance.now()") {
        AsmConstKind::PerformanceNow
    } else if has("getRandomValue()") {
        AsmConstKind::GetRandomValue
    } else if has("preinitializedWebGPUDevice") {
        if has(".lost.then") || has("rbxDeviceLost") {
            AsmConstKind::Noop
        } else {
            AsmConstKind::PreinitializedWebGpuAvailable
        }
    } else if has("saveIxpSettings") {
        AsmConstKind::SaveIxpSettings
    } else if has("[wasm-cors]") {
        AsmConstKind::WasmCors
    } else if has("requestFullscreen") || has("exitFullscreen") {
        AsmConstKind::ToggleFullscreen
    } else if has("contextForCheck") {
        AsmConstKind::AudioProbeWorklet
    } else if has("infocontext") {
        AsmConstKind::AudioSampleRate
    } else if has("mContext.destination.maxChannelCount") {
        AsmConstKind::AudioInitContext
    } else if has("FMOD_JS_MixerFastpathFunction") {
        AsmConstKind::AudioInitWorklet
    } else if has("mContext.audioWorklet.addModule(mUrl)") {
        AsmConstKind::AudioLoadModule
    } else if has("mSharedArrayBuffers") {
        AsmConstKind::AudioSetupShared
    } else if has("mFastpathPayload") && has("dataOffset") {
        AsmConstKind::AudioSetFastpath
    } else if has("mWorkletNode.connect(mContext.destination)") {
        AsmConstKind::AudioConnect
    } else if has("mContext.close()") {
        AsmConstKind::AudioClose
    } else if has("mWorkletNode.disconnect()") {
        AsmConstKind::AudioDisconnect
    } else if has("mContext.suspend()") {
        AsmConstKind::AudioSuspend
    } else if has("mContext.resume()") {
        AsmConstKind::AudioResume
    } else if has("waitForAudioWorklet") {
        // Only the block defining `window.waitForAudioWorklet` gets here. The block that connects
        // the worklet node also calls it, so it must be matched as `AudioConnect` above first.
        AsmConstKind::Noop
    } else if has("AudioContext")
        || has("mContext")
        || has("context.")
        || has("_as_script_node")
        || has("mWorkletNode")
        || has("[FMOD]")
    {
        AsmConstKind::AudioIgnored
    } else {
        AsmConstKind::Unknown
    }
}

pub(crate) fn classify_all(table: &HashMap<u32, String>) -> FastMap<AsmConstKind> {
    table
        .iter()
        .map(|(&code, src)| (code, classify_src(src)))
        .collect()
}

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

/// Stack-backed `EM_ASM` argument buffer (avoids heap allocations on every call).
struct ArgBuf {
    items: [Arg; 8],
    len: usize,
}

impl ArgBuf {
    #[inline]
    fn get(&self, i: usize) -> Option<&Arg> {
        (i < self.len).then(|| &self.items[i])
    }

    #[inline]
    fn first(&self) -> Option<&Arg> {
        self.get(0)
    }
}

/// The glue's `readEmAsmArgs`: `p` pointer, `i` i32, `j` i64, anything else f64; non-`i`/`p`
/// arguments are 8-byte aligned.
fn read_args(mem: Mem, sig: u32, mut buf: u32) -> wasmtime::Result<ArgBuf> {
    let mut items = [Arg::I32(0); 8];
    let mut len = 0;
    let mut s = sig;
    loop {
        let ch = mem.u8(s)?;
        if ch == 0 {
            return Ok(ArgBuf { items, len });
        }
        s += 1;
        let wide = ch != b'i' && ch != b'p';
        if wide && !buf.is_multiple_of(8) {
            buf += 4;
        }
        let arg = match ch {
            b'p' | b'i' => Arg::I32(mem.i32(buf)?),
            b'j' => Arg::I64(mem.u64(buf)? as i64),
            _ => Arg::F64(mem.f64(buf)?),
        };
        if len < items.len() {
            items[len] = arg;
            len += 1;
        }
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

fn finish_game_exit(c: &HostCx<'_>, reason: &str) {
    log_line(c, Level::Info, &format!("[game-exit] {reason}"));
    let rt = c.data().rt;
    rt.exiting.store(true, Ordering::SeqCst);
    rt.main_queue.terminate();
}

/// Run one block; returns its numeric result.
fn run(c: &mut HostCx<'_>, code: u32, sig: u32, buf: u32) -> wasmtime::Result<f64> {
    let rt = c.data().rt;
    let mem = rt.mem;
    let kind = if let Some(&k) = rt.asm_consts.get(&code) {
        k
    } else {
        let src = mem.cstr(code).unwrap_or_default();
        classify_src(&src)
    };
    match kind {
        AsmConstKind::Noop => Ok(0.0),
        AsmConstKind::PerformanceNow => Ok(rt.perf_now()),
        AsmConstKind::GetRandomValue => {
            let mut b = [0u8; 4];
            getrandom::fill(&mut b).map_err(|e| wasmtime::format_err!("getrandom: {e}"))?;
            Ok(f64::from(u32::from_le_bytes(b)))
        }
        AsmConstKind::PreinitializedWebGpuAvailable => {
            Ok(if rt.gpu.available() { 1.0 } else { 0.0 })
        }
        AsmConstKind::GameExitNative => {
            finish_game_exit(c, "native_exit");
            Ok(0.0)
        }
        AsmConstKind::GameExitLeave => {
            finish_game_exit(c, "leave");
            Ok(0.0)
        }
        AsmConstKind::GameExitJoinFailed => {
            let args = read_args(mem, sig, buf)?;
            finish_game_exit(
                c,
                &format!(
                    "join_failed (status {})",
                    args.first().map_or(0, |a| a.as_i64())
                ),
            );
            Ok(0.0)
        }
        AsmConstKind::GameExitTeleportFailed => {
            let args = read_args(mem, sig, buf)?;
            finish_game_exit(
                c,
                &format!(
                    "teleport_failed (status {})",
                    args.first().map_or(0, |a| a.as_i64())
                ),
            );
            Ok(0.0)
        }
        AsmConstKind::GameExitCrash => {
            let args = read_args(mem, sig, buf)?;
            finish_game_exit(
                c,
                &format!(
                    "crash: {}: {}",
                    str_arg(mem, args.first()),
                    str_arg(mem, args.get(1))
                ),
            );
            Ok(0.0)
        }
        AsmConstKind::GameExitOther => {
            let args = read_args(mem, sig, buf)?;
            finish_game_exit(c, &str_arg(mem, args.first()));
            Ok(0.0)
        }
        AsmConstKind::EngineLoadingStatus => {
            let args = read_args(mem, sig, buf)?;
            let kind = if args.first().map_or(0, |a| a.as_i64()) != 0 {
                "failure"
            } else {
                "status"
            };
            let msg = str_arg(mem, args.get(2));
            log_line(c, Level::Info, &format!("[loading] {kind}: {msg}"));
            Ok(0.0)
        }
        AsmConstKind::DefaultLoadingScreenRemoved => {
            log_line(
                c,
                Level::Info,
                "[loading] default loading screen removed (first frame rendered)",
            );
            Ok(0.0)
        }
        AsmConstKind::ExperienceJoined => {
            log_line(c, Level::Info, "[loading] experience joined");
            Ok(0.0)
        }
        AsmConstKind::ExperienceLeft => {
            log_line(c, Level::Info, "[loading] experience left");
            Ok(0.0)
        }
        AsmConstKind::WasmTiming => {
            log_line(
                c,
                Level::Info,
                &format!("[WASM-TIMING] main() entered: +{:.1}ms", rt.perf_now()),
            );
            Ok(0.0)
        }
        AsmConstKind::SaveIxpSettings => {
            let args = read_args(mem, sig, buf)?;
            let len = args.get(1).map_or(0, |a| a.as_i64()) as usize;
            let s = mem.str_n(args.first().map_or(0, |a| a.as_i64() as u32), len)?;
            if let Some(path) = &rt.config.ixp_cache {
                let _ = std::fs::write(path, s);
            }
            Ok(0.0)
        }
        AsmConstKind::WasmCors => {
            let args = read_args(mem, sig, buf)?;
            log_line(
                c,
                Level::Warn,
                &format!(
                    "[wasm-cors] non-allowlisted request header: {}",
                    str_arg(mem, args.first())
                ),
            );
            Ok(0.0)
        }
        AsmConstKind::ToggleFullscreen => {
            rt.input.request_fullscreen_toggle();
            Ok(0.0)
        }
        AsmConstKind::AudioProbeWorklet => Ok(f64::from(rt.audio.probe_worklet())),
        AsmConstKind::AudioSampleRate => Ok(f64::from(rt.audio.sample_rate())),
        AsmConstKind::AudioInitContext => Ok(f64::from(rt.audio.init_context())),
        AsmConstKind::AudioInitWorklet => Ok(f64::from(rt.audio.init_worklet())),
        AsmConstKind::AudioLoadModule => {
            rt.audio.load_module(rt);
            Ok(0.0)
        }
        AsmConstKind::AudioSetupShared => {
            let args = read_args(mem, sig, buf)?;
            let ch = args.first().map_or(2, |a| a.as_i64() as u32);
            Ok(f64::from(rt.audio.setup_shared(ch)))
        }
        AsmConstKind::AudioSetFastpath => {
            let args = read_args(mem, sig, buf)?;
            let data_off = args.first().map_or(0, |a| a.as_i64() as u32);
            let sync_off = args.get(1).map_or(0, |a| a.as_i64() as u32);
            let ch = args.get(2).map_or(2, |a| a.as_i64() as u32);
            let frames = args.get(3).map_or(1024, |a| a.as_i64() as u32);
            rt.audio.set_fastpath(rt, data_off, sync_off, ch, frames);
            Ok(0.0)
        }
        AsmConstKind::AudioConnect => {
            rt.audio.connect(rt);
            Ok(0.0)
        }
        AsmConstKind::AudioClose => {
            rt.audio.close();
            Ok(0.0)
        }
        AsmConstKind::AudioDisconnect => {
            rt.audio.disconnect();
            Ok(0.0)
        }
        AsmConstKind::AudioSuspend => {
            rt.audio.suspend();
            Ok(0.0)
        }
        AsmConstKind::AudioResume => Ok(f64::from(rt.audio.resume(rt))),
        AsmConstKind::AudioIgnored => {
            if first_time(code) {
                let src = rt
                    .config
                    .asm_consts
                    .get(&code)
                    .cloned()
                    .unwrap_or_else(|| mem.cstr(code).unwrap_or_default());
                tracing::debug!(
                    "audio EM_ASM ignored: {}",
                    src.chars().take(80).collect::<String>()
                );
            }
            Ok(0.0)
        }
        AsmConstKind::Unknown => {
            if first_time(code) {
                let src = rt
                    .config
                    .asm_consts
                    .get(&code)
                    .cloned()
                    .unwrap_or_else(|| mem.cstr(code).unwrap_or_default());
                let short: String = src.chars().take(160).collect();
                tracing::warn!("[{}] unhandled EM_ASM at {code}: {short}", c.data().name);
            }
            Ok(0.0)
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: the connect block also mentions `waitForAudioWorklet`. Classifying it as a
    /// no-op left the output stream unstarted, so games had no sound.
    #[test]
    fn worklet_connect_is_not_a_noop() {
        let connect = "()=>{mStartInterval=waitForAudioWorklet(function(){return \
                       mWorkletNode===null&&mModulePolling},function(){mWorkletNode&&\
                       (mWorkletNode.connect(mContext.destination),mWorkletNodeConnected=!0)})}";
        assert!(matches!(classify_src(connect), AsmConstKind::AudioConnect));

        let define = "()=>{window.waitForAudioWorklet=function(e,r){var t=null;if(e())\
                      t=setInterval(function(){e()||(r(),clearInterval(t))},50);else return \
                      r(),null;return t}}";
        assert!(matches!(classify_src(define), AsmConstKind::Noop));
    }
}
