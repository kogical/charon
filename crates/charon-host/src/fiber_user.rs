//! Same-thread user-space stackful fibers for the LLVM AOT backend using `corosensei`.
//!
//! Replaces OS-thread worker pools and kernel `park`/`unpark` handoffs (~16 µs per transfer,
//! ~14 µs per create) with ~30 ns user-space stack switches on the owning OS thread, reusing
//! pooled 2 MiB stacks with hardware guard pages.

use std::cell::{Cell, RefCell};
use std::sync::Mutex;

use corosensei::stack::{DefaultStack, Stack, StackPointer};
use corosensei::{Coroutine, CoroutineResult, Yielder};
use wasmtime::error::Context as _;

use crate::backend::{EngineBackend, HostCx};
use crate::fiber::FiberKilled;
use crate::gpu::FastMap;
use crate::runtime::{Runtime, globals};

/// Stack size per user-space fiber (2 MiB virtual; Linux faults physical pages lazily).
const FIBER_STACK_BYTES: usize = 2 << 20;
/// Maximum idle stacks kept per OS thread pool.
const MAX_LOCAL_STACKS: usize = 64;
/// Maximum idle stacks kept in the shared fallback pool.
const MAX_GLOBAL_STACKS: usize = 128;
/// Shards for parked fiber lookup (avoids cross-thread mutex contention).
const SHARDS: usize = 16;

static GLOBAL_STACKS: Mutex<Vec<DefaultStack>> = Mutex::new(Vec::new());

thread_local! {
    static LOCAL_STACKS: RefCell<Vec<DefaultStack>> = const { RefCell::new(Vec::new()) };
    /// Pointer to the active coroutine's `Yielder` when executing inside a user-space fiber,
    /// or null when executing on the OS thread's root stack.
    static ACTIVE_YIELDER: Cell<*const Yielder<ResumeMsg, YieldCmd>> = const { Cell::new(std::ptr::null()) };
    /// Unique non-zero ID for this OS thread (for same-thread 3-global fast-path switching).
    static THREAD_ID: u64 = {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    };
}

fn current_tid() -> u64 {
    THREAD_ID.with(|&id| id)
}

/// Pooled stack wrapper: returns its underlying `DefaultStack` to the thread-local / global pool
/// on drop instead of calling `munmap`.
struct PooledStack(Option<DefaultStack>);

impl PooledStack {
    fn acquire() -> wasmtime::Result<Self> {
        if let Some(s) = LOCAL_STACKS.with(|p| p.borrow_mut().pop()) {
            return Ok(Self(Some(s)));
        }
        if let Some(s) = Runtime::lock(&GLOBAL_STACKS).pop() {
            return Ok(Self(Some(s)));
        }
        let s = DefaultStack::new(FIBER_STACK_BYTES)
            .map_err(|e| wasmtime::format_err!("alloc fiber stack: {e}"))?;
        Ok(Self(Some(s)))
    }
}

impl Drop for PooledStack {
    fn drop(&mut self) {
        if let Some(s) = self.0.take() {
            let leftover = LOCAL_STACKS.with(|p| {
                let mut v = p.borrow_mut();
                if v.len() < MAX_LOCAL_STACKS {
                    v.push(s);
                    None
                } else {
                    Some(s)
                }
            });
            if let Some(s) = leftover {
                let mut g = Runtime::lock(&GLOBAL_STACKS);
                if g.len() < MAX_GLOBAL_STACKS {
                    g.push(s);
                }
            }
        }
    }
}

/// Non-owning `Copy` stack handle passed to `corosensei::Coroutine` while [`UserFiber`] owns the
/// backing [`PooledStack`]. This lets `kill_and_recycle` skip `corosensei`'s forced DWARF unwind
/// (~6 µs) via `mem::forget(coro)` when the fiber has no Rust `Drop` frames on its stack, while
/// returning the 2 MiB `DefaultStack` directly to the local pool in ~5 ns.
#[derive(Clone, Copy)]
struct RawStack {
    base: StackPointer,
    limit: StackPointer,
}

