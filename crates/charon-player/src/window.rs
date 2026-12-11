//! The game window: winit owns the process main thread, the engine runs on its own thread and
//! renders into the window through wgpu (see `docs/host/rendering.md`, "Rendering").

use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context as _;
use charon_host::input::{self, Event, Modifiers};
use charon_host::text_input::ImeCommand;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{DeviceEvent, DeviceId, ElementState, Ime, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Fullscreen, Icon, Window, WindowAttributes, WindowId};

use charon_host::{EngineResult, Session, SessionHandle};

/// Freedesktop / Wayland application ID, matching `com.kogical.charon.player.desktop`
/// (installed with `NoDisplay=true` alongside `com.kogical.charon.desktop` so Wayland resolves
/// the Charon icon while keeping the game window separate from the manager in the taskbar).
const APP_ID: &str = "com.kogical.charon.player";
/// Shared hicolor icon name installed by `just icons-install`.
const ICON_ID: &str = "com.kogical.charon";

/// Events for the winit thread from engine threads.
#[derive(Debug)]
enum UserEvent {
    /// The engine stopped.
    EngineStopped,
    /// The engine requested (`true`) or released pointer lock.
    PointerLock(bool),
    /// The engine updated text-input IME state.
    Ime(ImeCommand),
    /// The engine toggled fullscreen from Settings.
    ToggleFullscreen,
}

struct App {
    session: Session,
    io: tokio::runtime::Handle,
    proxy: EventLoopProxy<UserEvent>,
    window: Option<Arc<Window>>,
    engine: Option<SessionHandle>,
    error: Option<anyhow::Error>,
    /// Physical window size from `--window-size` (default: 1280×720 logical).
    size: Option<(u32, u32)>,
}

