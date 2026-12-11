//! Hidden text-input overlay (`#input-textarea` / `#input-input`): the `*_text_input`,
//! `sync_text_and_pos`, `copy_pending_text` and `update_text_box_rect` imports, and their
//! `html_text_input_*` replacements (0.750+, behind `FFlagWASMWebKeyboardRefactor`).
//!
//! The engine renders text boxes itself and only delegates editing state and IME to a hidden
//! browser `<input>` / `<textarea>`. When the text changes we store the UTF-8 bytes in
//! `pending_bytes` and call the `on_virtual_text_changed(len, sel_start, sel_end)` wasm export;
//! the engine immediately reads those bytes back through `copy_pending_text(dst)`. Pressing Enter
//! on a single-line input calls `on_return_pressed()`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use wasmtime::Val;

use crate::backend::{HostStore, get_export_dyn};

use crate::imp;
use crate::imports::Reg;
use crate::input::{Key, Modifiers};
use crate::runtime::{Runtime, handle_call};

/// Commands from the engine to the window's IME.
#[derive(Debug, Clone, Copy)]
pub enum ImeCommand {
    /// Enable or disable IME (`focus_text_input` / `blur_text_input` / `reset_current_text_input`).
    Allowed(bool),
    /// Text box rectangle in canvas pixels (`update_text_box_rect`).
    CursorArea { x: f32, y: f32, w: f32, h: f32 },
}

/// A font downloaded from the engine's CDN via `setup_font`, ready to register with Parley.
#[derive(Debug, Clone)]
pub(crate) struct LoadedFont {
    pub family: String,
    pub weight: f32,
    pub italic: bool,
    pub data: Arc<Vec<u8>>,
}

/// Snapshot of the active text-box overlay for Vello + Parley compositing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OverlaySnapshot {
    pub value: String,
    pub sel_start: usize,
    pub sel_end: usize,
    pub rect: [f32; 4],
    pub color: [f32; 4],
    pub font_family: Option<String>,
    pub font_weight: f32,
    pub font_italic: bool,
    pub font_size: f32,
    pub line_height: Option<f32>,
    pub multiline: bool,
    pub h_align: String,
    pub v_align: String,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug)]
struct State {
    /// Whether a text input is currently selected (`d.currentInput != null`).
    active: bool,
    /// Whether the active input is focused.
    focused: bool,
    /// Whether the active input is multiline (`d.currentInputMultiline`).
    multiline: bool,
    /// Whether the engine hid its own text and expects the overlay (`set_text_box_overlay`).
    overlay: bool,
    /// Whether edits are refused (`html_text_input_set_read_only`); selection still moves.
    read_only: bool,
    /// Line height in pixels (`html_text_input_set_line_height`); `None` uses 1.2 × font size.
    line_height: Option<f32>,
    /// Text box rect in canvas pixels (`[x, y, w, h]`).
    rect: [f32; 4],
    /// Text color RGBA (`0.0..=1.0`).
    color: [f32; 4],
    /// Font family requested by `setup_font` (`rbx-<name>`).
    font_family: Option<String>,
    /// Font weight requested by `setup_font` (CSS 100..=900, default 400).
    font_weight: f32,
    /// Italic flag requested by `setup_font`.
    font_italic: bool,
    /// Font size in pixels (`setup_font`).
    font_size: f32,
    h_align: String,
    v_align: String,
    /// Current UTF-8 value (`d.currentInput.value`).
    value: String,
    /// Selection start as a UTF-8 byte offset into `value`.
    sel_start: usize,
    /// Selection end as a UTF-8 byte offset into `value` (`>= sel_start`).
    sel_end: usize,
    /// Active IME preedit byte range inside `value`, if any.
    preedit: Option<(usize, usize)>,
    /// UTF-8 bytes awaiting `copy_pending_text` (`d.pendingBytes`).
    pending_bytes: Vec<u8>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            active: false,
            focused: false,
            multiline: false,
            overlay: false,
            read_only: false,
            line_height: None,
            rect: [0.0; 4],
            color: [1.0, 1.0, 1.0, 1.0],
            font_family: None,
            font_weight: 400.0,
            font_italic: false,
            font_size: 16.0,
            h_align: "left".to_owned(),
            v_align: "center".to_owned(),
            value: String::new(),
            sel_start: 0,
            sel_end: 0,
            preedit: None,
            pending_bytes: Vec::new(),
        }
    }
}

type ImeHook = Box<dyn Fn(ImeCommand) + Send + Sync>;

