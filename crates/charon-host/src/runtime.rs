//! Shared runtime state, per-thread contexts and the per-thread event loop.
//!
//! Every engine thread (the engine's main thread and each pthread) is a dedicated OS thread with
//! its own wasmtime `Store` and `Instance`, sharing one `Module` and one `SharedMemory`. This is
//! the browser's Worker model: each thread also has an event queue ([`Queue`]) that stands in for
//! the JS event loop (timers, mailbox wake-ups, fetch completions).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use wasmtime::error::Context as _;
use wasmtime::{Global, Instance, Store, Table, Val};

use crate::HostConfig;
use crate::backend::{
    AsHostCx, DynWasmFunc, EngineBackend, HostCx, HostStore, LlvmInvoke, WasmFunc,
};
use crate::embind::Embind;
use crate::fetch::Fetches;
use crate::fiber::Fibers;
use crate::mem::Mem;
use crate::net::Net;
use crate::stats::ImportStats;
pub use crate::threads::THREAD_STACK;

/// Non-trap ways a wasm call can end early, mirroring the glue's thrown `"unwind"` and
/// `ExitStatus`. Raised from host functions as errors so wasmtime unwinds the wasm stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unwind {
    /// `emscripten_unwind_to_js_event_loop` / `emscripten_exit_with_live_runtime`.
    Unwind,
    /// `exit(code)` / `proc_exit(code)`.
    Exit(i32),
}

impl fmt::Display for Unwind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unwind => f.write_str("unwind"),
            Self::Exit(c) => write!(f, "exit({c})"),
        }
    }
}

impl std::error::Error for Unwind {}

/// A unit of work for a thread's event loop.
pub type Task = Box<dyn FnOnce(&mut HostStore) -> wasmtime::Result<()> + Send>;

struct Timer {
    due: Instant,
    seq: u64,
    task: Task,
}

impl PartialEq for Timer {
    fn eq(&self, o: &Self) -> bool {
        (self.due, self.seq) == (o.due, o.seq)
    }
}
impl Eq for Timer {}
impl PartialOrd for Timer {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Timer {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (self.due, self.seq).cmp(&(o.due, o.seq))
    }
}

#[derive(Default)]
struct QState {
    tasks: VecDeque<Task>,
    timers: BinaryHeap<Reverse<Timer>>,
    seq: u64,
    /// Scheduled deadline of the most recent vsync `requestAnimationFrame` grid tick.
    last_raf_due: Option<Instant>,
    /// True while the owning thread is parked in `cv.wait` / `cv.wait_timeout`.
    sleeping: bool,
    terminate: bool,
}

/// A thread's event queue: the native stand-in for a Worker's (or the page's) JS event loop.
#[derive(Default)]
pub struct Queue {
    state: Mutex<QState>,
    cv: Condvar,
    /// Coalesces duplicate `_emscripten_notify_mailbox_postmessage` wakeups.
    mailbox_pending: AtomicBool,
}

impl fmt::Debug for Queue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Queue").finish_non_exhaustive()
    }
}

impl Queue {
    /// Queue a task to run on the owning thread as soon as it is idle.
    pub fn post(&self, task: Task) {
        let notify = {
            let mut s = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            s.tasks.push_back(task);
            s.sleeping
        };
        if notify {
            self.cv.notify_one();
        }
    }

    /// Coalesced mailbox check (`_emscripten_notify_mailbox_postmessage`): avoids boxing a new
    /// closure when a mailbox check is already queued for this thread.
    pub fn post_mailbox(self: &Arc<Self>, run: fn(&mut HostStore) -> wasmtime::Result<()>) {
        if !self.mailbox_pending.swap(true, Ordering::AcqRel) {
            let q = Arc::clone(self);
            self.post(Box::new(move |store: &mut HostStore| {
                // Clear before checking the mailbox so concurrent notifies aren't lost.
                q.mailbox_pending.store(false, Ordering::Release);
                run(store)
            }));
        }
    }

    /// Queue a `requestAnimationFrame` callback (`emscripten_async_call` with negative delay).
    ///
    /// When `interval` is zero (uncapped presentation), posts straight to `tasks` without touching
    /// the timer heap or sleeping. Otherwise snaps to a fixed refresh grid (`max(now, prev +
    /// interval)`) and coalesces multiple rAF requests onto the same upcoming tick.
    pub fn post_raf(&self, interval: Duration, task: Task) {
        let notify = {
            let mut s = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if interval.is_zero() {
                s.tasks.push_back(task);
            } else {
                let now = Instant::now();
                let due = match s.last_raf_due {
                    Some(prev) if prev > now => prev,
                    Some(prev) => (prev + interval).max(now),
                    None => now + interval,
                };
                s.last_raf_due = Some(due);
                s.seq += 1;
                let seq = s.seq;
                s.timers.push(Reverse(Timer { due, seq, task }));
            }
            s.sleeping
        };
        if notify {
            self.cv.notify_one();
        }
    }