// SAFETY: `RawStack` points into the backing `DefaultStack` owned by the enclosing `UserFiber`,
// which always disposes of `coro` before dropping `stack`.
unsafe impl Stack for RawStack {
    fn base(&self) -> StackPointer {
        self.base
    }

    fn limit(&self) -> StackPointer {
        self.limit
    }
}

enum ResumeMsg {
    Start,
    Value(u32),
    Die,
}

enum YieldCmd {
    Transfer {
        from: u32,
        to: u32,
    },
    Create {
        caller_id: u32,
        stack: u32,
        limit: u32,
        func: u32,
        arg: u32,
    },
}

/// Most globals a module may have for [`FiberGlobals`]. Engine builds add TLS-derived globals
/// over time (22 in 0.750); `Exports::from_llvm` rejects a module above this instead of
/// silently truncating the snapshot.
pub(crate) const MAX_GLOBALS: usize = 64;

/// Saved Wasm TLS globals for a suspended fiber (fast 3-word stack slice + full snapshot if
/// ever migrated across OS threads).
struct FiberGlobals {
    owner_tid: u64,
    stack_ptr: u64,
    stack_end: u64,
    stack_base: u64,
    all: [u64; MAX_GLOBALS],
    count: usize,
}

impl FiberGlobals {
    #[inline]
    fn save(module: &charon_llvm::LoadedModule) -> Self {
        let ptr = module.thread_globals_ptr();
        let n = module.num_globals();
        debug_assert!(n <= MAX_GLOBALS, "checked in Exports::from_llvm");
        let n = n.min(MAX_GLOBALS);
        let mut all = [0u64; MAX_GLOBALS];
        // SAFETY: `ptr` points to `num_globals` thread-local `u64` slots.
        unsafe {
            std::ptr::copy_nonoverlapping(ptr, all.as_mut_ptr(), n);
        }
        Self {
            owner_tid: current_tid(),
            stack_ptr: all[globals::STACK_POINTER],
            stack_end: all[globals::STACK_END],
            stack_base: all[globals::STACK_BASE],
            all,
            count: n,
        }
    }

    #[inline]
    fn restore(&self, module: &charon_llvm::LoadedModule) {
        let ptr = module.thread_globals_ptr();
        // SAFETY: `ptr` points to `num_globals` thread-local `u64` slots.
        unsafe {
            if self.owner_tid == current_tid() {
                ptr.add(globals::STACK_POINTER).write(self.stack_ptr);
                ptr.add(globals::STACK_END).write(self.stack_end);
                ptr.add(globals::STACK_BASE).write(self.stack_base);
            } else {
                std::ptr::copy_nonoverlapping(self.all.as_ptr(), ptr, self.count);
            }
        }
    }
}

struct UserFiber {
    coro: Option<Coroutine<ResumeMsg, YieldCmd, (), RawStack>>,
    /// Backing 2 MiB guard-paged stack; always dropped *after* `coro` is disposed of.
    #[allow(dead_code)]
    stack: PooledStack,
    saved: FiberGlobals,
    /// Number of active `call_llvm_guarded` Rust host frames on this fiber's coroutine stack.
    /// Zero means abandoning the fiber needs no DWARF unwind.
    nested_rust_frames: u32,
}

impl Drop for UserFiber {
    fn drop(&mut self) {
        if let Some(coro) = self.coro.take()
            && !coro.done()
            && self.nested_rust_frames == 0
        {
            std::mem::forget(coro);
        }
    }
}

// SAFETY: A suspended Wasm fiber holds only its native stack frames (referencing shared linear
// memory) and `FiberGlobals` (plain `u64` values); `ACTIVE_YIELDER` and `TLS_CTX` are cleared or
// rebound per OS thread before any resume.
unsafe impl Send for UserFiber {}