impl App {
    fn rt(&self) -> &'static charon_host::Runtime {
        self.session.runtime()
    }

    fn start(&mut self, el: &ActiveEventLoop) -> anyhow::Result<()> {
        let attrs = Window::default_attributes().with_title("Charon");
        let attrs = match self.size {
            Some((w, h)) => attrs
                .with_inner_size(PhysicalSize::new(w, h))
                .with_resizable(false),
            None => attrs.with_inner_size(LogicalSize::new(1280.0, 720.0)),
        };
        let mut attrs = with_platform_attributes(attrs);
        if let Some(icon) = load_window_icon() {
            attrs = attrs.with_window_icon(Some(icon));
        }
        let window = Arc::new(el.create_window(attrs).context("creating window")?);
        window.set_cursor_visible(false);
        log_backend(el);
        pace_animation_frames(el, &window, self.rt().config.present_mode);
        let size = window.inner_size();
        charon_host::platform::set_canvas_size(size.width, size.height);
        let gpu = charon_host::gpu::Gpu::for_window(
            Arc::clone(&window),
            el.owned_display_handle(),
            &self.io,
        )?;
        self.rt().gpu.install(gpu);
        self.window = Some(window);
        let proxy = self.proxy.clone();
        self.rt().input.set_pointer_lock_hook(move |on| {
            let _ = proxy.send_event(UserEvent::PointerLock(on));
        });
        let proxy = self.proxy.clone();
        self.rt().input.set_fullscreen_hook(move || {
            let _ = proxy.send_event(UserEvent::ToggleFullscreen);
        });
        let proxy = self.proxy.clone();
        self.rt().text_input.set_ime_hook(move |cmd| {
            let _ = proxy.send_event(UserEvent::Ime(cmd));
        });
        let proxy = self.proxy.clone();
        self.engine = Some(self.session.start(move |_| {
            let _ = proxy.send_event(UserEvent::EngineStopped);
        })?);
        Ok(())
    }

    /// Grab and hide the cursor while the engine holds pointer lock (and the window has focus).
    fn apply_pointer_lock(&self, on: bool) {
        let Some(w) = &self.window else {
            return;
        };
        if on {
            if w.set_cursor_grab(CursorGrabMode::Locked).is_err()
                && let Err(e) = w.set_cursor_grab(CursorGrabMode::Confined)
            {
                tracing::warn!("pointer lock: cannot grab the cursor: {e}");
            }
        } else {
            let _ = w.set_cursor_grab(CursorGrabMode::None);
        }
    }

    /// Toggle borderless fullscreen and notify the engine (`fullscreenchange`).
    fn toggle_fullscreen(&self) {
        let Some(w) = &self.window else {
            return;
        };
        let entering = w.fullscreen().is_none();
        w.set_fullscreen(entering.then_some(Fullscreen::Borderless(None)));
        tracing::info!(
            "fullscreen: {}",
            if entering { "enabled" } else { "disabled" }
        );
        input::notify_fullscreen(self.rt(), entering);
    }

    fn input(&self, ev: Event) {
        input::send(self.rt(), ev);
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() || self.error.is_some() {
            return;
        }
        if let Err(e) = self.start(el) {
            self.error = Some(e);
            el.exit();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                tracing::info!("window closed");
                if let Some(w) = &self.window {
                    w.set_visible(false);
                }
                el.exit();
            }
            WindowEvent::Resized(size) => {
                charon_host::platform::set_canvas_size(size.width, size.height);
            }
            // The canvas is the window's physical size at device pixel ratio 1, so physical
            // positions are canvas pixels.
            WindowEvent::CursorMoved { position, .. } => self.input(Event::CursorMoved {
                x: position.x,
                y: position.y,
            }),
            WindowEvent::CursorEntered { .. } => self.input(Event::CursorInside(true)),
            WindowEvent::CursorLeft { .. } => self.input(Event::CursorInside(false)),
            WindowEvent::MouseInput { state, button, .. } => self.input(Event::Button {
                pressed: state == ElementState::Pressed,
                button: input::dom_button(button),
            }),
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = input::dom_wheel(delta);
                self.input(Event::Wheel { dx, dy });
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.physical_key == PhysicalKey::Code(KeyCode::F11) {
                    if event.state == ElementState::Pressed && !event.repeat {
                        self.toggle_fullscreen();
                    }
                    return;
                }
                self.input(Event::Key(input::dom_key(&event)));
            }
            WindowEvent::Ime(ime) => match ime {
                Ime::Commit(text) => self.input(Event::ImeCommit(text)),
                Ime::Preedit(text, cursor) => self.input(Event::ImePreedit(text, cursor)),
                Ime::Disabled => self.input(Event::ImePreedit(String::new(), None)),
                Ime::Enabled => {}
            },
            WindowEvent::ModifiersChanged(m) => {
                let s = m.state();
                self.input(Event::Modifiers(Modifiers {
                    ctrl: s.control_key(),
                    shift: s.shift_key(),
                    alt: s.alt_key(),
                    meta: s.super_key(),
                }));
            }
            WindowEvent::Focused(on) => {
                // Like the browser, give the cursor back while unfocused.
                if self.rt().input.pointer_locked() {
                    self.apply_pointer_lock(on);
                }
                self.input(Event::Focus(on));
            }
            _ => {}
        }
    }

    fn device_event(&mut self, _el: &ActiveEventLoop, _id: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event
            && self.rt().input.pointer_locked()
        {
            self.input(Event::RawMotion { dx, dy });
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::EngineStopped => {
                if let Some(w) = &self.window {
                    w.set_visible(false);
                }
                el.exit();
            }
            UserEvent::PointerLock(on) => self.apply_pointer_lock(on),
            UserEvent::ToggleFullscreen => self.toggle_fullscreen(),
            UserEvent::Ime(cmd) => {
                if let Some(w) = &self.window {
                    match cmd {
                        ImeCommand::Allowed(on) => w.set_ime_allowed(on),
                        ImeCommand::CursorArea { x, y, w: rw, h } => w.set_ime_cursor_area(
                            PhysicalPosition::new(f64::from(x), f64::from(y)),
                            PhysicalSize::new(f64::from(rw.max(1.0)), f64::from(h.max(1.0))),
                        ),
                    }
                }
            }
        }
    }
}

/// Attach Linux desktop identity (`xdg_toplevel.app_id` on Wayland, `WM_CLASS` on X11).
///
/// On Wayland, `winit` 0.30 ignores `with_window_icon`; compositors resolve the window icon by
/// matching `app_id` against `<app_id>.desktop` in `$XDG_DATA_HOME/applications` (see `just icons-install`).
#[cfg(target_os = "linux")]
fn with_platform_attributes(attrs: WindowAttributes) -> WindowAttributes {
    use winit::platform::wayland::WindowAttributesExtWayland;
    use winit::platform::x11::WindowAttributesExtX11;

    let attrs = WindowAttributesExtWayland::with_name(attrs, APP_ID, APP_ID);
    WindowAttributesExtX11::with_name(attrs, APP_ID, APP_ID)
}