    /// Queue a task to run after `delay` (like `setTimeout`).
    pub fn post_after(&self, delay: Duration, task: Task) {
        let notify = {
            let mut s = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            s.seq += 1;
            let seq = s.seq;
            s.timers.push(Reverse(Timer {
                due: Instant::now() + delay,
                seq,
                task,
            }));
            s.sleeping
        };
        if notify {
            self.cv.notify_one();
        }
    }

    /// Ask the owning thread's event loop to stop.
    pub fn terminate(&self) {
        let mut s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.terminate = true;
        drop(s);
        self.cv.notify_all();
    }

    /// Wake the loop without a task (used after changing state it polls, e.g. the main loop).
    pub fn wake(&self) {
        let notify = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .sleeping;
        if notify {
            self.cv.notify_one();
        }
    }

    /// Next runnable item: a task, a due timer, `None` on terminate or when `deadline` passes.
    fn next(&self, deadline: Option<Instant>) -> Option<Task> {
        let mut s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if s.terminate {
                return None;
            }
            if let Some(t) = s.tasks.pop_front() {
                return Some(t);
            }
            let now = Instant::now();
            if s.timers.peek().is_some_and(|Reverse(t)| t.due <= now) {
                return s.timers.pop().map(|Reverse(t)| t.task);
            }
            let next_timer = s.timers.peek().map(|Reverse(t)| t.due);
            let wake_at = match (next_timer, deadline) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            if let Some(d) = deadline
                && now >= d
            {
                return None;
            }
            s.sleeping = true;
            s = match wake_at {
                Some(at) => {
                    self.cv
                        .wait_timeout(s, at.saturating_duration_since(now))
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .0
                }
                None => self
                    .cv
                    .wait(s)
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            };
            s.sleeping = false;
        }
    }
}

/// Cached WebGPU export handles (`emwgpuCreate*` / `emwgpuOn*` / `wgpuDeviceAddRef`),
/// avoiding per-call string formatting and export table lookups on hot GPU paths.
#[allow(missing_debug_implementations)]
pub struct GpuExports {
    pub create_queue: Option<WasmFunc<u32, u32>>,
    pub create_device: Option<WasmFunc<(u32, u32), u32>>,
    pub create_texture: Option<WasmFunc<u32, u32>>,
    pub create_texture_view: Option<WasmFunc<u32, u32>>,
    pub create_sampler: Option<WasmFunc<u32, u32>>,
    pub create_query_set: Option<WasmFunc<u32, u32>>,
    pub create_bind_group_layout: Option<WasmFunc<u32, u32>>,
    pub create_pipeline_layout: Option<WasmFunc<u32, u32>>,
    pub create_bind_group: Option<WasmFunc<u32, u32>>,
    pub create_compute_pipeline: Option<WasmFunc<u32, u32>>,
    pub create_render_pipeline: Option<WasmFunc<u32, u32>>,
    pub create_command_encoder: Option<WasmFunc<u32, u32>>,
    pub create_command_buffer: Option<WasmFunc<u32, u32>>,
    pub create_render_pass_encoder: Option<WasmFunc<u32, u32>>,
    pub create_compute_pass_encoder: Option<WasmFunc<u32, u32>>,
    pub create_surface: Option<WasmFunc<u32, u32>>,
    pub on_map_async_completed: Option<WasmFunc<(f64, u32, u32), ()>>,
    pub on_compilation_info_completed: Option<WasmFunc<(f64, u32, u32), ()>>,
    pub device_add_ref: Option<WasmFunc<u32, ()>>,
}

