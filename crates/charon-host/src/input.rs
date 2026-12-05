//! Keyboard, mouse, wheel and focus input: the `emscripten_set_*_callback_on_thread` imports and
//! the DOM events behind them.
//!
//! In the browser these registrations are proxied to the page's main thread, which owns the DOM.
//! An event fills one reusable struct per kind (allocated with `malloc` on first use) and either
//! calls the callback right there or, when the registration named another thread, hands it to the
//! `_emscripten_run_callback_on_thread` export, which copies the struct and proxies the call. We do
//! the same on the engine main thread's queue: the window posts [`Event`]s with [`send`].
//!
//! Struct layouts (from the glue):
//!
//! | kind | size | fields |
//! |---|---|---|
//! | mouse | 64 | f64 timeStamp 0; i32 screenX/Y 8/12, clientX/Y 16/20; u8 ctrl/shift/alt/meta 24..27; u16 button 28, buttons 30; i32 movementX/Y 32/36, targetX/Y 40/44 |
//! | wheel | 96 | mouse, then f64 deltaX/Y/Z 64/72/80, i32 deltaMode 88 |
//! | key | 160 | f64 timeStamp 0; i32 location 8; u8 ctrl/shift/alt/meta/repeat 12..16; i32 charCode/keyCode/which 20/24/28; char[32] key 32, code 64, char 96, locale 128 |
//! | focus | 256 | char[128] nodeName 0, id 128 |

use std::sync::Mutex;

use wasmtime::{Store, Val};
use winit::event::{KeyEvent, MouseButton, MouseScrollDelta};
use winit::keyboard::{Key as WKey, KeyCode, KeyLocation, NamedKey, PhysicalKey};

use crate::imports::Reg;
use crate::runtime::{Ctx, Runtime, call_indirect_typed, globals, handle_call, host_malloc};

// DOM event type ids, as the glue passes them to callbacks.
const KEYDOWN: u32 = 2;
const KEYUP: u32 = 3;
const MOUSEDOWN: u32 = 5;
const MOUSEUP: u32 = 6;
const MOUSEMOVE: u32 = 8;
const WHEEL: u32 = 9;
const BLUR: u32 = 12;
const FOCUS: u32 = 13;
const MOUSEENTER: u32 = 33;
const MOUSELEAVE: u32 = 34;

/// Struct sizes, which also identify the kind.
const MOUSE_SIZE: u32 = 64;
const WHEEL_SIZE: u32 = 96;
const KEY_SIZE: u32 = 160;
const FOCUS_SIZE: u32 = 256;

/// Pixels per wheel notch; Chrome reports line scrolls as 100 px (`deltaMode` 0).
const PIXELS_PER_LINE: f64 = 100.0;

/// Modifier keys held (`KeyboardEvent.ctrlKey` ...).
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
}

/// A key event in DOM terms (`KeyboardEvent.key`, `.code`, `.keyCode`, `.location`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub pressed: bool,
    pub key: String,
    pub code: String,
    pub key_code: u32,
    pub location: u32,
    pub repeat: bool,
}

/// An input event from the window.
#[derive(Debug, Clone)]
pub enum Event {
    /// Cursor position in canvas pixels.
    CursorMoved {
        x: f64,
        y: f64,
    },
    /// Raw mouse motion (used for `movementX/Y` while the pointer is locked).
    RawMotion {
        dx: f64,
        dy: f64,
    },
    /// DOM button number (0 left, 1 middle, 2 right, 3 back, 4 forward).
    Button {
        pressed: bool,
        button: u16,
    },
    /// Scroll in pixels, DOM sign (positive y = scroll down).
    Wheel {
        dx: f64,
        dy: f64,
    },
    Key(Key),
    Modifiers(Modifiers),
    Focus(bool),
    CursorInside(bool),
}

#[derive(Debug, Clone, Copy)]
struct Handler {
    event: u32,
    target: u32,
    user: u32,
    cb: u32,
    /// Resolved target thread (0 = the main thread).
    thread: u32,
}

