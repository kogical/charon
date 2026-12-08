//! Zero-cost Itanium DWARF Exception Handling for WebAssembly `try_table` / `throw` / `throw_ref`
//! plus clean Rust host-error unwinding across compiled Wasm frames.

use std::cell::{Cell, RefCell};
use std::ffi::{c_int, c_void};

use anyhow::{Error, Result, anyhow};

/// Unique 8-byte Itanium exception class for Wasm exceptions (`"CHRNWASM"`).
/// Rust panics and host unwinds carry `"RUST\0\0\0\0"`, so `charon_eh_personality` ignores them
/// and lets them unwind straight through Wasm `try_table (catch_all)` back to `catch_wasm`.
pub const CHARON_WASM_EXN_CLASS: u64 = u64::from_be_bytes(*b"CHRNWASM");

/// Byte offset of `WasmExn::tag` (must match LLVM IR GEP in `translate.rs`).
pub const WASM_EXN_TAG_OFFSET: u64 = 32;
/// Byte offset of `WasmExn::payload` (must match LLVM IR GEP in `translate.rs`).
pub const WASM_EXN_PAYLOAD_OFFSET: u64 = 36;

/// Trap reason codes passed from generated code to `charon_trap`.
pub const TRAP_UNREACHABLE: u32 = 1;
pub const TRAP_INT_DIV_BY_ZERO: u32 = 2;
pub const TRAP_INT_OVERFLOW: u32 = 3;
pub const TRAP_INVALID_CONVERSION: u32 = 4;
pub const TRAP_OUT_OF_BOUNDS_MEMORY: u32 = 5;
pub const TRAP_OUT_OF_BOUNDS_TABLE: u32 = 6;
pub const TRAP_INDIRECT_CALL_TYPE_MISMATCH: u32 = 7;
pub const TRAP_NULL_REF: u32 = 8;
pub const TRAP_UNALIGNED_ATOMIC: u32 = 9;

// Itanium Unwind ABI constants (Linux x86_64 libgcc_s / libunwind).
const _UA_SEARCH_PHASE: c_int = 1;
const _UA_CLEANUP_PHASE: c_int = 2;
const _UA_FORCE_UNWIND: c_int = 8;

const _URC_HANDLER_FOUND: c_int = 6;
const _URC_INSTALL_CONTEXT: c_int = 7;
const _URC_CONTINUE_UNWIND: c_int = 8;

// DWARF EH pointer encoding constants.
const DW_EH_PE_OMIT: u8 = 0xff;
const DW_EH_PE_ULEB128: u8 = 0x01;
const DW_EH_PE_UDATA2: u8 = 0x02;
const DW_EH_PE_UDATA4: u8 = 0x03;
const DW_EH_PE_UDATA8: u8 = 0x04;
const DW_EH_PE_SLEB128: u8 = 0x09;
const DW_EH_PE_SDATA2: u8 = 0x0a;
const DW_EH_PE_SDATA4: u8 = 0x0b;
const DW_EH_PE_SDATA8: u8 = 0x0c;
const DW_EH_PE_PCREL: u8 = 0x10;
const DW_EH_PE_INDIRECT: u8 = 0x80;

#[repr(C, align(16))]
pub struct UnwindException {
    pub exception_class: u64,
    pub exception_cleanup: Option<unsafe extern "C" fn(c_int, *mut UnwindException)>,
    pub private_1: usize,
    pub private_2: usize,
}

#[repr(C, align(16))]
pub struct WasmExn {
    pub header: UnwindException,
    pub tag: u32,
    pub payload: u32,
    pub payload_hi: u32,
    pub _pad: u32,
}

const _: () = assert!(std::mem::offset_of!(WasmExn, tag) == WASM_EXN_TAG_OFFSET as usize);
const _: () = assert!(std::mem::offset_of!(WasmExn, payload) == WASM_EXN_PAYLOAD_OFFSET as usize);

unsafe extern "C" {
    fn _Unwind_RaiseException(exn: *mut UnwindException) -> c_int;
    fn _Unwind_GetIPInfo(ctx: *mut c_void, ip_before_insn: *mut c_int) -> usize;
    fn _Unwind_GetLanguageSpecificData(ctx: *mut c_void) -> *const u8;
    fn _Unwind_GetRegionStart(ctx: *mut c_void) -> usize;
    fn _Unwind_SetGR(ctx: *mut c_void, reg: c_int, val: usize);
    fn _Unwind_SetIP(ctx: *mut c_void, val: usize);
}