/// Typed handles to the exports the host calls.
#[allow(missing_debug_implementations)]
pub struct Exports {
    pub table: Option<Table>,
    pub malloc: WasmFunc<u32, u32>,
    pub free: WasmFunc<u32, ()>,
    pub realloc: WasmFunc<(u32, u32), u32>,
    pub alloc_enter: WasmFunc<(), ()>,
    pub alloc_leave: WasmFunc<(), ()>,
    pub stack_alloc: WasmFunc<u32, u32>,
    pub stack_restore: WasmFunc<u32, ()>,
    pub stack_current: WasmFunc<(), u32>,
    pub stack_set_limits: WasmFunc<(u32, u32), ()>,
    pub tls_init: WasmFunc<(), u32>,
    pub thread_init: WasmFunc<(u32, i32, i32, i32, i32, i32), ()>,
    pub thread_exit: WasmFunc<u32, ()>,
    pub thread_free_data: WasmFunc<u32, ()>,
    pub check_mailbox: WasmFunc<(), ()>,
    pub embind_init: WasmFunc<(), ()>,
    pub pthread_self: WasmFunc<(), u32>,
    pub fiber_entry: WasmFunc<(u32, u32, u32), ()>,
    /// The fiber glue's `_set_stack_limits(base, end)` and `_set_stack_ptr(sp)`.
    pub set_stack_limits: WasmFunc<(u32, u32), ()>,
    pub set_stack_ptr: WasmFunc<u32, ()>,
    pub call_ctors: WasmFunc<(), ()>,
    pub main: WasmFunc<(u32, u32), i32>,
    pub main_loop_iteration: WasmFunc<(), ()>,
    pub run_callback_on_thread: Option<DynWasmFunc>,
    pub gpu: GpuExports,
    /// All module globals, exported by the load-time patch (Wasmtime backend only).
    pub globals: Vec<Global>,
}

impl Exports {
    fn from_wasmtime(store: &mut Store<Ctx>, inst: &Instance) -> wasmtime::Result<Self> {
        macro_rules! f {
            ($name:literal) => {
                WasmFunc::Wasmtime(inst.get_typed_func(&mut *store, $name).context($name)?)
            };
        }
        macro_rules! opt_f {
            ($name:literal) => {
                inst.get_typed_func(&mut *store, $name)
                    .ok()
                    .map(WasmFunc::Wasmtime)
            };
        }
        let mut globals = Vec::new();
        while let Some(g) = inst.get_global(
            &mut *store,
            &format!("{}{}", crate::module::GLOBAL_EXPORT_PREFIX, globals.len()),
        ) {
            globals.push(g);
        }
        Ok(Self {
            table: Some(
                inst.get_table(&mut *store, "__indirect_function_table")
                    .context("table")?,
            ),
            malloc: f!("malloc"),
            free: f!("free"),
            realloc: f!("realloc"),
            alloc_enter: f!("rbxJspiJsAllocatorEnter"),
            alloc_leave: f!("rbxJspiJsAllocatorLeave"),
            stack_alloc: f!("_emscripten_stack_alloc"),
            stack_restore: f!("_emscripten_stack_restore"),
            stack_current: f!("emscripten_stack_get_current"),
            stack_set_limits: f!("emscripten_stack_set_limits"),
            tls_init: f!("_emscripten_tls_init"),
            thread_init: f!("_emscripten_thread_init"),
            thread_exit: f!("_emscripten_thread_exit"),
            thread_free_data: f!("_emscripten_thread_free_data"),
            check_mailbox: f!("_emscripten_check_mailbox"),
            embind_init: f!("_embind_initialize_bindings"),
            pthread_self: f!("pthread_self"),
            fiber_entry: f!("fiber_entry"),
            set_stack_limits: f!("set_stack_limits"),
            set_stack_ptr: f!("set_stack_ptr"),
            call_ctors: f!("__wasm_call_ctors"),
            main: f!("__main_argc_argv"),
            main_loop_iteration: f!("main_loop_iteration"),
            run_callback_on_thread: inst
                .get_func(&mut *store, "_emscripten_run_callback_on_thread")
                .map(DynWasmFunc::Wasmtime),
            gpu: GpuExports {
                create_queue: opt_f!("emwgpuCreateQueue"),
                create_device: opt_f!("emwgpuCreateDevice"),
                create_texture: opt_f!("emwgpuCreateTexture"),
                create_texture_view: opt_f!("emwgpuCreateTextureView"),
                create_sampler: opt_f!("emwgpuCreateSampler"),
                create_query_set: opt_f!("emwgpuCreateQuerySet"),
                create_bind_group_layout: opt_f!("emwgpuCreateBindGroupLayout"),
                create_pipeline_layout: opt_f!("emwgpuCreatePipelineLayout"),
                create_bind_group: opt_f!("emwgpuCreateBindGroup"),
                create_compute_pipeline: opt_f!("emwgpuCreateComputePipeline"),
                create_render_pipeline: opt_f!("emwgpuCreateRenderPipeline"),
                create_command_encoder: opt_f!("emwgpuCreateCommandEncoder"),
                create_command_buffer: opt_f!("emwgpuCreateCommandBuffer"),
                create_render_pass_encoder: opt_f!("emwgpuCreateRenderPassEncoder"),
                create_compute_pass_encoder: opt_f!("emwgpuCreateComputePassEncoder"),
                create_surface: opt_f!("emwgpuCreateSurface"),
                on_map_async_completed: opt_f!("emwgpuOnMapAsyncCompleted"),
                on_compilation_info_completed: opt_f!("emwgpuOnCompilationInfoCompleted"),
                device_add_ref: opt_f!("wgpuDeviceAddRef"),
            },
            globals,
        })
    }