/// Text-input state shared by the window and the engine.
#[derive(Default)]
pub struct TextInput {
    state: Mutex<State>,
    ime_hook: Mutex<Option<ImeHook>>,
    /// Keys (`family\0path`) whose font fetch has already been kicked off.
    font_requests: Mutex<HashSet<String>>,
    /// Fonts downloaded by `setup_font` awaiting registration into the overlay's `FontContext`.
    pending_fonts: Mutex<Vec<LoadedFont>>,
}

impl std::fmt::Debug for TextInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextInput").finish_non_exhaustive()
    }
}

impl TextInput {
    /// Register a hook to drive the window's IME (`set_ime_allowed`, `set_ime_cursor_area`).
    pub fn set_ime_hook(&self, hook: impl Fn(ImeCommand) + Send + Sync + 'static) {
        *Runtime::lock(&self.ime_hook) = Some(Box::new(hook));
    }

    /// Whether a text input is currently focused.
    pub fn is_focused(&self) -> bool {
        let s = Runtime::lock(&self.state);
        s.active && s.focused
    }

    /// Whether the currently focused text input accepts newlines on Enter.
    pub fn is_multiline(&self) -> bool {
        let s = Runtime::lock(&self.state);
        s.active && s.multiline
    }

    /// Snapshot of the focused overlay for rendering on top of the frame, if active.
    pub(crate) fn overlay_snapshot(&self) -> Option<OverlaySnapshot> {
        let s = Runtime::lock(&self.state);
        if !(s.active && s.focused && s.overlay && s.rect[2] > 1.0 && s.rect[3] > 1.0) {
            return None;
        }
        Some(OverlaySnapshot {
            value: s.value.clone(),
            sel_start: s.sel_start,
            sel_end: s.sel_end,
            rect: s.rect,
            color: s.color,
            font_family: s.font_family.clone(),
            font_weight: s.font_weight,
            font_italic: s.font_italic,
            font_size: s.font_size,
            line_height: s.line_height,
            multiline: s.multiline,
            h_align: s.h_align.clone(),
            v_align: s.v_align.clone(),
        })
    }

    /// Take any newly downloaded `setup_font` faces to register in the overlay's `FontContext`.
    pub(crate) fn take_loaded_fonts(&self) -> Vec<LoadedFont> {
        let mut pending = Runtime::lock(&self.pending_fonts);
        if pending.is_empty() {
            return Vec::new();
        }
        std::mem::take(&mut *pending)
    }

    fn emit_ime(&self, cmd: ImeCommand) {
        if let Some(h) = Runtime::lock(&self.ime_hook).as_ref() {
            h(cmd);
        }
    }

    /// Notify the engine that Return/Enter was pressed on a single-line input.
    pub(crate) fn on_return(store: &mut HostStore) -> wasmtime::Result<()> {
        call_export(store, "on_return_pressed", &[])
    }

    /// Apply a `keydown` event to the focused text input buffer and notify the engine if it changed.
    pub(crate) fn handle_key(
        &self,
        store: &mut HostStore,
        k: &Key,
        mods: Modifiers,
    ) -> wasmtime::Result<()> {
        let update = {
            let mut s = Runtime::lock(&self.state);
            if !s.active || !s.focused {
                return Ok(());
            }
            let before = s.read_only.then(|| s.value.clone());
            if !apply_key(&mut s, k, mods) {
                return Ok(());
            }
            if let Some(before) = before
                && before != s.value
            {
                // Read-only: keep caret moves and selection, undo the edit.
                let len = before.len();
                s.value = before;
                s.sel_start = s.sel_start.min(len);
                s.sel_end = s.sel_end.min(len);
                return Ok(());
            }
            snapshot_pending(&mut s)
        };
        notify_changed(store, update)
    }

    /// Apply an IME commit string to the focused text input buffer.
    pub(crate) fn handle_ime_commit(
        &self,
        store: &mut HostStore,
        text: &str,
    ) -> wasmtime::Result<()> {
        let update = {
            let mut s = Runtime::lock(&self.state);
            if !s.active || !s.focused || s.read_only {
                return Ok(());
            }
            clear_preedit(&mut s);
            if text.is_empty() {
                return Ok(());
            }
            insert_text(&mut s, text);
            snapshot_pending(&mut s)
        };
        notify_changed(store, update)
    }

