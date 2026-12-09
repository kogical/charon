//! Browser/page facts and the out-of-scope subsystems (input, text input, gamepad, pointer lock,
//! linking, sharing, WebSocket, WebTransport), stubbed to "nothing here" answers.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::imp;
use crate::imports::Reg;

/// Canvas size in physical pixels.
pub static CANVAS_W: AtomicU32 = AtomicU32::new(1280);
pub static CANVAS_H: AtomicU32 = AtomicU32::new(720);
/// Set when the window size changed and the engine hasn't picked it up yet (`ResizeObserver`).
pub static RESIZE_PENDING: AtomicBool = AtomicBool::new(true);

/// `requestAnimationFrame` period in microseconds. Browsers fire it once per display refresh;
/// headless runs keep the historical 16 ms until a window reports its monitor.
static RAF_INTERVAL_US: AtomicU32 = AtomicU32::new(16_000);

/// Pace `requestAnimationFrame` callbacks (`emscripten_async_call` with a negative delay) at
/// `interval`. Zero means uncapped (post directly to the task queue without sleeping).
pub fn set_raf_interval(interval: std::time::Duration) {
    let us = u32::try_from(interval.as_micros()).unwrap_or(u32::MAX);
    RAF_INTERVAL_US.store(us, Ordering::Relaxed);
}

/// Current `requestAnimationFrame` period.
#[must_use]
pub fn raf_interval() -> std::time::Duration {
    std::time::Duration::from_micros(u64::from(RAF_INTERVAL_US.load(Ordering::Relaxed)))
}

/// Presented frames counted by the frame-pacing imports (`rbxFramePacing.swapCount`).
static RAF_SWAP_COUNT: AtomicU32 = AtomicU32::new(0);

/// Frame-pacing imports (`FFlagWebClientRafFramePacing`, 0.750+).
///
/// In the browser `presentBrowserFrame` parks the frame and a `requestAnimationFrame` loop
/// presents it ("swaps") once `mark_raf_frame_ready` was called and enough of the display's
/// refreshes passed. Here `presentBrowserFrame` already presents and the main loop is paced by
/// [`raf_interval`], so marking a frame ready swaps it at once. The engine only reads the
/// interval and the swap count back.
fn register_frame_pacing(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    fn swap() {
        RAF_SWAP_COUNT.fetch_add(1, Ordering::Relaxed);
    }
    imp!(r, "install_raf_frame_pacing", |_c, _auto_interval: i32| {
        Ok(())
    });
    imp!(r, "mark_raf_frame_ready", |_c| {
        swap();
        Ok(())
    });
    imp!(r, "swap_raf_frame_now", |_c| {
        swap();
        Ok(())
    });
    imp!(r, "set_rafs_per_swap", |_c, _n: i32| { Ok(()) });
    imp!(r, "raf_swap_count", |_c| -> i32 {
        Ok(RAF_SWAP_COUNT.load(Ordering::Relaxed).cast_signed())
    });
    imp!(r, "raf_interval_ms", |_c| -> f64 {
        // Uncapped (zero) still reports a 60 Hz display, like the glue's initial value.
        let d = raf_interval();
        Ok(if d.is_zero() {
            1000.0 / 60.0
        } else {
            d.as_secs_f64() * 1000.0
        })
    });
    Ok(())
}

/// Report a new canvas size to the engine (window resize).
pub fn set_canvas_size(w: u32, h: u32) {
    CANVAS_W.store(w.max(1), Ordering::Relaxed);
    CANVAS_H.store(h.max(1), Ordering::Relaxed);
    RESIZE_PENDING.store(true, Ordering::Release);
}

/// Current canvas size in physical pixels.
#[must_use]
pub fn canvas_size() -> (u32, u32) {
    size()
}

fn size() -> (u32, u32) {
    (
        CANVAS_W.load(Ordering::Relaxed),
        CANVAS_H.load(Ordering::Relaxed),
    )
}