    pub(crate) fn from_llvm(m: &charon_llvm::LoadedModule) -> wasmtime::Result<Self> {
        if m.num_globals() > crate::fiber_user::MAX_GLOBALS {
            wasmtime::bail!(
                "module has {} globals; fibers save at most {} (raise fiber_user::MAX_GLOBALS)",
                m.num_globals(),
                crate::fiber_user::MAX_GLOBALS
            );
        }
        macro_rules! f {
            ($name:literal) => {
                WasmFunc::from_llvm(m.export_ptr($name).context($name)?)
            };
        }
        macro_rules! opt_f {
            ($name:literal) => {
                m.export_ptr($name).map(WasmFunc::from_llvm)
            };
        }
        Ok(Self {
            table: None,
            malloc: f!("malloc"),
            free: f!("free"),
            realloc: f!("realloc"),
            alloc_enter: f!("rbxJspiJsAllocatorEnter"),
            alloc_leave: f!("rbxJspiJsAllocatorLeave"),
            stack_alloc: f!("_emscripten_stack_alloc"),
            stack_restore: f!("_emscripten_stack_restore"),
            stack_current: f!("emscripten_stack_get_current"),
            stack_set_limits: f!("emscripten_stack_set_limits"),
            tls_init: f!("_emscripten_tls_init"),
            thread_init: f!("_emscripten_thread_init"),
            thread_exit: f!("_emscripten_thread_exit"),
            thread_free_data: f!("_emscripten_thread_free_data"),
            check_mailbox: f!("_emscripten_check_mailbox"),
            embind_init: f!("_embind_initialize_bindings"),
            pthread_self: f!("pthread_self"),
            fiber_entry: f!("fiber_entry"),
            set_stack_limits: f!("set_stack_limits"),
            set_stack_ptr: f!("set_stack_ptr"),
            call_ctors: f!("__wasm_call_ctors"),
            main: f!("__main_argc_argv"),
            main_loop_iteration: f!("main_loop_iteration"),
            run_callback_on_thread: m.export_entry("_emscripten_run_callback_on_thread").map(
                |(ptr, sig)| DynWasmFunc::Llvm {
                    ptr,
                    sig: sig.clone(),
                },
            ),
            gpu: GpuExports {
                create_queue: opt_f!("emwgpuCreateQueue"),
                create_device: opt_f!("emwgpuCreateDevice"),
                create_texture: opt_f!("emwgpuCreateTexture"),
                create_texture_view: opt_f!("emwgpuCreateTextureView"),
                create_sampler: opt_f!("emwgpuCreateSampler"),
                create_query_set: opt_f!("emwgpuCreateQuerySet"),
                create_bind_group_layout: opt_f!("emwgpuCreateBindGroupLayout"),
                create_pipeline_layout: opt_f!("emwgpuCreatePipelineLayout"),
                create_bind_group: opt_f!("emwgpuCreateBindGroup"),
                create_compute_pipeline: opt_f!("emwgpuCreateComputePipeline"),
                create_render_pipeline: opt_f!("emwgpuCreateRenderPipeline"),
                create_command_encoder: opt_f!("emwgpuCreateCommandEncoder"),
                create_command_buffer: opt_f!("emwgpuCreateCommandBuffer"),
                create_render_pass_encoder: opt_f!("emwgpuCreateRenderPassEncoder"),
                create_compute_pass_encoder: opt_f!("emwgpuCreateComputePassEncoder"),
                create_surface: opt_f!("emwgpuCreateSurface"),
                on_map_async_completed: opt_f!("emwgpuOnMapAsyncCompleted"),
                on_compilation_info_completed: opt_f!("emwgpuOnCompilationInfoCompleted"),
                device_add_ref: opt_f!("wgpuDeviceAddRef"),
            },
            globals: Vec::new(),
        })
    }
}

