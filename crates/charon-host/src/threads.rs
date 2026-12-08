//! pthreads, the main loop, timers, mailboxes and futex waits.
//!
//! Each `__pthread_create_js` becomes an OS thread with its own store and instance, initialised the
//! way the glue's worker `cmd: 1` (instantiate) and `cmd: 2` (run) messages do it.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use wasmtime::error::Context as _;

use crate::backend::{EngineBackend, HostStore};
use crate::imp;
use crate::imports::Reg;
use crate::runtime::{
    Queue, Runtime, Unwind, call_indirect_typed, event_loop, handle_call, instantiate,
};

/// OS stack for engine threads. Generous: wasm frames live here (see `MAX_WASM_STACK`).
pub const THREAD_STACK: usize = 64 << 20;

/// The glue's `nr()` / `checkMailbox`: process this thread's proxied work.
pub fn check_mailbox(store: &mut HostStore) -> wasmtime::Result<()> {
    let ex = store.data().ex()?;
    let r = ex.check_mailbox.call(store, ());
    handle_call(store, "_emscripten_check_mailbox", r).map(|_| ())
}

fn spawn_pthread(rt: &'static Runtime, ptr: u32, start: u32, arg: u32) -> wasmtime::Result<()> {
    let queue = Arc::new(Queue::default());
    Runtime::lock(&rt.threads).insert(ptr, queue.clone());
    std::thread::Builder::new()
        .name(format!("em-pthread-{ptr:x}"))
        .stack_size(THREAD_STACK)
        .spawn(move || {
            if let Err(e) = run_pthread(rt, queue, ptr, start, arg) {
                tracing::error!("pthread {ptr:#x} died: {e:?}");
            }
            Runtime::lock(&rt.threads).remove(&ptr);
        })?;
    Ok(())
}

