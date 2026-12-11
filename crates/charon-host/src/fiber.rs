//! JSPI fibers (`__asyncjs__create_suspended_fiber_js`, `__asyncjs__fiber_transfer_js`,
//! `fiber_destroy_js`) as OS threads handing a baton to each other. See
//! `docs/host/threads-and-fibers.md`.
//!
//! The glue keeps `resumptions[id]`: the continuation of whichever context last parked under
//! `id`. `create(id, sp, limit, fn, arg)` parks the caller under `id` and starts
//! `fiber_entry(id, fn, arg)` on a new stack; `fiber_entry` immediately parks the new fiber under
//! its own id (an address on its stack) and resumes `id` with that id, so `create` returns the new
//! fiber's id. `transfer(from, to)` parks the caller under `from` and resumes `to` with `from`.
//! `destroy(id)` resumes `id` with 0, which makes `fiber_entry` hit `unreachable`; the glue
//! swallows that trap.
//!
//! Natively each fiber runs on a pooled worker: an OS thread with its own store and instance. It gets the owning
//! thread's globals (TLS base, thread pointer, ...) and its own stack pointer and limits. Exactly
//! one context of an engine thread runs at a time: a parked context blocks on a channel until it
//! is resumed. A destroyed fiber is resumed with [`FiberKilled`], which unwinds it without running
//! more wasm, like the trap in the browser.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::Thread;

use wasmtime::error::Context as _;
use wasmtime::{AsContextMut, Mutability, Val};

use crate::backend::{AsHostCx, EngineBackend, HostCx, HostStore};
use crate::gpu::FastMap;
use crate::imp;
use crate::imports::Reg;
use crate::runtime::{
    Ctx, Queue, Runtime, THREAD_STACK, ThreadShared, globals, handle_call, instantiate,
};

enum Resume {
    Value(u32),
    Die,
}

/// Encodings for [`Slot::state`]: `0` = empty, `1` = destroyed, `(1 << 32) | v` = resumed with `v`.
const SLOT_EMPTY: u64 = 0;
const SLOT_DIE: u64 = 1;
const SLOT_VALUE_TAG: u64 = 1 << 32;

/// Spin iterations before falling back to `thread::park` on a fiber handoff.
const SPIN_LIMIT: u32 = 64;

/// Reusable lock-free one-shot rendezvous slot per thread/fiber, avoiding a heap-allocated channel
/// and mutex/condvar lock traffic on every fiber transfer (~5,000/s).
struct Slot {
    state: AtomicU64,
    thread: Thread,
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slot").finish_non_exhaustive()
    }
}

impl Slot {
    fn new() -> Self {
        Self {
            state: AtomicU64::new(SLOT_EMPTY),
            thread: std::thread::current(),
        }
    }

    fn send(&self, v: Resume) {
        let encoded = match v {
            Resume::Value(v) => SLOT_VALUE_TAG | u64::from(v),
            Resume::Die => SLOT_DIE,
        };
        self.state.store(encoded, Ordering::Release);
        self.thread.unpark();
    }

    fn take(&self, s: u64) -> wasmtime::Result<i32> {
        self.state.store(SLOT_EMPTY, Ordering::Relaxed);
        if s == SLOT_DIE {
            Err(FiberKilled.into())
        } else {
            Ok((s & 0xffff_ffff) as u32 as i32)
        }
    }

    fn wait(&self) -> wasmtime::Result<i32> {
        for _ in 0..SPIN_LIMIT {
            let s = self.state.load(Ordering::Acquire);
            if s != SLOT_EMPTY {
                return self.take(s);
            }
            std::hint::spin_loop();
        }
        loop {
            let s = self.state.load(Ordering::Acquire);
            if s != SLOT_EMPTY {
                return self.take(s);
            }
            std::thread::park();
        }
    }
}

fn thread_slot() -> Arc<Slot> {
    std::thread_local! {
        static SLOT: Arc<Slot> = Arc::new(Slot::new());
    }
    SLOT.with(Arc::clone)
}

enum IdleState {
    Empty,
    Job(Job),
    Closed,
}

/// Reusable rendezvous slot for an idle pooled worker, avoiding a fresh `mpsc::channel`
/// allocation every time a fiber finishes.
struct IdleSlot {
    state: Mutex<IdleState>,
    cv: Condvar,
}

impl std::fmt::Debug for IdleSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdleSlot").finish_non_exhaustive()
    }
}

impl IdleSlot {
    fn new() -> Self {
        Self {
            state: Mutex::new(IdleState::Empty),
            cv: Condvar::new(),
        }
    }