/// Marker payload carried through `std::panic::resume_unwind` for host errors and Wasm traps.
struct HostErrorUnwind;

/// Per-thread ring pool of `WasmExn` objects (zero malloc on throw, zero leak on catch/discard).
const EXN_RING_LEN: usize = 1024;

struct ExnPool {
    slots: Box<[WasmExn]>,
    next: usize,
}

impl ExnPool {
    fn new() -> Self {
        let mut v = Vec::with_capacity(EXN_RING_LEN);
        for _ in 0..EXN_RING_LEN {
            v.push(WasmExn {
                header: UnwindException {
                    exception_class: CHARON_WASM_EXN_CLASS,
                    exception_cleanup: Some(wasm_exn_cleanup),
                    private_1: 0,
                    private_2: 0,
                },
                tag: 0,
                payload: 0,
                payload_hi: 0,
                _pad: 0,
            });
        }
        Self {
            slots: v.into_boxed_slice(),
            next: 0,
        }
    }

    fn alloc(&mut self, tag: u32, payload: u32) -> *mut WasmExn {
        let idx = self.next;
        self.next = (self.next + 1) & (EXN_RING_LEN - 1);
        let slot = &mut self.slots[idx];
        slot.header.exception_class = CHARON_WASM_EXN_CLASS;
        slot.header.exception_cleanup = Some(wasm_exn_cleanup);
        slot.header.private_1 = 0;
        slot.header.private_2 = 0;
        slot.tag = tag;
        slot.payload = payload;
        slot.payload_hi = 0;
        std::ptr::from_mut(slot)
    }
}

unsafe extern "C" fn wasm_exn_cleanup(_reason: c_int, _exn: *mut UnwindException) {
    // Backed by thread-local ExnPool ring; nothing to free.
}

pub type CatchBoundaryFn = unsafe extern "C-unwind" fn(
    unsafe extern "C-unwind" fn(*mut c_void),
    *mut c_void,
) -> *mut WasmExn;

thread_local! {
    static PENDING_ERR: RefCell<Option<Error>> = const { RefCell::new(None) };
    static PENDING_ANY: RefCell<Option<Box<dyn std::any::Any + Send>>> = const { RefCell::new(None) };
    static EXN_POOL: RefCell<Option<ExnPool>> = const { RefCell::new(None) };
    /// Nesting depth of `catch_wasm` on this thread.
    static CATCH_DEPTH: Cell<u32> = const { Cell::new(0) };
    /// Active `__cw_catch_boundary` for the module initialized on this thread.
    static CATCH_BOUNDARY: Cell<Option<CatchBoundaryFn>> = const { Cell::new(None) };
}

/// Marker payload carried through `std::panic::resume_unwind` for typed host errors (`wasmtime::Error`).
struct HostAnyUnwind;

/// Unwind the current Wasm call stack with an arbitrary typed error (e.g. `wasmtime::Error`)
/// without losing its downcastable cause chain (`Unwind`, `FiberKilled`, etc.).
pub fn raise_host_any<E: Send + 'static>(err: E) -> ! {
    PENDING_ANY.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(err));
    });
    std::panic::resume_unwind(Box::new(HostAnyUnwind))
}

/// Run a closure calling AOT-compiled Wasm code, returning either `Ok(T)`, an exact typed host
/// error raised via [`raise_host_any`], or an [`anyhow::Error`] from a Wasm trap / uncaught Wasm
/// exception.
pub fn catch_wasm_any<E: Send + 'static, F: FnOnce() -> T, T>(
    f: F,
) -> std::result::Result<T, std::result::Result<E, Error>> {
    CATCH_DEPTH.with(|d| d.set(d.get() + 1));
    let boundary = CATCH_BOUNDARY.with(Cell::get);
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Some(bound) = boundary {
            struct State<F, T> {
                f: Option<F>,
                out: Option<T>,
            }
            unsafe extern "C-unwind" fn trampoline<F: FnOnce() -> T, T>(arg: *mut c_void) {
                let st = unsafe { &mut *arg.cast::<State<F, T>>() };
                if let Some(f) = st.f.take() {
                    st.out = Some(f());
                }
            }
            let mut st = State {
                f: Some(f),
                out: None,
            };
            let exn = unsafe { bound(trampoline::<F, T>, std::ptr::from_mut(&mut st).cast()) };
            if !exn.is_null() {
                let (tag, payload) = unsafe { ((*exn).tag, (*exn).payload) };
                return Err(Err(anyhow!(
                    "uncaught wasm exception (tag={tag}, payload={payload:#x})"
                )));
            }
            Ok(st.out.expect("trampoline ran without setting output"))
        } else {
            Ok(f())
        }
    }));
    CATCH_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    match res {
        Ok(inner) => inner,
        Err(payload) => {
            if payload.is::<HostAnyUnwind>() {
                let boxed = PENDING_ANY.with(|slot| slot.borrow_mut().take());
                if let Some(b) = boxed
                    && let Ok(e) = b.downcast::<E>()
                {
                    return Err(Ok(*e));
                }
                Err(Err(anyhow!("unknown typed wasm host unwind")))
            } else if payload.is::<HostErrorUnwind>() {
                let err = PENDING_ERR
                    .with(|slot| slot.borrow_mut().take())
                    .unwrap_or_else(|| anyhow!("unknown wasm host unwind"));
                Err(Err(err))
            } else {
                std::panic::resume_unwind(payload)
            }
        }
    }
}