/// Sharded map of parked user-space fibers owned by [`crate::fiber::Fibers`].
pub(crate) struct UserFibers {
    shards: [Mutex<FastMap<UserFiber>>; SHARDS],
}

impl std::fmt::Debug for UserFibers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserFibers").finish_non_exhaustive()
    }
}

impl Default for UserFibers {
    fn default() -> Self {
        Self {
            shards: std::array::from_fn(|_| Mutex::new(FastMap::default())),
        }
    }
}

impl UserFibers {
    #[inline]
    fn shard(&self, id: u32) -> &Mutex<FastMap<UserFiber>> {
        &self.shards[((id >> 4) as usize) & (SHARDS - 1)]
    }

    #[inline]
    fn park(&self, id: u32, fiber: UserFiber) {
        if Runtime::lock(self.shard(id)).insert(id, fiber).is_some() {
            tracing::warn!("user fiber {id:#x} parked twice; older context dropped");
        }
    }

    #[inline]
    fn take(&self, id: u32) -> wasmtime::Result<UserFiber> {
        Runtime::lock(self.shard(id))
            .remove(&id)
            .with_context(|| format!("resuming user fiber {id:#x}, which is not parked"))
    }
}

/// Spawn a new `corosensei` fiber executing `fiber_entry(caller_id, func, arg)` on a pooled stack.
fn spawn_user_fiber(
    rt: &'static Runtime,
    module: &charon_llvm::LoadedModule,
    caller_id: u32,
    stack_top: u32,
    stack_limit: u32,
    func: u32,
    arg: u32,
) -> wasmtime::Result<UserFiber> {
    let pooled = PooledStack::acquire()?;
    let raw_stack = {
        let s = pooled.0.as_ref().expect("pooled stack present");
        RawStack {
            base: s.base(),
            limit: s.limit(),
        }
    };
    let ex = rt
        .llvm_exports
        .as_ref()
        .context("llvm exports missing for user fiber")?;
    // Extract raw function pointers as `usize` so the coroutine closure captures ONLY `Copy`
    // values (zero `Drop` state on the coroutine stack, enabling zero-unwind fast discard).
    let crate::backend::WasmFunc::Llvm(p_limits, _) = ex.set_stack_limits else {
        unreachable!()
    };
    let crate::backend::WasmFunc::Llvm(p_sp, _) = ex.set_stack_ptr else {
        unreachable!()
    };
    let crate::backend::WasmFunc::Llvm(p_entry, _) = ex.fiber_entry else {
        unreachable!()
    };
    let p_limits = p_limits as usize;
    let p_sp = p_sp as usize;
    let p_entry = p_entry as usize;

    // Inherit current thread's globals and initialize this fiber's Wasm stack bounds.
    let mut saved = FiberGlobals::save(module);
    saved.stack_ptr = u64::from(stack_top);
    saved.stack_base = u64::from(stack_top);
    saved.stack_end = u64::from(stack_limit);
    saved.all[globals::STACK_POINTER] = u64::from(stack_top);
    saved.all[globals::STACK_BASE] = u64::from(stack_top);
    saved.all[globals::STACK_END] = u64::from(stack_limit);

    let coro = Coroutine::with_stack(raw_stack, move |yielder, first_msg| {
        if matches!(first_msg, ResumeMsg::Die) {
            return;
        }
        let prev = ACTIVE_YIELDER.with(|cell| cell.replace(std::ptr::from_ref(yielder)));
        let res = charon_llvm::catch_wasm_any::<wasmtime::Error, _, _>(|| {
            // SAFETY: `p_limits`, `p_sp`, `p_entry` are validated LLVM exports living for `'static`.
            unsafe {
                let f_limits: unsafe extern "C-unwind" fn(u32, u32) =
                    std::mem::transmute(p_limits as *const std::ffi::c_void);
                let f_sp: unsafe extern "C-unwind" fn(u32) =
                    std::mem::transmute(p_sp as *const std::ffi::c_void);
                let f_entry: unsafe extern "C-unwind" fn(u32, u32, u32) =
                    std::mem::transmute(p_entry as *const std::ffi::c_void);
                f_limits(stack_top, stack_limit);
                f_sp(stack_top);
                f_entry(caller_id, func, arg);
            }
        });
        ACTIVE_YIELDER.with(|cell| cell.set(prev));
        match res {
            Ok(()) => {}
            Err(Ok(e)) if e.root_cause().downcast_ref::<FiberKilled>().is_some() => {}
            Err(Ok(e))
                if matches!(
                    e.downcast_ref::<crate::runtime::Unwind>(),
                    Some(crate::runtime::Unwind::Unwind)
                ) => {}
            Err(Ok(e))
                if matches!(
                    e.downcast_ref::<crate::runtime::Unwind>(),
                    Some(crate::runtime::Unwind::Exit(_))
                ) =>
            {
                rt.exiting.store(true, std::sync::atomic::Ordering::SeqCst);
                rt.main_queue.terminate();
            }
            Err(Ok(e)) => tracing::error!("user fiber died: {e:?}"),
            Err(Err(e)) => tracing::error!("user fiber trap: {e:#}"),
        }
    });

    Ok(UserFiber {
        coro: Some(coro),
        stack: pooled,
        saved,
        nested_rust_frames: 0,
    })
}

