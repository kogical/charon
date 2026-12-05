//! JSPI fibers (`__asyncjs__create_suspended_fiber_js`, `__asyncjs__fiber_transfer_js`,
//! `fiber_destroy_js`) as OS threads handing a baton to each other. See `docs/architecture.md`,
//! "Fibers".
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

use std::sync::{Arc, Condvar, Mutex, mpsc};

use wasmtime::error::Context as _;
use wasmtime::{AsContextMut, Mutability, Store, Val};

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

/// Reusable one-shot rendezvous slot per thread/fiber, avoiding a heap-allocated `mpsc::channel`
/// on every fiber transfer (~5,000/s).
#[derive(Default)]
struct Slot {
    value: Mutex<Option<Resume>>,
    cv: Condvar,
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slot").finish_non_exhaustive()
    }
}

impl Slot {
    fn send(&self, v: Resume) {
        let mut g = Runtime::lock(&self.value);
        *g = Some(v);
        self.cv.notify_one();
    }

    fn wait(&self) -> wasmtime::Result<i32> {
        let mut g = Runtime::lock(&self.value);
        while g.is_none() {
            g = self
                .cv
                .wait(g)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        match g.take() {
            Some(Resume::Value(v)) => Ok(v as i32),
            Some(Resume::Die) | None => Err(FiberKilled.into()),
        }
    }
}

fn thread_slot() -> Arc<Slot> {
    std::thread_local! {
        static SLOT: Arc<Slot> = Arc::new(Slot::default());
    }
    SLOT.with(Arc::clone)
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
    idle: Mutex<Vec<mpsc::Sender<Job>>>,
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
}

/// Block the calling context until something resumes it.
fn wait(slot: &Slot) -> wasmtime::Result<i32> {
    slot.wait()
}

/// Plain values of every mutable global the fiber inherits from its thread.
fn thread_globals(mut store: impl AsContextMut<Data = Ctx>) -> wasmtime::Result<Vec<(usize, Val)>> {
    let mut store = store.as_context_mut();
    let ex = store.data().ex()?;
    let mut out = Vec::new();
    for (i, g) in ex.globals.iter().enumerate() {
        if matches!(
            i,
            globals::STACK_POINTER | globals::STACK_END | globals::STACK_BASE
        ) || g.ty(&store).mutability() != Mutability::Var
        {
            continue;
        }
        let v = g.get(&mut store);
        if matches!(v, Val::I32(_) | Val::I64(_) | Val::F32(_) | Val::F64(_)) {
            out.push((i, v));
        }
    }
    Ok(out)
}

struct Spawn {
    id: u32,
    stack: u32,
    limit: u32,
    func: u32,
    arg: u32,
    globals: Vec<(usize, Val)>,
}

/// A fiber to run, with the owning engine thread's context.
struct Job {
    queue: Arc<Queue>,
    is_main: bool,
    shared: Arc<ThreadShared>,
    name: String,
    spawn: Spawn,
}

fn run_fiber(store: &mut Store<Ctx>, s: Spawn) -> wasmtime::Result<()> {
    let ex = store.data().ex()?;
    for (i, v) in s.globals {
        ex.globals[i].set(&mut *store, v)?;
    }
    ex.set_stack_limits.call(&mut *store, (s.stack, s.limit))?;
    ex.set_stack_ptr.call(&mut *store, s.stack)?;
    let r = ex.fiber_entry.call(&mut *store, (s.id, s.func, s.arg));
    handle_call(store, "fiber_entry", r)?;
    tracing::debug!("[{}] fiber returned", store.data().name);
    Ok(())
}

/// A fiber worker: runs one fiber after another on the same OS thread and store. A fiber's
/// complete state is its globals (copied in by every job) and its stack in linear memory, so a
/// store whose fiber ended (returned, or unwound with [`FiberKilled`]) is as good as new. This
/// replaces a thread spawn and an instantiation per fiber with a channel send.
fn worker(rt: &Arc<Runtime>, mut job: Job) {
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
        let (tx, rx) = mpsc::channel();
        {
            let mut idle = Runtime::lock(&rt.fibers.idle);
            if idle.len() >= MAX_IDLE_WORKERS {
                return;
            }
            idle.push(tx);
        }
        match rx.recv() {
            Ok(next) => job = next,
            Err(_) => return,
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
        let Some(tx) = Runtime::lock(&d.rt.fibers.idle).pop() else {
            break;
        };
        match tx.send(job) {
            Ok(()) => return Ok(()),
            Err(mpsc::SendError(j)) => job = j,
        }
    }
    let rt = d.rt.clone();
    std::thread::Builder::new()
        .name("em-fiber".into())
        .stack_size(THREAD_STACK)
        .spawn(move || worker(&rt, job))?;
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
        tracing::debug!(
            "[{}] fiber create (id={id:#x} stack={stack:#x} limit={limit:#x} fn={func} arg={arg:#x})",
            c.data().name
        );
        let globals = thread_globals(&mut c)?;
        let rt = c.data().rt.clone();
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
        if from == to {
            return Ok(0);
        }
        let rt = c.data().rt.clone();
        let rx = (from != 0).then(|| rt.fibers.park(from));
        rt.fibers.resume(to, Resume::Value(from))?;
        match rx {
            Some(rx) => wait(&rx),
            // Nothing can resume this context again; the glue just drops its stack.
            None => Err(FiberKilled.into()),
        }
    });
    imp!(r, "fiber_destroy_js", |c, id: u32| {
        c.data().rt.fibers.resume(id, Resume::Die)
    });
    Ok(())
}
