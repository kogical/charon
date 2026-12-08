//! Direct FFI bindings to the LLVM C API (`libLLVM`).

#![allow(
    non_camel_case_types,
    non_upper_case_globals,
    dead_code,
    clippy::upper_case_acronyms
)]

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::sync::OnceLock;

/// Declares the libLLVM C functions charon uses. Each becomes a thin `unsafe fn` wrapper that
/// calls through a function pointer resolved once by [`load`].
macro_rules! llvm_api {
    ($(pub fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)?;)*) => {
        #[allow(non_snake_case)]
        struct Api {
            $($name: unsafe extern "C" fn($($ty),*) $(-> $ret)?,)*
        }

        impl Api {
            fn resolve(lib: &libloading::Library) -> Result<Self, String> {
                Ok(Self {
                    $($name: {
                        // SAFETY: the symbol's C signature matches the declaration above.
                        let sym = unsafe {
                            lib.get::<unsafe extern "C" fn($($ty),*) $(-> $ret)?>(
                                concat!(stringify!($name), "\0").as_bytes(),
                            )
                        };
                        *sym.map_err(|e| format!("{}: {e}", stringify!($name)))?
                    },)*
                })
            }
        }

        $(
            #[inline]
            #[allow(non_snake_case, clippy::missing_safety_doc)]
            pub unsafe fn $name($($arg: $ty),*) $(-> $ret)? {
                // SAFETY: forwarded to libLLVM; the caller upholds the C API contract.
                unsafe { (api().$name)($($arg),*) }
            }
        )*
    };
}

/// Oldest LLVM major version the translator's C API usage and pass pipelines are tested with.
pub const MIN_LLVM_MAJOR: u32 = 20;
/// Newest LLVM major version probed for.
const MAX_LLVM_MAJOR: u32 = 30;

struct Loaded {
    api: Api,
    path: String,
    version: (u32, u32, u32),
}

static LOADED: OnceLock<Result<Loaded, String>> = OnceLock::new();

fn candidates() -> Vec<String> {
    let mut c = Vec::new();
    if let Ok(p) = std::env::var("CHARON_LIBLLVM") {
        c.push(p);
    }
    for v in (MIN_LLVM_MAJOR..=MAX_LLVM_MAJOR).rev() {
        c.extend([
            format!("libLLVM.so.{v}.1"),
            format!("libLLVM-{v}.so.1"),
            format!("libLLVM-{v}.so"),
            format!("libLLVM.so.{v}"),
            format!("/usr/lib/llvm-{v}/lib/libLLVM.so"),
            format!("/usr/lib64/llvm{v}/lib64/libLLVM.so"),
            format!("/usr/lib/llvm{v}/lib/libLLVM.so"),
        ]);
    }
    c.push("libLLVM.so".to_owned());
    c
}

fn llvm_version(lib: &libloading::Library) -> Option<(u32, u32, u32)> {
    // SAFETY: `LLVMGetVersion(unsigned*, unsigned*, unsigned*)` exists since LLVM 16.
    let get = unsafe {
        lib.get::<unsafe extern "C" fn(*mut c_uint, *mut c_uint, *mut c_uint)>(b"LLVMGetVersion\0")
    }
    .ok()?;
    let (mut major, mut minor, mut patch) = (0, 0, 0);
    // SAFETY: three valid out-pointers.
    unsafe { get(&raw mut major, &raw mut minor, &raw mut patch) };
    Some((major, minor, patch))
}

fn try_load() -> Result<Loaded, String> {
    let mut errors = Vec::new();
    for cand in candidates() {
        // SAFETY: loading libLLVM runs only its static initializers.
        let Ok(lib) = (unsafe { libloading::Library::new(&cand) }) else {
            continue;
        };
        let version = match llvm_version(&lib) {
            Some(v) if v.0 >= MIN_LLVM_MAJOR => v,
            other => {
                errors.push(format!(
                    "{cand}: LLVM {other:?} is older than {MIN_LLVM_MAJOR}"
                ));
                continue;
            }
        };
        match Api::resolve(&lib) {
            Ok(api) => {
                // Function pointers stay valid for the process lifetime.
                std::mem::forget(lib);
                return Ok(Loaded {
                    api,
                    path: cand,
                    version,
                });
            }
            Err(e) => errors.push(format!("{cand}: missing {e}")),
        }
    }
    if errors.is_empty() {
        errors.push(format!(
            "no libLLVM >= {MIN_LLVM_MAJOR} found (set CHARON_LIBLLVM)"
        ));
    }
    Err(errors.join("; "))
}