/// Wasm global indices (see `docs/host/threads-and-fibers.md`, "Wasm globals").
pub mod globals {
    pub const STACK_POINTER: usize = 0;
    pub const TLS_BASE: usize = 1;
    pub const THREAD_PTR: usize = 3;
    pub const IS_MAIN: usize = 4;
    pub const IS_RUNTIME: usize = 5;
    pub const STACK_END: usize = 6;
    pub const STACK_BASE: usize = 7;
    /// 8 and up hold TLS-relative addresses computed from `TLS_BASE` by `__wasm_init_tls`
    /// (8..=14 up to 0.749, 8..=21 from 0.750). Nothing indexes them; fibers copy them all.
    pub const TLS_DERIVED_START: usize = 8;
}

/// State shared by all engine threads.
pub struct Runtime {
    pub config: HostConfig,
    pub backend: EngineBackend,
    /// Shared exports handle for the LLVM backend (built once at load time).
    pub llvm_exports: Option<Arc<Exports>>,
    pub mem: Mem,
    pub stats: ImportStats,
    pub net: Net,
    pub embind: Mutex<Embind>,
    pub fetches: Fetches,
    pub fibers: Fibers,
    /// Pre-classified `EM_ASM` dispatch table (populated once from `config.asm_consts`).
    pub(crate) asm_consts: crate::gpu::FastMap<crate::asmconst::AsmConstKind>,
    /// pthread pointer → that thread's event queue.
    pub(crate) threads: Mutex<crate::gpu::FastMap<Arc<Queue>>>,
    /// The engine main thread's pthread pointer (set by `_emscripten_init_main_thread_js`).
    pub main_ptr: AtomicU32,
    pub main_queue: Arc<Queue>,
    pub started: Instant,
    pub(crate) epoch_ms_at_start: f64,
    /// Set when the engine asks to leave (`exit`, `__resolveGameExit`).
    pub exiting: AtomicBool,
    pub gpu: crate::gpu::GpuState,
    /// WebTransport connections (`rbx_wasm_rna_*`).
    pub rna: crate::webtransport::Rna,
    /// Keyboard/mouse handlers and state (`input.rs`).
    pub input: crate::input::Input,
    /// Hidden text-input overlay and IME state (`text_input.rs`).
    pub text_input: crate::text_input::TextInput,
    /// Native audio output (`audio.rs`).
    pub audio: crate::audio::Audio,
    /// Emscripten WebSockets (`websocket.rs`).
    pub websockets: crate::websocket::WebSockets,
}

impl fmt::Debug for Runtime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Runtime").finish_non_exhaustive()
    }
}

impl Runtime {
    pub(crate) fn new(
        config: HostConfig,
        backend: EngineBackend,
        llvm_exports: Option<Arc<Exports>>,
        mem: Mem,
        stats: ImportStats,
        net: Net,
    ) -> Self {
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64()
            * 1000.0;
        let show_debug = config.show_debug;
        let asm_consts = crate::asmconst::classify_all(&config.asm_consts);
        Self {
            config,
            backend,
            llvm_exports,
            mem,
            stats,
            net,
            embind: Mutex::new(Embind::default()),
            fetches: Fetches::default(),
            fibers: Fibers::default(),
            asm_consts,
            threads: Mutex::new(crate::gpu::FastMap::default()),
            main_ptr: AtomicU32::new(0),
            main_queue: Arc::new(Queue::default()),
            started: Instant::now(),
            epoch_ms_at_start: epoch,
            exiting: AtomicBool::new(false),
            gpu: {
                let gpu = crate::gpu::GpuState::default();
                gpu.set_show_debug(show_debug);
                gpu
            },
            rna: crate::webtransport::Rna::default(),
            input: crate::input::Input::default(),
            text_input: crate::text_input::TextInput::default(),
            audio: crate::audio::Audio::default(),
            websockets: crate::websocket::WebSockets::default(),
        }
    }

    /// `performance.timeOrigin + performance.now()` in milliseconds.
    pub fn now_ms(&self) -> f64 {
        self.epoch_ms_at_start + self.started.elapsed().as_secs_f64() * 1000.0
    }

    /// `performance.now()` (ms since start).
    pub fn perf_now(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.0
    }

    /// Event queue of the thread with pthread pointer `ptr`, if it is alive.
    pub fn queue_of(&self, ptr: u32) -> Option<Arc<Queue>> {
        if ptr != 0 && ptr == self.main_ptr.load(Ordering::Relaxed) {
            return Some(self.main_queue.clone());
        }
        self.threads.lock().ok()?.get(&ptr).cloned()
    }