/// Register the current thread's `__cw_catch_boundary` trampoline (called by `LoadedModule::init_thread`).
pub fn set_thread_catch_boundary(f: Option<CatchBoundaryFn>) {
    CATCH_BOUNDARY.with(|c| c.set(f));
}

/// Unwind the current Wasm call stack cleanly back to the enclosing [`catch_wasm`] with `err`.
///
/// Bypasses Rust's panic hook via `std::panic::resume_unwind` and skips all Wasm `try_table`
/// handlers because `charon_eh_personality` only matches `CHARON_WASM_EXN_CLASS`.
pub fn raise_host_error(err: Error) -> ! {
    PENDING_ERR.with(|slot| {
        *slot.borrow_mut() = Some(err);
    });
    std::panic::resume_unwind(Box::new(HostErrorUnwind))
}

/// Run a closure that invokes AOT-compiled Wasm code, catching any Wasm trap, uncaught Wasm
/// exception, or host error (`Unwind`, `FiberKilled`, etc.) raised by an import.
pub fn catch_wasm<F: FnOnce() -> T, T>(f: F) -> Result<T> {
    CATCH_DEPTH.with(|d| d.set(d.get() + 1));
    let boundary = CATCH_BOUNDARY.with(Cell::get);
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Some(bound) = boundary {
            struct State<F, T> {
                f: Option<F>,
                out: Option<T>,
            }
            unsafe extern "C-unwind" fn trampoline<F: FnOnce() -> T, T>(arg: *mut c_void) {
                // SAFETY: `arg` points to `State<F, T>` on the caller's stack.
                let st = unsafe { &mut *arg.cast::<State<F, T>>() };
                if let Some(f) = st.f.take() {
                    st.out = Some(f());
                }
            }
            let mut st = State {
                f: Some(f),
                out: None,
            };
            // SAFETY: `bound` is `__cw_catch_boundary` from the loaded AOT module.
            let exn = unsafe { bound(trampoline::<F, T>, std::ptr::from_mut(&mut st).cast()) };
            if !exn.is_null() {
                // SAFETY: `exn` is a `*mut WasmExn` allocated by `charon_wasm_throw`.
                let (tag, payload) = unsafe { ((*exn).tag, (*exn).payload) };
                return Err(anyhow!(
                    "uncaught wasm exception (tag={tag}, payload={payload:#x})"
                ));
            }
            Ok(st.out.expect("trampoline ran without setting output"))
        } else {
            Ok(f())
        }
    }));
    CATCH_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    match res {
        Ok(inner) => inner,
        Err(payload) => {
            if payload.is::<HostErrorUnwind>() {
                let err = PENDING_ERR
                    .with(|slot| slot.borrow_mut().take())
                    .unwrap_or_else(|| anyhow!("unknown wasm host unwind"));
                Err(err)
            } else {
                std::panic::resume_unwind(payload)
            }
        }
    }
}

/// Runtime entry called by generated code on Wasm traps.
pub unsafe extern "C-unwind" fn charon_trap(code: u32) -> ! {
    let msg = match code {
        TRAP_UNREACHABLE => "wasm trap: unreachable executed",
        TRAP_INT_DIV_BY_ZERO => "wasm trap: integer divide by zero",
        TRAP_INT_OVERFLOW => "wasm trap: integer overflow",
        TRAP_INVALID_CONVERSION => "wasm trap: invalid conversion to integer",
        TRAP_OUT_OF_BOUNDS_MEMORY => "wasm trap: out of bounds memory access",
        TRAP_OUT_OF_BOUNDS_TABLE => "wasm trap: undefined element (out of bounds table access)",
        TRAP_INDIRECT_CALL_TYPE_MISMATCH => "wasm trap: indirect call type mismatch",
        TRAP_NULL_REF => "wasm trap: null reference",
        TRAP_UNALIGNED_ATOMIC => "wasm trap: unaligned atomic",
        _ => "wasm trap: unknown",
    };
    raise_host_error(anyhow!("{msg}"))
}