/// Load libLLVM (once). Returns the library path, or why it is unusable.
pub fn load() -> Result<&'static str, String> {
    match LOADED.get_or_init(try_load) {
        Ok(l) => Ok(&l.path),
        Err(e) => Err(e.clone()),
    }
}

/// Loaded libLLVM version (`major.minor.patch`), if [`load`] succeeded.
pub fn version() -> Option<(u32, u32, u32)> {
    match LOADED.get() {
        Some(Ok(l)) => Some(l.version),
        _ => None,
    }
}

fn api() -> &'static Api {
    match LOADED.get() {
        Some(Ok(l)) => &l.api,
        _ => panic!("libLLVM used before charon_llvm::llvm_sys::load succeeded"),
    }
}

pub type LLVMBool = c_int;
pub type LLVMContextRef = *mut c_void;
pub type LLVMModuleRef = *mut c_void;
pub type LLVMBuilderRef = *mut c_void;
pub type LLVMTypeRef = *mut c_void;
pub type LLVMValueRef = *mut c_void;
pub type LLVMBasicBlockRef = *mut c_void;
pub type LLVMMetadataRef = *mut c_void;
pub type LLVMAttributeRef = *mut c_void;
pub type LLVMTargetRef = *mut c_void;

pub const LLVMAttributeFunctionIndex: c_uint = c_uint::MAX;
pub type LLVMTargetMachineRef = *mut c_void;
pub type LLVMPassBuilderOptionsRef = *mut c_void;
pub type LLVMErrorRef = *mut c_void;

// LLVMIntPredicate
pub const LLVMIntEQ: c_int = 32;
pub const LLVMIntNE: c_int = 33;
pub const LLVMIntUGT: c_int = 34;
pub const LLVMIntUGE: c_int = 35;
pub const LLVMIntULT: c_int = 36;
pub const LLVMIntULE: c_int = 37;
pub const LLVMIntSGT: c_int = 38;
pub const LLVMIntSGE: c_int = 39;
pub const LLVMIntSLT: c_int = 40;
pub const LLVMIntSLE: c_int = 41;

// LLVMRealPredicate
pub const LLVMRealPredicateFalse: c_int = 0;
pub const LLVMRealOEQ: c_int = 1;
pub const LLVMRealOGT: c_int = 2;
pub const LLVMRealOGE: c_int = 3;
pub const LLVMRealOLT: c_int = 4;
pub const LLVMRealOLE: c_int = 5;
pub const LLVMRealONE: c_int = 6;
pub const LLVMRealORD: c_int = 7;
pub const LLVMRealUNO: c_int = 8;
pub const LLVMRealUEQ: c_int = 9;
pub const LLVMRealUGT: c_int = 10;
pub const LLVMRealUGE: c_int = 11;
pub const LLVMRealULT: c_int = 12;
pub const LLVMRealULE: c_int = 13;
pub const LLVMRealUNE: c_int = 14;
pub const LLVMRealPredicateTrue: c_int = 15;

// LLVMCodeGenOptLevel
pub const LLVMCodeGenLevelNone: c_int = 0;
pub const LLVMCodeGenLevelLess: c_int = 1;
pub const LLVMCodeGenLevelDefault: c_int = 2;
pub const LLVMCodeGenLevelAggressive: c_int = 3;

// LLVMRelocMode
pub const LLVMRelocDefault: c_int = 0;
pub const LLVMRelocStatic: c_int = 1;
pub const LLVMRelocPIC: c_int = 2;

// LLVMCodeModel
pub const LLVMCodeModelDefault: c_int = 0;

// LLVMCodeGenFileType
pub const LLVMAssemblyFile: c_int = 0;
pub const LLVMObjectFile: c_int = 1;

// LLVMVisibility
pub const LLVMDefaultVisibility: c_int = 0;
pub const LLVMHiddenVisibility: c_int = 1;
pub const LLVMProtectedVisibility: c_int = 2;

// LLVMUnnamedAddr
pub const LLVMGlobalUnnamedAddr: c_int = 2;

// LLVMLinkage
pub const LLVMExternalLinkage: c_int = 0;
pub const LLVMAvailableExternallyLinkage: c_int = 1;
pub const LLVMInternalLinkage: c_int = 8;
pub const LLVMPrivateLinkage: c_int = 9;