#[cfg(not(target_os = "linux"))]
fn with_platform_attributes(attrs: WindowAttributes) -> WindowAttributes {
    attrs
}

/// Best-effort runtime window icon for backends that support `with_window_icon` (X11, Windows,
/// macOS). Wayland compositors ignore this and use the `.desktop` entry matched by [`APP_ID`].
fn load_window_icon() -> Option<Icon> {
    let rel = format!("icons/hicolor/256x256/apps/{ICON_ID}.png");
    let mut candidates = Vec::new();
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(xdg).join(&rel));
    } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(home).join(".local/share").join(&rel));
    }
    candidates.push(PathBuf::from(".cache").join(&rel));

    for path in candidates {
        if let Some(icon) = decode_png_icon(&path) {
            return Some(icon);
        }
    }
    None
}

fn decode_png_icon(path: &std::path::Path) -> Option<Icon> {
    let file = File::open(path).ok()?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => bytes
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        _ => return None,
    };
    Icon::from_rgba(rgba, info.width, info.height).ok()
}

/// Linux targets Wayland; X11 is best-effort (see `docs/dev/setup.md`).
#[cfg(target_os = "linux")]
fn log_backend(el: &ActiveEventLoop) {
    use winit::platform::wayland::ActiveEventLoopExtWayland as _;
    if el.is_wayland() {
        tracing::info!("window backend: Wayland");
    } else {
        tracing::warn!("window backend: X11 (best-effort; Wayland is the supported backend)");
    }
}

#[cfg(not(target_os = "linux"))]
fn log_backend(_el: &ActiveEventLoop) {}

/// Open the window, start the engine and run the event loop until the window closes or the
/// engine stops. Returns the engine's result (`Ok` if the window was closed first).
/// Fire `requestAnimationFrame` once per refresh of the window's monitor, or as often as the
/// engine asks (1 ms floor) when presentation is uncapped.
/// Wayland only knows the window's monitor once the surface is mapped, so fall back to the
/// primary monitor, then the fastest connected one.
fn pace_animation_frames(
    el: &ActiveEventLoop,
    window: &Window,
    mode: charon_host::gpu::PresentMode,
) {
    let mhz = window
        .current_monitor()
        .and_then(|m| m.refresh_rate_millihertz())
        .or_else(|| {
            el.primary_monitor()
                .and_then(|m| m.refresh_rate_millihertz())
        })
        .or_else(|| {
            el.available_monitors()
                .filter_map(|m| m.refresh_rate_millihertz())
                .max()
        });
    let interval = if mode.uncapped() {
        std::time::Duration::ZERO
    } else {
        std::time::Duration::from_secs_f64(1000.0 / f64::from(mhz.unwrap_or(60_000)))
    };
    tracing::info!(
        "[Window] monitor refresh {} Hz; requestAnimationFrame every {:.2} ms",
        mhz.map_or_else(
            || "unknown".into(),
            |m| format!("{:.1}", f64::from(m) / 1000.0)
        ),
        interval.as_secs_f64() * 1000.0
    );
    charon_host::timeline::mark(
        "display",
        serde_json::json!({
            "refresh_mhz": mhz,
            "raf_interval_us": interval.as_micros(),
        }),
    );
    charon_host::platform::set_raf_interval(interval);
}

pub(crate) fn run(
    session: Session,
    io: &tokio::runtime::Handle,
    size: Option<(u32, u32)>,
) -> anyhow::Result<EngineResult> {
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .context("creating event loop")?;
    let mut app = App {
        session,
        io: io.clone(),
        proxy: event_loop.create_proxy(),
        window: None,
        engine: None,
        error: None,
        size,
    };
    event_loop.run_app(&mut app)?;
    // The surface (owned by the runtime) must not outlive its window, and the GPU driver must
    // not be torn down under the poll thread: stop audio/GPU work and keep the window until exit.
    if let Some(h) = &app.engine {
        h.stop();
    } else {
        app.rt().audio.close();
        app.rt().gpu.shutdown();
    }
    std::mem::forget(app.window.take());
    if let Some(e) = app.error {
        return Err(e);
    }
    match app.engine {
        Some(h) if h.is_finished() => h
            .join()
            .map_err(|_| anyhow::anyhow!("engine main thread panicked")),
        _ => Ok(Ok(())),
    }
}