    fn send(&self, job: Job) -> Result<(), Job> {
        let mut g = Runtime::lock(&self.state);
        if matches!(*g, IdleState::Closed) {
            return Err(job);
        }
        *g = IdleState::Job(job);
        self.cv.notify_one();
        Ok(())
    }

    fn wait(&self) -> Option<Job> {
        let mut g = Runtime::lock(&self.state);
        while matches!(*g, IdleState::Empty) {
            g = self
                .cv
                .wait(g)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        match std::mem::replace(&mut *g, IdleState::Empty) {
            IdleState::Job(job) => Some(job),
            IdleState::Closed => {
                *g = IdleState::Closed;
                None
            }
            IdleState::Empty => unreachable!(),
        }
    }

    fn close(&self) {
        let mut g = Runtime::lock(&self.state);
        *g = IdleState::Closed;
        self.cv.notify_one();
    }
}

/// A fiber was destroyed (or abandoned) while parked; its OS thread unwinds and exits.
#[derive(Debug)]
pub struct FiberKilled;

impl std::fmt::Display for FiberKilled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("fiber destroyed")
    }
}

impl std::error::Error for FiberKilled {}

/// Idle fiber workers kept for reuse; more than this many exit instead.
const MAX_IDLE_WORKERS: usize = 512;

/// Parked fiber contexts, by fiber id (`resumptions` in the glue), and the worker pool.
#[derive(Debug, Default)]
pub struct Fibers {
    parked: Mutex<FastMap<Arc<Slot>>>,
    /// Idle workers: OS threads with an instantiated store, waiting for their next fiber.
    idle: Mutex<Vec<Arc<IdleSlot>>>,
    /// Cached indices of mutable non-stack numeric globals inherited by fibers.
    mutable_globals: OnceLock<Vec<usize>>,
    /// Same-thread user-space `corosensei` fibers (used by the LLVM backend).
    pub(crate) user: crate::fiber_user::UserFibers,
}

impl Drop for Fibers {
    fn drop(&mut self) {
        let idle = self
            .idle
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for slot in idle.drain(..) {
            slot.close();
        }
    }
}

impl Fibers {
    fn park(&self, id: u32) -> Arc<Slot> {
        let slot = thread_slot();
        if Runtime::lock(&self.parked)
            .insert(id, Arc::clone(&slot))
            .is_some()
        {
            tracing::warn!("fiber {id:#x} parked twice; the older context is lost");
        }
        slot
    }

    fn resume(&self, id: u32, how: Resume) -> wasmtime::Result<()> {
        let slot = Runtime::lock(&self.parked)
            .remove(&id)
            .with_context(|| format!("resuming fiber {id:#x}, which is not parked"))?;
        slot.send(how);
        Ok(())
    }

    /// Park the caller under `from` and resume `to` in a single lock acquisition.
    fn park_and_resume(&self, from: u32, to: u32, how: Resume) -> wasmtime::Result<Arc<Slot>> {
        let slot = thread_slot();
        let target = {
            let mut parked = Runtime::lock(&self.parked);
            let target = parked
                .remove(&to)
                .with_context(|| format!("resuming fiber {to:#x}, which is not parked"))?;
            if parked.insert(from, Arc::clone(&slot)).is_some() {
                tracing::warn!("fiber {from:#x} parked twice; the older context is lost");
            }
            target
        };
        target.send(how);
        Ok(slot)
    }
}

/// Block the calling context until something resumes it.
fn wait(slot: &Slot) -> wasmtime::Result<i32> {
    slot.wait()
}

#[derive(Clone)]
enum SavedGlobals {
    Wasmtime(Vec<(usize, Val)>),
    Llvm(Vec<(usize, u64)>),
}