    /// Lock helper that ignores poisoning (a panicking import already aborted that call).
    pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Per-thread store data.
pub struct Ctx {
    pub rt: &'static Runtime,
    pub queue: Arc<Queue>,
    /// The engine's main thread (the page's main JS thread in the browser).
    pub is_main: bool,
    pub ex: Option<Arc<Exports>>,
    pub instance: Option<Instance>,
    /// State shared by an engine thread and all of its fibers.
    pub shared: Arc<ThreadShared>,
    /// Per-store cache of resolved embind functions (`embind.rs`).
    pub(crate) embind_cache: HashMap<String, crate::embind::PreparedEmbind>,
    /// Per-store cache of typed indirect function handles (`call_indirect_typed`).
    indirect_cache: HashMap<(u32, std::any::TypeId), Box<dyn std::any::Any + Send>>,
    /// Short name for log lines.
    pub name: String,
}

impl fmt::Debug for Ctx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ctx")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Per engine thread state that its fibers (separate stores) must see too.
#[derive(Debug, Default)]
pub struct ThreadShared {
    /// `runtimeKeepaliveCounter`.
    keepalive: std::sync::atomic::AtomicI32,
    /// `schedule_main_loop` has been called.
    main_loop: AtomicBool,
}

impl Ctx {
    /// `runtimeKeepaliveCounter`.
    #[must_use]
    pub fn keepalive(&self) -> i32 {
        self.shared.keepalive.load(Ordering::Relaxed)
    }

    pub fn keepalive_add(&self, n: i32) {
        self.shared.keepalive.fetch_add(n, Ordering::Relaxed);
    }

    pub fn keepalive_clear(&self) {
        self.shared.keepalive.store(0, Ordering::Relaxed);
    }

    /// Whether `schedule_main_loop` has been called on this thread.
    #[must_use]
    pub fn main_loop(&self) -> bool {
        self.shared.main_loop.load(Ordering::Acquire)
    }

    pub fn set_main_loop(&self) {
        self.shared.main_loop.store(true, Ordering::Release);
    }

    pub fn ex(&self) -> wasmtime::Result<Arc<Exports>> {
        self.ex
            .clone()
            .context("exports used before instantiation finished")
    }
}

/// Create a store and instance for a new engine thread.
pub fn instantiate(
    rt: &'static Runtime,
    queue: Arc<Queue>,
    is_main: bool,
    shared: Arc<ThreadShared>,
    name: String,
) -> wasmtime::Result<HostStore> {
    let t = Instant::now();
    match &rt.backend {
        EngineBackend::Wasmtime {
            engine,
            module,
            memory,
            linker,
        } => {
            let mut store = Store::new(
                engine,
                Ctx {
                    rt,
                    queue,
                    is_main,
                    ex: None,
                    instance: None,
                    shared,
                    embind_cache: HashMap::new(),
                    indirect_cache: HashMap::new(),
                    name,
                },
            );
            let mut linker = linker.clone();
            linker.define(
                &store,
                "env",
                "memory",
                wasmtime::Extern::SharedMemory(memory.clone()),
            )?;
            let inst = linker
                .instantiate(&mut store, module)
                .context("instantiating engine")?;
            tracing::debug!("instantiated {} in {:?}", store.data().name, t.elapsed());
            let ex = Exports::from_wasmtime(&mut store, &inst)?;
            store.data_mut().ex = Some(Arc::new(ex));
            store.data_mut().instance = Some(inst);
            Ok(HostStore::Wasmtime(store))
        }
        EngineBackend::Llvm { module } => {
            let ex = rt.llvm_exports.clone().context("llvm exports missing")?;
            let mut ctx = Box::new(Ctx {
                rt,
                queue,
                is_main,
                ex: Some(ex),
                instance: None,
                shared,
                embind_cache: HashMap::new(),
                indirect_cache: HashMap::new(),
                name,
            });
            // Run module start (`__wasm_init_memory`) & initialize thread-local globals with TLS_CTX bound.
            crate::backend::call_llvm_guarded(&mut ctx, || {
                if let Err(e) = module.init_thread() {
                    charon_llvm::raise_host_error(e);
                }
            })?;
            tracing::debug!("instantiated llvm {} in {:?}", ctx.name, t.elapsed());
            Ok(HostStore::Llvm(ctx))
        }
    }
}

/// Outcome of a wasm call made from the host, with `"unwind"` treated as a normal return like the
/// glue's `callUserCallback`.
pub fn handle_call<T>(
    store: &mut impl AsHostCx,
    what: &str,
    r: wasmtime::Result<T>,
) -> wasmtime::Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) => match e.downcast_ref::<Unwind>() {
            Some(Unwind::Unwind) => Ok(None),
            Some(Unwind::Exit(code)) => {
                let ctx = store.as_host_cx();
                tracing::info!(
                    "[{}] engine called exit({code}) during {what}",
                    ctx.data().name
                );
                ctx.data().rt.exiting.store(true, Ordering::SeqCst);
                ctx.data().rt.main_queue.terminate();
                Err(e)
            }
            None => Err(e.context(format!("trap in {what}"))),
        },
    }
}