#[derive(Debug, Default)]
struct State {
    handlers: Vec<Handler>,
    /// Struct size → buffer address.
    buffers: Vec<(u32, u32)>,
    x: f64,
    y: f64,
    buttons: u16,
    mods: Modifiers,
    locked: bool,
}

type LockHook = Box<dyn Fn(bool) + Send + Sync>;

/// Input state shared by the window and the engine.
#[derive(Default)]
pub struct Input {
    state: Mutex<State>,
    lock_hook: Mutex<Option<LockHook>>,
}

impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Input").finish_non_exhaustive()
    }
}

impl Input {
    /// Called with `true`/`false` when the engine requests/exits pointer lock.
    pub fn set_pointer_lock_hook(&self, hook: impl Fn(bool) + Send + Sync + 'static) {
        *Runtime::lock(&self.lock_hook) = Some(Box::new(hook));
    }

    /// Whether the engine holds the pointer lock.
    pub fn pointer_locked(&self) -> bool {
        Runtime::lock(&self.state).locked
    }

    fn set_locked(&self, on: bool) {
        Runtime::lock(&self.state).locked = on;
        if let Some(h) = Runtime::lock(&self.lock_hook).as_ref() {
            h(on);
        }
    }
}

/// Deliver `ev` to the engine (on its main thread).
pub fn send(rt: &Runtime, ev: Event) {
    rt.main_queue
        .post(Box::new(move |store| dispatch(store, ev)));
}

/// What one DOM event writes.
enum Payload {
    Mouse { button: u16, dx: f64, dy: f64 },
    Wheel { dx: f64, dy: f64 },
    Key(Key),
    Focus,
}

fn dispatch(store: &mut Store<Ctx>, ev: Event) -> wasmtime::Result<()> {
    let rt = store.data().rt.clone();
    let mut events: Vec<(u32, Payload)> = Vec::new();
    {
        let mut s = Runtime::lock(&rt.input.state);
        match ev {
            Event::CursorMoved { x, y } => {
                let (dx, dy) = (x - s.x, y - s.y);
                s.x = x;
                s.y = y;
                if !s.locked {
                    events.push((MOUSEMOVE, Payload::Mouse { button: 0, dx, dy }));
                }
            }
            Event::RawMotion { dx, dy } => {
                if s.locked {
                    events.push((MOUSEMOVE, Payload::Mouse { button: 0, dx, dy }));
                }
            }
            Event::Button { pressed, button } => {
                let bit = match button {
                    0 => 1,
                    1 => 4,
                    2 => 2,
                    n => 1u16 << n.min(15),
                };
                if pressed {
                    s.buttons |= bit;
                } else {
                    s.buttons &= !bit;
                }
                let kind = if pressed { MOUSEDOWN } else { MOUSEUP };
                events.push((
                    kind,
                    Payload::Mouse {
                        button,
                        dx: 0.0,
                        dy: 0.0,
                    },
                ));
            }
            Event::Wheel { dx, dy } => events.push((WHEEL, Payload::Wheel { dx, dy })),
            Event::Key(k) => {
                let kind = if k.pressed { KEYDOWN } else { KEYUP };
                events.push((kind, Payload::Key(k)));
            }
            Event::Modifiers(m) => s.mods = m,
            Event::Focus(on) => events.push((if on { FOCUS } else { BLUR }, Payload::Focus)),
            Event::CursorInside(on) => {
                let kind = if on { MOUSEENTER } else { MOUSELEAVE };
                events.push((
                    kind,
                    Payload::Mouse {
                        button: 0,
                        dx: 0.0,
                        dy: 0.0,
                    },
                ));
            }
        }
    }
    for (kind, payload) in events {
        deliver(store, kind, &payload)?;
    }
    Ok(())
}

