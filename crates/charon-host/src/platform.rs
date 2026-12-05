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

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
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
        Ok(match key.as_str() {
            "cpuLogicalCount" => std::thread::available_parallelism().map_or(4, |n| n.get() as i32),
            "memoryMB" => 8192,
            _ => 0,
        })
    });
    imp!(
        r,
        "read_host_info_string",
        |c, _key: u32, buf: u32, cap: i32| {
            c.data().rt.mem.write_cstr(buf, "", cap.max(0) as usize)?;
            Ok(())
        }
    );

    // Input: accept registrations, never deliver events (out of scope).
    for n in [
        "emscripten_set_mousedown_callback_on_thread",
        "emscripten_set_mouseup_callback_on_thread",
        "emscripten_set_mousemove_callback_on_thread",
        "emscripten_set_mouseenter_callback_on_thread",
        "emscripten_set_mouseleave_callback_on_thread",
        "emscripten_set_keydown_callback_on_thread",
        "emscripten_set_keyup_callback_on_thread",
        "emscripten_set_touchstart_callback_on_thread",
        "emscripten_set_touchend_callback_on_thread",
        "emscripten_set_touchmove_callback_on_thread",
        "emscripten_set_touchcancel_callback_on_thread",
        "emscripten_set_wheel_callback_on_thread",
        "emscripten_set_blur_callback_on_thread",
        "emscripten_set_focus_callback_on_thread",
        "emscripten_set_pointerlockerror_callback_on_thread",
    ] {
        if r.wants(n) {
            r.linker.func_wrap(
                "env",
                n,
                |_t: u32, _u: u32, _cap: i32, _f: u32, _th: u32| 0i32,
            )?;
            r.done(n);
        }
    }
    for n in [
        "emscripten_set_visibilitychange_callback_on_thread",
        "emscripten_set_gamepadconnected_callback_on_thread",
        "emscripten_set_gamepaddisconnected_callback_on_thread",
    ] {
        if r.wants(n) {
            r.linker
                .func_wrap("env", n, |_u: u32, _cap: i32, _f: u32, _th: u32| 0i32)?;
            r.done(n);
        }
    }
    imp!(r, "install_pointer_source_tracking", |_c| { Ok(()) });
    imp!(
        r,
        "preallocate_emscripten_key_event_buffer",
        |_c, _p: u32| { Ok(()) }
    );
    imp!(r, "emscripten_request_pointerlock", |_c,
                                               _t: u32,
                                               _defer: i32|
     -> i32 { Ok(-1) });
    imp!(r, "emscripten_exit_pointerlock", |_c| -> i32 { Ok(-1) });
    imp!(r, "emscripten_sample_gamepad_data", |_c| -> i32 { Ok(-1) });
    imp!(r, "emscripten_get_num_gamepads", |_c| -> i32 { Ok(0) });
    imp!(r, "emscripten_get_gamepad_status", |_c,
                                              _i: i32,
                                              _p: u32|
     -> i32 { Ok(-5) });
    imp!(r, "js_keyboard_layout_status", |_c| -> i32 { Ok(-1) });
    imp!(r, "js_request_keyboard_layout", |_c| { Ok(()) });

    // Text input overlay: nothing to show.
    imp!(r, "focus_text_input", |_c| { Ok(()) });
    imp!(r, "blur_text_input", |_c| { Ok(()) });
    imp!(r, "reset_current_text_input", |_c| { Ok(()) });
    imp!(
        r,
        "choose_current_text_input",
        |_c, _k: u32, _m: i32, _s: i32| { Ok(()) }
    );
    imp!(r, "copy_pending_text", |_c, _p: u32| { Ok(()) });
    imp!(r, "sync_text_and_pos", |_c, _p: u32, _a: i32, _b: i32| {
        Ok(())
    });
    imp!(
        r,
        "set_text_color",
        |_c, _r: f32, _g: f32, _b: f32, _a: f32| { Ok(()) }
    );
    imp!(r, "set_text_box_horiz_alignment", |_c, _p: u32| { Ok(()) });
    imp!(r, "set_text_box_vert_alignment", |_c, _p: u32| { Ok(()) });
    imp!(r, "set_text_box_overlay", |_c, _v: i32| { Ok(()) });
    imp!(
        r,
        "update_text_box_rect",
        |_c, _x: f32, _y: f32, _w: f32, _h: f32| { Ok(()) }
    );
    imp!(r, "setup_font", |_c,
                           _n: u32,
                           _p: u32,
                           _w: i32,
                           _s: f32,
                           _i: i32,
                           _f: i32| {
        Ok(())
    });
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

    // Networking we don't provide yet.
    imp!(r, "rbx_wasm_rna_is_supported_js", |_c| -> i32 { Ok(0) });
    imp!(r, "emscripten_websocket_new", |_c, _a: u32| -> i32 {
        Ok(-1)
    });
    imp!(
        r,
        "js_web_client_start_webtransport_probe",
        |_c, _u: u32, _t: i32| { Ok(()) }
    );
    imp!(
        r,
        "js_web_client_take_webtransport_probe_result",
        |c, buf: u32, cap: i32| -> i32 {
            static TAKEN: AtomicBool = AtomicBool::new(false);
            if TAKEN.swap(true, Ordering::Relaxed) {
                return Ok(0);
            }
            c.data()
                .rt
                .mem
                .write_cstr(buf, "unsupported", cap.max(0) as usize)?;
            Ok(1)
        }
    );
    imp!(r, "getWebGpuTimestampInterval", |_c| -> i32 { Ok(4) });
    Ok(())
}