    /// Apply an IME preedit update to the focused text input buffer.
    pub(crate) fn handle_ime_preedit(
        &self,
        store: &mut HostStore,
        text: &str,
        cursor: Option<(usize, usize)>,
    ) -> wasmtime::Result<()> {
        let update = {
            let mut s = Runtime::lock(&self.state);
            if !s.active || !s.focused || s.read_only {
                return Ok(());
            }
            let had_preedit = s.preedit.is_some();
            clear_preedit(&mut s);
            if text.is_empty() {
                if !had_preedit {
                    return Ok(());
                }
            } else {
                let start = s.sel_start;
                insert_text(&mut s, text);
                let end = start + text.len();
                s.preedit = Some((start, end));
                if let Some((cs, ce)) = cursor {
                    let cs = snap_boundary(text, cs);
                    let ce = snap_boundary(text, ce).max(cs);
                    s.sel_start = start + cs;
                    s.sel_end = start + ce;
                }
            }
            snapshot_pending(&mut s)
        };
        notify_changed(store, update)
    }
}

fn snapshot_pending(s: &mut State) -> (i32, i32, i32) {
    s.pending_bytes.clear();
    s.pending_bytes.extend_from_slice(s.value.as_bytes());
    (
        s.pending_bytes.len() as i32,
        s.sel_start as i32,
        s.sel_end as i32,
    )
}

fn notify_changed(
    store: &mut HostStore,
    (len, start, end): (i32, i32, i32),
) -> wasmtime::Result<()> {
    call_export(
        store,
        "on_virtual_text_changed",
        &[Val::I32(len), Val::I32(start), Val::I32(end)],
    )
}

fn call_export(store: &mut HostStore, name: &str, args: &[Val]) -> wasmtime::Result<()> {
    let rt = store.data().rt;
    let Some(f) = get_export_dyn(store, name)? else {
        tracing::warn!("text input export {name} not found");
        return Ok(());
    };
    let mut out: Vec<Val> = vec![Val::I32(0); f.result_count(&store.as_cx())];
    let r = f.call_vals(store, args, &mut out);
    if let Err(e) = handle_call(store, name, r) {
        if rt.exiting.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(e);
        }
        tracing::error!("{name} failed: {e:?}");
    }
    Ok(())
}

fn clear_preedit(s: &mut State) {
    if let Some((ps, pe)) = s.preedit.take()
        && ps <= pe
        && pe <= s.value.len()
        && s.value.is_char_boundary(ps)
        && s.value.is_char_boundary(pe)
    {
        s.value.replace_range(ps..pe, "");
        s.sel_start = ps;
        s.sel_end = ps;
    }
}

fn insert_text(s: &mut State, text: &str) {
    let start = s.sel_start.min(s.value.len());
    let end = s.sel_end.clamp(start, s.value.len());
    s.value.replace_range(start..end, text);
    let caret = start + text.len();
    s.sel_start = caret;
    s.sel_end = caret;
}

fn snap_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let i = snap_boundary(s, idx);
    s[..i].char_indices().next_back().map_or(0, |(p, _)| p)
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let i = snap_boundary(s, idx);
    s[i..].chars().next().map_or(s.len(), |c| i + c.len_utf8())
}

fn prev_word_boundary(s: &str, idx: usize) -> usize {
    let i = snap_boundary(s, idx);
    let prefix = &s[..i];
    let trimmed = prefix.trim_end_matches(char::is_whitespace);
    trimmed
        .rfind(char::is_whitespace)
        .map_or(0, |p| next_char_boundary(trimmed, p))
}

fn next_word_boundary(s: &str, idx: usize) -> usize {
    let i = snap_boundary(s, idx);
    let rest = &s[i..];
    let after_ws = rest.trim_start_matches(char::is_whitespace);
    let ws_len = rest.len() - after_ws.len();
    let word_len = after_ws.find(char::is_whitespace).unwrap_or(after_ws.len());
    i + ws_len + word_len
}