fn run_pthread(
    rt: &'static Runtime,
    queue: Arc<Queue>,
    ptr: u32,
    start: u32,
    arg: u32,
) -> wasmtime::Result<()> {
    let mut store = instantiate(rt, queue, false, Arc::default(), format!("t{ptr:x}"))?;
    let ex = store.data().ex()?;
    // cmd 2: stack limits (pthread->stack at +48, ->stack_size at +52), thread state, TLS.
    let top = rt.mem.u32(ptr + 48)?;
    let size = rt.mem.u32(ptr + 52)?;
    ex.stack_set_limits.call(&mut store, (top, top - size))?;
    ex.stack_restore.call(&mut store, top)?;
    ex.thread_init.call(&mut store, (ptr, 0, 0, 1, 0, 0))?;
    ex.tls_init.call(&mut store, ())?;
    ex.embind_init.call(&mut store, ())?;
    store.data().keepalive_clear();
    tracing::debug!("pthread {ptr:#x} starting routine {start}");
    let r = call_indirect_typed::<u32, u32>(&mut store, start, arg);
    match handle_call(&mut store, "pthread start routine", r)? {
        Some(ret) if store.data().keepalive() == 0 => {
            let r = ex.thread_exit.call(&mut store, ret);
            handle_call(&mut store, "_emscripten_thread_exit", r)?;
            return Ok(());
        }
        _ => {}
    }
    event_loop(&mut store, None)
}

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    imp!(r, "__pthread_create_js", |c,
                                    ptr: u32,
                                    _attr: u32,
                                    start: u32,
                                    arg: u32|
     -> i32 {
        let rt = c.data().rt;
        spawn_pthread(rt, ptr, start, arg)?;
        Ok(0)
    });
    imp!(r, "_emscripten_init_main_thread_js", |c, tb: u32| {
        let rt = c.data().rt;
        rt.main_ptr.store(tb, Ordering::SeqCst);
        let ex = c.data().ex()?;
        // Like the browser main thread: is_main, is_runtime, cannot block (it must keep
        // servicing its mailbox), default stack size 256 KiB.
        ex.thread_init.call(&mut c, (tb, 1, 1, 0, 262_144, 0))?;
        ex.tls_init.call(&mut c, ())?;
        Ok(())
    });
    // The glue arms `Atomics.waitAsync` on the thread pointer and sets `waiting_async`
    // (pthread + 112) so senders notify the futex. We leave the flag clear, so senders always go
    // through `_emscripten_notify_mailbox_postmessage` and our native queue instead.
    imp!(r, "_emscripten_thread_mailbox_await", |_c, _ptr: u32| {
        Ok(())
    });
    imp!(
        r,
        "_emscripten_notify_mailbox_postmessage",
        |c, target: u32, _curr: u32| {
            let rt = c.data().rt;
            if let Some(q) = rt.queue_of(target) {
                q.post_mailbox(check_mailbox);
            } else {
                tracing::debug!("mailbox notify for unknown thread {target:#x}");
            }
            Ok(())
        }
    );
    imp!(r, "_emscripten_thread_set_strongref", |_c, _ptr: u32| {
        Ok(())
    });
    imp!(r, "_emscripten_thread_cleanup", |c, ptr: u32| {
        let rt = c.data().rt;
        if let Some(q) = Runtime::lock(&rt.threads).remove(&ptr) {
            q.terminate();
        }
        rt.main_queue.post(Box::new(move |store: &mut HostStore| {
            let ex = store.data().ex()?;
            let r = ex.thread_free_data.call(store, ptr);
            handle_call(store, "_emscripten_thread_free_data", r).map(|_| ())
        }));
        Ok(())
    });
    imp!(
        r,
        "_emscripten_receive_on_main_thread_js",
        |c, f: i32, code: u32, _caller: u32, n: i32, args: u32, _ctx: u32, _cargs: u32| -> f64 {
            // We execute proxied imports directly on the calling thread, so the engine should never
            // route one here.
            tracing::warn!(
                "[{}] unexpected proxied call: func={f} code={code} nargs={n} args={args:#x}",
                c.data().name
            );
            Ok(0.0)
        }
    );
    imp!(r, "emscripten_check_blocking_allowed", |_c| { Ok(()) });
    imp!(r, "emscripten_num_logical_cores", |_c| -> i32 {
        Ok(cores())
    });
    imp!(r, "get_hardware_concurrency", |_c| -> i32 { Ok(cores()) });

    // Keepalive and unwinding.
    imp!(r, "emscripten_runtime_keepalive_push", |c| {
        c.data().keepalive_add(1);
        Ok(())
    });
    imp!(r, "_emscripten_runtime_keepalive_clear", |c| {
        c.data().keepalive_clear();
        Ok(())
    });
    imp!(r, "emscripten_exit_with_live_runtime", |c| {
        c.data().keepalive_add(1);
        Err(Unwind::Unwind.into())
    });
    imp!(r, "emscripten_unwind_to_js_event_loop", |_c| {
        Err(Unwind::Unwind.into())
    });

    // Main loop and timers.
    imp!(r, "schedule_main_loop", |c| {
        tracing::info!("[{}] schedule_main_loop", c.data().name);
        c.data().set_main_loop();
        c.data().queue.wake();
        Ok(())
    });
    imp!(
        r,
        "emscripten_async_call",
        |c, f: u32, arg: u32, millis: i32| {
            c.data().keepalive_add(1);
            let task: crate::runtime::Task = Box::new(move |store: &mut HostStore| {
                store.data().keepalive_add(-1);
                let r = call_indirect_typed::<u32, ()>(store, f, arg);
                handle_call(store, "emscripten_async_call callback", r).map(|_| ())
            });
            // millis < 0 means requestAnimationFrame: fixed refresh grid or immediate when uncapped.
            if millis < 0 {
                c.data()
                    .queue
                    .post_raf(crate::platform::raf_interval(), task);
            } else {
                c.data()
                    .queue
                    .post_after(Duration::from_millis(millis as u64), task);
            }
            Ok(())
        }
    );

    // Main-thread futex wait (JSPI in the browser): we can simply block.
    imp!(r, "__asyncjs__rbxFutexWaitMainJspi", |c,
                                                addr: u32,
                                                val: i32,
                                                timeout_ms: f64|
     -> i32 {
        let timeout = (timeout_ms.is_finite() && timeout_ms >= 0.0)
            .then(|| Duration::from_secs_f64(timeout_ms / 1000.0));
        match &c.data().rt.backend {
            EngineBackend::Wasmtime { memory, .. } => {
                let r = memory
                    .atomic_wait32(u64::from(addr), val as u32, timeout)
                    .context("rbxFutexWaitMainJspi")?;
                Ok(match r {
                    wasmtime::WaitResult::Ok => 0,
                    wasmtime::WaitResult::Mismatch => 1,
                    wasmtime::WaitResult::TimedOut => 2,
                })
            }
            EngineBackend::Llvm { module } => module
                .memory()
                .atomic_wait32(addr, val as u32, timeout)
                .map_err(|e| wasmtime::format_err!("{e:#}")),
        }
    });
    Ok(())
}

fn cores() -> i32 {
    std::thread::available_parallelism().map_or(4, |n| i32::try_from(n.get()).unwrap_or(4))
}