fn buffer(store: &mut Store<Ctx>, size: u32) -> wasmtime::Result<u32> {
    let rt = store.data().rt.clone();
    if let Some((_, p)) = Runtime::lock(&rt.input.state)
        .buffers
        .iter()
        .find(|(s, _)| *s == size)
    {
        return Ok(*p);
    }
    let p = host_malloc(store, size)?;
    rt.mem.fill(p, 0, size as usize)?;
    Runtime::lock(&rt.input.state).buffers.push((size, p));
    Ok(p)
}

fn deliver(store: &mut Store<Ctx>, kind: u32, payload: &Payload) -> wasmtime::Result<()> {
    let rt = store.data().rt.clone();
    let (handlers, x, y, buttons, mods) = {
        let s = Runtime::lock(&rt.input.state);
        let h: Vec<Handler> = s
            .handlers
            .iter()
            .filter(|h| h.event == kind)
            .copied()
            .collect();
        (h, s.x, s.y, s.buttons, s.mods)
    };
    if handlers.is_empty() {
        return Ok(());
    }
    let mem = rt.mem;
    let now = rt.perf_now();
    let (size, p) = match payload {
        Payload::Mouse { .. } => (MOUSE_SIZE, buffer(store, MOUSE_SIZE)?),
        Payload::Wheel { .. } => (WHEEL_SIZE, buffer(store, WHEEL_SIZE)?),
        Payload::Key(_) => (KEY_SIZE, buffer(store, KEY_SIZE)?),
        Payload::Focus => (FOCUS_SIZE, buffer(store, FOCUS_SIZE)?),
    };
    let write_mouse = |button: u16, dx: f64, dy: f64| -> wasmtime::Result<()> {
        mem.set_f64(p, now)?;
        for (off, v) in [(8, x), (12, y), (16, x), (20, y)] {
            mem.set_i32(p + off, v as i32)?;
        }
        mem.set_u8(p + 24, mods.ctrl.into())?;
        mem.set_u8(p + 25, mods.shift.into())?;
        mem.set_u8(p + 26, mods.alt.into())?;
        mem.set_u8(p + 27, mods.meta.into())?;
        mem.set_u16(p + 28, button)?;
        mem.set_u16(p + 30, buttons)?;
        mem.set_i32(p + 32, dx.round() as i32)?;
        mem.set_i32(p + 36, dy.round() as i32)?;
        mem.set_i32(p + 40, x as i32)?;
        mem.set_i32(p + 44, y as i32)
    };
    match payload {
        Payload::Mouse { button, dx, dy } => write_mouse(*button, *dx, *dy)?,
        Payload::Wheel { dx, dy } => {
            write_mouse(0, 0.0, 0.0)?;
            mem.set_f64(p + 64, *dx)?;
            mem.set_f64(p + 72, *dy)?;
            mem.set_f64(p + 80, 0.0)?;
            mem.set_i32(p + 88, 0)?;
        }
        Payload::Key(k) => {
            mem.set_f64(p, now)?;
            mem.set_u32(p + 8, k.location)?;
            mem.set_u8(p + 12, mods.ctrl.into())?;
            mem.set_u8(p + 13, mods.shift.into())?;
            mem.set_u8(p + 14, mods.alt.into())?;
            mem.set_u8(p + 15, mods.meta.into())?;
            mem.set_u8(p + 16, k.repeat.into())?;
            mem.set_u32(p + 20, 0)?; // charCode is only set for keypress
            mem.set_u32(p + 24, k.key_code)?;
            mem.set_u32(p + 28, k.key_code)?;
            mem.write_cstr(p + 32, &k.key, 32)?;
            mem.write_cstr(p + 64, &k.code, 32)?;
            mem.write_cstr(p + 96, "", 32)?;
            mem.write_cstr(p + 128, "", 32)?;
        }
        Payload::Focus => {
            mem.write_cstr(p, "#window", 128)?;
            mem.write_cstr(p + 128, "", 128)?;
        }
    }
    let main = rt.main_ptr.load(std::sync::atomic::Ordering::Relaxed);
    for h in handlers {
        let r = if h.thread == 0 || h.thread == main {
            call_indirect_typed::<(u32, u32, u32), i32>(store, h.cb, (kind, p, h.user)).map(|_| ())
        } else {
            run_on_thread(store, &h, kind, p, size)
        };
        if let Err(e) = handle_call(store, "input callback", r) {
            if rt.exiting.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(e);
            }
            tracing::error!("input callback (event {kind}) failed: {e:?}");
        }
    }
    Ok(())
}