/// Apply one keydown to `s`. Returns `true` if `value` or selection changed.
fn apply_key(s: &mut State, k: &Key, mods: Modifiers) -> bool {
    if !k.pressed {
        return false;
    }
    clear_preedit(s);

    // Ctrl+A / Cmd+A: select all.
    if (mods.ctrl || mods.meta) && !mods.alt && k.key.eq_ignore_ascii_case("a") {
        let changed = s.sel_start != 0 || s.sel_end != s.value.len();
        s.sel_start = 0;
        s.sel_end = s.value.len();
        return changed;
    }

    match k.key.as_str() {
        "Backspace" => {
            if s.sel_start != s.sel_end {
                s.value.replace_range(s.sel_start..s.sel_end, "");
                s.sel_end = s.sel_start;
                return true;
            }
            if s.sel_start == 0 {
                return false;
            }
            let from = if mods.ctrl {
                prev_word_boundary(&s.value, s.sel_start)
            } else {
                prev_char_boundary(&s.value, s.sel_start)
            };
            s.value.replace_range(from..s.sel_start, "");
            s.sel_start = from;
            s.sel_end = from;
            true
        }
        "Delete" => {
            if s.sel_start != s.sel_end {
                s.value.replace_range(s.sel_start..s.sel_end, "");
                s.sel_end = s.sel_start;
                return true;
            }
            if s.sel_start >= s.value.len() {
                return false;
            }
            let to = if mods.ctrl {
                next_word_boundary(&s.value, s.sel_start)
            } else {
                next_char_boundary(&s.value, s.sel_start)
            };
            s.value.replace_range(s.sel_start..to, "");
            true
        }
        "ArrowLeft" => {
            let old = (s.sel_start, s.sel_end);
            if mods.shift {
                s.sel_start = if mods.ctrl {
                    prev_word_boundary(&s.value, s.sel_start)
                } else {
                    prev_char_boundary(&s.value, s.sel_start)
                };
            } else if s.sel_start != s.sel_end {
                s.sel_end = s.sel_start;
            } else {
                let p = if mods.ctrl {
                    prev_word_boundary(&s.value, s.sel_start)
                } else {
                    prev_char_boundary(&s.value, s.sel_start)
                };
                s.sel_start = p;
                s.sel_end = p;
            }
            old != (s.sel_start, s.sel_end)
        }
        "ArrowRight" => {
            let old = (s.sel_start, s.sel_end);
            if mods.shift {
                s.sel_end = if mods.ctrl {
                    next_word_boundary(&s.value, s.sel_end)
                } else {
                    next_char_boundary(&s.value, s.sel_end)
                };
            } else if s.sel_start != s.sel_end {
                s.sel_start = s.sel_end;
            } else {
                let p = if mods.ctrl {
                    next_word_boundary(&s.value, s.sel_end)
                } else {
                    next_char_boundary(&s.value, s.sel_end)
                };
                s.sel_start = p;
                s.sel_end = p;
            }
            old != (s.sel_start, s.sel_end)
        }
        "Home" => {
            let old = (s.sel_start, s.sel_end);
            s.sel_start = 0;
            if !mods.shift {
                s.sel_end = 0;
            }
            old != (s.sel_start, s.sel_end)
        }
        "End" => {
            let old = (s.sel_start, s.sel_end);
            s.sel_end = s.value.len();
            if !mods.shift {
                s.sel_start = s.value.len();
            }
            old != (s.sel_start, s.sel_end)
        }
        "Enter" if s.multiline => {
            insert_text(s, "\n");
            true
        }
        _ => {
            if mods.ctrl || mods.alt || mods.meta {
                return false;
            }
            let Some(text) = k.text.as_deref() else {
                return false;
            };
            // Filter out ASCII control characters (Enter, Backspace, Tab, Escape, Delete).
            if text.is_empty() || text.chars().all(char::is_control) {
                return false;
            }
            let filtered: String = text.chars().filter(|c| !c.is_control()).collect();
            if filtered.is_empty() {
                return false;
            }
            insert_text(s, &filtered);
            true
        }
    }
}

fn font_url_and_cache(rt: &Runtime, path: &str) -> Option<(String, Option<PathBuf>)> {
    if path.is_empty() {
        return None;
    }
    let url = if path.starts_with("http://") || path.starts_with("https://") {
        path.to_owned()
    } else if path.starts_with('/') {
        format!("{}{path}", rt.config.engine_base_url)
    } else {
        format!("{}/{path}", rt.config.engine_base_url)
    };
    let rel = url
        .strip_prefix(&rt.config.engine_base_url)
        .and_then(|s| s.strip_prefix('/'))
        .filter(|s| !s.is_empty() && !s.contains("..") && !s.contains('?'));
    let cache = rel.map(|r| rt.config.asset_dir.join(r));
    Some((url, cache))
}

/// `choose_current_text_input` / `html_text_input_show`: select an input element.
fn show(rt: &'static Runtime, multiline: bool) {
    let mut s = Runtime::lock(&rt.text_input.state);
    s.active = true;
    s.multiline = multiline;
    s.read_only = false;
}

fn focus(rt: &'static Runtime) {
    let active = {
        let mut s = Runtime::lock(&rt.text_input.state);
        if s.active {
            s.focused = true;
        }
        s.active
    };
    tracing::debug!("text_input: focus (active={active})");
    if active {
        rt.text_input.emit_ime(ImeCommand::Allowed(true));
    }
}