/// Suspend the currently running user-space coroutine with `cmd` and return the resumed value.
#[inline]
fn suspend_current(
    yielder: *const Yielder<ResumeMsg, YieldCmd>,
    cmd: YieldCmd,
) -> wasmtime::Result<i32> {
    // Clear ACTIVE_YIELDER while control returns to the root trampoline.
    ACTIVE_YIELDER.with(|cell| cell.set(std::ptr::null()));
    // SAFETY: `yielder` is the active coroutine's live `Yielder`.
    let msg = unsafe { (*yielder).suspend(cmd) };
    ACTIVE_YIELDER.with(|cell| cell.set(yielder));
    match msg {
        ResumeMsg::Value(v) => Ok(v as i32),
        ResumeMsg::Start => Ok(0),
        ResumeMsg::Die => Err(FiberKilled.into()),
    }
}

/// Dispose of a finished/killed coroutine and return its `PooledStack` to the pool.
///
/// When `nested_rust_frames == 0` (zero Rust `call_llvm_guarded` frames on the coroutine stack),
/// skips DWARF unwinding completely (~5 ns vs ~6 µs). Otherwise falls back to `ResumeMsg::Die`.
fn kill_and_recycle(mut fiber: UserFiber, module: &charon_llvm::LoadedModule) {
    if let Some(mut coro) = fiber.coro.take()
        && !coro.done()
    {
        if fiber.nested_rust_frames == 0 {
            std::mem::forget(coro);
        } else {
            let caller_globals = FiberGlobals::save(module);
            let prev_yielder = ACTIVE_YIELDER.with(|c| c.replace(std::ptr::null()));
            let prev_depth = crate::backend::reentrant_depth();
            crate::backend::set_reentrant_depth(fiber.nested_rust_frames);
            fiber.saved.restore(module);
            let _ = coro.resume(ResumeMsg::Die);
            crate::backend::set_reentrant_depth(prev_depth);
            ACTIVE_YIELDER.with(|c| c.set(prev_yielder));
            caller_globals.restore(module);
            drop(coro);
        }
    }
    drop(fiber);
}

