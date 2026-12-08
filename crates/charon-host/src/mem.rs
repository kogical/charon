//! Bounds-checked access to the engine's shared linear memory.
//!
//! The memory is a wasm `SharedMemory` that every engine thread mutates concurrently, exactly like
//! a JS `SharedArrayBuffer`. Like the JS glue's typed-array views we do plain (non-atomic) loads
//! and stores; the engine provides its own synchronisation.

use std::sync::atomic::{AtomicU32, Ordering};

use wasmtime::SharedMemory;
use wasmtime::bail;
use wasmtime::error::Context as _;

/// A copyable view of linear memory.
#[derive(Clone, Copy, Debug)]
pub struct Mem {
    base: *mut u8,
    len: usize,
}

// SAFETY: the pointer refers to a `SharedMemory` that lives (and never moves or shrinks) for the
// whole process; concurrent access is the documented semantics of shared wasm memory.
#[allow(unsafe_code)]
unsafe impl Send for Mem {}
#[allow(unsafe_code)]
unsafe impl Sync for Mem {}

#[allow(unsafe_code)]
impl Mem {
    /// View `mem`. The `SharedMemory` must outlive every use of the view (the runtime keeps it
    /// alive for the life of the process).
    #[must_use]
    pub fn new(mem: &SharedMemory) -> Self {
        let data = mem.data();
        Self {
            base: data.as_ptr().cast_mut().cast::<u8>(),
            len: data.len(),
        }
    }

    /// View raw shared linear memory (`charon-llvm::LinearMemory`).
    #[must_use]
    pub fn from_raw(base: *mut u8, len: usize) -> Self {
        Self { base, len }
    }

    /// Raw base pointer of linear memory.
    #[must_use]
    pub fn raw_base(&self) -> *mut u8 {
        self.base
    }