/// Plain values of every mutable global the fiber inherits from its thread.
fn thread_globals(store: &mut impl AsHostCx) -> wasmtime::Result<SavedGlobals> {
    match store.as_host_cx() {
        HostCx::Wasmtime(mut s) => {
            let ex = s.data().ex()?;
            let rt = s.data().rt;
            let indices = rt.fibers.mutable_globals.get_or_init(|| {
                let mut out = Vec::new();
                for (i, g) in ex.globals.iter().enumerate() {
                    if matches!(
                        i,
                        globals::STACK_POINTER | globals::STACK_END | globals::STACK_BASE
                    ) || g.ty(&s).mutability() != Mutability::Var
                    {
                        continue;
                    }
                    let v = g.get(s.as_context_mut());
                    if matches!(v, Val::I32(_) | Val::I64(_) | Val::F32(_) | Val::F64(_)) {
                        out.push(i);
                    }
                }
                out
            });
            let mut out = Vec::with_capacity(indices.len());
            for &i in indices {
                out.push((i, ex.globals[i].get(s.as_context_mut())));
            }
            Ok(SavedGlobals::Wasmtime(out))
        }
        HostCx::Llvm(c) => {
            let EngineBackend::Llvm { module } = &c.rt.backend else {
                wasmtime::bail!("backend mismatch");
            };
            let n = module.num_globals();
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                if matches!(
                    i,
                    globals::STACK_POINTER | globals::STACK_END | globals::STACK_BASE
                ) {
                    continue;
                }
                out.push((i, module.get_global_u64(i)));
            }
            Ok(SavedGlobals::Llvm(out))
        }
    }
}

struct Spawn {
    id: u32,
    stack: u32,
    limit: u32,
    func: u32,
    arg: u32,
    globals: SavedGlobals,
}

/// A fiber to run, with the owning engine thread's context.
struct Job {
    queue: Arc<Queue>,
    is_main: bool,
    shared: Arc<ThreadShared>,
    name: String,
    spawn: Spawn,
}

fn run_fiber(store: &mut HostStore, s: Spawn) -> wasmtime::Result<()> {
    let ex = store.data().ex()?;
    match (store.as_cx(), s.globals) {
        (HostCx::Wasmtime(mut sc), SavedGlobals::Wasmtime(vals)) => {
            for (i, v) in vals {
                ex.globals[i].set(sc.as_context_mut(), v)?;
            }
        }
        (HostCx::Llvm(c), SavedGlobals::Llvm(vals)) => {
            if let EngineBackend::Llvm { module } = &c.rt.backend {
                for (i, v) in vals {
                    module.set_global_u64(i, v);
                }
            }
        }
        _ => wasmtime::bail!("backend mismatch in run_fiber"),
    }
    ex.set_stack_limits.call(store, (s.stack, s.limit))?;
    ex.set_stack_ptr.call(store, s.stack)?;
    let r = ex.fiber_entry.call(store, (s.id, s.func, s.arg));
    handle_call(store, "fiber_entry", r)?;
    tracing::debug!("[{}] fiber returned", store.data().name);
    Ok(())
}

/// A fiber worker: runs one fiber after another on the same OS thread and store. A fiber's
/// complete state is its globals (copied in by every job) and its stack in linear memory, so a
/// store whose fiber ended (returned, or unwound with [`FiberKilled`]) is as good as new. This
/// replaces a thread spawn and an instantiation per fiber with a reusable slot handoff.
fn worker(rt: &'static Runtime, mut job: Job) {
    let mut store = match instantiate(
        rt,
        job.queue.clone(),
        job.is_main,
        job.shared.clone(),
        job.name.clone(),
    ) {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("[{}] fiber instantiation failed: {e:?}", job.name);
            return;
        }
    };
    let idle_slot = Arc::new(IdleSlot::new());
    loop {
        let d = store.data_mut();
        d.queue = job.queue;
        d.is_main = job.is_main;
        d.shared = job.shared;
        d.name = job.name;
        match run_fiber(&mut store, job.spawn) {
            Ok(()) => {}
            Err(e) if e.root_cause().downcast_ref::<FiberKilled>().is_some() => {
                tracing::debug!("[{}] fiber destroyed", store.data().name);
            }
            Err(e) => tracing::error!("[{}] fiber died: {e:?}", store.data().name),
        }
        {
            let mut idle = Runtime::lock(&rt.fibers.idle);
            if idle.len() >= MAX_IDLE_WORKERS {
                return;
            }
            idle.push(Arc::clone(&idle_slot));
        }
        match idle_slot.wait() {
            Some(next) => job = next,
            None => return,
        }
    }
}