/// Runtime entry called by generated code for Wasm `throw $tag`.
pub unsafe extern "C-unwind" fn charon_wasm_throw(tag: u32, payload: u32) -> ! {
    let exn = EXN_POOL.with(|cell| {
        let mut borrow = cell.borrow_mut();
        borrow.get_or_insert_with(ExnPool::new).alloc(tag, payload)
    });
    // SAFETY: `exn` points to a valid `WasmExn` with `header` at offset 0.
    unsafe { _Unwind_RaiseException(&raw mut (*exn).header) };
    // Only reached if no Wasm `try_table` caught this exception.
    raise_host_error(anyhow!(
        "uncaught wasm exception (tag={tag}, payload={payload:#x})"
    ))
}

/// Runtime entry called by generated code for Wasm `throw_ref`.
pub unsafe extern "C-unwind" fn charon_wasm_throw_ref(exn_ptr: *mut c_void) -> ! {
    if exn_ptr.is_null() {
        // SAFETY: `charon_trap` never returns.
        unsafe { charon_trap(TRAP_NULL_REF) };
    }
    let exn = exn_ptr.cast::<WasmExn>();
    // SAFETY: `exn` came from `charon_wasm_throw` / `landingpad`.
    let (tag, payload) = unsafe {
        (*exn).header.private_1 = 0;
        (*exn).header.private_2 = 0;
        ((*exn).tag, (*exn).payload)
    };
    // SAFETY: valid `_Unwind_Exception` header.
    unsafe { _Unwind_RaiseException(&raw mut (*exn).header) };
    raise_host_error(anyhow!(
        "uncaught wasm exception (tag={tag}, payload={payload:#x})"
    ))
}

/// DWARF Itanium personality function for all AOT-compiled Wasm functions containing `try_table`.
///
/// Every Wasm `landingpad` uses `catch ptr null` and dispatches on `WasmExn::tag` in IR, so this
/// personality simply matches `CHARON_WASM_EXN_CLASS` and locates the call-site landing pad in the
/// `.gcc_except_table` LSDA.
pub unsafe extern "C" fn charon_eh_personality(
    version: c_int,
    actions: c_int,
    exception_class: u64,
    ue_header: *mut UnwindException,
    context: *mut c_void,
) -> c_int {
    if version != 1 {
        return _URC_CONTINUE_UNWIND;
    }
    if exception_class != CHARON_WASM_EXN_CLASS || (actions & _UA_FORCE_UNWIND) != 0 {
        return _URC_CONTINUE_UNWIND;
    }

    // SAFETY: `context` is valid during personality invocation.
    let lsda = unsafe { _Unwind_GetLanguageSpecificData(context) };
    if lsda.is_null() {
        return _URC_CONTINUE_UNWIND;
    }
    // SAFETY: `context` is valid.
    let region_start = unsafe { _Unwind_GetRegionStart(context) };
    let mut ip_before_insn: c_int = 0;
    // SAFETY: `context` is valid.
    let mut ip = unsafe { _Unwind_GetIPInfo(context, &raw mut ip_before_insn) };
    if ip_before_insn == 0 {
        ip = ip.wrapping_sub(1);
    }

    // SAFETY: `lsda` is a compiler-emitted `.gcc_except_table` entry for this function.
    let Some(landing_pad) = (unsafe { find_landing_pad(lsda, region_start, ip) }) else {
        return _URC_CONTINUE_UNWIND;
    };

    if (actions & _UA_SEARCH_PHASE) != 0 {
        return _URC_HANDLER_FOUND;
    }
    if (actions & _UA_CLEANUP_PHASE) != 0 {
        // SAFETY: x86_64 EH data registers: 0 = RAX (exception ptr), 1 = RDX (selector).
        unsafe {
            _Unwind_SetGR(context, 0, ue_header as usize);
            _Unwind_SetGR(context, 1, 1);
            _Unwind_SetIP(context, landing_pad);
        }
        return _URC_INSTALL_CONTEXT;
    }
    _URC_CONTINUE_UNWIND
}