/// `_emscripten_run_callback_on_thread(thread, cb, type, data, size, userData)`.
fn run_on_thread(
    store: &mut Store<Ctx>,
    h: &Handler,
    kind: u32,
    p: u32,
    size: u32,
) -> wasmtime::Result<()> {
    let inst = store
        .data()
        .instance
        .ok_or_else(|| wasmtime::format_err!("no instance"))?;
    let f = inst
        .get_func(&mut *store, "_emscripten_run_callback_on_thread")
        .ok_or_else(|| wasmtime::format_err!("_emscripten_run_callback_on_thread not exported"))?;
    let args = [h.thread, h.cb, kind, p, size, h.user].map(|v| Val::I32(v as i32));
    let mut out: Vec<Val> = f.ty(&*store).results().map(|_| Val::I32(0)).collect();
    f.call(store, &args, &mut out)
}

fn register_handler(
    c: &mut wasmtime::Caller<'_, Ctx>,
    event: u32,
    target: u32,
    user: u32,
    cb: u32,
    thread: u32,
) -> wasmtime::Result<i32> {
    let rt = c.data().rt.clone();
    // The glue's `getTargetThreadForEventCallback`: 1 = main runtime thread, 2 = calling thread.
    let thread = match thread {
        1 => 0,
        2 if c.data().is_main => 0,
        2 => {
            let ex = c.data().ex()?;
            match ex.globals[globals::THREAD_PTR].get(&mut *c) {
                Val::I32(p) => p as u32,
                _ => 0,
            }
        }
        t => t,
    };
    let what = match target {
        0 => "-".to_owned(),
        1 => "document".to_owned(),
        2 => "window".to_owned(),
        p => rt.mem.cstr(p)?,
    };
    let mut s = Runtime::lock(&rt.input.state);
    if cb == 0 {
        s.handlers
            .retain(|h| !(h.event == event && h.target == target));
        return Ok(0);
    }
    tracing::debug!(
        "[{}] input handler: event {event} on {what} cb={cb} thread={thread:#x}",
        c.data().name
    );
    s.handlers.push(Handler {
        event,
        target,
        user,
        cb,
        thread,
    });
    Ok(0)
}

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    for (name, event) in [
        ("emscripten_set_keydown_callback_on_thread", KEYDOWN),
        ("emscripten_set_keyup_callback_on_thread", KEYUP),
        ("emscripten_set_mousedown_callback_on_thread", MOUSEDOWN),
        ("emscripten_set_mouseup_callback_on_thread", MOUSEUP),
        ("emscripten_set_mousemove_callback_on_thread", MOUSEMOVE),
        ("emscripten_set_wheel_callback_on_thread", WHEEL),
        ("emscripten_set_blur_callback_on_thread", BLUR),
        ("emscripten_set_focus_callback_on_thread", FOCUS),
        ("emscripten_set_mouseenter_callback_on_thread", MOUSEENTER),
        ("emscripten_set_mouseleave_callback_on_thread", MOUSELEAVE),
    ] {
        if !r.wants(name) {
            continue;
        }
        let idx = r.idx(name);
        r.linker.func_wrap(
            "env",
            name,
            move |mut c: wasmtime::Caller<'_, Ctx>,
                  target: u32,
                  user: u32,
                  _capture: i32,
                  cb: u32,
                  thread: u32|
                  -> wasmtime::Result<i32> {
                if let Some(i) = idx {
                    c.data().rt.stats.hit(i);
                }
                register_handler(&mut c, event, target, user, cb, thread)
            },
        )?;
        r.done(name);
    }
    // Touch and pointer-lock errors: accepted, never fired.
    for n in [
        "emscripten_set_touchstart_callback_on_thread",
        "emscripten_set_touchend_callback_on_thread",
        "emscripten_set_touchmove_callback_on_thread",
        "emscripten_set_touchcancel_callback_on_thread",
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
    crate::imp!(r, "emscripten_request_pointerlock", |c,
                                                      _target: u32,
                                                      _defer: i32|
     -> i32 {
        c.data().rt.input.set_locked(true);
        Ok(0)
    });
    crate::imp!(r, "emscripten_exit_pointerlock", |c| -> i32 {
        c.data().rt.input.set_locked(false);
        Ok(0)
    });
    Ok(())
}