fn spawn_fiber(owner: &Ctx, spawn: Spawn) -> wasmtime::Result<()> {
    let d = owner;
    let name = format!("{}/f{:x}", d.name.split('/').next().unwrap_or(""), spawn.id);
    let mut job = Job {
        queue: d.queue.clone(),
        is_main: d.is_main,
        shared: d.shared.clone(),
        name,
        spawn,
    };
    // Reuse an idle worker if there is one.
    loop {
        let Some(slot) = Runtime::lock(&d.rt.fibers.idle).pop() else {
            break;
        };
        match slot.send(job) {
            Ok(()) => return Ok(()),
            Err(j) => job = j,
        }
    }
    let rt = d.rt;
    std::thread::Builder::new()
        .name("em-fiber".into())
        .stack_size(THREAD_STACK)
        .spawn(move || worker(rt, job))?;
    Ok(())
}

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    imp!(r, "__asyncjs__create_suspended_fiber_js", |c,
                                                     id: u32,
                                                     stack: u32,
                                                     limit: u32,
                                                     func: u32,
                                                     arg: u32|
     -> i32 {
        if matches!(c.data().rt.backend, EngineBackend::Llvm { .. }) {
            return crate::fiber_user::create_suspended(&mut c, id, stack, limit, func, arg);
        }
        tracing::debug!(
            "[{}] fiber create (id={id:#x} stack={stack:#x} limit={limit:#x} fn={func} arg={arg:#x})",
            c.data().name
        );
        let globals = thread_globals(&mut c)?;
        let rt = c.data().rt;
        let rx = rt.fibers.park(id);
        spawn_fiber(
            c.data(),
            Spawn {
                id,
                stack,
                limit,
                func,
                arg,
                globals,
            },
        )?;
        wait(&rx)
    });
    imp!(r, "__asyncjs__fiber_transfer_js", |c,
                                             from: u32,
                                             to: u32|
     -> i32 {
        if matches!(c.data().rt.backend, EngineBackend::Llvm { .. }) {
            return crate::fiber_user::transfer(&mut c, from, to);
        }
        if from == to {
            return Ok(0);
        }
        let rt = c.data().rt;
        if from != 0 {
            let rx = rt.fibers.park_and_resume(from, to, Resume::Value(from))?;
            wait(&rx)
        } else {
            rt.fibers.resume(to, Resume::Value(0))?;
            // Nothing can resume this context again; the glue just drops its stack.
            Err(FiberKilled.into())
        }
    });
    imp!(r, "fiber_destroy_js", |c, id: u32| {
        if matches!(c.data().rt.backend, EngineBackend::Llvm { .. }) {
            return crate::fiber_user::destroy(&mut c, id);
        }
        c.data().rt.fibers.resume(id, Resume::Die)
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_pong_transfer_and_destroy() {
        let fibers = Arc::new(Fibers::default());
        let f2 = Arc::clone(&fibers);

        // Thread A parks under id 1, Thread B resumes 1 and ping-pongs with it.
        let slot_a = fibers.park(1);
        let handle = std::thread::spawn(move || {
            let mut last = 1u32;
            for _ in 0..1_000 {
                let rx = f2.park_and_resume(2, last, Resume::Value(2)).unwrap();
                last = rx.wait().unwrap() as u32;
                assert_eq!(last, 1);
            }
            // Kill thread A.
            f2.resume(1, Resume::Die).unwrap();
        });

        for _ in 0..1_000 {
            let from = slot_a.wait().unwrap() as u32;
            assert_eq!(from, 2);
            let rx = fibers.park_and_resume(1, 2, Resume::Value(1)).unwrap();
            assert!(Arc::ptr_eq(&rx, &slot_a));
        }
        let err = slot_a.wait().unwrap_err();
        assert!(err.root_cause().downcast_ref::<FiberKilled>().is_some());
        handle.join().unwrap();
    }

    /// What the running fiber does next.
    #[derive(Debug, Clone, Copy)]
    enum Cmd {
        /// `transfer(me, to)`: park me, resume `to` with my id.
        Transfer(u32),
        /// `destroy(id)`: resume `id` with [`Resume::Die`].
        Destroy(u32),
    }

    /// Something the running fiber saw, in the order they happen (one fiber runs at a time).
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Event {
        Woke { fiber: u32, from: u32 },
        TransferFailed { fiber: u32, to: u32 },
        Destroyed { fiber: u32, target: u32, ok: bool },
    }

    const FIBERS: u32 = 4;

    /// The glue's view: which fibers are parked, and who runs.
    fn model(cmds: &[Cmd]) -> (Vec<Event>, Vec<u32>) {
        let mut parked: Vec<u32> = (2..=FIBERS).collect();
        let mut running = 1;
        let mut log = vec![Event::Woke { fiber: 1, from: 0 }];
        let mut killed = Vec::new();
        for &c in cmds {
            match c {
                Cmd::Transfer(to) => {
                    if let Some(i) = parked.iter().position(|&p| p == to) {
                        parked[i] = running;
                        log.push(Event::Woke {
                            fiber: to,
                            from: running,
                        });
                        running = to;
                    } else {
                        log.push(Event::TransferFailed { fiber: running, to });
                    }
                }
                Cmd::Destroy(target) => {
                    let ok = parked
                        .iter()
                        .position(|&p| p == target)
                        .map(|i| parked.remove(i));
                    killed.extend(ok);
                    log.push(Event::Destroyed {
                        fiber: running,
                        target,
                        ok: ok.is_some(),
                    });
                }
            }
        }
        killed.extend(parked);
        killed.sort_unstable();
        (log, killed)
    }

    /// Runs `cmds` on real OS threads through the real [`Fibers`] and [`Slot`] handoff.
    fn run_real(cmds: &[Cmd]) -> Result<(Vec<Event>, Vec<u32>), String> {
        use std::collections::VecDeque;
        let fibers = Arc::new(Fibers::default());
        let script = Arc::new(Mutex::new(cmds.iter().copied().collect::<VecDeque<_>>()));
        let log = Arc::new(Mutex::new(Vec::new()));
        let killed = Arc::new(Mutex::new(Vec::new()));
        let parked = Arc::new(std::sync::Barrier::new(FIBERS as usize + 1));
        let (done_tx, done_rx) = std::sync::mpsc::channel();

        let threads: Vec<_> = (1..=FIBERS)
            .map(|id| {
                let (fibers, script, log, killed, parked, done_tx) = (
                    Arc::clone(&fibers),
                    Arc::clone(&script),
                    Arc::clone(&log),
                    Arc::clone(&killed),
                    Arc::clone(&parked),
                    done_tx.clone(),
                );
                std::thread::spawn(move || {
                    let slot = fibers.park(id);
                    parked.wait();
                    let mut woke = slot.wait();
                    loop {
                        let Ok(from) = woke else {
                            Runtime::lock(&killed).push(id);
                            return;
                        };
                        Runtime::lock(&log).push(Event::Woke {
                            fiber: id,
                            from: from as u32,
                        });
                        loop {
                            let next = Runtime::lock(&script).pop_front();
                            match next {
                                Some(Cmd::Transfer(to)) => {
                                    match fibers.park_and_resume(id, to, Resume::Value(id)) {
                                        Ok(slot) => {
                                            woke = slot.wait();
                                            break;
                                        }
                                        Err(_) => Runtime::lock(&log)
                                            .push(Event::TransferFailed { fiber: id, to }),
                                    }
                                }
                                Some(Cmd::Destroy(target)) => {
                                    let ok = fibers.resume(target, Resume::Die).is_ok();
                                    Runtime::lock(&log).push(Event::Destroyed {
                                        fiber: id,
                                        target,
                                        ok,
                                    });
                                }
                                None => {
                                    // Script done: destroy everyone still parked, then finish.
                                    for other in (1..=FIBERS).filter(|&o| o != id) {
                                        let _ = fibers.resume(other, Resume::Die);
                                    }
                                    let _ = done_tx.send(());
                                    return;
                                }
                            }
                        }
                    }
                })
            })
            .collect();

        parked.wait();
        fibers
            .resume(1, Resume::Value(0))
            .map_err(|e| e.to_string())?;
        done_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .map_err(|_| "deadlock: the script never finished".to_owned())?;
        for t in threads {
            t.join().map_err(|_| "a fiber thread panicked".to_owned())?;
        }
        let log = std::mem::take(&mut *Runtime::lock(&log));
        let mut killed = std::mem::take(&mut *Runtime::lock(&killed));
        killed.sort_unstable();
        Ok((log, killed))
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(1_000))]

        /// Model-based test: random transfer/destroy scripts across four OS-thread fibers must
        /// wake exactly the fiber the glue expects, with the caller's id, and every fiber left
        /// parked must die.
        #[test]
        fn random_handoffs_match_the_glue_model(
            // Ids 0 and 5 are never parked, so they exercise the error paths.
            script in proptest::collection::vec((proptest::bool::ANY, 0u32..=5), 0..=40),
        ) {
            let cmds: Vec<Cmd> = script
                .into_iter()
                .map(|(transfer, id)| if transfer { Cmd::Transfer(id) } else { Cmd::Destroy(id) })
                .collect();
            let real = run_real(&cmds).map_err(proptest::test_runner::TestCaseError::fail)?;
            proptest::prop_assert_eq!(real, model(&cmds));
        }
    }

    #[test]
    fn park_and_resume_missing_target_does_not_leak_caller() {
        let fibers = Fibers::default();
        assert!(fibers.park_and_resume(10, 99, Resume::Value(10)).is_err());
        assert!(!Runtime::lock(&fibers.parked).contains_key(&10));
    }
}
