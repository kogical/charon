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
use wasmtime::{
    AsContextMut, Engine, Global, Instance, Linker, Module, SharedMemory, Store, Table, TypedFunc,
    Val,
};

use crate::HostConfig;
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
pub type Task = Box<dyn FnOnce(&mut Store<Ctx>) -> wasmtime::Result<()> + Send>;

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
    terminate: bool,
}

/// A thread's event queue: the native stand-in for a Worker's (or the page's) JS event loop.
#[derive(Default)]
pub struct Queue {
    state: Mutex<QState>,
    cv: Condvar,
}

impl fmt::Debug for Queue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Queue").finish_non_exhaustive()
    }
}

impl Queue {
    /// Queue a task to run on the owning thread as soon as it is idle.
    pub fn post(&self, task: Task) {
        let mut s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.tasks.push_back(task);
        self.cv.notify_all();
    }

    /// Queue a task to run after `delay` (like `setTimeout`).
    pub fn post_after(&self, delay: Duration, task: Task) {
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
        self.cv.notify_all();
    }

    /// Ask the owning thread's event loop to stop.
    pub fn terminate(&self) {
        let mut s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.terminate = true;
        self.cv.notify_all();
    }

    /// Wake the loop without a task (used after changing state it polls, e.g. the main loop).
    pub fn wake(&self) {
        let _s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.cv.notify_all();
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
        }
    }
}

/// Typed handles to the exports the host calls.
#[allow(missing_debug_implementations)]
pub struct Exports {
    pub table: Table,
    pub malloc: TypedFunc<u32, u32>,
    pub free: TypedFunc<u32, ()>,
    pub realloc: TypedFunc<(u32, u32), u32>,
    pub alloc_enter: TypedFunc<(), ()>,
    pub alloc_leave: TypedFunc<(), ()>,
    pub stack_alloc: TypedFunc<u32, u32>,
    pub stack_restore: TypedFunc<u32, ()>,
    pub stack_current: TypedFunc<(), u32>,
    pub stack_set_limits: TypedFunc<(u32, u32), ()>,
    pub tls_init: TypedFunc<(), u32>,
    pub thread_init: TypedFunc<(u32, i32, i32, i32, i32, i32), ()>,
    pub thread_exit: TypedFunc<u32, ()>,
    pub thread_free_data: TypedFunc<u32, ()>,
    pub check_mailbox: TypedFunc<(), ()>,
    pub embind_init: TypedFunc<(), ()>,
    pub pthread_self: TypedFunc<(), u32>,
    pub fiber_entry: TypedFunc<(u32, u32, u32), ()>,
    /// The fiber glue's `_set_stack_limits(base, end)` and `_set_stack_ptr(sp)`.
    pub set_stack_limits: TypedFunc<(u32, u32), ()>,
    pub set_stack_ptr: TypedFunc<u32, ()>,
    pub call_ctors: TypedFunc<(), ()>,
    pub main: TypedFunc<(u32, u32), i32>,
    pub main_loop_iteration: TypedFunc<(), ()>,
    /// All module globals, exported by the load-time patch (see `module.rs`).
    pub globals: Vec<Global>,
}

impl Exports {
    fn new(store: &mut Store<Ctx>, inst: &Instance) -> wasmtime::Result<Self> {
        macro_rules! f {
            ($name:literal) => {
                inst.get_typed_func(&mut *store, $name).context($name)?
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
            table: inst
                .get_table(&mut *store, "__indirect_function_table")
                .context("table")?,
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
            globals,
        })
    }
}

/// Wasm global indices (see `docs/architecture.md`, "Module globals").
pub mod globals {
    pub const STACK_POINTER: usize = 0;
    pub const TLS_BASE: usize = 1;
    pub const THREAD_PTR: usize = 3;
    pub const IS_MAIN: usize = 4;
    pub const IS_RUNTIME: usize = 5;
    pub const STACK_END: usize = 6;
    pub const STACK_BASE: usize = 7;
    /// 8..=14 hold TLS-relative addresses computed from `TLS_BASE` by `__wasm_init_tls`.
    pub const TLS_DERIVED: std::ops::RangeInclusive<usize> = 8..=14;
}

