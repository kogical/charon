//! WebGPU (emdawnwebgpu ABI) backed by wgpu. See `docs/architecture.md`, "Rendering".

use std::sync::atomic::{AtomicBool, Ordering};

use crate::imports::Reg;

/// Renderer state shared by all threads.
#[derive(Debug, Default)]
pub struct GpuState {
    available: AtomicBool,
}

impl GpuState {
    /// Whether a WebGPU device is offered to the engine (`Module.preinitializedWebGPUDevice`).
    pub fn available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }
}

pub(crate) fn register(_r: &mut Reg<'_>) -> wasmtime::Result<()> {
    Ok(())
}
