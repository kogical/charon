//! High-level session API for spawning and managing a `charon` engine instance from a CLI or
//! desktop GUI.
//!
//! ```no_run
//! # async fn example(io: tokio::runtime::Handle) -> Result<(), charon_host::Error> {
//! let opts = charon_host::LaunchOptions {
//!     place_id: Some(2551991523),
//!     memory_mb: Some(4096),
//!     desktop_graphics: true,
//!     ..Default::default()
//! };
//! let session = charon_host::Session::launch(&opts, None, io).await?;
//! let handle = session.start(|_result| {})?;
//! // Later:
//! handle.stop();
//! # Ok(())
//! # }
//! ```

use std::sync::Arc;
use std::sync::atomic::Ordering;

use wasmtime::error::Context as _;

use crate::{Error, LaunchOptions, Runtime, net};

/// Outcome of the engine's main thread.
pub type EngineResult = Result<(), Error>;

/// A prepared and loaded engine instance, ready to attach a window/GPU and start.
#[derive(Debug)]
pub struct Session {
    rt: Arc<Runtime>,
}

impl Session {
    /// Prepare the web client build, compile/load `WebClient.wasm`, and initialize the shared
    /// runtime (async).
    pub async fn launch(
        opts: &LaunchOptions,
        cookie: Option<String>,
        io: tokio::runtime::Handle,
    ) -> wasmtime::Result<Self> {
        let net = net::Net::new(io, cookie)?;
        let config = crate::prepare(&net, opts).await?;
        let rt = crate::load(config, net)?;
        Ok(Self { rt })
    }

    /// Blocking wrapper around [`Self::launch`] for non-async callers (such as a GUI main thread).
    pub fn launch_blocking(
        opts: &LaunchOptions,
        cookie: Option<String>,
        io: &tokio::runtime::Handle,
    ) -> wasmtime::Result<Self> {
        io.block_on(Self::launch(opts, cookie, io.clone()))
    }

    /// The underlying shared runtime (for attaching GPU, pointer lock, IME, or fullscreen hooks).
    #[must_use]
    pub fn runtime(&self) -> &Arc<Runtime> {
        &self.rt
    }

    /// Spawn the engine's main thread (`wasm-main`). `on_exit` is invoked on that thread once the
    /// engine stops or fails.
    pub fn start(
        &self,
        on_exit: impl FnOnce(&EngineResult) + Send + 'static,
    ) -> wasmtime::Result<SessionHandle> {
        let rt = Arc::clone(&self.rt);
        let thread = std::thread::Builder::new()
            .name("wasm-main".into())
            .stack_size(crate::runtime::THREAD_STACK)
            .spawn(move || {
                let res = crate::run_main_thread(&rt);
                on_exit(&res);
                res
            })
            .context("spawning engine main thread")?;
        Ok(SessionHandle {
            rt: Arc::clone(&self.rt),
            thread,
        })
    }
}

/// Handle to a running engine instance spawned by [`Session::start`].
#[derive(Debug)]
pub struct SessionHandle {
    rt: Arc<Runtime>,
    thread: std::thread::JoinHandle<EngineResult>,
}

impl SessionHandle {
    /// The underlying shared runtime.
    #[must_use]
    pub fn runtime(&self) -> &Arc<Runtime> {
        &self.rt
    }

    /// Whether the engine main thread has already exited.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }

    /// Ask the engine to stop cleanly (wakes the main loop and shuts down audio and GPU polling).
    pub fn stop(&self) {
        self.rt.exiting.store(true, Ordering::SeqCst);
        self.rt.main_queue.terminate();
        self.rt.audio.close();
        self.rt.gpu.shutdown();
    }

    /// Wait for the engine main thread to finish and return its result.
    pub fn join(self) -> std::thread::Result<EngineResult> {
        self.thread.join()
    }
}