fn blur(rt: &'static Runtime) {
    let active = {
        let mut s = Runtime::lock(&rt.text_input.state);
        let was = s.active;
        if was {
            s.focused = false;
            s.preedit = None;
        }
        was
    };
    tracing::debug!("text_input: blur (active={active})");
    if active {
        rt.text_input.emit_ime(ImeCommand::Allowed(false));
    }
}

/// `reset_current_text_input` / `html_text_input_hide`.
fn hide(rt: &'static Runtime) {
    tracing::debug!("text_input: hide");
    {
        let mut s = Runtime::lock(&rt.text_input.state);
        s.active = false;
        s.focused = false;
        s.multiline = false;
        s.overlay = false;
        s.read_only = false;
        s.preedit = None;
    }
    rt.text_input.emit_ime(ImeCommand::Allowed(false));
}

fn set_rect(rt: &'static Runtime, rect: [f32; 4]) {
    let active = {
        let mut s = Runtime::lock(&rt.text_input.state);
        s.rect = rect;
        s.active
    };
    if active {
        let [x, y, w, h] = rect;
        rt.text_input
            .emit_ime(ImeCommand::CursorArea { x, y, w, h });
    }
}

/// `setup_font` / `html_text_input_set_font`: style the input and fetch the font once.
fn setup_font(
    rt: &'static Runtime,
    name: u32,
    path: u32,
    weight: i32,
    size: f32,
    italic: i32,
) -> wasmtime::Result<()> {
    let name = rt.mem.cstr(name)?;
    let path = rt.mem.cstr(path)?;
    let css_weight = if weight > 0 { weight as f32 } else { 400.0 };
    let is_italic = italic != 0;
    let family = (!name.is_empty()).then(|| format!("rbx-{name}"));
    {
        let mut s = Runtime::lock(&rt.text_input.state);
        if size.is_finite() && size > 0.0 {
            s.font_size = size;
        }
        s.font_family.clone_from(&family);
        s.font_weight = css_weight;
        s.font_italic = is_italic;
    }
    if let Some(family) = family
        && let Some((url, cache_path)) = font_url_and_cache(rt, &path)
    {
        let key = format!("{family}\0{path}");
        let is_new = Runtime::lock(&rt.text_input.font_requests).insert(key);
        if is_new {
            tracing::debug!(
                "text_input: setup_font family={family:?} weight={css_weight} italic={is_italic} size={size} url={url}"
            );
            rt.net.handle().clone().spawn(async move {
                match rt.net.get_cached(&url, cache_path).await {
                    Ok(bytes) if !bytes.is_empty() => {
                        tracing::debug!(
                            "text_input: loaded font {family:?} ({} bytes)",
                            bytes.len()
                        );
                        Runtime::lock(&rt.text_input.pending_fonts).push(LoadedFont {
                            family,
                            weight: css_weight,
                            italic: is_italic,
                            data: Arc::new(bytes),
                        });
                    }
                    Ok(_) => {
                        tracing::debug!("text_input: empty font response for {family:?}");
                    }
                    Err(e) => {
                        tracing::warn!(
                            "text_input: failed to fetch font {family:?} from {url}: {e:#}"
                        );
                    }
                }
            });
        }
    }
    Ok(())
}

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    register_legacy(r)?;
    register_html(r)
}