// LLVMThreadLocalMode
pub const LLVMNotThreadLocal: c_int = 0;
pub const LLVMGeneralDynamicTLSModel: c_int = 1;
pub const LLVMLocalDynamicTLSModel: c_int = 2;
pub const LLVMInitialExecTLSModel: c_int = 3;
pub const LLVMLocalExecTLSModel: c_int = 4;

// LLVMAtomicOrdering
pub const LLVMAtomicOrderingNotAtomic: c_int = 0;
pub const LLVMAtomicOrderingUnordered: c_int = 1;
pub const LLVMAtomicOrderingMonotonic: c_int = 2;
pub const LLVMAtomicOrderingAcquire: c_int = 4;
pub const LLVMAtomicOrderingRelease: c_int = 5;
pub const LLVMAtomicOrderingAcquireRelease: c_int = 6;
pub const LLVMAtomicOrderingSequentiallyConsistent: c_int = 7;

// LLVMAtomicRMWBinOp
pub const LLVMAtomicRMWBinOpXchg: c_int = 0;
pub const LLVMAtomicRMWBinOpAdd: c_int = 1;
pub const LLVMAtomicRMWBinOpSub: c_int = 2;
pub const LLVMAtomicRMWBinOpAnd: c_int = 3;
pub const LLVMAtomicRMWBinOpNand: c_int = 4;
pub const LLVMAtomicRMWBinOpOr: c_int = 5;
pub const LLVMAtomicRMWBinOpXor: c_int = 6;

// LLVMTailCallKind
pub const LLVMTailCallKindNone: c_int = 0;
pub const LLVMTailCallKindTail: c_int = 1;
pub const LLVMTailCallKindMustTail: c_int = 2;
pub const LLVMTailCallKindNoTail: c_int = 3;

// LLVMVerifierFailureAction
pub const LLVMAbortProcessAction: c_int = 0;
pub const LLVMPrintMessageAction: c_int = 1;
pub const LLVMReturnStatusAction: c_int = 2;

// LLVMFastMathFlags
pub const LLVMFastMathAllowReassoc: c_uint = 1 << 0;
pub const LLVMFastMathNoNaNs: c_uint = 1 << 1;
pub const LLVMFastMathNoInfs: c_uint = 1 << 2;
pub const LLVMFastMathNoSignedZeros: c_uint = 1 << 3;
pub const LLVMFastMathAllowReciprocal: c_uint = 1 << 4;
pub const LLVMFastMathAllowContract: c_uint = 1 << 5;
pub const LLVMFastMathApproxFunc: c_uint = 1 << 6;
/// Safe fast-math for `f32`/`f32x4` arithmetic: FMA contraction, reassociation, signed-zero,
/// and reciprocal without assuming NoNaNs/NoInfs (keeps NaN comparisons intact).
pub const LLVMFastMathSafeF32: c_uint = LLVMFastMathAllowReassoc
    | LLVMFastMathNoSignedZeros
    | LLVMFastMathAllowReciprocal
    | LLVMFastMathAllowContract;
/// Fast-math for `f32`/`f32x4` `min`/`max`: enables single-instruction `vminps`/`vmaxps` instead
/// of IEEE-754-2019 NaN-propagating 4-instruction compare+blend sequences.
pub const LLVMFastMathMinMaxF32: c_uint = LLVMFastMathNoNaNs | LLVMFastMathNoSignedZeros;
/// Fast-math for `f32`/`f32x4` `sqrt`: enables `vrsqrtps`/`vrsqrtss` + Newton-Raphson for `1/sqrt`.
pub const LLVMFastMathSqrtF32: c_uint = LLVMFastMathSafeF32 | LLVMFastMathApproxFunc;