/// State shared by all engine threads.
pub struct Runtime {
    pub config: HostConfig,
    pub engine: Engine,
    pub module: Module,
    pub memory: SharedMemory,
    pub mem: Mem,
    pub linker: Linker<Ctx>,
    pub stats: ImportStats,
    pub net: Net,
    pub embind: Mutex<Embind>,
    pub fetches: Fetches,
    pub fibers: Fibers,
    /// pthread pointer → that thread's event queue.
    pub threads: Mutex<HashMap<u32, Arc<Queue>>>,
    /// The engine main thread's pthread pointer (set by `_emscripten_init_main_thread_js`).
    pub main_ptr: AtomicU32,
    pub main_queue: Arc<Queue>,
    pub started: Instant,
    epoch_ms_at_start: f64,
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
        engine: Engine,
        module: Module,
        memory: SharedMemory,
        linker: Linker<Ctx>,
        net: Net,
    ) -> Self {
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64()
            * 1000.0;
        let mem = Mem::new(&memory);
        let stats = ImportStats::new(&module, config.collect_stats, config.import_timing);
        let show_debug = config.show_debug;
        Self {
            config,
            engine,
            module,
            mem,
            memory,
            linker,
            stats,
            net,
            embind: Mutex::new(Embind::default()),
            fetches: Fetches::default(),
            fibers: Fibers::default(),
            threads: Mutex::new(HashMap::new()),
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
    pub rt: Arc<Runtime>,
    pub queue: Arc<Queue>,
    /// The engine's main thread (the page's main JS thread in the browser).
    pub is_main: bool,
    pub ex: Option<Arc<Exports>>,
    pub instance: Option<Instance>,
    /// State shared by an engine thread and all of its fibers.
    pub shared: Arc<ThreadShared>,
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
        self.shared.keepalive.load(Ordering::SeqCst)
    }

    pub fn keepalive_add(&self, n: i32) {
        self.shared.keepalive.fetch_add(n, Ordering::SeqCst);
    }

    pub fn keepalive_clear(&self) {
        self.shared.keepalive.store(0, Ordering::SeqCst);
    }

    /// Whether `schedule_main_loop` has been called on this thread.
    #[must_use]
    pub fn main_loop(&self) -> bool {
        self.shared.main_loop.load(Ordering::SeqCst)
    }

    pub fn set_main_loop(&self) {
        self.shared.main_loop.store(true, Ordering::SeqCst);
    }

    pub fn ex(&self) -> wasmtime::Result<Arc<Exports>> {
        self.ex
            .clone()
            .context("exports used before instantiation finished")
    }
}

/// Create a store and instance for a new engine thread.
pub fn instantiate(
    rt: &Arc<Runtime>,
    queue: Arc<Queue>,
    is_main: bool,
    shared: Arc<ThreadShared>,
    name: String,
) -> wasmtime::Result<Store<Ctx>> {
    let mut store = Store::new(
        &rt.engine,
        Ctx {
            rt: rt.clone(),
            queue,
            is_main,
            ex: None,
            instance: None,
            shared,
            name,
        },
    );
    let t = Instant::now();
    // The shared memory is defined per store (`Linker::define` needs a store of the right type).
    let mut linker = rt.linker.clone();
    linker.define(
        &store,
        "env",
        "memory",
        wasmtime::Extern::SharedMemory(rt.memory.clone()),
    )?;
    let inst = linker
        .instantiate(&mut store, &rt.module)
        .context("instantiating engine")?;
    tracing::debug!("instantiated {} in {:?}", store.data().name, t.elapsed());
    let ex = Exports::new(&mut store, &inst)?;
    store.data_mut().ex = Some(Arc::new(ex));
    store.data_mut().instance = Some(inst);
    Ok(store)
}