/// Call a function pointer from the indirect table with dynamically typed arguments.
pub fn call_indirect(
    store: &mut impl AsHostCx,
    fptr: u32,
    args: &[Val],
    results: &mut [Val],
) -> wasmtime::Result<()> {
    let f = match store.as_host_cx() {
        HostCx::Wasmtime(mut s) => {
            let ex = s.data().ex()?;
            let tbl = ex.table.context("no table")?;
            let wf = tbl
                .get(&mut s, u64::from(fptr))
                .and_then(|r| r.as_func().flatten().copied())
                .with_context(|| format!("null or invalid function pointer {fptr}"))?;
            DynWasmFunc::Wasmtime(wf)
        }
        HostCx::Llvm(c) => match &c.rt.backend {
            EngineBackend::Llvm { module } => {
                let (ptr, sig) = module
                    .table_entry_sig(fptr)
                    .with_context(|| format!("null or invalid function pointer {fptr}"))?;
                DynWasmFunc::Llvm {
                    ptr,
                    sig: sig.clone(),
                }
            }
            EngineBackend::Wasmtime { .. } => wasmtime::bail!("backend mismatch"),
        },
    };
    f.call_vals(store, args, results)
}

/// Typed call through the indirect table, cached per `(fptr, (P, R))` on the store.
pub fn call_indirect_typed<P, R>(
    store: &mut impl AsHostCx,
    fptr: u32,
    args: P,
) -> wasmtime::Result<R>
where
    P: wasmtime::WasmParams + 'static,
    R: wasmtime::WasmResults + 'static,
    WasmFunc<P, R>: LlvmInvoke<P, R>,
{
    let wf = match store.as_host_cx() {
        HostCx::Llvm(c) => match &c.rt.backend {
            EngineBackend::Llvm { module } => {
                let (ptr, _) = module
                    .table_entry(fptr)
                    .with_context(|| format!("null or invalid function pointer {fptr}"))?;
                WasmFunc::<P, R>::from_llvm(ptr)
            }
            EngineBackend::Wasmtime { .. } => wasmtime::bail!("backend mismatch"),
        },
        HostCx::Wasmtime(mut s) => {
            let key = (fptr, std::any::TypeId::of::<(P, R)>());
            let cached = s
                .data()
                .indirect_cache
                .get(&key)
                .and_then(|b| b.downcast_ref::<wasmtime::TypedFunc<P, R>>())
                .cloned();
            let tf = if let Some(tf) = cached {
                tf
            } else {
                let ex = s.data().ex()?;
                let tbl = ex.table.context("no table")?;
                let f = tbl
                    .get(&mut s, u64::from(fptr))
                    .and_then(|r| r.as_func().flatten().copied())
                    .with_context(|| format!("null or invalid function pointer {fptr}"))?;
                let tf = f.typed::<P, R>(&s)?;
                s.data_mut()
                    .indirect_cache
                    .insert(key, Box::new(tf.clone()));
                tf
            };
            WasmFunc::Wasmtime(tf)
        }
    };
    wf.call(store, args)
}

/// `malloc` from the host. On the main thread the glue brackets allocator calls with
/// `rbxJspiJsAllocatorEnter/Leave`, so we do too.
pub fn host_malloc(store: &mut impl AsHostCx, n: u32) -> wasmtime::Result<u32> {
    let (ex, main) = {
        let c = store.as_host_cx();
        (c.data().ex()?, c.data().is_main)
    };
    if main {
        ex.alloc_enter.call(store, ())?;
    }
    let r = ex.malloc.call(store, n);
    if main {
        ex.alloc_leave.call(store, ())?;
    }
    r
}

/// `free` from the host (see [`host_malloc`]).
pub fn host_free(store: &mut impl AsHostCx, p: u32) -> wasmtime::Result<()> {
    let (ex, main) = {
        let c = store.as_host_cx();
        (c.data().ex()?, c.data().is_main)
    };
    if main {
        ex.alloc_enter.call(store, ())?;
    }
    let r = ex.free.call(store, p);
    if main {
        ex.alloc_leave.call(store, ())?;
    }
    r
}