/// The original API, used while `FFlagWASMWebKeyboardRefactor` is off.
fn register_legacy(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    imp!(
        r,
        "choose_current_text_input",
        |c, kind: u32, multiline: i32, _show_suggestions: i32| {
            let rt = c.data().rt;
            let kind = rt.mem.cstr(kind)?;
            tracing::debug!("text_input: choose kind={kind:?} multiline={multiline}");
            show(rt, multiline != 0);
            Ok(())
        }
    );
    imp!(r, "focus_text_input", |c| {
        focus(c.data().rt);
        Ok(())
    });
    imp!(r, "blur_text_input", |c| {
        blur(c.data().rt);
        Ok(())
    });
    imp!(r, "reset_current_text_input", |c| {
        hide(c.data().rt);
        Ok(())
    });
    imp!(
        r,
        "sync_text_and_pos",
        |c, text: u32, sel_start: i32, sel_end: i32| {
            let rt = c.data().rt;
            let text = rt.mem.cstr(text)?;
            let mut s = Runtime::lock(&rt.text_input.state);
            if !s.active {
                tracing::debug!("text_input: sync_text_and_pos with no active input");
                return Ok(());
            }
            let start = snap_boundary(&text, sel_start.max(0) as usize);
            let end = snap_boundary(&text, sel_end.max(0) as usize).max(start);
            // The engine echoes `sync_text_and_pos(text, 0, 0)` after edits when cursor sync is
            // off; keep our caret position if the text matches.
            let keep_sel = text == s.value
                && !text.is_empty()
                && sel_start == 0
                && sel_end == 0
                && s.sel_end > 0;
            tracing::debug!(
                "text_input: sync text={text:?} raw_sel={sel_start}..{sel_end} keep_sel={keep_sel}"
            );
            s.value = text;
            if !keep_sel {
                s.sel_start = start;
                s.sel_end = end;
            }
            s.preedit = None;
            Ok(())
        }
    );
    imp!(r, "copy_pending_text", |c, dst: u32| {
        let rt = c.data().rt;
        let bytes = Runtime::lock(&rt.text_input.state).pending_bytes.clone();
        if !bytes.is_empty() {
            rt.mem.write_bytes(dst, &bytes)?;
        }
        Ok(())
    });
    imp!(
        r,
        "update_text_box_rect",
        |c, x: f32, y: f32, w: f32, h: f32| {
            set_rect(c.data().rt, [x, y, w, h]);
            Ok(())
        }
    );
    imp!(r, "set_text_color", |c,
                               r_ch: f32,
                               g: f32,
                               b: f32,
                               a: f32| {
        Runtime::lock(&c.data().rt.text_input.state).color = [r_ch, g, b, a];
        Ok(())
    });
    imp!(r, "set_text_box_horiz_alignment", |c, p: u32| {
        let rt = c.data().rt;
        Runtime::lock(&rt.text_input.state).h_align = rt.mem.cstr(p)?;
        Ok(())
    });
    imp!(r, "set_text_box_vert_alignment", |c, p: u32| {
        let rt = c.data().rt;
        Runtime::lock(&rt.text_input.state).v_align = rt.mem.cstr(p)?;
        Ok(())
    });
    imp!(r, "set_text_box_overlay", |c, v: i32| {
        tracing::debug!("text_input: set_text_box_overlay({v})");
        Runtime::lock(&c.data().rt.text_input.state).overlay = v != 0;
        Ok(())
    });
    imp!(r, "setup_font", |c,
                           name: u32,
                           path: u32,
                           weight: i32,
                           size: f32,
                           italic: i32,
                           _from_buf: i32| {
        setup_font(c.data().rt, name, path, weight, size, italic)
    });
    Ok(())
}