    /// Size in bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the memory is empty (never true for the engine).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn check(&self, addr: u32, n: usize) -> wasmtime::Result<*mut u8> {
        let a = addr as usize;
        if a.checked_add(n).is_none_or(|end| end > self.len) {
            bail!("out-of-bounds host access at {addr:#x}+{n}");
        }
        // SAFETY: bounds checked above.
        Ok(unsafe { self.base.add(a) })
    }

    /// Copy `n` bytes out of memory.
    pub fn read_bytes(&self, addr: u32, n: usize) -> wasmtime::Result<Vec<u8>> {
        let mut v = vec![0u8; n];
        self.read_into(addr, &mut v)?;
        Ok(v)
    }

    /// Copy `dst.len()` bytes out of memory directly into `dst` (zero intermediate allocation).
    pub fn read_into(&self, addr: u32, dst: &mut [u8]) -> wasmtime::Result<()> {
        let n = dst.len();
        if n == 0 {
            return Ok(());
        }
        let p = self.check(addr, n)?;
        // SAFETY: `p..p+n` is in bounds; racing writers can only make the copy stale.
        unsafe { std::ptr::copy_nonoverlapping(p, dst.as_mut_ptr(), n) };
        Ok(())
    }

    /// Copy `len` bytes out of memory directly into `dst[dst_offset..dst_offset + len]` of a
    /// mapped `wgpu::BufferViewMut`.
    pub fn read_into_buffer_view_at(
        &self,
        addr: u32,
        dst: &mut wgpu::BufferViewMut,
        dst_offset: usize,
        len: usize,
    ) -> wasmtime::Result<()> {
        if len == 0 {
            return Ok(());
        }
        let p = self.check(addr, len)?;
        // SAFETY: `p..p+len` is in bounds of linear memory; `copy_from_slice` copies directly into
        // write-only mapped GPU staging memory.
        let src = unsafe { std::slice::from_raw_parts(p, len) };
        dst.slice(dst_offset..dst_offset + len).copy_from_slice(src);
        Ok(())
    }

    /// Copy `len` bytes out of memory directly into the prefix of a mapped `wgpu::BufferViewMut`.
    pub fn read_into_buffer_view(
        &self,
        addr: u32,
        dst: &mut wgpu::BufferViewMut,
        len: usize,
    ) -> wasmtime::Result<()> {
        self.read_into_buffer_view_at(addr, dst, 0, len)
    }

    /// Copy `data` into memory at `addr`.
    pub fn write_bytes(&self, addr: u32, data: &[u8]) -> wasmtime::Result<()> {
        let p = self.check(addr, data.len())?;
        // SAFETY: in bounds.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len()) };
        Ok(())
    }

    /// Fill `n` bytes with `byte`.
    pub fn fill(&self, addr: u32, byte: u8, n: usize) -> wasmtime::Result<()> {
        let p = self.check(addr, n)?;
        // SAFETY: in bounds.
        unsafe { std::ptr::write_bytes(p, byte, n) };
        Ok(())
    }

    fn read<T: Copy>(&self, addr: u32) -> wasmtime::Result<T> {
        let p = self.check(addr, size_of::<T>())?;
        // SAFETY: in bounds; unaligned read of a plain-old-data type.
        Ok(unsafe { p.cast::<T>().read_unaligned() })
    }

    fn write<T: Copy>(&self, addr: u32, v: T) -> wasmtime::Result<()> {
        let p = self.check(addr, size_of::<T>())?;
        // SAFETY: in bounds.
        unsafe { p.cast::<T>().write_unaligned(v) };
        Ok(())
    }

    pub fn u8(&self, addr: u32) -> wasmtime::Result<u8> {
        self.read(addr)
    }
    pub fn u16(&self, addr: u32) -> wasmtime::Result<u16> {
        self.read::<u16>(addr).map(u16::from_le)
    }
    pub fn u32(&self, addr: u32) -> wasmtime::Result<u32> {
        self.read::<u32>(addr).map(u32::from_le)
    }
    pub fn i32(&self, addr: u32) -> wasmtime::Result<i32> {
        self.read::<i32>(addr).map(i32::from_le)
    }
    pub fn u64(&self, addr: u32) -> wasmtime::Result<u64> {
        self.read::<u64>(addr).map(u64::from_le)
    }
    pub fn f64(&self, addr: u32) -> wasmtime::Result<f64> {
        self.u64(addr).map(f64::from_bits)
    }
    pub fn f32(&self, addr: u32) -> wasmtime::Result<f32> {
        self.u32(addr).map(f32::from_bits)
    }
    pub fn set_u8(&self, addr: u32, v: u8) -> wasmtime::Result<()> {
        self.write(addr, v)
    }
    pub fn set_u16(&self, addr: u32, v: u16) -> wasmtime::Result<()> {
        self.write(addr, v.to_le())
    }
    pub fn set_u32(&self, addr: u32, v: u32) -> wasmtime::Result<()> {
        self.write(addr, v.to_le())
    }
    pub fn set_i32(&self, addr: u32, v: i32) -> wasmtime::Result<()> {
        self.write(addr, v.to_le())
    }
    pub fn set_u64(&self, addr: u32, v: u64) -> wasmtime::Result<()> {
        self.write(addr, v.to_le())
    }
    pub fn set_f64(&self, addr: u32, v: f64) -> wasmtime::Result<()> {
        self.set_u64(addr, v.to_bits())
    }

    /// Atomic 32-bit load (`Atomics.load` on `HEAP32`).
    pub fn atomic_load_u32(&self, addr: u32) -> wasmtime::Result<u32> {
        if !addr.is_multiple_of(4) {
            bail!("unaligned atomic at {addr:#x}");
        }
        let p = self.check(addr, 4)?;
        // SAFETY: in bounds and aligned; shared memory may be accessed atomically.
        #[allow(clippy::cast_ptr_alignment)]
        Ok(unsafe { (*p.cast::<AtomicU32>()).load(Ordering::SeqCst) })
    }

    /// Atomic 32-bit store (for flags other threads poll).
    pub fn atomic_store_u32(&self, addr: u32, v: u32) -> wasmtime::Result<()> {
        if !addr.is_multiple_of(4) {
            bail!("unaligned atomic at {addr:#x}");
        }
        let p = self.check(addr, 4)?;
        // SAFETY: in bounds and aligned; shared memory may be accessed atomically.
        #[allow(clippy::cast_ptr_alignment)]
        unsafe {
            (*p.cast::<AtomicU32>()).store(v, Ordering::SeqCst);
        };
        Ok(())
    }

    /// NUL-terminated UTF-8 string (lossy), like the glue's `UTF8ToString`.
    pub fn cstr(&self, addr: u32) -> wasmtime::Result<String> {
        if addr == 0 {
            return Ok(String::new());
        }
        let start = addr as usize;
        if start >= self.len {
            bail!("string pointer {addr:#x} out of bounds");
        }
        // SAFETY: we only read inside `start..len`.
        let tail = unsafe { std::slice::from_raw_parts(self.base.add(start), self.len - start) };
        let end = tail
            .iter()
            .position(|&b| b == 0)
            .context("unterminated string")?;
        Ok(String::from_utf8_lossy(&tail[..end]).into_owned())
    }

    /// String of at most `max` bytes, stopping early at NUL (the glue's `UTF8ToString(ptr, max)`).
    pub fn str_n(&self, addr: u32, max: usize) -> wasmtime::Result<String> {
        if addr == 0 {
            return Ok(String::new());
        }
        let bytes = self.read_bytes(addr, max)?;
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        Ok(String::from_utf8_lossy(&bytes[..end]).into_owned())
    }

    /// Exactly `len` bytes as a string (embedded NULs kept).
    pub fn str_exact(&self, addr: u32, len: usize) -> wasmtime::Result<String> {
        Ok(String::from_utf8_lossy(&self.read_bytes(addr, len)?).into_owned())
    }

    /// Write `s` NUL-terminated into a buffer of `cap` bytes, truncating like the glue's
    /// `stringToUTF8`. Returns bytes written excluding the terminator.
    pub fn write_cstr(&self, addr: u32, s: &str, cap: usize) -> wasmtime::Result<usize> {
        if cap == 0 {
            return Ok(0);
        }
        let mut n = s.len().min(cap - 1);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.write_bytes(addr, &s.as_bytes()[..n])?;
        self.set_u8(addr + u32::try_from(n)?, 0)?;
        Ok(n)
    }
}