// --- winit → DOM ---

/// DOM `KeyboardEvent` fields for a winit key event.
#[must_use]
pub fn dom_key(ev: &KeyEvent) -> Key {
    let code = match ev.physical_key {
        PhysicalKey::Code(c) => dom_code(c),
        PhysicalKey::Unidentified(_) => String::new(),
    };
    let key = match &ev.logical_key {
        WKey::Character(s) => s.to_string(),
        WKey::Named(NamedKey::Space) => " ".to_owned(),
        WKey::Named(NamedKey::Super) => "Meta".to_owned(),
        WKey::Named(n) => format!("{n:?}"),
        WKey::Dead(_) => "Dead".to_owned(),
        WKey::Unidentified(_) => "Unidentified".to_owned(),
    };
    let location = match ev.location {
        KeyLocation::Standard => 0,
        KeyLocation::Left => 1,
        KeyLocation::Right => 2,
        KeyLocation::Numpad => 3,
    };
    Key {
        pressed: ev.state.is_pressed(),
        key_code: key_code(&code),
        key,
        code,
        location,
        repeat: ev.repeat,
    }
}

/// A key event for DOM `code` (`KeyW`, `Space`, `ArrowLeft`, ...) on a US layout, for scripted
/// input.
#[must_use]
pub fn key_from_code(code: &str, pressed: bool) -> Key {
    let key = match code {
        "Space" => " ".to_owned(),
        c if c.len() == 4 && c.starts_with("Key") => c[3..].to_ascii_lowercase(),
        c if c.len() == 6 && c.starts_with("Digit") => c[5..].to_owned(),
        c => c
            .trim_end_matches("Left")
            .trim_end_matches("Right")
            .to_owned(),
    };
    let location = if code.ends_with("Left") && !code.starts_with("Arrow") {
        1
    } else if code.ends_with("Right") && !code.starts_with("Arrow") {
        2
    } else {
        0
    };
    Key {
        pressed,
        key,
        code: code.to_owned(),
        key_code: key_code(code),
        location,
        repeat: false,
    }
}

/// DOM `KeyboardEvent.code`. winit's `KeyCode` names follow the same W3C spec.
fn dom_code(c: KeyCode) -> String {
    match c {
        KeyCode::SuperLeft => "MetaLeft".to_owned(),
        KeyCode::SuperRight => "MetaRight".to_owned(),
        c => format!("{c:?}"),
    }
}

