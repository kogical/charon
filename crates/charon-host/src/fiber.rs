//! JSPI fibers (`__asyncjs__create_suspended_fiber_js`, `__asyncjs__fiber_transfer_js`,
//! `fiber_destroy_js`). See `docs/architecture.md`, "Fibers".

use crate::imp;
use crate::imports::Reg;

/// Fiber bookkeeping (filled in once the engine is seen to use fibers).
#[derive(Debug, Default)]
pub struct Fibers {}

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    imp!(r, "__asyncjs__create_suspended_fiber_js", |c,
                                                     id: u32,
                                                     stack: u32,
                                                     limit: u32,
                                                     f: u32,
                                                     arg: u32|
     -> i32 {
        wasmtime::bail!(
            "[{}] fiber create (id={id:#x} stack={stack:#x} limit={limit:#x} fn={f} arg={arg:#x}): fibers not implemented",
            c.data().name
        )
    });
    imp!(r, "__asyncjs__fiber_transfer_js", |c,
                                             from: u32,
                                             to: u32|
     -> i32 {
        wasmtime::bail!(
            "[{}] fiber transfer {from:#x} -> {to:#x}: fibers not implemented",
            c.data().name
        )
    });
    imp!(r, "fiber_destroy_js", |c, id: u32| {
        wasmtime::bail!(
            "[{}] fiber destroy {id:#x}: fibers not implemented",
            c.data().name
        )
    });
    Ok(())
}
