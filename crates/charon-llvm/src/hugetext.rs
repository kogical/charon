//! Back the hot code of a loaded AOT `.so` with 2 MiB pages.
//!
//! `dlopen` maps code from the page cache in 4 KiB pages, and this kernel config has no
//! read-only file THP, so hot code spread over megabytes misses the iTLB. After loading, we copy
//! the 2 MiB-aligned interior of `.text.hot` into anonymous memory with `MADV_HUGEPAGE` and map
//! it back at the same address, so symbols, unwind tables and profilers see no change.

use std::path::Path;

use anyhow::{Context as _, Result, bail};

const HUGE: usize = 2 << 20;

/// `(sh_addr, sh_size)` of the named section from the ELF64 section headers.
fn find_section(elf: &[u8], name: &str) -> Result<(usize, usize)> {
    let u16_at = |o: usize| -> Result<usize> {
        Ok(u16::from_le_bytes(elf.get(o..o + 2).context("short ELF")?.try_into()?) as usize)
    };
    let u32_at = |o: usize| -> Result<usize> {
        Ok(u32::from_le_bytes(elf.get(o..o + 4).context("short ELF")?.try_into()?) as usize)
    };
    let u64_at = |o: usize| -> Result<usize> {
        Ok(u64::from_le_bytes(elf.get(o..o + 8).context("short ELF")?.try_into()?) as usize)
    };
    if elf.get(..5) != Some(b"\x7fELF\x02") {
        bail!("not an ELF64 file");
    }
    let shoff = u64_at(0x28)?;
    let shentsize = u16_at(0x3a)?;
    let shnum = u16_at(0x3c)?;
    let shstrndx = u16_at(0x3e)?;
    let sh = |i: usize| shoff + i * shentsize;
    let strtab = u64_at(sh(shstrndx) + 0x18)?;
    for i in 0..shnum {
        let name_off = strtab + u32_at(sh(i))?;
        let end = elf[name_off..]
            .iter()
            .position(|&b| b == 0)
            .context("bad section name")?;
        if &elf[name_off..name_off + end] == name.as_bytes() {
            return Ok((u64_at(sh(i) + 0x10)?, u64_at(sh(i) + 0x20)?));
        }
    }
    bail!("no {name} section")
}

/// Remap the 2 MiB-aligned interior of `.text.hot` onto huge pages. `anchor` is any symbol in
/// the library (used to find its load base). Must run before any thread executes the library.
///
/// # Safety
/// `anchor` must point into the library loaded from `so_path`, and no thread may be running its
/// code during the call.
pub unsafe fn remap_hot_text(so_path: &Path, anchor: *const libc::c_void) -> Result<usize> {
    let elf = std::fs::read(so_path).with_context(|| format!("read {}", so_path.display()))?;
    let (addr, size) = find_section(&elf, ".text.hot")?;
    drop(elf);

    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    if unsafe { libc::dladdr(anchor, &raw mut info) } == 0 {
        bail!("dladdr failed");
    }
    let base = info.dli_fbase as usize;
    let start = (base + addr).next_multiple_of(HUGE);
    let end = (base + addr + size) & !(HUGE - 1);
    if end <= start {
        return Ok(0);
    }
    let len = end - start;

    unsafe {
        let copy = libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        if copy == libc::MAP_FAILED {
            bail!("mmap scratch: {}", std::io::Error::last_os_error());
        }
        std::ptr::copy_nonoverlapping(start as *const u8, copy.cast::<u8>(), len);

        let fixed = libc::mmap(
            start as *mut libc::c_void,
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED,
            -1,
            0,
        );
        // The old mapping may already be gone on failure; nothing sane to fall back to.
        assert!(
            fixed != libc::MAP_FAILED,
            "mmap fixed hot text: {}",
            std::io::Error::last_os_error()
        );
        libc::madvise(fixed, len, libc::MADV_HUGEPAGE);
        std::ptr::copy_nonoverlapping(copy.cast::<u8>(), fixed.cast::<u8>(), len);
        libc::munmap(copy, len);
        assert!(
            libc::mprotect(fixed, len, libc::PROT_READ | libc::PROT_EXEC) == 0,
            "mprotect hot text: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(len)
}