/// Outcome of a wasm call made from the host, with `"unwind"` treated as a normal return like the
/// glue's `callUserCallback`.
pub fn handle_call<T>(
    store: &mut impl AsContextMut<Data = Ctx>,
    what: &str,
    r: wasmtime::Result<T>,
) -> wasmtime::Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) => match e.downcast_ref::<Unwind>() {
            Some(Unwind::Unwind) => Ok(None),
            Some(Unwind::Exit(code)) => {
                let ctx = store.as_context_mut();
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
    store: &mut impl AsContextMut<Data = Ctx>,
    fptr: u32,
    args: &[Val],
    results: &mut [Val],
) -> wasmtime::Result<()> {
    let ex = store.as_context_mut().data().ex()?;
    let f = ex
        .table
        .get(&mut *store, u64::from(fptr))
        .and_then(|r| r.as_func().flatten().copied())
        .with_context(|| format!("null or invalid function pointer {fptr}"))?;
    f.call(store, args, results)
}

/// Typed call through the indirect table.
pub fn call_indirect_typed<P: wasmtime::WasmParams, R: wasmtime::WasmResults>(
    store: &mut impl AsContextMut<Data = Ctx>,
    fptr: u32,
    args: P,
) -> wasmtime::Result<R> {
    let ex = store.as_context_mut().data().ex()?;
    let f = ex
        .table
        .get(&mut *store, u64::from(fptr))
        .and_then(|r| r.as_func().flatten().copied())
        .with_context(|| format!("null or invalid function pointer {fptr}"))?;
    f.typed::<P, R>(&*store)?.call(store, args)
}

/// `malloc` from the host. On the main thread the glue brackets allocator calls with
/// `rbxJspiJsAllocatorEnter/Leave`, so we do too.
pub fn host_malloc(store: &mut impl AsContextMut<Data = Ctx>, n: u32) -> wasmtime::Result<u32> {
    let (ex, main) = {
        let c = store.as_context_mut();
        (c.data().ex()?, c.data().is_main)
    };
    if main {
        ex.alloc_enter.call(&mut *store, ())?;
    }
    let r = ex.malloc.call(&mut *store, n);
    if main {
        ex.alloc_leave.call(&mut *store, ())?;
    }
    r
}

/// `free` from the host (see [`host_malloc`]).
pub fn host_free(store: &mut impl AsContextMut<Data = Ctx>, p: u32) -> wasmtime::Result<()> {
    let (ex, main) = {
        let c = store.as_context_mut();
        (c.data().ex()?, c.data().is_main)
    };
    if main {
        ex.alloc_enter.call(&mut *store, ())?;
    }
    let r = ex.free.call(&mut *store, p);
    if main {
        ex.alloc_leave.call(&mut *store, ())?;
    }
    r
}

/// `realloc` from the host (see [`host_malloc`]).
pub fn host_realloc(
    store: &mut impl AsContextMut<Data = Ctx>,
    p: u32,
    n: u32,
) -> wasmtime::Result<u32> {
    let (ex, main) = {
        let c = store.as_context_mut();
        (c.data().ex()?, c.data().is_main)
    };
    if main {
        ex.alloc_enter.call(&mut *store, ())?;
    }
    let r = ex.realloc.call(&mut *store, (p, n));
    if main {
        ex.alloc_leave.call(&mut *store, ())?;
    }
    r
}

/// Copy `data` into a fresh `malloc` block.
pub fn host_alloc_bytes(
    store: &mut impl AsContextMut<Data = Ctx>,
    data: &[u8],
) -> wasmtime::Result<u32> {
    let p = host_malloc(store, u32::try_from(data.len().max(1))?)?;
    if p == 0 {
        wasmtime::bail!("malloc({}) failed", data.len());
    }
    store.as_context_mut().data().rt.mem.write_bytes(p, data)?;
    Ok(p)
}

/// `stringToNewUTF8`: NUL-terminated copy in a fresh `malloc` block.
pub fn host_alloc_cstr(
    store: &mut impl AsContextMut<Data = Ctx>,
    s: &str,
) -> wasmtime::Result<u32> {
    let mut v = Vec::with_capacity(s.len() + 1);
    v.extend_from_slice(s.as_bytes());
    v.push(0);
    host_alloc_bytes(store, &v)
}

/// Run `store`'s event loop until it is terminated, the thread exits, or `deadline` passes.
///
/// The main thread also drives `main_loop_iteration` here once the engine called
/// `schedule_main_loop`, at most once per millisecond like the glue's `MessageChannel` loop.
pub fn event_loop(store: &mut Store<Ctx>, deadline: Option<Instant>) -> wasmtime::Result<()> {
    let queue = store.data().queue.clone();
    let mut last_iter = Instant::now();
    let mut iterations: u64 = 0;
    let mut last_report = Instant::now();
    loop {
        if store.data().rt.exiting.load(Ordering::Relaxed) {
            return Ok(());
        }
        if store.data().main_loop() {
            // Drain everything already queued, and wait on the queue's condvar until the next
            // 1 ms tick so incoming input/network/mailbox tasks wake the main thread immediately
            // instead of sleeping blindly.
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
            let ex = store.data().ex()?;
            let r = {
                let _span =
                    tracing::trace_span!(target: "charon::prof", "main_loop_iteration").entered();
                ex.main_loop_iteration.call(&mut *store, ())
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

fn run_task(store: &mut Store<Ctx>, task: Task) -> wasmtime::Result<()> {
    let _span = tracing::trace_span!(target: "charon::prof", "event_task").entered();
    let r = task(store);
    handle_call(store, "event task", r).map(|_| ())
}

/// Whether this pthread has exited (`_emscripten_thread_exit` clears the thread pointer).
fn thread_gone(store: &mut Store<Ctx>) -> bool {
    let Ok(ex) = store.data().ex() else {
        return false;
    };
    matches!(
        ex.globals
            .get(globals::THREAD_PTR)
            .map(|g| g.get(&mut *store)),
        Some(Val::I32(0))
    )
}