/// `realloc` from the host (see [`host_malloc`]).
pub fn host_realloc(store: &mut impl AsHostCx, p: u32, n: u32) -> wasmtime::Result<u32> {
    let (ex, main) = {
        let c = store.as_host_cx();
        (c.data().ex()?, c.data().is_main)
    };
    if main {
        ex.alloc_enter.call(store, ())?;
    }
    let r = ex.realloc.call(store, (p, n));
    if main {
        ex.alloc_leave.call(store, ())?;
    }
    r
}

/// Copy `data` into a fresh `malloc` block.
pub fn host_alloc_bytes(store: &mut impl AsHostCx, data: &[u8]) -> wasmtime::Result<u32> {
    let p = host_malloc(store, u32::try_from(data.len().max(1))?)?;
    if p == 0 {
        wasmtime::bail!("malloc({}) failed", data.len());
    }
    store.as_host_cx().data().rt.mem.write_bytes(p, data)?;
    Ok(p)
}

/// `stringToNewUTF8`: NUL-terminated copy in a fresh `malloc` block.
pub fn host_alloc_cstr(store: &mut impl AsHostCx, s: &str) -> wasmtime::Result<u32> {
    let mut v = Vec::with_capacity(s.len() + 1);
    v.extend_from_slice(s.as_bytes());
    v.push(0);
    host_alloc_bytes(store, &v)
}

/// Run `store`'s event loop until it is terminated, the thread exits, or `deadline` passes.
///
/// The main thread also drives `main_loop_iteration` here once the engine called
/// `schedule_main_loop`, at most once per millisecond like the glue's `MessageChannel` loop.
pub fn event_loop(store: &mut HostStore, deadline: Option<Instant>) -> wasmtime::Result<()> {
    let queue = store.data().queue.clone();
    let ex = store.data().ex.clone();
    let mut last_iter = Instant::now();
    let mut iterations: u64 = 0;
    let mut last_report = Instant::now();
    loop {
        if store.data().rt.exiting.load(Ordering::Relaxed) {
            return Ok(());
        }
        if store.data().main_loop() {
            let mut next_tick = last_iter + Duration::from_millis(1);
            if let Some(d) = deadline {
                next_tick = next_tick.min(d);
            }
            loop {
                while let Some(task) = queue_try(&queue) {
                    run_task(store, task)?;
                    if store.data().rt.exiting.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                }
                if Instant::now() >= next_tick {
                    break;
                }
                match queue.next(Some(next_tick)) {
                    Some(task) => {
                        run_task(store, task)?;
                        if store.data().rt.exiting.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                    }
                    None => break,
                }
            }
            if store.data().rt.exiting.load(Ordering::Relaxed) {
                return Ok(());
            }
            last_iter = Instant::now();
            let ex_ref = match &ex {
                Some(ex) => ex,
                None => store
                    .data()
                    .ex
                    .as_ref()
                    .context("exports used before instantiation finished")?,
            };
            let main_loop_iteration = ex_ref.main_loop_iteration.clone();
            let r = {
                let _span =
                    tracing::trace_span!(target: "charon::prof", "main_loop_iteration").entered();
                main_loop_iteration.call(store, ())
            };
            handle_call(store, "main_loop_iteration", r)?;
            iterations += 1;
            if last_report.elapsed() >= Duration::from_secs(1) {
                tracing::info!(
                    "main loop: {iterations} iterations, t={:.1}s",
                    store.data().rt.started.elapsed().as_secs_f64()
                );
                last_report = Instant::now();
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return Ok(());
            }
            continue;
        }
        let Some(task) = queue.next(deadline) else {
            return Ok(());
        };
        run_task(store, task)?;
        if store.data().ex.is_some() && !store.data().is_main && thread_gone(store) {
            return Ok(());
        }
    }
}

fn queue_try(q: &Queue) -> Option<Task> {
    let mut s = q
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(t) = s.tasks.pop_front() {
        return Some(t);
    }
    if s.timers
        .peek()
        .is_some_and(|Reverse(t)| t.due <= Instant::now())
    {
        return s.timers.pop().map(|Reverse(t)| t.task);
    }
    None
}

fn run_task(store: &mut HostStore, task: Task) -> wasmtime::Result<()> {
    let _span = tracing::trace_span!(target: "charon::prof", "event_task").entered();
    let r = task(store);
    handle_call(store, "event task", r).map(|_| ())
}

/// Whether this pthread has exited (`_emscripten_thread_exit` clears the thread pointer).
fn thread_gone(store: &mut HostStore) -> bool {
    store.as_cx().get_global_i32(globals::THREAD_PTR) == Some(0)
}