/// Legacy `KeyboardEvent.keyCode` for a DOM `code` (US layout, as Chrome reports it).
fn key_code(code: &str) -> u32 {
    if let Some(l) = code.strip_prefix("Key")
        && let [b] = l.as_bytes()
        && b.is_ascii_uppercase()
    {
        return u32::from(*b);
    }
    if let Some(d) = code.strip_prefix("Digit")
        && let [b] = d.as_bytes()
        && b.is_ascii_digit()
    {
        return u32::from(*b);
    }
    if let Some(d) = code.strip_prefix("Numpad")
        && let [b] = d.as_bytes()
        && b.is_ascii_digit()
    {
        return 96 + u32::from(b - b'0');
    }
    if let Some(n) = code.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return 111 + n;
    }
    match code {
        "Backspace" => 8,
        "Tab" => 9,
        "Enter" | "NumpadEnter" => 13,
        "ShiftLeft" | "ShiftRight" => 16,
        "ControlLeft" | "ControlRight" => 17,
        "AltLeft" | "AltRight" => 18,
        "Pause" => 19,
        "CapsLock" => 20,
        "Escape" => 27,
        "Space" => 32,
        "PageUp" => 33,
        "PageDown" => 34,
        "End" => 35,
        "Home" => 36,
        "ArrowLeft" => 37,
        "ArrowUp" => 38,
        "ArrowRight" => 39,
        "ArrowDown" => 40,
        "PrintScreen" => 44,
        "Insert" => 45,
        "Delete" => 46,
        "MetaLeft" => 91,
        "MetaRight" => 92,
        "ContextMenu" => 93,
        "NumpadMultiply" => 106,
        "NumpadAdd" => 107,
        "NumpadSubtract" => 109,
        "NumpadDecimal" => 110,
        "NumpadDivide" => 111,
        "NumLock" => 144,
        "ScrollLock" => 145,
        "Semicolon" => 186,
        "Equal" => 187,
        "Comma" => 188,
        "Minus" => 189,
        "Period" => 190,
        "Slash" => 191,
        "Backquote" => 192,
        "BracketLeft" => 219,
        "Backslash" => 220,
        "BracketRight" => 221,
        "Quote" => 222,
        _ => 0,
    }
}

/// DOM `MouseEvent.button` for a winit button.
#[must_use]
pub fn dom_button(b: MouseButton) -> u16 {
    match b {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::Back => 3,
        MouseButton::Forward => 4,
        MouseButton::Other(n) => n,
    }
}

/// A wheel event in DOM pixels (positive y = scroll down), like Chrome.
#[must_use]
pub fn dom_wheel(d: MouseScrollDelta) -> (f64, f64) {
    match d {
        MouseScrollDelta::LineDelta(x, y) => (
            -f64::from(x) * PIXELS_PER_LINE,
            -f64::from(y) * PIXELS_PER_LINE,
        ),
        MouseScrollDelta::PixelDelta(p) => (-p.x, -p.y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_codes() {
        assert_eq!(key_code("KeyW"), 87);
        assert_eq!(key_code("Digit1"), 49);
        assert_eq!(key_code("Numpad5"), 101);
        assert_eq!(key_code("F1"), 112);
        assert_eq!(key_code("F12"), 123);
        assert_eq!(key_code("Space"), 32);
        assert_eq!(key_code("ShiftLeft"), 16);
        assert_eq!(key_code("Fn"), 0);
        assert_eq!(dom_code(KeyCode::KeyW), "KeyW");
        assert_eq!(dom_code(KeyCode::ShiftLeft), "ShiftLeft");
        assert_eq!(dom_code(KeyCode::SuperLeft), "MetaLeft");
        assert_eq!(dom_code(KeyCode::ArrowUp), "ArrowUp");
        let k = key_from_code("KeyW", true);
        assert_eq!((k.key.as_str(), k.key_code, k.location), ("w", 87, 0));
        let k = key_from_code("ShiftLeft", false);
        assert_eq!((k.key.as_str(), k.key_code, k.location), ("Shift", 16, 1));
        assert_eq!(key_from_code("ArrowLeft", true).location, 0);
        assert_eq!(key_from_code("Space", true).key, " ");
    }

    #[test]
    fn wheel_sign() {
        assert_eq!(
            dom_wheel(MouseScrollDelta::LineDelta(0.0, 1.0)),
            (-0.0, -100.0)
        );
    }
}