/// Total host RAM in MiB (falls back to 16 GiB if unavailable so the engine picks desktop tier).
fn system_memory_mb() -> i32 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(s) = std::fs::read_to_string("/proc/meminfo") {
            for line in s.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:")
                    && let Some(kb) = rest
                        .split_whitespace()
                        .next()
                        .and_then(|v| v.parse::<u64>().ok())
                {
                    return (kb / 1024).min(i32::MAX as u64) as i32;
                }
            }
        }
    }
    16_384
}

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    register_frame_pacing(r)?;
    // Canvas and display.
    imp!(r, "emscripten_get_canvas_element_size", |c,
                                                   _t: u32,
                                                   w: u32,
                                                   h: u32|
     -> i32 {
        let (cw, ch) = size();
        c.data().rt.mem.set_u32(w, cw)?;
        c.data().rt.mem.set_u32(h, ch)?;
        Ok(0)
    });
    imp!(r, "emscripten_set_canvas_element_size", |_c,
                                                   _t: u32,
                                                   _w: i32,
                                                   _h: i32|
     -> i32 {
        Ok(0)
    });
    imp!(r, "emscripten_get_element_css_size", |c,
                                                _t: u32,
                                                w: u32,
                                                h: u32|
     -> i32 {
        let (cw, ch) = size();
        c.data().rt.mem.set_f64(w, f64::from(cw))?;
        c.data().rt.mem.set_f64(h, f64::from(ch))?;
        Ok(0)
    });
    imp!(r, "emscripten_get_device_pixel_ratio", |_c| -> f64 {
        Ok(1.0)
    });
    imp!(r, "get_effective_device_pixel_ratio", |_c| -> f64 {
        Ok(1.0)
    });
    imp!(r, "applyPendingCanvasResize", |c, w: u32, h: u32| -> i32 {
        if !RESIZE_PENDING.swap(false, Ordering::AcqRel) {
            return Ok(0);
        }
        let (cw, ch) = size();
        c.data().rt.mem.set_u32(w, cw)?;
        c.data().rt.mem.set_u32(h, ch)?;
        Ok(1)
    });
    imp!(r, "applyPendingBrowserCanvasResize", |_c| {
        RESIZE_PENDING.store(false, Ordering::Release);
        Ok(())
    });
    imp!(r, "emscripten_get_visibility_status", |c, p: u32| -> i32 {
        c.data().rt.mem.set_u8(p, 0)?;
        c.data().rt.mem.set_i32(p + 4, 1)?;
        Ok(0)
    });
    imp!(r, "js_web_client_page_visible", |_c| -> i32 { Ok(1) });
    imp!(r, "js_web_client_wasm_cache_state", |_c| -> i32 { Ok(0) });
    imp!(r, "is_mobile_browser", |_c| -> i32 { Ok(0) });
    imp!(r, "is_touch_mobile", |_c| -> i32 { Ok(0) });
    imp!(r, "is_touch_screen_device", |_c| -> i32 { Ok(0) });
    imp!(r, "has_keyboard", |_c| -> i32 { Ok(1) });
    imp!(r, "has_mouse", |_c| -> i32 { Ok(1) });
    imp!(r, "is_mouse_sourced_event", |_c| -> i32 { Ok(1) });
    imp!(r, "read_host_info_int", |c, key: u32| -> i32 {
        let key = c.data().rt.mem.cstr(key)?;
        let (cw, ch) = size();
        Ok(match key.as_str() {
            "cpuLogicalCount" => std::thread::available_parallelism().map_or(4, |n| n.get() as i32),
            "memoryMB" => system_memory_mb(),
            "screenWidthPx" | "screenWidthDip" => cw as i32,
            "screenHeightPx" | "screenHeightDip" => ch as i32,
            "dpi" => 96,
            _ => 0,
        })
    });
    imp!(
        r,
        "read_host_info_string",
        |c, key: u32, buf: u32, cap: i32| {
            let key = c.data().rt.mem.cstr(key)?;
            let val: String = match key.as_str() {
                "gpuVendor" => c
                    .data()
                    .rt
                    .gpu
                    .adapter_info()
                    .map_or_default(|i| format!("{:#x}", i.vendor)),
                "gpuRenderer" => c.data().rt.gpu.adapter_info().map_or_default(|i| i.name),
                "hostOS" | "osName" => std::env::consts::OS.to_owned(),
                "browserName" => "charon".to_owned(),
                _ => String::new(),
            };
            c.data().rt.mem.write_cstr(buf, &val, cap.max(0) as usize)?;
            Ok(())
        }
    );

    // Input lives in `input.rs`; visibility and gamepads: accepted, never fired.
    imp!(
        r,
        "emscripten_set_visibilitychange_callback_on_thread",
        |_c, _u: u32, _cap: i32, _f: u32, _th: u32| -> i32 { Ok(0) }
    );
    imp!(
        r,
        "emscripten_set_gamepadconnected_callback_on_thread",
        |_c, _u: u32, _cap: i32, _f: u32, _th: u32| -> i32 { Ok(0) }
    );
    imp!(
        r,
        "emscripten_set_gamepaddisconnected_callback_on_thread",
        |_c, _u: u32, _cap: i32, _f: u32, _th: u32| -> i32 { Ok(0) }
    );
    imp!(r, "install_pointer_source_tracking", |_c| { Ok(()) });
    imp!(
        r,
        "preallocate_emscripten_key_event_buffer",
        |_c, _p: u32| { Ok(()) }
    );
    imp!(r, "emscripten_sample_gamepad_data", |_c| -> i32 { Ok(-1) });
    imp!(r, "emscripten_get_num_gamepads", |_c| -> i32 { Ok(0) });
    imp!(r, "emscripten_get_gamepad_status", |_c,
                                              _i: i32,
                                              _p: u32|
     -> i32 { Ok(-5) });
    imp!(r, "js_keyboard_layout_status", |_c| -> i32 { Ok(-1) });
    imp!(r, "js_request_keyboard_layout", |_c| { Ok(()) });

    // Text input overlay lives in `text_input.rs`; mobile virtual-keyboard canvas shift is unused.
    imp!(r, "shift_canvas", |_c, _y: f32| { Ok(()) });

    // Linking / sharing: refuse quietly.
    imp!(r, "js_linking_open_url", |_c, _u: u32, _id: i32| -> i32 {
        Ok(0)
    });
    imp!(
        r,
        "js_external_content_sharing_deliver",
        |_c, _t: u32, _s: i32| { Ok(()) }
    );

    imp!(r, "getWebGpuTimestampInterval", |_c| -> i32 { Ok(4) });
    Ok(())
}