/// Symmetric trampoline loop running on the OS thread's root stack until a fiber transfers back
/// to `root_id`.
fn run_trampoline(
    rt: &'static Runtime,
    module: &charon_llvm::LoadedModule,
    root_id: u32,
    mut current: UserFiber,
    mut next_msg: ResumeMsg,
) -> wasmtime::Result<i32> {
    let root_globals = FiberGlobals::save(module);
    let root_depth = crate::backend::reentrant_depth();
    loop {
        current.saved.restore(module);
        crate::backend::set_reentrant_depth(current.nested_rust_frames);
        let res = current
            .coro
            .as_mut()
            .expect("active user fiber missing coroutine")
            .resume(next_msg);
        current.nested_rust_frames = crate::backend::reentrant_depth();
        crate::backend::set_reentrant_depth(root_depth);
        current.saved = FiberGlobals::save(module);

        match res {
            CoroutineResult::Yield(YieldCmd::Transfer { from, to }) => {
                if from != 0 {
                    rt.fibers.user.park(from, current);
                } else {
                    // Dying fiber: unwind cleanly and recycle its 2 MiB stack.
                    kill_and_recycle(current, module);
                }
                if to == root_id {
                    root_globals.restore(module);
                    return Ok(from as i32);
                }
                current = rt.fibers.user.take(to)?;
                next_msg = ResumeMsg::Value(from);
            }
            CoroutineResult::Yield(YieldCmd::Create {
                caller_id,
                stack,
                limit,
                func,
                arg,
            }) => {
                // Park the calling fiber under `caller_id` and immediately step the new fiber.
                rt.fibers.user.park(caller_id, current);
                // Restore caller's globals before spawning so `spawn_user_fiber` inherits them.
                current = spawn_user_fiber(rt, module, caller_id, stack, limit, func, arg)?;
                next_msg = ResumeMsg::Start;
            }
            CoroutineResult::Return(()) => {
                drop(current);
                root_globals.restore(module);
                return Ok(0);
            }
        }
    }
}

/// LLVM backend fast-path for `__asyncjs__create_suspended_fiber_js`.
pub(crate) fn create_suspended(
    c: &mut HostCx<'_>,
    id: u32,
    stack: u32,
    limit: u32,
    func: u32,
    arg: u32,
) -> wasmtime::Result<i32> {
    let yielder = ACTIVE_YIELDER.with(Cell::get);
    if !yielder.is_null() {
        return suspend_current(
            yielder,
            YieldCmd::Create {
                caller_id: id,
                stack,
                limit,
                func,
                arg,
            },
        );
    }
    let rt = c.data().rt;
    let EngineBackend::Llvm { module } = &rt.backend else {
        wasmtime::bail!("user fibers only supported on LLVM backend");
    };
    let fiber = spawn_user_fiber(rt, module, id, stack, limit, func, arg)?;
    run_trampoline(rt, module, id, fiber, ResumeMsg::Start)
}

/// LLVM backend fast-path for `__asyncjs__fiber_transfer_js`.
pub(crate) fn transfer(c: &mut HostCx<'_>, from: u32, to: u32) -> wasmtime::Result<i32> {
    if from == to {
        return Ok(0);
    }
    let yielder = ACTIVE_YIELDER.with(Cell::get);
    if !yielder.is_null() {
        return suspend_current(yielder, YieldCmd::Transfer { from, to });
    }
    let rt = c.data().rt;
    let EngineBackend::Llvm { module } = &rt.backend else {
        wasmtime::bail!("user fibers only supported on LLVM backend");
    };
    let target = rt.fibers.user.take(to)?;
    run_trampoline(rt, module, from, target, ResumeMsg::Value(from))
}

/// LLVM backend fast-path for `fiber_destroy_js`.
pub(crate) fn destroy(c: &mut HostCx<'_>, id: u32) -> wasmtime::Result<()> {
    let rt = c.data().rt;
    let EngineBackend::Llvm { module } = &rt.backend else {
        wasmtime::bail!("user fibers only supported on LLVM backend");
    };
    let fiber = rt.fibers.user.take(id)?;
    kill_and_recycle(fiber, module);
    Ok(())
}