// SAFETY: Bindings to libLLVM C API functions verified against `/usr/include/llvm-c/`.
// libLLVM is loaded at runtime (`dlopen`) so charon builds and runs without LLVM installed;
// the LLVM backend is simply unavailable then (see [`load`]).
llvm_api! {
    pub fn LLVMInitializeX86TargetInfo();
    pub fn LLVMInitializeX86Target();
    pub fn LLVMInitializeX86TargetMC();
    pub fn LLVMInitializeX86AsmPrinter();
    pub fn LLVMParseCommandLineOptions(argc: c_int, argv: *const *const c_char, overview: *const c_char);
    pub fn LLVMGetDefaultTargetTriple() -> *mut c_char;
    pub fn LLVMGetHostCPUName() -> *mut c_char;
    pub fn LLVMGetHostCPUFeatures() -> *mut c_char;
    pub fn LLVMDisposeMessage(msg: *mut c_char);
    pub fn LLVMGetTargetFromTriple(triple: *const c_char, t: *mut LLVMTargetRef, err: *mut *mut c_char) -> LLVMBool;
    pub fn LLVMCreateTargetMachine(t: LLVMTargetRef, triple: *const c_char, cpu: *const c_char, features: *const c_char, level: c_int, reloc: c_int, code_model: c_int) -> LLVMTargetMachineRef;
    pub fn LLVMDisposeTargetMachine(tm: LLVMTargetMachineRef);
    pub fn LLVMTargetMachineEmitToFile(tm: LLVMTargetMachineRef, m: LLVMModuleRef, filename: *const c_char, codegen: c_int, err: *mut *mut c_char) -> LLVMBool;
    pub fn LLVMCreatePassBuilderOptions() -> LLVMPassBuilderOptionsRef;
    pub fn LLVMDisposePassBuilderOptions(opts: LLVMPassBuilderOptionsRef);
    pub fn LLVMRunPasses(m: LLVMModuleRef, passes: *const c_char, tm: LLVMTargetMachineRef, opts: LLVMPassBuilderOptionsRef) -> LLVMErrorRef;
    pub fn LLVMGetErrorMessage(err: LLVMErrorRef) -> *mut c_char;
    pub fn LLVMVerifyModule(m: LLVMModuleRef, action: c_int, out_message: *mut *mut c_char) -> LLVMBool;
    pub fn LLVMPrintModuleToString(m: LLVMModuleRef) -> *mut c_char;
    pub fn LLVMContextCreate() -> LLVMContextRef;
    pub fn LLVMContextDispose(c: LLVMContextRef);
    pub fn LLVMModuleCreateWithNameInContext(name: *const c_char, c: LLVMContextRef) -> LLVMModuleRef;
    pub fn LLVMDisposeModule(m: LLVMModuleRef);
    pub fn LLVMSetTarget(m: LLVMModuleRef, triple: *const c_char);
    pub fn LLVMCreateBuilderInContext(c: LLVMContextRef) -> LLVMBuilderRef;
    pub fn LLVMDisposeBuilder(b: LLVMBuilderRef);
    pub fn LLVMVoidTypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    pub fn LLVMInt1TypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    pub fn LLVMInt8TypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    pub fn LLVMInt16TypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    pub fn LLVMInt32TypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    pub fn LLVMInt64TypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    pub fn LLVMIntTypeInContext(c: LLVMContextRef, num_bits: c_uint) -> LLVMTypeRef;
    pub fn LLVMFloatTypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    pub fn LLVMDoubleTypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    pub fn LLVMPointerTypeInContext(c: LLVMContextRef, addr_space: c_uint) -> LLVMTypeRef;
    pub fn LLVMVectorType(elem_ty: LLVMTypeRef, elem_count: c_uint) -> LLVMTypeRef;
    pub fn LLVMArrayType2(elem_ty: LLVMTypeRef, elem_count: u64) -> LLVMTypeRef;
    pub fn LLVMStructTypeInContext(c: LLVMContextRef, elem_tys: *mut LLVMTypeRef, elem_count: c_uint, packed: LLVMBool) -> LLVMTypeRef;
    pub fn LLVMFunctionType(ret: LLVMTypeRef, params: *mut LLVMTypeRef, n: c_uint, vararg: LLVMBool) -> LLVMTypeRef;
    pub fn LLVMTypeOf(val: LLVMValueRef) -> LLVMTypeRef;
    pub fn LLVMAddGlobal(m: LLVMModuleRef, ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMGetNamedGlobal(m: LLVMModuleRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMSetInitializer(gv: LLVMValueRef, init: LLVMValueRef);
    pub fn LLVMSetGlobalConstant(gv: LLVMValueRef, is_const: LLVMBool);
    pub fn LLVMSetUnnamedAddress(gv: LLVMValueRef, unnamed_addr: c_int);
    pub fn LLVMBlockAddress(f: LLVMValueRef, bb: LLVMBasicBlockRef) -> LLVMValueRef;
    pub fn LLVMSetThreadLocalMode(gv: LLVMValueRef, mode: c_int);
    pub fn LLVMSetVisibility(gv: LLVMValueRef, viz: c_int);
    pub fn LLVMSetLinkage(gv: LLVMValueRef, linkage: c_int);
    pub fn LLVMSetSection(gv: LLVMValueRef, section: *const c_char);
    pub fn LLVMSetAlignment(val: LLVMValueRef, bytes: c_uint);
    pub fn LLVMAddFunction(m: LLVMModuleRef, name: *const c_char, ty: LLVMTypeRef) -> LLVMValueRef;
    pub fn LLVMGetNamedFunction(m: LLVMModuleRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMGetParam(f: LLVMValueRef, idx: c_uint) -> LLVMValueRef;
    pub fn LLVMSetPersonalityFn(f: LLVMValueRef, pers_fn: LLVMValueRef);
    pub fn LLVMGetEnumAttributeKindForName(name: *const c_char, len: usize) -> c_uint;
    pub fn LLVMCreateEnumAttribute(c: LLVMContextRef, kind_id: c_uint, val: u64) -> LLVMAttributeRef;
    pub fn LLVMAddAttributeAtIndex(f: LLVMValueRef, idx: c_uint, attr: LLVMAttributeRef);
    pub fn LLVMLookupIntrinsicID(name: *const c_char, name_len: usize) -> c_uint;
    pub fn LLVMGetIntrinsicDeclaration(m: LLVMModuleRef, id: c_uint, overload_tys: *mut LLVMTypeRef, overload_count: usize) -> LLVMValueRef;
    pub fn LLVMIntrinsicGetType(c: LLVMContextRef, id: c_uint, overload_tys: *mut LLVMTypeRef, overload_count: usize) -> LLVMTypeRef;
    pub fn LLVMGetMDKindIDInContext(c: LLVMContextRef, name: *const c_char, len: c_uint) -> c_uint;
    pub fn LLVMMDNodeInContext2(c: LLVMContextRef, mds: *mut LLVMMetadataRef, count: usize) -> LLVMMetadataRef;
    pub fn LLVMMetadataAsValue(c: LLVMContextRef, md: LLVMMetadataRef) -> LLVMValueRef;
    pub fn LLVMSetMetadata(val: LLVMValueRef, kind_id: c_uint, node: LLVMValueRef);
    pub fn LLVMConstNull(ty: LLVMTypeRef) -> LLVMValueRef;
    pub fn LLVMConstPointerNull(ty: LLVMTypeRef) -> LLVMValueRef;
    pub fn LLVMGetUndef(ty: LLVMTypeRef) -> LLVMValueRef;
    pub fn LLVMGetPoison(ty: LLVMTypeRef) -> LLVMValueRef;
    pub fn LLVMConstInt(ty: LLVMTypeRef, n: u64, sign_ext: LLVMBool) -> LLVMValueRef;
    pub fn LLVMConstReal(ty: LLVMTypeRef, n: f64) -> LLVMValueRef;
    pub fn LLVMConstVector(vals: *mut LLVMValueRef, count: c_uint) -> LLVMValueRef;
    pub fn LLVMConstArray2(elem_ty: LLVMTypeRef, vals: *mut LLVMValueRef, len: u64) -> LLVMValueRef;
    pub fn LLVMConstStructInContext(c: LLVMContextRef, vals: *mut LLVMValueRef, count: c_uint, packed: LLVMBool) -> LLVMValueRef;
    pub fn LLVMConstStringInContext(c: LLVMContextRef, s: *const c_char, len: c_uint, dont_null_terminate: LLVMBool) -> LLVMValueRef;
    pub fn LLVMAppendBasicBlockInContext(c: LLVMContextRef, f: LLVMValueRef, name: *const c_char) -> LLVMBasicBlockRef;
    pub fn LLVMPositionBuilderAtEnd(b: LLVMBuilderRef, bb: LLVMBasicBlockRef);
    pub fn LLVMPositionBuilderBefore(b: LLVMBuilderRef, instr: LLVMValueRef);
    pub fn LLVMGetInsertBlock(b: LLVMBuilderRef) -> LLVMBasicBlockRef;
    pub fn LLVMGetFirstInstruction(bb: LLVMBasicBlockRef) -> LLVMValueRef;
    pub fn LLVMGetBasicBlockTerminator(bb: LLVMBasicBlockRef) -> LLVMValueRef;
    pub fn LLVMGetEntryBasicBlock(f: LLVMValueRef) -> LLVMBasicBlockRef;
    pub fn LLVMBuildAlloca(b: LLVMBuilderRef, ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildLoad2(b: LLVMBuilderRef, ty: LLVMTypeRef, ptr: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildStore(b: LLVMBuilderRef, val: LLVMValueRef, ptr: LLVMValueRef) -> LLVMValueRef;
    pub fn LLVMSetOrdering(inst: LLVMValueRef, ordering: c_int);
    pub fn LLVMSetVolatile(inst: LLVMValueRef, is_volatile: LLVMBool);
    pub fn LLVMBuildGEP2(b: LLVMBuilderRef, ty: LLVMTypeRef, ptr: LLVMValueRef, idxs: *mut LLVMValueRef, n: c_uint, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildMemMove(b: LLVMBuilderRef, dst: LLVMValueRef, dst_align: c_uint, src: LLVMValueRef, src_align: c_uint, size: LLVMValueRef) -> LLVMValueRef;
    pub fn LLVMBuildMemSet(b: LLVMBuilderRef, ptr: LLVMValueRef, val: LLVMValueRef, len: LLVMValueRef, align: c_uint) -> LLVMValueRef;
    pub fn LLVMBuildAtomicRMW(b: LLVMBuilderRef, op: c_int, ptr: LLVMValueRef, val: LLVMValueRef, ordering: c_int, single_thread: LLVMBool) -> LLVMValueRef;
    pub fn LLVMBuildAtomicCmpXchg(b: LLVMBuilderRef, ptr: LLVMValueRef, cmp: LLVMValueRef, new_val: LLVMValueRef, success_ordering: c_int, failure_ordering: c_int, single_thread: LLVMBool) -> LLVMValueRef;
    pub fn LLVMBuildFence(b: LLVMBuilderRef, ordering: c_int, single_thread: LLVMBool, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildTrunc(b: LLVMBuilderRef, val: LLVMValueRef, dst: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildZExt(b: LLVMBuilderRef, val: LLVMValueRef, dst: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildSExt(b: LLVMBuilderRef, val: LLVMValueRef, dst: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildFPToUI(b: LLVMBuilderRef, val: LLVMValueRef, dst: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildFPToSI(b: LLVMBuilderRef, val: LLVMValueRef, dst: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildUIToFP(b: LLVMBuilderRef, val: LLVMValueRef, dst: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildSIToFP(b: LLVMBuilderRef, val: LLVMValueRef, dst: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildFPTrunc(b: LLVMBuilderRef, val: LLVMValueRef, dst: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildFPExt(b: LLVMBuilderRef, val: LLVMValueRef, dst: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildBitCast(b: LLVMBuilderRef, val: LLVMValueRef, dst: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildPtrToInt(b: LLVMBuilderRef, val: LLVMValueRef, dst: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildIntToPtr(b: LLVMBuilderRef, val: LLVMValueRef, dst: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildAdd(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildSub(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildMul(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildUDiv(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildSDiv(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildURem(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildSRem(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildShl(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildLShr(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildAShr(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildAnd(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMSetIsInBounds(gep: LLVMValueRef, in_bounds: LLVMBool);
    pub fn LLVMSetNUW(arith_inst: LLVMValueRef, has_nuw: LLVMBool);
    pub fn LLVMSetNSW(arith_inst: LLVMValueRef, has_nsw: LLVMBool);
    pub fn LLVMBuildOr(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildXor(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildNot(b: LLVMBuilderRef, v: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildNeg(b: LLVMBuilderRef, v: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildFAdd(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildFSub(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildFMul(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildFDiv(b: LLVMBuilderRef, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildFNeg(b: LLVMBuilderRef, v: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMSetFastMathFlags(val: LLVMValueRef, flags: c_uint);
    pub fn LLVMBuildICmp(b: LLVMBuilderRef, op: c_int, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildFCmp(b: LLVMBuilderRef, op: c_int, l: LLVMValueRef, r: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildSelect(b: LLVMBuilderRef, cond: LLVMValueRef, t: LLVMValueRef, f: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildExtractElement(b: LLVMBuilderRef, vec: LLVMValueRef, idx: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildInsertElement(b: LLVMBuilderRef, vec: LLVMValueRef, elem: LLVMValueRef, idx: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildShuffleVector(b: LLVMBuilderRef, v1: LLVMValueRef, v2: LLVMValueRef, mask: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildExtractValue(b: LLVMBuilderRef, agg: LLVMValueRef, idx: c_uint, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildInsertValue(b: LLVMBuilderRef, agg: LLVMValueRef, elem: LLVMValueRef, idx: c_uint, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildCall2(b: LLVMBuilderRef, ty: LLVMTypeRef, f: LLVMValueRef, args: *mut LLVMValueRef, n: c_uint, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMSetTailCallKind(call_inst: LLVMValueRef, kind: c_int);
    pub fn LLVMBuildInvoke2(b: LLVMBuilderRef, ty: LLVMTypeRef, f: LLVMValueRef, args: *mut LLVMValueRef, n: c_uint, then_bb: LLVMBasicBlockRef, catch_bb: LLVMBasicBlockRef, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMBuildLandingPad(b: LLVMBuilderRef, ty: LLVMTypeRef, pers_fn: LLVMValueRef, num_clauses: c_uint, name: *const c_char) -> LLVMValueRef;
    pub fn LLVMAddClause(lpad: LLVMValueRef, clause: LLVMValueRef);
    pub fn LLVMBuildBr(b: LLVMBuilderRef, dst: LLVMBasicBlockRef) -> LLVMValueRef;
    pub fn LLVMBuildCondBr(b: LLVMBuilderRef, cond: LLVMValueRef, t: LLVMBasicBlockRef, f: LLVMBasicBlockRef) -> LLVMValueRef;
    pub fn LLVMBuildSwitch(b: LLVMBuilderRef, v: LLVMValueRef, default: LLVMBasicBlockRef, n: c_uint) -> LLVMValueRef;
    pub fn LLVMBuildIndirectBr(b: LLVMBuilderRef, addr: LLVMValueRef, num_dests: c_uint) -> LLVMValueRef;
    pub fn LLVMAddDestination(ibr: LLVMValueRef, dest: LLVMBasicBlockRef);
    pub fn LLVMAddCase(sw: LLVMValueRef, on_val: LLVMValueRef, dst: LLVMBasicBlockRef);
    pub fn LLVMBuildRet(b: LLVMBuilderRef, v: LLVMValueRef) -> LLVMValueRef;
    pub fn LLVMBuildRetVoid(b: LLVMBuilderRef) -> LLVMValueRef;
    pub fn LLVMBuildUnreachable(b: LLVMBuilderRef) -> LLVMValueRef;
}

/// Empty NUL-terminated C string for unnamed LLVM instructions.
pub const EMPTY: *const c_char = c"".as_ptr();

/// Convert a Rust `&str` to an owned `CString` (stripping any interior NULs).
#[must_use]
pub fn cstr(s: &str) -> CString {
    CString::new(s).unwrap_or_else(|_| CString::new(s.replace('\0', "_")).unwrap_or_default())
}

/// Take ownership of an LLVM-allocated `char*` message and dispose it.
///
/// # Safety
/// `ptr` must be a valid pointer returned by an LLVM C API function, or null.
pub unsafe fn take_llvm_message(ptr: *mut c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    // SAFETY: caller guarantees `ptr` is an LLVM-allocated NUL-terminated C string.
    let s = unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned();
    // SAFETY: `ptr` was allocated by LLVM.
    unsafe { LLVMDisposeMessage(ptr) };
    s
}

/// Attach an enum attribute by name to a function (`LLVMAttributeFunctionIndex`) or parameter (`1..=N`).
///
/// # Safety
/// `ctx` and `func` must be valid LLVM handles in the same context.
pub unsafe fn add_enum_attr(
    ctx: LLVMContextRef,
    func: LLVMValueRef,
    idx: c_uint,
    name: &str,
    val: u64,
) {
    unsafe {
        let kind = LLVMGetEnumAttributeKindForName(name.as_ptr().cast(), name.len());
        if kind != 0 {
            let attr = LLVMCreateEnumAttribute(ctx, kind, val);
            LLVMAddAttributeAtIndex(func, idx, attr);
        }
    }
}

/// Attach `uwtable(async)` to a function so LLVM emits DWARF `.eh_frame` unwind tables.
///
/// # Safety
/// `ctx` and `func` must be valid LLVM handles in the same context.
pub unsafe fn add_uwtable_attr(ctx: LLVMContextRef, func: LLVMValueRef) {
    unsafe {
        add_enum_attr(ctx, func, LLVMAttributeFunctionIndex, "uwtable", 2);
    }
}
