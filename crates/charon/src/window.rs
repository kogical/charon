//! The game window: winit owns the process main thread, the engine runs on its own thread and
//! renders into the window through wgpu (see `docs/host.md`, "Rendering").

use std::sync::Arc;

use anyhow::Context as _;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};

use crate::EngineResult;

/// Sent by the engine thread when it stops.
#[derive(Debug)]
struct EngineStopped;

struct App {
    rt: Arc<charon_host::Runtime>,
    io: tokio::runtime::Handle,
    proxy: EventLoopProxy<EngineStopped>,
    window: Option<Arc<Window>>,
    engine: Option<std::thread::JoinHandle<EngineResult>>,
    error: Option<anyhow::Error>,
}

impl App {
    fn start(&mut self, el: &ActiveEventLoop) -> anyhow::Result<()> {
        let attrs = Window::default_attributes()
            .with_title("charon")
            .with_inner_size(LogicalSize::new(1280.0, 720.0));
        let window = Arc::new(el.create_window(attrs).context("creating window")?);
        let size = window.inner_size();
        charon_host::platform::set_canvas_size(size.width, size.height);
        let gpu = charon_host::gpu::Gpu::for_window(
            Arc::clone(&window),
            el.owned_display_handle(),
            &self.io,
        )?;
        self.rt.gpu.install(gpu);
        self.window = Some(window);
        let proxy = self.proxy.clone();
        self.engine = Some(crate::spawn_engine(&self.rt, move |_| {
            let _ = proxy.send_event(EngineStopped);
        })?);
        Ok(())
    }
}

impl ApplicationHandler<EngineStopped> for App {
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
                el.exit();
            }
            WindowEvent::Resized(size) => {
                charon_host::platform::set_canvas_size(size.width, size.height);
            }
            _ => {}
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, _event: EngineStopped) {
        el.exit();
    }
}

/// Open the window, start the engine and run the event loop until the window closes or the
/// engine stops. Returns the engine's result (`Ok` if the window was closed first).
pub(crate) fn run(
    rt: &Arc<charon_host::Runtime>,
    io: &tokio::runtime::Handle,
) -> anyhow::Result<EngineResult> {
    let event_loop = EventLoop::<EngineStopped>::with_user_event()
        .build()
        .context("creating event loop")?;
    let mut app = App {
        rt: Arc::clone(rt),
        io: io.clone(),
        proxy: event_loop.create_proxy(),
        window: None,
        engine: None,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    // The surface (owned by the runtime) must not outlive its window, and the GPU driver must
    // not be torn down under the poll thread: stop GPU work and keep the window until exit.
    rt.gpu.shutdown();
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