unsafe fn read_uleb128(p: &mut *const u8) -> usize {
    let mut result = 0usize;
    let mut shift = 0u32;
    loop {
        // SAFETY: reading valid LSDA bytes.
        let byte = unsafe {
            let b = **p;
            *p = (*p).add(1);
            b
        };
        result |= usize::from(byte & 0x7f) << shift;
        if (byte & 0x80) == 0 {
            return result;
        }
        shift += 7;
    }
}

unsafe fn read_sleb128(p: &mut *const u8) -> isize {
    let mut result = 0isize;
    let mut shift = 0u32;
    let mut byte;
    loop {
        // SAFETY: reading valid LSDA bytes.
        byte = unsafe {
            let b = **p;
            *p = (*p).add(1);
            b
        };
        result |= (isize::from(byte & 0x7f)) << shift;
        shift += 7;
        if (byte & 0x80) == 0 {
            break;
        }
    }
    if shift < usize::BITS && (byte & 0x40) != 0 {
        result |= !0isize << shift;
    }
    result
}

unsafe fn read_encoded(p: &mut *const u8, encoding: u8) -> usize {
    if encoding == DW_EH_PE_OMIT {
        return 0;
    }
    let start_addr = *p as usize;
    let mut val = match encoding & 0x0f {
        DW_EH_PE_ULEB128 => unsafe { read_uleb128(p) },
        DW_EH_PE_UDATA2 => unsafe {
            let v = (*p).cast::<u16>().read_unaligned();
            *p = (*p).add(2);
            usize::from(v)
        },
        DW_EH_PE_UDATA4 => unsafe {
            let v = (*p).cast::<u32>().read_unaligned();
            *p = (*p).add(4);
            v as usize
        },
        DW_EH_PE_UDATA8 => unsafe {
            let v = (*p).cast::<u64>().read_unaligned();
            *p = (*p).add(8);
            v as usize
        },
        DW_EH_PE_SLEB128 => unsafe { read_sleb128(p) as usize },
        DW_EH_PE_SDATA2 => unsafe {
            let v = (*p).cast::<i16>().read_unaligned();
            *p = (*p).add(2);
            v as isize as usize
        },
        DW_EH_PE_SDATA4 => unsafe {
            let v = (*p).cast::<i32>().read_unaligned();
            *p = (*p).add(4);
            v as isize as usize
        },
        DW_EH_PE_SDATA8 => unsafe {
            let v = (*p).cast::<i64>().read_unaligned();
            *p = (*p).add(8);
            v as isize as usize
        },
        _ => unsafe {
            let v = (*p).cast::<usize>().read_unaligned();
            *p = (*p).add(size_of::<usize>());
            v
        },
    };
    if (encoding & 0x70) == DW_EH_PE_PCREL {
        val = val.wrapping_add(start_addr);
    }
    if (encoding & DW_EH_PE_INDIRECT) != 0 && val != 0 {
        val = unsafe { *(val as *const usize) };
    }
    val
}

unsafe fn find_landing_pad(lsda: *const u8, region_start: usize, ip: usize) -> Option<usize> {
    let mut p = lsda;
    // SAFETY: parsing standard Itanium LSDA header emitted by LLVM.
    let lp_start_enc = unsafe {
        let b = *p;
        p = p.add(1);
        b
    };
    let lp_start = if lp_start_enc == DW_EH_PE_OMIT {
        region_start
    } else {
        unsafe { read_encoded(&mut p, lp_start_enc) }
    };

    let ttype_enc = unsafe {
        let b = *p;
        p = p.add(1);
        b
    };
    if ttype_enc != DW_EH_PE_OMIT {
        let _ttype_offset = unsafe { read_uleb128(&mut p) };
    }

    let cs_enc = unsafe {
        let b = *p;
        p = p.add(1);
        b
    };
    let cs_table_len = unsafe { read_uleb128(&mut p) };
    let cs_end = unsafe { p.add(cs_table_len) };

    while p < cs_end {
        let cs_start = unsafe { read_encoded(&mut p, cs_enc) };
        let cs_len = unsafe { read_encoded(&mut p, cs_enc) };
        let cs_lp = unsafe { read_encoded(&mut p, cs_enc) };
        let _cs_action = unsafe { read_uleb128(&mut p) };

        let range_start = region_start.wrapping_add(cs_start);
        let range_end = range_start.wrapping_add(cs_len);
        if ip >= range_start && ip < range_end {
            return (cs_lp != 0).then(|| lp_start.wrapping_add(cs_lp));
        }
    }
    None
}
