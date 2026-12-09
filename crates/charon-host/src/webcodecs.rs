//! `rbxWebCodecs*` imports (0.750+): hardware video decoding through the browser's WebCodecs
//! `VideoDecoder`.
//!
//! Not implemented. We answer like a browser whose decoder rejects every config, so the engine
//! takes its non-WebCodecs path instead of waiting:
//!
//! - `rbxWebCodecsBeginConfig` hands out a config id (the glue never returns 0).
//! - `rbxWebCodecsCheckConfigSupport(id, status)` stores `-1` ("unsupported") into `*status`.
//!   The glue resolves this asynchronously and the engine polls the word, so a stub that leaves
//!   it at 0 would make the engine wait forever.
//! - `rbxWebCodecsCreate` returns 0 (configure failed), so no decoder handle ever exists and the
//!   per-decoder and per-frame imports are never reached; they stay as logging stubs.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::imp;
use crate::imports::Reg;

static NEXT_CONFIG: AtomicU32 = AtomicU32::new(1);

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    imp!(r, "rbxWebCodecsBeginConfig", |_c| -> u32 {
        Ok(NEXT_CONFIG.fetch_add(1, Ordering::Relaxed).max(1))
    });
    imp!(
        r,
        "rbxWebCodecsCheckConfigSupport",
        |c, _id: u32, status: u32| {
            tracing::debug!("webcodecs: config check -> unsupported");
            c.data()
                .rt
                .mem
                .atomic_store_u32(status, (-1i32).cast_unsigned())?;
            Ok(())
        }
    );
    imp!(r, "rbxWebCodecsCreate", |_c, _id: u32| -> u32 {
        tracing::debug!("webcodecs: decoder unavailable");
        Ok(0)
    });
    Ok(())
}