/// The `html_text_input_*` API (0.750+, `FFlagWASMWebKeyboardRefactor`). Same element model as
/// [`register_legacy`], with text and selection set separately, plus read-only and line height.
/// `shift_canvas` and clip insets only move/clip DOM elements, so they are accepted and ignored.
fn register_html(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    imp!(
        r,
        "html_text_input_show",
        |c, kind: u32, input_mode: u32, textarea: i32, multiline: i32, suggestions: i32| {
            let rt = c.data().rt;
            tracing::debug!(
                "text_input: show kind={:?} inputmode={:?} textarea={textarea} multiline={multiline} suggestions={suggestions}",
                rt.mem.cstr(kind)?,
                rt.mem.cstr(input_mode)?
            );
            show(rt, multiline != 0);
            Ok(())
        }
    );
    imp!(r, "html_text_input_hide", |c| {
        hide(c.data().rt);
        Ok(())
    });
    imp!(r, "html_text_input_focus", |c| {
        focus(c.data().rt);
        Ok(())
    });
    imp!(r, "html_text_input_blur", |c| {
        blur(c.data().rt);
        Ok(())
    });
    imp!(
        r,
        "html_text_input_copy_pending_text",
        |c, dst: u32, len: i32| {
            let rt = c.data().rt;
            let s = Runtime::lock(&rt.text_input.state);
            let n = s.pending_bytes.len().min(len.max(0) as usize);
            if n > 0 {
                rt.mem.write_bytes(dst, &s.pending_bytes[..n])?;
            }
            Ok(())
        }
    );
    imp!(r, "html_text_input_set_text", |c, ptr: u32, len: i32| {
        let rt = c.data().rt;
        let text = rt.mem.str_n(ptr, len.max(0) as usize)?;
        let mut s = Runtime::lock(&rt.text_input.state);
        if s.active {
            // Like assigning `input.value`: the caret moves to the end.
            s.sel_start = text.len();
            s.sel_end = text.len();
            s.value = text;
            s.preedit = None;
        }
        Ok(())
    });
    imp!(
        r,
        "html_text_input_set_selection",
        |c, anchor: i32, focus: i32| {
            let rt = c.data().rt;
            let mut s = Runtime::lock(&rt.text_input.state);
            if s.active {
                let a = snap_boundary(&s.value, anchor.max(0) as usize);
                let f = snap_boundary(&s.value, focus.max(0) as usize);
                s.sel_start = a.min(f);
                s.sel_end = a.max(f);
            }
            Ok(())
        }
    );
    imp!(r, "html_text_input_set_read_only", |c, v: i32| {
        Runtime::lock(&c.data().rt.text_input.state).read_only = v != 0;
        Ok(())
    });
    imp!(
        r,
        "html_text_input_set_rect",
        |c, x: f32, y: f32, w: f32, h: f32| {
            set_rect(c.data().rt, [x, y, w, h]);
            Ok(())
        }
    );
    imp!(
        r,
        "html_text_input_set_clip_insets",
        |_c, _t: f32, _r: f32, _b: f32, _l: f32| { Ok(()) }
    );
    imp!(r, "html_text_input_shift_canvas", |_c, _dy: f32| { Ok(()) });
    imp!(
        r,
        "html_text_input_set_text_color",
        |c, r_ch: f32, g: f32, b: f32, a: f32| {
            Runtime::lock(&c.data().rt.text_input.state).color = [r_ch, g, b, a];
            Ok(())
        }
    );
    imp!(r, "html_text_input_set_line_height", |c, px: f32| {
        Runtime::lock(&c.data().rt.text_input.state).line_height =
            (px.is_finite() && px > 0.0).then_some(px);
        Ok(())
    });
    imp!(r, "html_text_input_set_x_alignment", |c, p: u32| {
        let rt = c.data().rt;
        Runtime::lock(&rt.text_input.state).h_align = rt.mem.cstr(p)?;
        Ok(())
    });
    imp!(r, "html_text_input_set_y_alignment", |c, p: u32| {
        let rt = c.data().rt;
        Runtime::lock(&rt.text_input.state).v_align = rt.mem.cstr(p)?;
        Ok(())
    });
    imp!(r, "html_text_input_set_overlay", |c, v: i32| {
        tracing::debug!("text_input: html_text_input_set_overlay({v})");
        Runtime::lock(&c.data().rt.text_input.state).overlay = v != 0;
        Ok(())
    });
    imp!(
        r,
        "html_text_input_set_font",
        |c, name: u32, path: u32, weight: i32, size: f32, italic: i32, _from_buf: i32| {
            setup_font(c.data().rt, name, path, weight, size, italic)
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: &str, text: Option<&str>) -> Key {
        Key {
            pressed: true,
            key: k.to_owned(),
            code: String::new(),
            key_code: 0,
            location: 0,
            repeat: false,
            text: text.map(str::to_owned),
        }
    }

    #[test]
    fn editing_and_utf8_boundaries() {
        let mut s = State {
            active: true,
            focused: true,
            ..Default::default()
        };
        let none = Modifiers::default();
        assert!(apply_key(&mut s, &key("h", Some("h")), none));
        assert!(apply_key(&mut s, &key("é", Some("é")), none));
        assert!(apply_key(&mut s, &key("!", Some("!")), none));
        assert_eq!(s.value, "hé!");
        assert_eq!((s.sel_start, s.sel_end), (4, 4));

        assert!(apply_key(&mut s, &key("ArrowLeft", None), none));
        assert_eq!((s.sel_start, s.sel_end), (3, 3));
        assert!(apply_key(&mut s, &key("Backspace", None), none));
        assert_eq!(s.value, "h!");
        assert_eq!((s.sel_start, s.sel_end), (1, 1));

        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        assert!(apply_key(&mut s, &key("a", Some("a")), ctrl));
        assert_eq!((s.sel_start, s.sel_end), (0, 2));
        assert!(apply_key(&mut s, &key("x", Some("x")), none));
        assert_eq!(s.value, "x");
    }

    #[derive(Debug, Clone)]
    enum Act {
        Type(String),
        Key(&'static str, Modifiers),
    }

    fn act() -> impl proptest::strategy::Strategy<Value = Act> {
        use proptest::prelude::*;
        let mods = (any::<bool>(), any::<bool>()).prop_map(|(ctrl, shift)| Modifiers {
            ctrl,
            shift,
            ..Default::default()
        });
        prop_oneof![
            proptest::sample::select(vec!["a", "é", "日本", " ", "x y", "🦀", "\t", "a\u{7}b"])
                .prop_map(|t| Act::Type(t.to_owned())),
            (
                proptest::sample::select(vec![
                    "Backspace",
                    "Delete",
                    "ArrowLeft",
                    "ArrowRight",
                    "Home",
                    "End",
                    "Enter",
                    "a",
                ]),
                mods,
            )
                .prop_map(|(k, m)| Act::Key(k, m)),
        ]
    }

    /// A deliberately naive editor over chars, for the keys without word jumps.
    #[derive(Debug, Default)]
    struct Model {
        text: Vec<char>,
        start: usize,
        end: usize,
    }

    impl Model {
        fn replace_sel(&mut self, with: &str) {
            self.text.splice(self.start..self.end, with.chars());
            self.start += with.chars().count();
            self.end = self.start;
        }

        /// Applies `a`, or returns `false` if the model doesn't cover it (word jumps).
        fn apply(&mut self, a: &Act, multiline: bool) -> bool {
            let len = self.text.len();
            let sel = self.start != self.end;
            match a {
                Act::Type(t) => {
                    let t: String = t.chars().filter(|c| !c.is_control()).collect();
                    if !t.is_empty() {
                        self.replace_sel(&t);
                    }
                }
                Act::Key(_, m) if m.ctrl && *a_key(a) != *"a" => return false,
                Act::Key("a", m) if m.ctrl => (self.start, self.end) = (0, len),
                Act::Key("a", _) => self.replace_sel("a"),
                Act::Key("Backspace" | "Delete", _) if sel => self.replace_sel(""),
                Act::Key("Backspace", _) if self.start > 0 => {
                    self.start -= 1;
                    self.replace_sel("");
                }
                Act::Key("Delete", _) if self.start < len => {
                    self.end += 1;
                    self.replace_sel("");
                }
                Act::Key("ArrowLeft", m) if m.shift => self.start = self.start.saturating_sub(1),
                Act::Key("ArrowLeft", _) if sel => self.end = self.start,
                Act::Key("ArrowLeft", _) => {
                    self.start = self.start.saturating_sub(1);
                    self.end = self.start;
                }
                Act::Key("ArrowRight", m) if m.shift => self.end = (self.end + 1).min(len),
                Act::Key("ArrowRight", _) if sel => self.start = self.end,
                Act::Key("ArrowRight", _) => {
                    self.end = (self.end + 1).min(len);
                    self.start = self.end;
                }
                Act::Key("Home", m) => {
                    self.start = 0;
                    if !m.shift {
                        self.end = 0;
                    }
                }
                Act::Key("End", m) => {
                    self.end = len;
                    if !m.shift {
                        self.start = len;
                    }
                }
                Act::Key("Enter", _) if multiline => self.replace_sel("\n"),
                Act::Key(..) => {}
            }
            true
        }

        fn byte(&self, i: usize) -> usize {
            self.text[..i].iter().map(|c| c.len_utf8()).sum()
        }
    }

    fn a_key(a: &Act) -> &str {
        match a {
            Act::Key(k, _) => k,
            Act::Type(_) => "",
        }
    }

    proptest::proptest! {
        /// Random edits keep the selection ordered and on UTF-8 boundaries, report changes
        /// honestly, and (for keys the model covers) match a naive char-based editor.
        #[test]
        fn edits_match_a_naive_model(
            multiline: bool,
            acts in proptest::collection::vec(act(), 0..60),
        ) {
            let mut s = State { active: true, focused: true, multiline, ..Default::default() };
            let mut model = Model::default();
            let mut model_valid = true;
            for a in &acts {
                let before = (s.value.clone(), s.sel_start, s.sel_end);
                let (k, mods) = match a {
                    Act::Type(t) => (key(t, Some(t)), Modifiers::default()),
                    Act::Key(name, m) => {
                        let text = (*name == "a").then_some("a");
                        (key(name, text), *m)
                    }
                };
                let changed = apply_key(&mut s, &k, mods);

                proptest::prop_assert!(s.sel_start <= s.sel_end && s.sel_end <= s.value.len());
                proptest::prop_assert!(s.value.is_char_boundary(s.sel_start));
                proptest::prop_assert!(s.value.is_char_boundary(s.sel_end));
                proptest::prop_assert_eq!(
                    changed,
                    before != (s.value.clone(), s.sel_start, s.sel_end),
                    "{:?} misreported a change", a
                );

                model_valid = model_valid && model.apply(a, multiline);
                if model_valid {
                    let text: String = model.text.iter().collect();
                    proptest::prop_assert_eq!(&s.value, &text, "after {:?}", a);
                    proptest::prop_assert_eq!(
                        (s.sel_start, s.sel_end),
                        (model.byte(model.start), model.byte(model.end)),
                        "after {:?}", a
                    );
                }
            }
        }
    }
}
