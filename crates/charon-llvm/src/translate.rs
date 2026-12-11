//! WebAssembly function body → LLVM IR translator.
//!
//! Covers all 418+ opcodes used by `WebClient.wasm` (scalar integer/float, bulk memory,
//! threads/atomics, reference-types, multi-value, SIMD128, and zero-cost DWARF `try_table` EH).

use std::collections::{HashMap, HashSet};
use std::ffi::c_uint;

use anyhow::{Context as _, Result, bail};
use wasmparser::{BlockType, Catch, FunctionBody, MemArg, Operator};

use crate::eh::{
    TRAP_INDIRECT_CALL_TYPE_MISMATCH, TRAP_INT_DIV_BY_ZERO, TRAP_INT_OVERFLOW,
    TRAP_INVALID_CONVERSION, TRAP_OUT_OF_BOUNDS_MEMORY, TRAP_OUT_OF_BOUNDS_TABLE, TRAP_UNREACHABLE,
    WASM_EXN_PAYLOAD_OFFSET, WASM_EXN_TAG_OFFSET,
};
use crate::llvm_sys::{
    EMPTY, LLVMAddCase, LLVMAddClause, LLVMAddDestination, LLVMAddFunction, LLVMAddGlobal,
    LLVMAppendBasicBlockInContext, LLVMArrayType2, LLVMAtomicOrderingSequentiallyConsistent,
    LLVMAtomicRMWBinOpAdd, LLVMAtomicRMWBinOpAnd, LLVMAtomicRMWBinOpOr, LLVMAtomicRMWBinOpSub,
    LLVMAtomicRMWBinOpXchg, LLVMAtomicRMWBinOpXor, LLVMAttributeFunctionIndex,
    LLVMAvailableExternallyLinkage, LLVMBasicBlockRef, LLVMBlockAddress, LLVMBuildAShr,
    LLVMBuildAdd, LLVMBuildAlloca, LLVMBuildAnd, LLVMBuildAtomicCmpXchg, LLVMBuildAtomicRMW,
    LLVMBuildBitCast, LLVMBuildBr, LLVMBuildCall2, LLVMBuildCondBr, LLVMBuildExtractValue,
    LLVMBuildFAdd, LLVMBuildFCmp, LLVMBuildFDiv, LLVMBuildFMul, LLVMBuildFNeg, LLVMBuildFPExt,
    LLVMBuildFPToSI, LLVMBuildFPToUI, LLVMBuildFPTrunc, LLVMBuildFSub, LLVMBuildFence,
    LLVMBuildGEP2, LLVMBuildICmp, LLVMBuildIndirectBr, LLVMBuildInsertValue, LLVMBuildIntToPtr,
    LLVMBuildInvoke2, LLVMBuildLShr, LLVMBuildLandingPad, LLVMBuildLoad2, LLVMBuildMemMove,
    LLVMBuildMemSet, LLVMBuildMul, LLVMBuildOr, LLVMBuildPtrToInt, LLVMBuildRet, LLVMBuildRetVoid,
    LLVMBuildSDiv, LLVMBuildSExt, LLVMBuildSIToFP, LLVMBuildSRem, LLVMBuildSelect, LLVMBuildShl,
    LLVMBuildStore, LLVMBuildSub, LLVMBuildSwitch, LLVMBuildTrunc, LLVMBuildUDiv, LLVMBuildUIToFP,
    LLVMBuildURem, LLVMBuildUnreachable, LLVMBuildXor, LLVMBuildZExt, LLVMBuilderRef,
    LLVMConstArray2, LLVMConstInt, LLVMConstNull, LLVMConstPointerNull, LLVMConstReal,
    LLVMContextRef, LLVMDoubleTypeInContext, LLVMFastMathAllowContract, LLVMFastMathMinMaxF32,
    LLVMFastMathSafeF32, LLVMFastMathSqrtF32, LLVMFloatTypeInContext, LLVMFunctionType,
    LLVMGetBasicBlockTerminator, LLVMGetFirstInstruction, LLVMGetInsertBlock,
    LLVMGetIntrinsicDeclaration, LLVMGetMDKindIDInContext, LLVMGetNamedFunction, LLVMGetParam,
    LLVMGetUndef, LLVMGlobalUnnamedAddr, LLVMHiddenVisibility, LLVMInitialExecTLSModel,
    LLVMInt1TypeInContext, LLVMInt8TypeInContext, LLVMInt16TypeInContext, LLVMInt32TypeInContext,
    LLVMInt64TypeInContext, LLVMIntEQ, LLVMIntNE, LLVMIntSGE, LLVMIntSGT, LLVMIntSLE, LLVMIntSLT,
    LLVMIntTypeInContext, LLVMIntUGE, LLVMIntUGT, LLVMIntULE, LLVMIntULT, LLVMIntrinsicGetType,
    LLVMLocalDynamicTLSModel, LLVMLookupIntrinsicID, LLVMMDNodeInContext2, LLVMMetadataAsValue,
    LLVMModuleRef, LLVMPointerTypeInContext, LLVMPositionBuilderAtEnd, LLVMPositionBuilderBefore,
    LLVMPrivateLinkage, LLVMRealOEQ, LLVMRealOGE, LLVMRealOGT, LLVMRealOLE, LLVMRealOLT,
    LLVMRealUNE, LLVMRealUNO, LLVMSetAlignment, LLVMSetFastMathFlags, LLVMSetGlobalConstant,
    LLVMSetInitializer, LLVMSetIsInBounds, LLVMSetLinkage, LLVMSetMetadata, LLVMSetNSW, LLVMSetNUW,
    LLVMSetOrdering, LLVMSetPersonalityFn, LLVMSetSection, LLVMSetThreadLocalMode,
    LLVMSetUnnamedAddress, LLVMSetVisibility, LLVMStructTypeInContext, LLVMTypeRef, LLVMValueRef,
    LLVMVectorType, LLVMVoidTypeInContext, add_enum_attr, add_uwtable_attr, cstr,
};
use crate::wasm_mod::{FuncSig, ParsedModule, WValType};

/// Convert a [`WValType`] to its canonical LLVM type in `ctx`.
pub unsafe fn llvm_val_type_in_ctx(ctx: LLVMContextRef, vt: WValType) -> LLVMTypeRef {
    unsafe {
        match vt {
            WValType::I32 => LLVMInt32TypeInContext(ctx),
            WValType::I64 => LLVMInt64TypeInContext(ctx),
            WValType::F32 => LLVMFloatTypeInContext(ctx),
            WValType::F64 => LLVMDoubleTypeInContext(ctx),
            WValType::V128 => LLVMVectorType(LLVMInt8TypeInContext(ctx), 16),
            WValType::Ref => LLVMPointerTypeInContext(ctx, 0),
        }
    }
}

/// Build an LLVM function type for a Wasm [`FuncSig`] in `ctx`.
pub unsafe fn llvm_func_type_in_ctx(ctx: LLVMContextRef, sig: &FuncSig) -> LLVMTypeRef {
    unsafe {
        let mut params: Vec<LLVMTypeRef> = sig
            .params
            .iter()
            .map(|&t| llvm_val_type_in_ctx(ctx, t))
            .collect();
        let ret = match sig.results.len() {
            0 => LLVMVoidTypeInContext(ctx),
            1 => llvm_val_type_in_ctx(ctx, sig.results[0]),
            _ => {
                let mut fields: Vec<LLVMTypeRef> = sig
                    .results
                    .iter()
                    .map(|&t| llvm_val_type_in_ctx(ctx, t))
                    .collect();
                LLVMStructTypeInContext(ctx, fields.as_mut_ptr(), fields.len() as c_uint, 0)
            }
        };
        LLVMFunctionType(ret, params.as_mut_ptr(), params.len() as c_uint, 0)
    }
}

/// Cached LLVM types and module-level symbol handles for one compilation chunk (`LLVMModule`).
pub struct ChunkBuilder<'m> {
    pub parsed: &'m ParsedModule,
    pub ctx: LLVMContextRef,
    pub module: LLVMModuleRef,
    pub builder: LLVMBuilderRef,
    pub hot: bool,
    pub contract_f32: bool,
    pub fast_math_f32: bool,
    pub explicit_bounds_checks: bool,
    pub unchecked_indirect_calls: bool,

    // Primitive types
    pub ty_i1: LLVMTypeRef,
    pub ty_i8: LLVMTypeRef,
    pub ty_i16: LLVMTypeRef,
    pub ty_i32: LLVMTypeRef,
    pub ty_i64: LLVMTypeRef,
    pub ty_i128: LLVMTypeRef,
    pub ty_f32: LLVMTypeRef,
    pub ty_f64: LLVMTypeRef,
    pub ty_ptr: LLVMTypeRef,
    pub ty_v16i8: LLVMTypeRef,
    pub ty_v8i16: LLVMTypeRef,
    pub ty_v4i32: LLVMTypeRef,
    pub ty_v2i64: LLVMTypeRef,
    pub ty_v4f32: LLVMTypeRef,
    pub ty_v2f64: LLVMTypeRef,
    pub ty_lpad: LLVMTypeRef,
    pub ty_table_entry: LLVMTypeRef,

    // Invariant-load metadata node for immutable runtime pointers
    pub md_invariant_kind: c_uint,
    pub md_empty_node: LLVMValueRef,

    // External hidden globals defined in `meta.o`
    pub gv_mem_base: LLVMValueRef,
    pub gv_mem_bytes: LLVMValueRef,
    pub gv_mem_pages: LLVMValueRef,
    pub gv_globals: LLVMValueRef,
    pub gv_imports: LLVMValueRef,
    pub gv_table: LLVMValueRef,

    // Runtime helper functions defined in `meta.o`
    pub fn_trap: LLVMValueRef,
    pub ty_fn_trap: LLVMTypeRef,
    pub fn_throw: LLVMValueRef,
    pub ty_fn_throw: LLVMTypeRef,
    pub fn_throw_ref: LLVMValueRef,
    pub ty_fn_throw_ref: LLVMTypeRef,
    pub fn_eh_personality: LLVMValueRef,
    pub fn_memory_init: LLVMValueRef,
    pub ty_fn_memory_init: LLVMTypeRef,
    pub fn_data_drop: LLVMValueRef,
    pub ty_fn_data_drop: LLVMTypeRef,
    pub fn_atomic_wait32: LLVMValueRef,
    pub ty_fn_atomic_wait32: LLVMTypeRef,
    pub fn_atomic_wait64: LLVMValueRef,
    pub ty_fn_atomic_wait64: LLVMTypeRef,
    pub fn_atomic_notify: LLVMValueRef,
    pub ty_fn_atomic_notify: LLVMTypeRef,

    /// Declared functions in this chunk (`func_idx -> LLVMValueRef`).
    declared_funcs: HashMap<u32, LLVMValueRef>,
    /// Monotonic counter for private `indirectbr` jump-table globals in this chunk.
    br_table_counter: usize,
}

impl<'m> ChunkBuilder<'m> {
    /// # Safety
    /// `ctx`, `module`, `builder` must be valid LLVM handles belonging to the same context.
    pub unsafe fn new(
        parsed: &'m ParsedModule,
        ctx: LLVMContextRef,
        module: LLVMModuleRef,
        builder: LLVMBuilderRef,
        hot: bool,
        contract_f32: bool,
        fast_math_f32: bool,
        explicit_bounds_checks: bool,
        initial_exec_tls: bool,
        unchecked_indirect_calls: bool,
    ) -> Self {
        unsafe {
            let ty_void = LLVMVoidTypeInContext(ctx);
            let ty_i1 = LLVMInt1TypeInContext(ctx);
            let ty_i8 = LLVMInt8TypeInContext(ctx);
            let ty_i16 = LLVMInt16TypeInContext(ctx);
            let ty_i32 = LLVMInt32TypeInContext(ctx);
            let ty_i64 = LLVMInt64TypeInContext(ctx);
            let ty_i128 = LLVMIntTypeInContext(ctx, 128);
            let ty_f32 = LLVMFloatTypeInContext(ctx);
            let ty_f64 = LLVMDoubleTypeInContext(ctx);
            let ty_ptr = LLVMPointerTypeInContext(ctx, 0);
            let ty_v16i8 = LLVMVectorType(ty_i8, 16);
            let ty_v8i16 = LLVMVectorType(ty_i16, 8);
            let ty_v4i32 = LLVMVectorType(ty_i32, 4);
            let ty_v2i64 = LLVMVectorType(ty_i64, 2);
            let ty_v4f32 = LLVMVectorType(ty_f32, 4);
            let ty_v2f64 = LLVMVectorType(ty_f64, 2);
            let mut lpad_fields = [ty_ptr, ty_i32];
            let ty_lpad = LLVMStructTypeInContext(ctx, lpad_fields.as_mut_ptr(), 2, 0);
            let mut tbl_fields = [ty_ptr, ty_i64];
            let ty_table_entry = LLVMStructTypeInContext(ctx, tbl_fields.as_mut_ptr(), 2, 0);

            let inv_name = c"invariant.load";
            let md_invariant_kind =
                LLVMGetMDKindIDInContext(ctx, inv_name.as_ptr(), inv_name.count_bytes() as c_uint);
            let empty_md = LLVMMDNodeInContext2(ctx, std::ptr::null_mut(), 0);
            let md_empty_node = LLVMMetadataAsValue(ctx, empty_md);

            // External declarations of hidden globals defined in `meta.o`
            let decl_gv = |name: &str, ty: LLVMTypeRef| {
                let g = LLVMAddGlobal(module, ty, cstr(name).as_ptr());
                LLVMSetVisibility(g, LLVMHiddenVisibility);
                g
            };

            // Linear memory base/size and import table are initialized once before any Wasm code
            // runs (and fixed-size memory never moves or grows), so marking these declarations
            // `constant` lets LLVM's IR & MachineLICM hoist them out of all hot loops.
            let gv_mem_base = decl_gv("__cw_mem_base", ty_ptr);
            LLVMSetGlobalConstant(gv_mem_base, 1);
            let gv_mem_bytes = decl_gv("__cw_mem_bytes", ty_i64);
            LLVMSetGlobalConstant(gv_mem_bytes, 1);
            let gv_mem_pages = decl_gv("__cw_mem_pages", ty_i32);
            LLVMSetGlobalConstant(gv_mem_pages, 1);

            let n_globals = parsed.globals.len().max(1) as u64;
            let gv_globals = decl_gv("__cw_globals", LLVMArrayType2(ty_i64, n_globals));
            LLVMSetThreadLocalMode(
                gv_globals,
                if initial_exec_tls {
                    LLVMInitialExecTLSModel
                } else {
                    LLVMLocalDynamicTLSModel
                },
            );

            let n_imports = parsed.num_imports().max(1) as u64;
            let gv_imports = decl_gv("__cw_imports", LLVMArrayType2(ty_ptr, n_imports));
            LLVMSetGlobalConstant(gv_imports, 1);

            let tlen = parsed.table_len.max(1) as u64;
            let gv_table = decl_gv("__cw_table", LLVMArrayType2(ty_table_entry, tlen));
            LLVMSetGlobalConstant(gv_table, 1);

            // Runtime helper declarations (defined with hidden visibility in `meta.o`)
            let decl_fn = |name: &str, ret: LLVMTypeRef, params: &mut [LLVMTypeRef]| {
                let fty = LLVMFunctionType(ret, params.as_mut_ptr(), params.len() as c_uint, 0);
                let f = LLVMAddFunction(module, cstr(name).as_ptr(), fty);
                LLVMSetVisibility(f, LLVMHiddenVisibility);
                (f, fty)
            };

            let (fn_trap, ty_fn_trap) = decl_fn("__cw_trap", ty_void, &mut [ty_i32]);
            add_enum_attr(ctx, fn_trap, LLVMAttributeFunctionIndex, "cold", 0);
            add_enum_attr(ctx, fn_trap, LLVMAttributeFunctionIndex, "noreturn", 0);
            let (fn_throw, ty_fn_throw) = decl_fn("__cw_throw", ty_void, &mut [ty_i32, ty_i32]);
            add_enum_attr(ctx, fn_throw, LLVMAttributeFunctionIndex, "cold", 0);
            add_enum_attr(ctx, fn_throw, LLVMAttributeFunctionIndex, "noreturn", 0);
            let (fn_throw_ref, ty_fn_throw_ref) = decl_fn("__cw_throw_ref", ty_void, &mut [ty_ptr]);
            add_enum_attr(ctx, fn_throw_ref, LLVMAttributeFunctionIndex, "cold", 0);
            add_enum_attr(ctx, fn_throw_ref, LLVMAttributeFunctionIndex, "noreturn", 0);
            let (fn_eh_personality, _) = decl_fn(
                "__cw_eh_personality",
                ty_i32,
                &mut [ty_i32, ty_i32, ty_i64, ty_ptr, ty_ptr],
            );
            let (fn_memory_init, ty_fn_memory_init) = decl_fn(
                "__cw_memory_init",
                ty_void,
                &mut [ty_i32, ty_i32, ty_i32, ty_i32],
            );
            let (fn_data_drop, ty_fn_data_drop) = decl_fn("__cw_data_drop", ty_void, &mut [ty_i32]);
            let (fn_atomic_wait32, ty_fn_atomic_wait32) =
                decl_fn("__cw_atomic_wait32", ty_i32, &mut [ty_i32, ty_i32, ty_i64]);
            let (fn_atomic_wait64, ty_fn_atomic_wait64) =
                decl_fn("__cw_atomic_wait64", ty_i32, &mut [ty_i32, ty_i64, ty_i64]);
            let (fn_atomic_notify, ty_fn_atomic_notify) =
                decl_fn("__cw_atomic_notify", ty_i32, &mut [ty_i32, ty_i32]);

            Self {
                parsed,
                ctx,
                module,
                builder,
                hot,
                contract_f32,
                fast_math_f32,
                explicit_bounds_checks,
                unchecked_indirect_calls,
                ty_i1,
                ty_i8,
                ty_i16,
                ty_i32,
                ty_i64,
                ty_i128,
                ty_f32,
                ty_f64,
                ty_ptr,
                ty_v16i8,
                ty_v8i16,
                ty_v4i32,
                ty_v2i64,
                ty_v4f32,
                ty_v2f64,
                ty_lpad,
                ty_table_entry,
                md_invariant_kind,
                md_empty_node,
                gv_mem_base,
                gv_mem_bytes,
                gv_mem_pages,
                gv_globals,
                gv_imports,
                gv_table,
                fn_trap,
                ty_fn_trap,
                fn_throw,
                ty_fn_throw,
                fn_throw_ref,
                ty_fn_throw_ref,
                fn_eh_personality,
                fn_memory_init,
                ty_fn_memory_init,
                fn_data_drop,
                ty_fn_data_drop,
                fn_atomic_wait32,
                ty_fn_atomic_wait32,
                fn_atomic_wait64,
                ty_fn_atomic_wait64,
                fn_atomic_notify,
                ty_fn_atomic_notify,
                declared_funcs: HashMap::new(),
                br_table_counter: 0,
            }
        }
    }

    pub fn llvm_val_type(&self, vt: WValType) -> LLVMTypeRef {
        match vt {
            WValType::I32 => self.ty_i32,
            WValType::I64 => self.ty_i64,
            WValType::F32 => self.ty_f32,
            WValType::F64 => self.ty_f64,
            WValType::V128 => self.ty_v16i8,
            WValType::Ref => self.ty_ptr,
        }
    }

    pub unsafe fn llvm_func_type(&self, sig: &FuncSig) -> LLVMTypeRef {
        unsafe { llvm_func_type_in_ctx(self.ctx, sig) }
    }

    /// Declare or fetch a defined Wasm function `__cw_f{func_idx}` in this module.
    pub unsafe fn get_or_declare_func(&mut self, func_idx: u32) -> LLVMValueRef {
        if let Some(&f) = self.declared_funcs.get(&func_idx) {
            return f;
        }
        unsafe {
            let sig = self.parsed.func_sig(func_idx);
            let fty = self.llvm_func_type(sig);
            let name = cstr(&format!("__cw_f{func_idx}"));
            let f = LLVMAddFunction(self.module, name.as_ptr(), fty);
            self.declared_funcs.insert(func_idx, f);
            f
        }
    }

    /// Lookup and declare an LLVM intrinsic by name + overload types.
    pub unsafe fn intrinsic(
        &self,
        name: &str,
        overloads: &mut [LLVMTypeRef],
    ) -> (LLVMValueRef, LLVMTypeRef) {
        unsafe {
            let id = LLVMLookupIntrinsicID(name.as_ptr().cast(), name.len());
            assert!(id != 0, "unknown LLVM intrinsic: {name}");
            let decl = LLVMGetIntrinsicDeclaration(
                self.module,
                id,
                overloads.as_mut_ptr(),
                overloads.len(),
            );
            let ty = LLVMIntrinsicGetType(self.ctx, id, overloads.as_mut_ptr(), overloads.len());
            (decl, ty)
        }
    }

    /// Mark an instruction as loading invariant runtime metadata so LLVM LICM hoists it out of loops.
    pub unsafe fn mark_invariant_load(&self, load_inst: LLVMValueRef) {
        unsafe {
            LLVMSetMetadata(load_inst, self.md_invariant_kind, self.md_empty_node);
        }
    }

    /// Return defined function indices (`0..num_defined()`) declared as external callees in this
    /// chunk that are not yet in `defined` (for ThinLTO-style `available_externally` inlining).
    pub fn external_callee_defs(&self, defined: &HashSet<usize>) -> Vec<usize> {
        let num_imports = self.parsed.num_imports() as u32;
        let mut out: Vec<usize> = self
            .declared_funcs
            .keys()
            .copied()
            .filter_map(|fidx| {
                let d = fidx.checked_sub(num_imports)? as usize;
                (!defined.contains(&d)).then_some(d)
            })
            .collect();
        out.sort_unstable();
        out
    }

    /// Translate `def_idx` with `available_externally` linkage so LLVM `-O3` can inline small
    /// cross-chunk helpers into hot loops without emitting duplicate definitions.
    pub unsafe fn translate_available_externally(&mut self, def_idx: usize) -> Result<()> {
        let func_idx = (self.parsed.num_imports() + def_idx) as u32;
        unsafe {
            self.translate_function_inner(def_idx, true)?;
            let func = self.get_or_declare_func(func_idx);
            LLVMSetLinkage(func, LLVMAvailableExternallyLinkage);
        }
        Ok(())
    }

    /// Translate one defined function (`def_idx` in `0..num_defined()`) into `self.module`.
    pub unsafe fn translate_function(&mut self, def_idx: usize) -> Result<()> {
        unsafe { self.translate_function_inner(def_idx, false) }
    }

    unsafe fn translate_function_inner(
        &mut self,
        def_idx: usize,
        available_externally: bool,
    ) -> Result<()> {
        let func_idx = (self.parsed.num_imports() + def_idx) as u32;
        let sig = self.parsed.func_sig(func_idx).clone();
        let body = self.parsed.body(def_idx)?;

        unsafe {
            let func = self.get_or_declare_func(func_idx);
            add_uwtable_attr(self.ctx, func);
            if self.hot && !available_externally {
                LLVMSetSection(func, c".text.hot".as_ptr());
            }
            // Non-exported internal functions can keep hidden visibility? Exported functions and
            // start function MUST have default visibility so `dlsym` finds them. Keeping default
            // visibility on `__cw_f{i}` works cleanly with `-Bsymbolic` during `ld.lld -shared`!

            let entry_bb = LLVMAppendBasicBlockInContext(self.ctx, func, c"entry".as_ptr());
            LLVMPositionBuilderAtEnd(self.builder, entry_bb);

            // Idiom recognition: replace musl/Emscripten scalar `memcmp(a, b, n)` with native
            // libc `@memcmp` so LLVM can optimize constant-length compares (`bcmp`/AVX-512) and
            // dynamic compares dispatch to glibc's vectorized `__memcmp_evex_movbe` / AVX2 IFUNC.
            let r = body.range();
            if is_musl_memcmp(
                &sig,
                &self.parsed.wasm_bytes[r.start as usize..r.end as usize],
            ) {
                self.emit_native_memcmp(func);
                return Ok(());
            }

            // Allocate entry-block stack slots for params and locals.
            let mut locals: Vec<(LLVMValueRef, WValType)> = Vec::new();
            for (i, &pt) in sig.params.iter().enumerate() {
                let lty = self.llvm_val_type(pt);
                let slot = LLVMBuildAlloca(self.builder, lty, EMPTY);
                let param = LLVMGetParam(func, i as c_uint);
                LLVMBuildStore(self.builder, param, slot);
                locals.push((slot, pt));
            }
            let locals_reader = body.get_locals_reader()?;
            for local in locals_reader {
                let (count, vt) = local?;
                let wt = WValType::from_parser(vt)?;
                let lty = self.llvm_val_type(wt);
                let zero = LLVMConstNull(lty);
                for _ in 0..count {
                    let slot = LLVMBuildAlloca(self.builder, lty, EMPTY);
                    LLVMBuildStore(self.builder, zero, slot);
                    locals.push((slot, wt));
                }
            }

            // Create body start block so all entry allocas stay in `entry_bb`.
            let body_bb = LLVMAppendBasicBlockInContext(self.ctx, func, c"body".as_ptr());
            let end_bb = LLVMAppendBasicBlockInContext(self.ctx, func, c"ret".as_ptr());

            let mut ft = FuncTranslator {
                cb: self,
                func,
                entry_bb,
                is_available_externally: available_externally,
                locals,
                stack: Vec::with_capacity(64),
                frames: Vec::with_capacity(32),
                lpad_stack: Vec::new(),
                has_eh: false,
                mem_base: std::ptr::null_mut(),
            };

            let ret_allocas = ft.alloc_slots(&sig.results);
            LLVMPositionBuilderAtEnd(ft.cb.builder, entry_bb);
            LLVMBuildBr(ft.cb.builder, body_bb);
            LLVMPositionBuilderAtEnd(ft.cb.builder, body_bb);

            ft.frames.push(ControlFrame {
                kind: FrameKind::Function,
                params: Vec::new(),
                results: sig.results.clone(),
                stack_height: 0,
                unreachable: false,
                branch_bb: end_bb,
                end_bb,
                else_bb: std::ptr::null_mut(),
                branch_allocas: ret_allocas.clone(),
                end_allocas: ret_allocas,
                param_allocas: Vec::new(),
            });

            ft.translate_body(&body)
                .with_context(|| format!("translating func #{func_idx} (def #{def_idx})"))?;

            if ft.has_eh {
                LLVMSetPersonalityFn(func, ft.cb.fn_eh_personality);
            }
        }
        Ok(())
    }

    /// Lower a recognized Wasm `memcmp(a: i32, b: i32, n: i32) -> i32` function directly to
    /// native `libc::memcmp` so LLVM can optimize constant-length compares (`bcmp`/AVX-512) and
    /// dynamic compares dispatch to glibc's vectorized IFUNC (`__memcmp_evex_movbe` / AVX2).
    unsafe fn emit_native_memcmp(&self, func: LLVMValueRef) {
        unsafe {
            let mut params = [self.ty_ptr, self.ty_ptr, self.ty_i64];
            let fty = LLVMFunctionType(self.ty_i32, params.as_mut_ptr(), 3, 0);
            let existing = LLVMGetNamedFunction(self.module, c"memcmp".as_ptr());
            let fn_memcmp = if existing.is_null() {
                let f = LLVMAddFunction(self.module, c"memcmp".as_ptr(), fty);
                add_enum_attr(self.ctx, f, LLVMAttributeFunctionIndex, "nounwind", 0);
                add_enum_attr(self.ctx, f, LLVMAttributeFunctionIndex, "willreturn", 0);
                add_enum_attr(self.ctx, f, 1, "readonly", 0);
                add_enum_attr(self.ctx, f, 1, "nocapture", 0);
                add_enum_attr(self.ctx, f, 2, "readonly", 0);
                add_enum_attr(self.ctx, f, 2, "nocapture", 0);
                f
            } else {
                existing
            };

            let p0 = LLVMGetParam(func, 0);
            let p1 = LLVMGetParam(func, 1);
            let p2 = LLVMGetParam(func, 2);
            let a64 = LLVMBuildZExt(self.builder, p0, self.ty_i64, EMPTY);
            let b64 = LLVMBuildZExt(self.builder, p1, self.ty_i64, EMPTY);
            let n64 = LLVMBuildZExt(self.builder, p2, self.ty_i64, EMPTY);

            if self.explicit_bounds_checks {
                let mbytes = LLVMBuildLoad2(self.builder, self.ty_i64, self.gv_mem_bytes, EMPTY);
                self.mark_invariant_load(mbytes);
                let a_end = LLVMBuildAdd(self.builder, a64, n64, EMPTY);
                let b_end = LLVMBuildAdd(self.builder, b64, n64, EMPTY);
                let oob_a = LLVMBuildICmp(self.builder, LLVMIntUGT, a_end, mbytes, EMPTY);
                let oob_b = LLVMBuildICmp(self.builder, LLVMIntUGT, b_end, mbytes, EMPTY);
                let oob = LLVMBuildOr(self.builder, oob_a, oob_b, EMPTY);
                let trap_bb = LLVMAppendBasicBlockInContext(self.ctx, func, EMPTY);
                let ok_bb = LLVMAppendBasicBlockInContext(self.ctx, func, EMPTY);
                LLVMBuildCondBr(self.builder, oob, trap_bb, ok_bb);
                LLVMPositionBuilderAtEnd(self.builder, trap_bb);
                let mut t_args = [LLVMConstInt(
                    self.ty_i32,
                    u64::from(TRAP_OUT_OF_BOUNDS_MEMORY),
                    0,
                )];
                LLVMBuildCall2(
                    self.builder,
                    self.ty_fn_trap,
                    self.fn_trap,
                    t_args.as_mut_ptr(),
                    1,
                    EMPTY,
                );
                LLVMBuildUnreachable(self.builder);
                LLVMPositionBuilderAtEnd(self.builder, ok_bb);
            }

            let base = LLVMBuildLoad2(self.builder, self.ty_ptr, self.gv_mem_base, EMPTY);
            self.mark_invariant_load(base);
            let mut a_idx = [a64];
            let mut b_idx = [b64];
            let pa = LLVMBuildGEP2(self.builder, self.ty_i8, base, a_idx.as_mut_ptr(), 1, EMPTY);
            let pb = LLVMBuildGEP2(self.builder, self.ty_i8, base, b_idx.as_mut_ptr(), 1, EMPTY);
            let mut args = [pa, pb, n64];
            let r = LLVMBuildCall2(self.builder, fty, fn_memcmp, args.as_mut_ptr(), 3, EMPTY);
            LLVMBuildRet(self.builder, r);
        }
    }
}

/// Exact canonical musl/Emscripten `memcmp(const void *vl, const void *vr, size_t n)` Wasm body:
/// 4-byte aligned word loop (`i32.load`) followed by byte-by-byte (`i32.load8_u`) diff loop.
const MUSL_MEMCMP_BODY: &[u8] = &[
    0x01, 0x02, 0x7f, 0x02, 0x40, 0x02, 0x40, 0x20, 0x02, 0x41, 0x04, 0x4f, 0x04, 0x40, 0x20, 0x00,
    0x20, 0x01, 0x72, 0x41, 0x03, 0x71, 0x0d, 0x01, 0x03, 0x40, 0x20, 0x00, 0x28, 0x02, 0x00, 0x20,
    0x01, 0x28, 0x02, 0x00, 0x47, 0x0d, 0x02, 0x20, 0x01, 0x41, 0x04, 0x6a, 0x21, 0x01, 0x20, 0x00,
    0x41, 0x04, 0x6a, 0x21, 0x00, 0x20, 0x02, 0x41, 0x04, 0x6b, 0x22, 0x02, 0x41, 0x03, 0x4b, 0x0d,
    0x00, 0x0b, 0x0b, 0x20, 0x02, 0x45, 0x0d, 0x01, 0x0b, 0x03, 0x40, 0x20, 0x00, 0x2d, 0x00, 0x00,
    0x22, 0x03, 0x20, 0x01, 0x2d, 0x00, 0x00, 0x22, 0x04, 0x46, 0x04, 0x40, 0x20, 0x01, 0x41, 0x01,
    0x6a, 0x21, 0x01, 0x20, 0x00, 0x41, 0x01, 0x6a, 0x21, 0x00, 0x20, 0x02, 0x41, 0x01, 0x6b, 0x22,
    0x02, 0x0d, 0x01, 0x0c, 0x02, 0x0b, 0x0b, 0x20, 0x03, 0x20, 0x04, 0x6b, 0x0f, 0x0b, 0x41, 0x00,
    0x0b,
];

fn is_musl_memcmp(sig: &FuncSig, raw_body: &[u8]) -> bool {
    sig.params == [WValType::I32, WValType::I32, WValType::I32]
        && sig.results == [WValType::I32]
        && raw_body == MUSL_MEMCMP_BODY
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameKind {
    Function,
    Block,
    Loop,
    If,
    Else,
    TryTable,
}

struct ControlFrame {
    kind: FrameKind,
    params: Vec<WValType>,
    results: Vec<WValType>,
    stack_height: usize,
    unreachable: bool,
    /// Target BB when `br` targets this frame (`header_bb` for Loop, `end_bb` for others).
    branch_bb: LLVMBasicBlockRef,
    /// Continuation BB after `End`.
    end_bb: LLVMBasicBlockRef,
    /// For `If`: the false-branch BB (created eagerly; filled on `Else` or closed on `End`).
    else_bb: LLVMBasicBlockRef,
    /// Allocas written before branching to `branch_bb`.
    branch_allocas: Vec<LLVMValueRef>,
    /// Allocas written before jumping to `end_bb` (same as `branch_allocas` except for `Loop`).
    end_allocas: Vec<LLVMValueRef>,
    /// For `If`: saved param allocas so `Else` receives the original block inputs!
    param_allocas: Vec<LLVMValueRef>,
}

pub(crate) struct FuncTranslator<'a, 'm> {
    pub(crate) cb: &'a mut ChunkBuilder<'m>,
    pub(crate) func: LLVMValueRef,
    pub(crate) entry_bb: LLVMBasicBlockRef,
    is_available_externally: bool,
    pub(crate) locals: Vec<(LLVMValueRef, WValType)>,
    pub(crate) stack: Vec<LLVMValueRef>,
    frames: Vec<ControlFrame>,
    lpad_stack: Vec<LLVMBasicBlockRef>,
    has_eh: bool,
    /// Linear-memory base, loaded once in `entry_bb` on first use (null until then).
    mem_base: LLVMValueRef,
}

impl FuncTranslator<'_, '_> {
    #[inline]
    pub(crate) fn b(&self) -> LLVMBuilderRef {
        self.cb.builder
    }

    #[inline]
    pub(crate) fn push(&mut self, v: LLVMValueRef) {
        self.stack.push(v);
    }

    #[inline]
    pub(crate) fn pop(&mut self) -> Result<LLVMValueRef> {
        self.stack
            .pop()
            .context("wasm operand stack underflow during translation")
    }

    pub(crate) fn apply_f32_fmf(&self, val: LLVMValueRef) {
        if self.cb.fast_math_f32 {
            // SAFETY: called only on floating-point instructions.
            unsafe { LLVMSetFastMathFlags(val, LLVMFastMathSafeF32) };
        }
    }

    pub(crate) fn apply_f32_contract(&self, val: LLVMValueRef) {
        if self.cb.fast_math_f32 {
            // SAFETY: called only on floating-point instructions.
            unsafe { LLVMSetFastMathFlags(val, LLVMFastMathSafeF32) };
        } else if self.cb.contract_f32 {
            // SAFETY: called only on fadd/fsub/fmul instructions.
            unsafe { LLVMSetFastMathFlags(val, LLVMFastMathAllowContract) };
        }
    }

    /// Create entry-block allocas for a slice of Wasm value types without disturbing builder position.
    unsafe fn alloc_slots(&self, tys: &[WValType]) -> Vec<LLVMValueRef> {
        if tys.is_empty() {
            return Vec::new();
        }
        unsafe {
            let saved_bb = LLVMGetInsertBlock(self.b());
            let first = LLVMGetFirstInstruction(self.entry_bb);
            if first.is_null() {
                LLVMPositionBuilderAtEnd(self.b(), self.entry_bb);
            } else {
                LLVMPositionBuilderBefore(self.b(), first);
            }
            let out = tys
                .iter()
                .map(|&vt| LLVMBuildAlloca(self.b(), self.cb.llvm_val_type(vt), EMPTY))
                .collect();
            if !saved_bb.is_null() {
                LLVMPositionBuilderAtEnd(self.b(), saved_bb);
            }
            out
        }
    }

    /// Resolve a `BlockType` into `(params, results)`.
    fn block_type_sig(&self, bt: BlockType) -> Result<(Vec<WValType>, Vec<WValType>)> {
        Ok(match bt {
            BlockType::Empty => (Vec::new(), Vec::new()),
            BlockType::Type(vt) => (Vec::new(), vec![WValType::from_parser(vt)?]),
            BlockType::FuncType(idx) => {
                let sig = &self.cb.parsed.types[idx as usize];
                (sig.params.clone(), sig.results.clone())
            }
        })
    }

    fn current_unreachable(&self) -> bool {
        self.frames.last().is_some_and(|f| f.unreachable)
    }

    fn set_unreachable(&mut self) {
        if let Some(f) = self.frames.last_mut() {
            f.unreachable = true;
            self.stack.truncate(f.stack_height);
        }
    }

    fn frame_at_depth(&self, depth: u32) -> Result<&ControlFrame> {
        let len = self.frames.len();
        let idx = len
            .checked_sub(1 + depth as usize)
            .context("invalid branch depth")?;
        Ok(&self.frames[idx])
    }

    unsafe fn store_slots(&self, slots: &[LLVMValueRef], vals: &[LLVMValueRef]) {
        unsafe {
            for (&slot, &val) in slots.iter().zip(vals.iter()) {
                LLVMBuildStore(self.b(), val, slot);
            }
        }
    }

    unsafe fn load_slots(&self, slots: &[LLVMValueRef], tys: &[WValType]) -> Vec<LLVMValueRef> {
        unsafe {
            slots
                .iter()
                .zip(tys.iter())
                .map(|(&slot, &vt)| {
                    LLVMBuildLoad2(self.b(), self.cb.llvm_val_type(vt), slot, EMPTY)
                })
                .collect()
        }
    }

    unsafe fn pop_n(&mut self, n: usize) -> Result<Vec<LLVMValueRef>> {
        if self.stack.len() < n {
            bail!("stack underflow popping {n} values");
        }
        let start = self.stack.len() - n;
        Ok(self.stack.split_off(start))
    }

    /// Emit a call or invoke (if inside an active `try_table`) to `callee`.
    unsafe fn emit_call_or_invoke(
        &mut self,
        fty: LLVMTypeRef,
        callee: LLVMValueRef,
        args: &mut [LLVMValueRef],
    ) -> LLVMValueRef {
        unsafe {
            if let Some(&lpad_bb) = self.lpad_stack.last() {
                let normal_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                let res = LLVMBuildInvoke2(
                    self.b(),
                    fty,
                    callee,
                    args.as_mut_ptr(),
                    args.len() as c_uint,
                    normal_bb,
                    lpad_bb,
                    EMPTY,
                );
                LLVMPositionBuilderAtEnd(self.b(), normal_bb);
                res
            } else {
                LLVMBuildCall2(
                    self.b(),
                    fty,
                    callee,
                    args.as_mut_ptr(),
                    args.len() as c_uint,
                    EMPTY,
                )
            }
        }
    }

    /// Emit an unconditional trap call + `unreachable`.
    pub(crate) unsafe fn emit_trap_code(&mut self, code: u32) {
        unsafe {
            let mut args = [LLVMConstInt(self.cb.ty_i32, u64::from(code), 0)];
            LLVMBuildCall2(
                self.b(),
                self.cb.ty_fn_trap,
                self.cb.fn_trap,
                args.as_mut_ptr(),
                1,
                EMPTY,
            );
            LLVMBuildUnreachable(self.b());
        }
    }

    /// Emit conditional trap: if `cond` is true, branch to a trap block.
    pub(crate) unsafe fn emit_trap_if(&mut self, cond: LLVMValueRef, code: u32) {
        unsafe {
            let trap_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
            let ok_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
            LLVMBuildCondBr(self.b(), cond, trap_bb, ok_bb);
            LLVMPositionBuilderAtEnd(self.b(), trap_bb);
            self.emit_trap_code(code);
            LLVMPositionBuilderAtEnd(self.b(), ok_bb);
        }
    }

    /// Linear memory base pointer. Loaded once per function in `entry_bb` (the base never moves:
    /// shared memory lives in a fixed reservation), so every access is dominated by a single
    /// load even at `WarmO1`, which runs no LICM.
    pub(crate) unsafe fn load_mem_base(&mut self) -> LLVMValueRef {
        if !self.mem_base.is_null() {
            return self.mem_base;
        }
        unsafe {
            let saved_bb = LLVMGetInsertBlock(self.b());
            let term = LLVMGetBasicBlockTerminator(self.entry_bb);
            if term.is_null() {
                LLVMPositionBuilderAtEnd(self.b(), self.entry_bb);
            } else {
                LLVMPositionBuilderBefore(self.b(), term);
            }
            let base = LLVMBuildLoad2(self.b(), self.cb.ty_ptr, self.cb.gv_mem_base, EMPTY);
            self.cb.mark_invariant_load(base);
            LLVMPositionBuilderAtEnd(self.b(), saved_bb);
            self.mem_base = base;
            base
        }
    }

    /// Compute effective pointer `mem_base + zext(addr) + memarg.offset`, with optional explicit
    /// bounds check (disabled by default when using the 8 GiB guard-mapped linear memory).
    pub(crate) unsafe fn mem_ptr(
        &mut self,
        addr: LLVMValueRef,
        memarg: &MemArg,
        width: u64,
    ) -> LLVMValueRef {
        unsafe {
            let base = self.load_mem_base();
            let addr64 = LLVMBuildZExt(self.b(), addr, self.cb.ty_i64, EMPTY);
            let ea = if memarg.offset == 0 {
                addr64
            } else {
                let off = LLVMConstInt(self.cb.ty_i64, memarg.offset, 0);
                let sum = LLVMBuildAdd(self.b(), addr64, off, EMPTY);
                if u32::try_from(memarg.offset).is_ok() {
                    LLVMSetNUW(sum, 1);
                    LLVMSetNSW(sum, 1);
                }
                sum
            };
            if self.cb.explicit_bounds_checks {
                let end = LLVMBuildAdd(self.b(), ea, LLVMConstInt(self.cb.ty_i64, width, 0), EMPTY);
                let mbytes = LLVMBuildLoad2(self.b(), self.cb.ty_i64, self.cb.gv_mem_bytes, EMPTY);
                self.cb.mark_invariant_load(mbytes);
                let oob = LLVMBuildICmp(self.b(), LLVMIntUGT, end, mbytes, EMPTY);
                self.emit_trap_if(oob, TRAP_OUT_OF_BOUNDS_MEMORY);
            }
            let mut idxs = [ea];
            let gep = LLVMBuildGEP2(self.b(), self.cb.ty_i8, base, idxs.as_mut_ptr(), 1, EMPTY);
            if u32::try_from(memarg.offset).is_ok() {
                LLVMSetIsInBounds(gep, 1);
            }
            gep
        }
    }

    /// Compute effective pointer for an atomic op: enforces Wasm required natural alignment!
    unsafe fn atomic_mem_ptr(
        &mut self,
        addr: LLVMValueRef,
        memarg: &MemArg,
        width: u64,
    ) -> LLVMValueRef {
        unsafe {
            let base = self.load_mem_base();
            let addr64 = LLVMBuildZExt(self.b(), addr, self.cb.ty_i64, EMPTY);
            let ea = if memarg.offset == 0 {
                addr64
            } else {
                let sum = LLVMBuildAdd(
                    self.b(),
                    addr64,
                    LLVMConstInt(self.cb.ty_i64, memarg.offset, 0),
                    EMPTY,
                );
                if u32::try_from(memarg.offset).is_ok() {
                    LLVMSetNUW(sum, 1);
                    LLVMSetNSW(sum, 1);
                }
                sum
            };
            if self.cb.explicit_bounds_checks {
                let end = LLVMBuildAdd(self.b(), ea, LLVMConstInt(self.cb.ty_i64, width, 0), EMPTY);
                let mbytes = LLVMBuildLoad2(self.b(), self.cb.ty_i64, self.cb.gv_mem_bytes, EMPTY);
                self.cb.mark_invariant_load(mbytes);
                let oob = LLVMBuildICmp(self.b(), LLVMIntUGT, end, mbytes, EMPTY);
                self.emit_trap_if(oob, TRAP_OUT_OF_BOUNDS_MEMORY);
            }
            let mut idxs = [ea];
            let gep = LLVMBuildGEP2(self.b(), self.cb.ty_i8, base, idxs.as_mut_ptr(), 1, EMPTY);
            if u32::try_from(memarg.offset).is_ok() {
                LLVMSetIsInBounds(gep, 1);
            }
            gep
        }
    }

    /// Emit a single-result unary LLVM intrinsic call (`llvm.<name>.<ty>`).
    pub(crate) unsafe fn call_unary_intrinsic(
        &self,
        name: &str,
        ty: LLVMTypeRef,
        v: LLVMValueRef,
    ) -> LLVMValueRef {
        unsafe {
            let (decl, fty) = self.cb.intrinsic(name, &mut [ty]);
            let mut args = [v];
            LLVMBuildCall2(self.b(), fty, decl, args.as_mut_ptr(), 1, EMPTY)
        }
    }

    /// Emit a binary LLVM intrinsic call with a single overload type (`llvm.<name>.<ty>`).
    pub(crate) unsafe fn call_binary_intrinsic(
        &self,
        name: &str,
        ty: LLVMTypeRef,
        a: LLVMValueRef,
        b: LLVMValueRef,
    ) -> LLVMValueRef {
        unsafe {
            let (decl, fty) = self.cb.intrinsic(name, &mut [ty]);
            let mut args = [a, b];
            LLVMBuildCall2(self.b(), fty, decl, args.as_mut_ptr(), 2, EMPTY)
        }
    }

    /// Emit a `fptosi.sat` / `fptoui.sat` intrinsic call (`overloads = [dst_ty, src_ty]`).
    pub(crate) unsafe fn call_trunc_sat(
        &self,
        signed: bool,
        dst_ty: LLVMTypeRef,
        src_ty: LLVMTypeRef,
        v: LLVMValueRef,
    ) -> LLVMValueRef {
        unsafe {
            let name = if signed {
                "llvm.fptosi.sat"
            } else {
                "llvm.fptoui.sat"
            };
            let (decl, fty) = self.cb.intrinsic(name, &mut [dst_ty, src_ty]);
            let mut args = [v];
            LLVMBuildCall2(self.b(), fty, decl, args.as_mut_ptr(), 1, EMPTY)
        }
    }

    unsafe fn emit_branch_to(&mut self, depth: u32) -> Result<()> {
        unsafe {
            let frame = self.frame_at_depth(depth)?;
            let n = frame.branch_allocas.len();
            let target_bb = frame.branch_bb;
            let slots = frame.branch_allocas.clone();
            let vals = self.pop_n(n)?;
            self.store_slots(&slots, &vals);
            LLVMBuildBr(self.b(), target_bb);
            Ok(())
        }
    }

    unsafe fn emit_return_from_end(&self, slots: &[LLVMValueRef], results: &[WValType]) {
        unsafe {
            match results.len() {
                0 => {
                    LLVMBuildRetVoid(self.b());
                }
                1 => {
                    let v = LLVMBuildLoad2(
                        self.b(),
                        self.cb.llvm_val_type(results[0]),
                        slots[0],
                        EMPTY,
                    );
                    LLVMBuildRet(self.b(), v);
                }
                _ => {
                    let mut field_tys: Vec<LLVMTypeRef> =
                        results.iter().map(|&t| self.cb.llvm_val_type(t)).collect();
                    let sty = LLVMStructTypeInContext(
                        self.cb.ctx,
                        field_tys.as_mut_ptr(),
                        field_tys.len() as c_uint,
                        0,
                    );
                    let mut agg = LLVMGetUndef(sty);
                    for (i, (&slot, &vt)) in slots.iter().zip(results.iter()).enumerate() {
                        let v = LLVMBuildLoad2(self.b(), self.cb.llvm_val_type(vt), slot, EMPTY);
                        agg = LLVMBuildInsertValue(self.b(), agg, v, i as c_uint, EMPTY);
                    }
                    LLVMBuildRet(self.b(), agg);
                }
            }
        }
    }

    unsafe fn translate_body(&mut self, body: &FunctionBody<'_>) -> Result<()> {
        let mut reader = body.get_operators_reader()?;
        while !reader.eof() {
            let op = reader.read()?;
            if self.current_unreachable() {
                self.handle_unreachable_op(&op)?;
                continue;
            }
            unsafe {
                self.translate_op(op)?;
            }
        }
        Ok(())
    }

    /// Track nesting while in dead/unreachable code after `br`/`return`/`unreachable`/`throw`.
    fn handle_unreachable_op(&mut self, op: &Operator<'_>) -> Result<()> {
        match op {
            Operator::Block { blockty } | Operator::Loop { blockty } | Operator::If { blockty } => {
                let (params, results) = self.block_type_sig(*blockty)?;
                let kind = match op {
                    Operator::Loop { .. } => FrameKind::Loop,
                    Operator::If { .. } => FrameKind::If,
                    _ => FrameKind::Block,
                };
                self.frames.push(ControlFrame {
                    kind,
                    params,
                    results,
                    stack_height: self.stack.len(),
                    unreachable: true,
                    branch_bb: std::ptr::null_mut(),
                    end_bb: std::ptr::null_mut(),
                    else_bb: std::ptr::null_mut(),
                    branch_allocas: Vec::new(),
                    end_allocas: Vec::new(),
                    param_allocas: Vec::new(),
                });
            }
            Operator::TryTable { try_table } => {
                let (params, results) = self.block_type_sig(try_table.ty)?;
                self.frames.push(ControlFrame {
                    kind: FrameKind::TryTable,
                    params,
                    results,
                    stack_height: self.stack.len(),
                    unreachable: true,
                    branch_bb: std::ptr::null_mut(),
                    end_bb: std::ptr::null_mut(),
                    else_bb: std::ptr::null_mut(),
                    branch_allocas: Vec::new(),
                    end_allocas: Vec::new(),
                    param_allocas: Vec::new(),
                });
            }
            Operator::Else => {
                let frame = self.frames.last_mut().context("else without if")?;
                if !frame.else_bb.is_null() {
                    // The `then` branch ended unreachable, but `else` is reachable!
                    frame.kind = FrameKind::Else;
                    frame.unreachable = false;
                    self.stack.truncate(frame.stack_height);
                    let p_allocas = frame.param_allocas.clone();
                    let p_tys = frame.params.clone();
                    let else_bb = frame.else_bb;
                    unsafe {
                        LLVMPositionBuilderAtEnd(self.b(), else_bb);
                        let restored = self.load_slots(&p_allocas, &p_tys);
                        self.stack.extend(restored);
                    }
                }
            }
            Operator::End => {
                let frame = self.frames.pop().context("extra end")?;
                if frame.kind == FrameKind::TryTable && !frame.end_bb.is_null() {
                    self.lpad_stack.pop();
                }
                self.stack.truncate(frame.stack_height);
                if frame.end_bb.is_null() {
                    // Closed a nested frame created inside dead code; stay unreachable.
                    return Ok(());
                }
                unsafe {
                    if frame.kind == FrameKind::If && !frame.else_bb.is_null() {
                        // `if` without `else`: wire `else_bb` straight to `end_bb`.
                        LLVMPositionBuilderAtEnd(self.b(), frame.else_bb);
                        if !frame.param_allocas.is_empty() {
                            let vals = self.load_slots(&frame.param_allocas, &frame.params);
                            self.store_slots(&frame.end_allocas, &vals);
                        }
                        LLVMBuildBr(self.b(), frame.end_bb);
                    }
                    LLVMPositionBuilderAtEnd(self.b(), frame.end_bb);
                    if frame.kind == FrameKind::Function {
                        self.emit_return_from_end(&frame.end_allocas, &frame.results);
                    } else {
                        let vals = self.load_slots(&frame.end_allocas, &frame.results);
                        self.stack.extend(vals);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    unsafe fn translate_op(&mut self, op: Operator<'_>) -> Result<()> {
        unsafe {
            match op {
                Operator::Nop => {}
                Operator::Unreachable => {
                    self.emit_trap_code(TRAP_UNREACHABLE);
                    self.set_unreachable();
                }
                Operator::Drop => {
                    let _ = self.pop()?;
                }
                Operator::Select | Operator::TypedSelect { .. } => {
                    let cond = self.pop()?;
                    let fval = self.pop()?;
                    let tval = self.pop()?;
                    let c1 = LLVMBuildICmp(
                        self.b(),
                        LLVMIntNE,
                        cond,
                        LLVMConstInt(self.cb.ty_i32, 0, 0),
                        EMPTY,
                    );
                    let r = LLVMBuildSelect(self.b(), c1, tval, fval, EMPTY);
                    self.push(r);
                }

                // ---- Structured Control Flow ----------------------------------------------
                Operator::Block { blockty } => {
                    let (params, results) = self.block_type_sig(blockty)?;
                    let stack_height = self.stack.len() - params.len();
                    let end_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                    let end_allocas = self.alloc_slots(&results);
                    self.frames.push(ControlFrame {
                        kind: FrameKind::Block,
                        params,
                        results,
                        stack_height,
                        unreachable: false,
                        branch_bb: end_bb,
                        end_bb,
                        else_bb: std::ptr::null_mut(),
                        branch_allocas: end_allocas.clone(),
                        end_allocas,
                        param_allocas: Vec::new(),
                    });
                }
                Operator::Loop { blockty } => {
                    let (params, results) = self.block_type_sig(blockty)?;
                    let init_vals = self.pop_n(params.len())?;
                    let stack_height = self.stack.len();
                    let param_allocas = self.alloc_slots(&params);
                    let end_allocas = self.alloc_slots(&results);
                    let header_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                    let end_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                    self.store_slots(&param_allocas, &init_vals);
                    LLVMBuildBr(self.b(), header_bb);
                    LLVMPositionBuilderAtEnd(self.b(), header_bb);
                    let loaded = self.load_slots(&param_allocas, &params);
                    self.stack.extend(loaded);
                    self.frames.push(ControlFrame {
                        kind: FrameKind::Loop,
                        params,
                        results,
                        stack_height,
                        unreachable: false,
                        branch_bb: header_bb,
                        end_bb,
                        else_bb: std::ptr::null_mut(),
                        branch_allocas: param_allocas,
                        end_allocas,
                        param_allocas: Vec::new(),
                    });
                }
                Operator::If { blockty } => {
                    let cond = self.pop()?;
                    let (params, results) = self.block_type_sig(blockty)?;
                    let param_vals = self.pop_n(params.len())?;
                    let stack_height = self.stack.len();
                    let param_allocas = self.alloc_slots(&params);
                    let end_allocas = self.alloc_slots(&results);
                    self.store_slots(&param_allocas, &param_vals);

                    let then_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                    let else_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                    let end_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);

                    let c1 = LLVMBuildICmp(
                        self.b(),
                        LLVMIntNE,
                        cond,
                        LLVMConstInt(self.cb.ty_i32, 0, 0),
                        EMPTY,
                    );
                    LLVMBuildCondBr(self.b(), c1, then_bb, else_bb);
                    LLVMPositionBuilderAtEnd(self.b(), then_bb);
                    self.stack.extend(param_vals);

                    self.frames.push(ControlFrame {
                        kind: FrameKind::If,
                        params,
                        results,
                        stack_height,
                        unreachable: false,
                        branch_bb: end_bb,
                        end_bb,
                        else_bb,
                        branch_allocas: end_allocas.clone(),
                        end_allocas,
                        param_allocas,
                    });
                }
                Operator::Else => {
                    let frame = self.frames.last_mut().context("else without if")?;
                    let end_bb = frame.end_bb;
                    let else_bb = frame.else_bb;
                    let end_allocas = frame.end_allocas.clone();
                    let p_allocas = frame.param_allocas.clone();
                    let p_tys = frame.params.clone();
                    let stack_height = frame.stack_height;
                    frame.kind = FrameKind::Else;

                    let vals = self.pop_n(end_allocas.len())?;
                    self.store_slots(&end_allocas, &vals);
                    LLVMBuildBr(self.b(), end_bb);

                    self.stack.truncate(stack_height);
                    LLVMPositionBuilderAtEnd(self.b(), else_bb);
                    let restored = self.load_slots(&p_allocas, &p_tys);
                    self.stack.extend(restored);
                }
                Operator::End => {
                    let frame = self.frames.pop().context("end without frame")?;
                    if frame.kind == FrameKind::TryTable {
                        self.lpad_stack.pop();
                    }
                    let vals = self.pop_n(frame.results.len())?;
                    self.store_slots(&frame.end_allocas, &vals);
                    LLVMBuildBr(self.b(), frame.end_bb);

                    if frame.kind == FrameKind::If && !frame.else_bb.is_null() {
                        LLVMPositionBuilderAtEnd(self.b(), frame.else_bb);
                        if !frame.param_allocas.is_empty() {
                            let pvals = self.load_slots(&frame.param_allocas, &frame.params);
                            self.store_slots(&frame.end_allocas, &pvals);
                        }
                        LLVMBuildBr(self.b(), frame.end_bb);
                    }

                    self.stack.truncate(frame.stack_height);
                    LLVMPositionBuilderAtEnd(self.b(), frame.end_bb);
                    if frame.kind == FrameKind::Function {
                        self.emit_return_from_end(&frame.end_allocas, &frame.results);
                    } else {
                        let loaded = self.load_slots(&frame.end_allocas, &frame.results);
                        self.stack.extend(loaded);
                    }
                }
                Operator::Br { relative_depth } => {
                    self.emit_branch_to(relative_depth)?;
                    self.set_unreachable();
                }
                Operator::BrIf { relative_depth } => {
                    let cond = self.pop()?;
                    let c1 = LLVMBuildICmp(
                        self.b(),
                        LLVMIntNE,
                        cond,
                        LLVMConstInt(self.cb.ty_i32, 0, 0),
                        EMPTY,
                    );
                    let frame = self.frame_at_depth(relative_depth)?;
                    let n = frame.branch_allocas.len();
                    let target_bb = frame.branch_bb;
                    let slots = frame.branch_allocas.clone();

                    let taken_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                    let cont_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                    LLVMBuildCondBr(self.b(), c1, taken_bb, cont_bb);

                    LLVMPositionBuilderAtEnd(self.b(), taken_bb);
                    if n > 0 {
                        let start = self.stack.len() - n;
                        let vals: Vec<LLVMValueRef> = self.stack[start..].to_vec();
                        self.store_slots(&slots, &vals);
                    }
                    LLVMBuildBr(self.b(), target_bb);

                    LLVMPositionBuilderAtEnd(self.b(), cont_bb);
                }
                Operator::BrTable { targets } => {
                    let idx = self.pop()?;
                    let default_depth = targets.default();
                    let target_depths: Vec<u32> = targets
                        .targets()
                        .collect::<std::result::Result<Vec<_>, _>>()?;

                    let default_frame = self.frame_at_depth(default_depth)?;
                    let arity = default_frame.branch_allocas.len();
                    let vals = self.pop_n(arity)?;

                    let make_trampoline = |this: &Self, depth: u32| -> Result<LLVMBasicBlockRef> {
                        let f = this.frame_at_depth(depth)?;
                        if arity == 0 {
                            return Ok(f.branch_bb);
                        }
                        let bb = LLVMAppendBasicBlockInContext(this.cb.ctx, this.func, EMPTY);
                        let saved = LLVMGetInsertBlock(this.b());
                        LLVMPositionBuilderAtEnd(this.b(), bb);
                        this.store_slots(&f.branch_allocas, &vals);
                        LLVMBuildBr(this.b(), f.branch_bb);
                        LLVMPositionBuilderAtEnd(this.b(), saved);
                        Ok(bb)
                    };

                    // Deduplicate trampolines by depth so large 1,075-entry Luau br_tables stay compact.
                    let mut depth_bb_cache: HashMap<u32, LLVMBasicBlockRef> = HashMap::new();
                    let def_bb = make_trampoline(self, default_depth)?;
                    depth_bb_cache.insert(default_depth, def_bb);

                    let mut target_bbs: Vec<LLVMBasicBlockRef> =
                        Vec::with_capacity(target_depths.len());
                    for &depth in &target_depths {
                        let bb = if let Some(&cached) = depth_bb_cache.get(&depth) {
                            cached
                        } else {
                            let new_bb = make_trampoline(self, depth)?;
                            depth_bb_cache.insert(depth, new_bb);
                            new_bb
                        };
                        target_bbs.push(bb);
                    }

                    // For large multi-way dispatchers (`>= 24` entries, `>= 16` unique targets) in
                    // hot `-O3` functions (e.g. Luau VM interpreters), lower `br_table` to a
                    // branchless clamp + `blockaddress` table + `indirectbr`. Unlike `switch`
                    // (which emits a conditional `cmp + ja` block that defeats `TailDuplicator`),
                    // `indirectbr` lets `-tail-dup-indirect-size=100` duplicate the dispatch into
                    // every handler for true threaded computed-goto ITTAGE branch prediction.
                    let mut unique_bbs: Vec<LLVMBasicBlockRef> =
                        Vec::with_capacity(depth_bb_cache.len());
                    for &bb in depth_bb_cache.values() {
                        if !unique_bbs.contains(&bb) {
                            unique_bbs.push(bb);
                        }
                    }
                    let use_indirectbr = self.cb.hot
                        && !self.is_available_externally
                        && target_bbs.len() >= 24
                        && unique_bbs.len() >= 16
                        && unique_bbs.iter().all(|&bb| bb != self.entry_bb);

                    if use_indirectbr {
                        let n = target_bbs.len() as u64;
                        let max_idx = LLVMConstInt(self.cb.ty_i32, n, 0);
                        let in_range = LLVMBuildICmp(self.b(), LLVMIntULT, idx, max_idx, EMPTY);
                        let clamped = LLVMBuildSelect(self.b(), in_range, idx, max_idx, EMPTY);
                        let idx64 = LLVMBuildZExt(self.b(), clamped, self.cb.ty_i64, EMPTY);

                        let mut addrs: Vec<LLVMValueRef> = Vec::with_capacity(target_bbs.len() + 1);
                        for &bb in &target_bbs {
                            addrs.push(LLVMBlockAddress(self.func, bb));
                        }
                        addrs.push(LLVMBlockAddress(self.func, def_bb));

                        let arr_ty = LLVMArrayType2(self.cb.ty_ptr, addrs.len() as u64);
                        let arr_val =
                            LLVMConstArray2(self.cb.ty_ptr, addrs.as_mut_ptr(), addrs.len() as u64);
                        let bt_id = self.cb.br_table_counter;
                        self.cb.br_table_counter += 1;
                        let gv_name = cstr(&format!("__cw_bt_{bt_id}"));
                        let gv = LLVMAddGlobal(self.cb.module, arr_ty, gv_name.as_ptr());
                        LLVMSetLinkage(gv, LLVMPrivateLinkage);
                        LLVMSetGlobalConstant(gv, 1);
                        LLVMSetUnnamedAddress(gv, LLVMGlobalUnnamedAddr);
                        LLVMSetInitializer(gv, arr_val);

                        let mut gep_idxs = [LLVMConstInt(self.cb.ty_i64, 0, 0), idx64];
                        let slot_ptr =
                            LLVMBuildGEP2(self.b(), arr_ty, gv, gep_idxs.as_mut_ptr(), 2, EMPTY);
                        LLVMSetIsInBounds(slot_ptr, 1);
                        let target_ptr = LLVMBuildLoad2(self.b(), self.cb.ty_ptr, slot_ptr, EMPTY);
                        LLVMSetMetadata(
                            target_ptr,
                            self.cb.md_invariant_kind,
                            self.cb.md_empty_node,
                        );
                        let ibr =
                            LLVMBuildIndirectBr(self.b(), target_ptr, unique_bbs.len() as c_uint);
                        for bb in unique_bbs {
                            LLVMAddDestination(ibr, bb);
                        }
                    } else {
                        let sw = LLVMBuildSwitch(self.b(), idx, def_bb, target_bbs.len() as c_uint);
                        for (case_i, &bb) in target_bbs.iter().enumerate() {
                            LLVMAddCase(sw, LLVMConstInt(self.cb.ty_i32, case_i as u64, 0), bb);
                        }
                    }
                    self.set_unreachable();
                }
                Operator::Return => {
                    let depth = (self.frames.len() - 1) as u32;
                    self.emit_branch_to(depth)?;
                    self.set_unreachable();
                }

                // ---- Exception Handling (`try_table`, `throw`, `throw_ref`) ----------------
                Operator::TryTable { try_table } => {
                    self.has_eh = true;
                    let (params, results) = self.block_type_sig(try_table.ty)?;
                    let stack_height = self.stack.len() - params.len();
                    let end_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                    let end_allocas = self.alloc_slots(&results);

                    // IMPORTANT: `try_table` catch labels resolve in the ENCLOSING scope (before
                    // pushing the `TryTable` frame itself!).
                    let mut resolved_catches: Vec<(Catch, LLVMBasicBlockRef, Vec<LLVMValueRef>)> =
                        Vec::with_capacity(try_table.catches.len());
                    for c in &try_table.catches {
                        let label = match *c {
                            Catch::One { label, .. }
                            | Catch::OneRef { label, .. }
                            | Catch::All { label }
                            | Catch::AllRef { label } => label,
                        };
                        let target = self.frame_at_depth(label)?;
                        resolved_catches.push((
                            *c,
                            target.branch_bb,
                            target.branch_allocas.clone(),
                        ));
                    }

                    let outer_lpad = self.lpad_stack.last().copied();
                    let lpad_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                    let saved_bb = LLVMGetInsertBlock(self.b());

                    // Build the landingpad dispatcher block.
                    LLVMPositionBuilderAtEnd(self.b(), lpad_bb);
                    let lp = LLVMBuildLandingPad(
                        self.b(),
                        self.cb.ty_lpad,
                        std::ptr::null_mut(),
                        1,
                        EMPTY,
                    );
                    LLVMAddClause(lp, LLVMConstPointerNull(self.cb.ty_ptr));
                    let exn_ptr = LLVMBuildExtractValue(self.b(), lp, 0, EMPTY);

                    let mut tag_off = [LLVMConstInt(self.cb.ty_i64, WASM_EXN_TAG_OFFSET, 0)];
                    let tag_ptr = LLVMBuildGEP2(
                        self.b(),
                        self.cb.ty_i8,
                        exn_ptr,
                        tag_off.as_mut_ptr(),
                        1,
                        EMPTY,
                    );
                    let caught_tag = LLVMBuildLoad2(self.b(), self.cb.ty_i32, tag_ptr, EMPTY);

                    let mut pay_off = [LLVMConstInt(self.cb.ty_i64, WASM_EXN_PAYLOAD_OFFSET, 0)];
                    let pay_ptr = LLVMBuildGEP2(
                        self.b(),
                        self.cb.ty_i8,
                        exn_ptr,
                        pay_off.as_mut_ptr(),
                        1,
                        EMPTY,
                    );
                    let caught_payload = LLVMBuildLoad2(self.b(), self.cb.ty_i32, pay_ptr, EMPTY);

                    let mut caught_all = false;
                    for (clause, target_bb, slots) in resolved_catches {
                        match clause {
                            Catch::One { tag, .. } => {
                                let next_bb =
                                    LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                                let match_bb =
                                    LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                                let cmp = LLVMBuildICmp(
                                    self.b(),
                                    LLVMIntEQ,
                                    caught_tag,
                                    LLVMConstInt(self.cb.ty_i32, u64::from(tag), 0),
                                    EMPTY,
                                );
                                LLVMBuildCondBr(self.b(), cmp, match_bb, next_bb);
                                LLVMPositionBuilderAtEnd(self.b(), match_bb);
                                if !slots.is_empty() {
                                    self.store_slots(&slots, &[caught_payload]);
                                }
                                LLVMBuildBr(self.b(), target_bb);
                                LLVMPositionBuilderAtEnd(self.b(), next_bb);
                            }
                            Catch::OneRef { tag, .. } => {
                                let next_bb =
                                    LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                                let match_bb =
                                    LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                                let cmp = LLVMBuildICmp(
                                    self.b(),
                                    LLVMIntEQ,
                                    caught_tag,
                                    LLVMConstInt(self.cb.ty_i32, u64::from(tag), 0),
                                    EMPTY,
                                );
                                LLVMBuildCondBr(self.b(), cmp, match_bb, next_bb);
                                LLVMPositionBuilderAtEnd(self.b(), match_bb);
                                if slots.len() == 2 {
                                    self.store_slots(&slots, &[caught_payload, exn_ptr]);
                                } else if slots.len() == 1 {
                                    self.store_slots(&slots, &[exn_ptr]);
                                }
                                LLVMBuildBr(self.b(), target_bb);
                                LLVMPositionBuilderAtEnd(self.b(), next_bb);
                            }
                            Catch::All { .. } => {
                                LLVMBuildBr(self.b(), target_bb);
                                caught_all = true;
                                break;
                            }
                            Catch::AllRef { .. } => {
                                if !slots.is_empty() {
                                    self.store_slots(&slots, &[exn_ptr]);
                                }
                                LLVMBuildBr(self.b(), target_bb);
                                caught_all = true;
                                break;
                            }
                        }
                    }

                    if !caught_all {
                        // Rethrow to enclosing `try_table` (if any), else unwind out of function.
                        let mut args = [exn_ptr];
                        if let Some(outer) = outer_lpad {
                            let dead_bb =
                                LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                            LLVMBuildInvoke2(
                                self.b(),
                                self.cb.ty_fn_throw_ref,
                                self.cb.fn_throw_ref,
                                args.as_mut_ptr(),
                                1,
                                dead_bb,
                                outer,
                                EMPTY,
                            );
                            LLVMPositionBuilderAtEnd(self.b(), dead_bb);
                            LLVMBuildUnreachable(self.b());
                        } else {
                            LLVMBuildCall2(
                                self.b(),
                                self.cb.ty_fn_throw_ref,
                                self.cb.fn_throw_ref,
                                args.as_mut_ptr(),
                                1,
                                EMPTY,
                            );
                            LLVMBuildUnreachable(self.b());
                        }
                    }

                    LLVMPositionBuilderAtEnd(self.b(), saved_bb);
                    self.lpad_stack.push(lpad_bb);
                    self.frames.push(ControlFrame {
                        kind: FrameKind::TryTable,
                        params,
                        results,
                        stack_height,
                        unreachable: false,
                        branch_bb: end_bb,
                        end_bb,
                        else_bb: std::ptr::null_mut(),
                        branch_allocas: end_allocas.clone(),
                        end_allocas,
                        param_allocas: Vec::new(),
                    });
                }
                Operator::Throw { tag_index } => {
                    let tag_params = self.cb.parsed.tags[tag_index as usize].param_types.clone();
                    let payload = match tag_params.len() {
                        0 => LLVMConstInt(self.cb.ty_i32, 0, 0),
                        1 => {
                            let v = self.pop()?;
                            match tag_params[0] {
                                WValType::I32 => v,
                                _ => bail!("unsupported throw tag param type: {:?}", tag_params[0]),
                            }
                        }
                        _ => bail!("multi-param exception tags not supported"),
                    };
                    let mut args = [
                        LLVMConstInt(self.cb.ty_i32, u64::from(tag_index), 0),
                        payload,
                    ];
                    let fty = self.cb.ty_fn_throw;
                    let callee = self.cb.fn_throw;
                    self.emit_call_or_invoke(fty, callee, &mut args);
                    LLVMBuildUnreachable(self.b());
                    self.set_unreachable();
                }
                Operator::ThrowRef => {
                    let exn_ptr = self.pop()?;
                    let mut args = [exn_ptr];
                    let fty = self.cb.ty_fn_throw_ref;
                    let callee = self.cb.fn_throw_ref;
                    self.emit_call_or_invoke(fty, callee, &mut args);
                    LLVMBuildUnreachable(self.b());
                    self.set_unreachable();
                }

                // ---- Calls ----------------------------------------------------------------
                Operator::Call { function_index } => {
                    let sig = self.cb.parsed.func_sig(function_index).clone();
                    let mut args = self.pop_n(sig.params.len())?;
                    let fty = self.cb.llvm_func_type(&sig);
                    let callee = if (function_index as usize) < self.cb.parsed.num_imports() {
                        let arr_ty = LLVMArrayType2(
                            self.cb.ty_ptr,
                            self.cb.parsed.num_imports().max(1) as u64,
                        );
                        let mut idxs = [
                            LLVMConstInt(self.cb.ty_i64, 0, 0),
                            LLVMConstInt(self.cb.ty_i64, u64::from(function_index), 0),
                        ];
                        let slot = LLVMBuildGEP2(
                            self.b(),
                            arr_ty,
                            self.cb.gv_imports,
                            idxs.as_mut_ptr(),
                            2,
                            EMPTY,
                        );
                        let fp = LLVMBuildLoad2(self.b(), self.cb.ty_ptr, slot, EMPTY);
                        self.cb.mark_invariant_load(fp);
                        fp
                    } else {
                        self.cb.get_or_declare_func(function_index)
                    };
                    let res = self.emit_call_or_invoke(fty, callee, &mut args);
                    match sig.results.len() {
                        0 => {}
                        1 => self.push(res),
                        n => {
                            for i in 0..n {
                                self.push(LLVMBuildExtractValue(self.b(), res, i as c_uint, EMPTY));
                            }
                        }
                    }
                }
                Operator::CallIndirect {
                    type_index,
                    table_index,
                    ..
                } => {
                    if table_index != 0 {
                        bail!("only table 0 is supported");
                    }
                    let elem_idx = self.pop()?;
                    let sig = self.cb.parsed.types[type_index as usize].clone();
                    let expected_canon = self.cb.parsed.canon_type_ids[type_index as usize];
                    let mut args = self.pop_n(sig.params.len())?;

                    let tlen = self.cb.parsed.table_len;
                    let checked = !self.cb.unchecked_indirect_calls;
                    // 1. Bounds check against table_len
                    if checked {
                        let oob = LLVMBuildICmp(
                            self.b(),
                            LLVMIntUGE,
                            elem_idx,
                            LLVMConstInt(self.cb.ty_i32, u64::from(tlen), 0),
                            EMPTY,
                        );
                        self.emit_trap_if(oob, TRAP_OUT_OF_BOUNDS_TABLE);
                    }

                    let idx64 = LLVMBuildZExt(self.b(), elem_idx, self.cb.ty_i64, EMPTY);
                    let tbl_ty = LLVMArrayType2(self.cb.ty_table_entry, tlen.max(1) as u64);

                    // 2. Signature check (interleaved `{ ptr, i64 }` keeps sig and fn_ptr in the
                    // same 16-byte cache-line slot; empty slots hold `sig = u32::MAX`).
                    if checked {
                        let mut sig_idxs = [
                            LLVMConstInt(self.cb.ty_i64, 0, 0),
                            idx64,
                            LLVMConstInt(self.cb.ty_i32, 1, 0),
                        ];
                        let sig_ptr = LLVMBuildGEP2(
                            self.b(),
                            tbl_ty,
                            self.cb.gv_table,
                            sig_idxs.as_mut_ptr(),
                            3,
                            EMPTY,
                        );
                        let actual_sig = LLVMBuildLoad2(self.b(), self.cb.ty_i64, sig_ptr, EMPTY);
                        self.cb.mark_invariant_load(actual_sig);
                        let bad_sig = LLVMBuildICmp(
                            self.b(),
                            LLVMIntNE,
                            actual_sig,
                            LLVMConstInt(self.cb.ty_i64, u64::from(expected_canon), 0),
                            EMPTY,
                        );
                        self.emit_trap_if(bad_sig, TRAP_INDIRECT_CALL_TYPE_MISMATCH);
                    }

                    // 3. Load target pointer from the same slot and call/invoke
                    let mut ptr_idxs = [
                        LLVMConstInt(self.cb.ty_i64, 0, 0),
                        idx64,
                        LLVMConstInt(self.cb.ty_i32, 0, 0),
                    ];
                    let fn_slot = LLVMBuildGEP2(
                        self.b(),
                        tbl_ty,
                        self.cb.gv_table,
                        ptr_idxs.as_mut_ptr(),
                        3,
                        EMPTY,
                    );
                    let callee = LLVMBuildLoad2(self.b(), self.cb.ty_ptr, fn_slot, EMPTY);
                    self.cb.mark_invariant_load(callee);
                    let fty = self.cb.llvm_func_type(&sig);
                    let res = self.emit_call_or_invoke(fty, callee, &mut args);
                    match sig.results.len() {
                        0 => {}
                        1 => self.push(res),
                        n => {
                            for i in 0..n {
                                self.push(LLVMBuildExtractValue(self.b(), res, i as c_uint, EMPTY));
                            }
                        }
                    }
                }

                // ---- Locals & Globals -----------------------------------------------------
                Operator::LocalGet { local_index } => {
                    let (slot, wt) = self.locals[local_index as usize];
                    let v = LLVMBuildLoad2(self.b(), self.cb.llvm_val_type(wt), slot, EMPTY);
                    self.push(v);
                }
                Operator::LocalSet { local_index } => {
                    let v = self.pop()?;
                    let (slot, _) = self.locals[local_index as usize];
                    LLVMBuildStore(self.b(), v, slot);
                }
                Operator::LocalTee { local_index } => {
                    let v = *self.stack.last().context("local.tee empty stack")?;
                    let (slot, _) = self.locals[local_index as usize];
                    LLVMBuildStore(self.b(), v, slot);
                }
                Operator::GlobalGet { global_index } => {
                    let gdef = &self.cb.parsed.globals[global_index as usize];
                    let arr_ty =
                        LLVMArrayType2(self.cb.ty_i64, self.cb.parsed.globals.len().max(1) as u64);
                    let mut idxs = [
                        LLVMConstInt(self.cb.ty_i64, 0, 0),
                        LLVMConstInt(self.cb.ty_i64, u64::from(global_index), 0),
                    ];
                    let slot = LLVMBuildGEP2(
                        self.b(),
                        arr_ty,
                        self.cb.gv_globals,
                        idxs.as_mut_ptr(),
                        2,
                        EMPTY,
                    );
                    let raw = LLVMBuildLoad2(self.b(), self.cb.ty_i64, slot, EMPTY);
                    if !gdef.mutable {
                        self.cb.mark_invariant_load(raw);
                    }
                    let val = match gdef.val_type {
                        WValType::I32 => LLVMBuildTrunc(self.b(), raw, self.cb.ty_i32, EMPTY),
                        WValType::I64 => raw,
                        WValType::F32 => {
                            let i = LLVMBuildTrunc(self.b(), raw, self.cb.ty_i32, EMPTY);
                            LLVMBuildBitCast(self.b(), i, self.cb.ty_f32, EMPTY)
                        }
                        WValType::F64 => LLVMBuildBitCast(self.b(), raw, self.cb.ty_f64, EMPTY),
                        WValType::Ref => LLVMBuildIntToPtr(self.b(), raw, self.cb.ty_ptr, EMPTY),
                        WValType::V128 => bail!("v128 global not supported"),
                    };
                    self.push(val);
                }
                Operator::GlobalSet { global_index } => {
                    let v = self.pop()?;
                    let gdef = &self.cb.parsed.globals[global_index as usize];
                    let raw = match gdef.val_type {
                        WValType::I32 => LLVMBuildZExt(self.b(), v, self.cb.ty_i64, EMPTY),
                        WValType::I64 => v,
                        WValType::F32 => {
                            let i = LLVMBuildBitCast(self.b(), v, self.cb.ty_i32, EMPTY);
                            LLVMBuildZExt(self.b(), i, self.cb.ty_i64, EMPTY)
                        }
                        WValType::F64 => LLVMBuildBitCast(self.b(), v, self.cb.ty_i64, EMPTY),
                        WValType::Ref => LLVMBuildPtrToInt(self.b(), v, self.cb.ty_i64, EMPTY),
                        WValType::V128 => bail!("v128 global not supported"),
                    };
                    let arr_ty =
                        LLVMArrayType2(self.cb.ty_i64, self.cb.parsed.globals.len().max(1) as u64);
                    let mut idxs = [
                        LLVMConstInt(self.cb.ty_i64, 0, 0),
                        LLVMConstInt(self.cb.ty_i64, u64::from(global_index), 0),
                    ];
                    let slot = LLVMBuildGEP2(
                        self.b(),
                        arr_ty,
                        self.cb.gv_globals,
                        idxs.as_mut_ptr(),
                        2,
                        EMPTY,
                    );
                    LLVMBuildStore(self.b(), raw, slot);
                }

                // ---- Constants ------------------------------------------------------------
                Operator::I32Const { value } => {
                    self.push(LLVMConstInt(self.cb.ty_i32, u64::from(value as u32), 0));
                }
                Operator::I64Const { value } => {
                    self.push(LLVMConstInt(self.cb.ty_i64, value as u64, 0));
                }
                Operator::F32Const { value } => {
                    // Use bitcast from i32 to preserve exact NaN bit patterns & -0.0!
                    let bits = LLVMConstInt(self.cb.ty_i32, u64::from(value.bits()), 0);
                    self.push(LLVMBuildBitCast(self.b(), bits, self.cb.ty_f32, EMPTY));
                }
                Operator::F64Const { value } => {
                    let bits = LLVMConstInt(self.cb.ty_i64, value.bits(), 0);
                    self.push(LLVMBuildBitCast(self.b(), bits, self.cb.ty_f64, EMPTY));
                }

                // ---- Linear Memory Loads & Stores (alignment = 1 for unaligned safety!) ---
                Operator::I32Load { memarg } => self.emit_load(&memarg, self.cb.ty_i32, 4, None)?,
                Operator::I64Load { memarg } => self.emit_load(&memarg, self.cb.ty_i64, 8, None)?,
                Operator::F32Load { memarg } => self.emit_load(&memarg, self.cb.ty_f32, 4, None)?,
                Operator::F64Load { memarg } => self.emit_load(&memarg, self.cb.ty_f64, 8, None)?,
                Operator::I32Load8S { memarg } => {
                    self.emit_load(&memarg, self.cb.ty_i8, 1, Some((self.cb.ty_i32, true)))?;
                }
                Operator::I32Load8U { memarg } => {
                    self.emit_load(&memarg, self.cb.ty_i8, 1, Some((self.cb.ty_i32, false)))?;
                }
                Operator::I32Load16S { memarg } => {
                    self.emit_load(&memarg, self.cb.ty_i16, 2, Some((self.cb.ty_i32, true)))?;
                }
                Operator::I32Load16U { memarg } => {
                    self.emit_load(&memarg, self.cb.ty_i16, 2, Some((self.cb.ty_i32, false)))?;
                }
                Operator::I64Load8S { memarg } => {
                    self.emit_load(&memarg, self.cb.ty_i8, 1, Some((self.cb.ty_i64, true)))?;
                }
                Operator::I64Load8U { memarg } => {
                    self.emit_load(&memarg, self.cb.ty_i8, 1, Some((self.cb.ty_i64, false)))?;
                }
                Operator::I64Load16S { memarg } => {
                    self.emit_load(&memarg, self.cb.ty_i16, 2, Some((self.cb.ty_i64, true)))?;
                }
                Operator::I64Load16U { memarg } => {
                    self.emit_load(&memarg, self.cb.ty_i16, 2, Some((self.cb.ty_i64, false)))?;
                }
                Operator::I64Load32S { memarg } => {
                    self.emit_load(&memarg, self.cb.ty_i32, 4, Some((self.cb.ty_i64, true)))?;
                }
                Operator::I64Load32U { memarg } => {
                    self.emit_load(&memarg, self.cb.ty_i32, 4, Some((self.cb.ty_i64, false)))?;
                }
                Operator::I32Store { memarg } => self.emit_store(&memarg, None, 4)?,
                Operator::I64Store { memarg } => self.emit_store(&memarg, None, 8)?,
                Operator::F32Store { memarg } => self.emit_store(&memarg, None, 4)?,
                Operator::F64Store { memarg } => self.emit_store(&memarg, None, 8)?,
                Operator::I32Store8 { memarg } | Operator::I64Store8 { memarg } => {
                    self.emit_store(&memarg, Some(self.cb.ty_i8), 1)?;
                }
                Operator::I32Store16 { memarg } | Operator::I64Store16 { memarg } => {
                    self.emit_store(&memarg, Some(self.cb.ty_i16), 2)?;
                }
                Operator::I64Store32 { memarg } => {
                    self.emit_store(&memarg, Some(self.cb.ty_i32), 4)?;
                }

                // ---- Memory Size & Bulk Memory --------------------------------------------
                Operator::MemorySize { .. } => {
                    let p = LLVMBuildLoad2(self.b(), self.cb.ty_i32, self.cb.gv_mem_pages, EMPTY);
                    self.cb.mark_invariant_load(p);
                    self.push(p);
                }
                Operator::MemoryCopy { .. } => {
                    let len = self.pop()?;
                    let src = self.pop()?;
                    let dst = self.pop()?;
                    let len64 = LLVMBuildZExt(self.b(), len, self.cb.ty_i64, EMPTY);
                    let src64 = LLVMBuildZExt(self.b(), src, self.cb.ty_i64, EMPTY);
                    let dst64 = LLVMBuildZExt(self.b(), dst, self.cb.ty_i64, EMPTY);
                    let mbytes =
                        LLVMBuildLoad2(self.b(), self.cb.ty_i64, self.cb.gv_mem_bytes, EMPTY);
                    self.cb.mark_invariant_load(mbytes);
                    let src_end = LLVMBuildAdd(self.b(), src64, len64, EMPTY);
                    let dst_end = LLVMBuildAdd(self.b(), dst64, len64, EMPTY);
                    let oob1 = LLVMBuildICmp(self.b(), LLVMIntUGT, src_end, mbytes, EMPTY);
                    let oob2 = LLVMBuildICmp(self.b(), LLVMIntUGT, dst_end, mbytes, EMPTY);
                    let oob = LLVMBuildOr(self.b(), oob1, oob2, EMPTY);
                    self.emit_trap_if(oob, TRAP_OUT_OF_BOUNDS_MEMORY);
                    let base = self.load_mem_base();
                    let mut d_idx = [dst64];
                    let mut s_idx = [src64];
                    let dst_p =
                        LLVMBuildGEP2(self.b(), self.cb.ty_i8, base, d_idx.as_mut_ptr(), 1, EMPTY);
                    let src_p =
                        LLVMBuildGEP2(self.b(), self.cb.ty_i8, base, s_idx.as_mut_ptr(), 1, EMPTY);
                    LLVMBuildMemMove(self.b(), dst_p, 1, src_p, 1, len64);
                }
                Operator::MemoryFill { .. } => {
                    let len = self.pop()?;
                    let val = self.pop()?;
                    let dst = self.pop()?;
                    let len64 = LLVMBuildZExt(self.b(), len, self.cb.ty_i64, EMPTY);
                    let dst64 = LLVMBuildZExt(self.b(), dst, self.cb.ty_i64, EMPTY);
                    let mbytes =
                        LLVMBuildLoad2(self.b(), self.cb.ty_i64, self.cb.gv_mem_bytes, EMPTY);
                    self.cb.mark_invariant_load(mbytes);
                    let dst_end = LLVMBuildAdd(self.b(), dst64, len64, EMPTY);
                    let oob = LLVMBuildICmp(self.b(), LLVMIntUGT, dst_end, mbytes, EMPTY);
                    self.emit_trap_if(oob, TRAP_OUT_OF_BOUNDS_MEMORY);
                    let base = self.load_mem_base();
                    let mut d_idx = [dst64];
                    let dst_p =
                        LLVMBuildGEP2(self.b(), self.cb.ty_i8, base, d_idx.as_mut_ptr(), 1, EMPTY);
                    let byte = LLVMBuildTrunc(self.b(), val, self.cb.ty_i8, EMPTY);
                    LLVMBuildMemSet(self.b(), dst_p, byte, len64, 1);
                }
                Operator::MemoryInit { data_index, .. } => {
                    let len = self.pop()?;
                    let src = self.pop()?;
                    let dst = self.pop()?;
                    let mut args = [
                        LLVMConstInt(self.cb.ty_i32, u64::from(data_index), 0),
                        dst,
                        src,
                        len,
                    ];
                    let fty = self.cb.ty_fn_memory_init;
                    let callee = self.cb.fn_memory_init;
                    self.emit_call_or_invoke(fty, callee, &mut args);
                }
                Operator::DataDrop { data_index } => {
                    let mut args = [LLVMConstInt(self.cb.ty_i32, u64::from(data_index), 0)];
                    LLVMBuildCall2(
                        self.b(),
                        self.cb.ty_fn_data_drop,
                        self.cb.fn_data_drop,
                        args.as_mut_ptr(),
                        1,
                        EMPTY,
                    );
                }

                // ---- Atomics & Threads ----------------------------------------------------
                Operator::AtomicFence { .. } => {
                    LLVMBuildFence(self.b(), LLVMAtomicOrderingSequentiallyConsistent, 0, EMPTY);
                }
                Operator::MemoryAtomicWait32 { memarg } => {
                    let timeout = self.pop()?;
                    let expected = self.pop()?;
                    let addr = self.pop()?;
                    let ea = if memarg.offset == 0 {
                        addr
                    } else {
                        LLVMBuildAdd(
                            self.b(),
                            addr,
                            LLVMConstInt(self.cb.ty_i32, memarg.offset, 0),
                            EMPTY,
                        )
                    };
                    let mut args = [ea, expected, timeout];
                    let fty = self.cb.ty_fn_atomic_wait32;
                    let callee = self.cb.fn_atomic_wait32;
                    let r = self.emit_call_or_invoke(fty, callee, &mut args);
                    self.push(r);
                }
                Operator::MemoryAtomicWait64 { memarg } => {
                    let timeout = self.pop()?;
                    let expected = self.pop()?;
                    let addr = self.pop()?;
                    let ea = if memarg.offset == 0 {
                        addr
                    } else {
                        LLVMBuildAdd(
                            self.b(),
                            addr,
                            LLVMConstInt(self.cb.ty_i32, memarg.offset, 0),
                            EMPTY,
                        )
                    };
                    let mut args = [ea, expected, timeout];
                    let fty = self.cb.ty_fn_atomic_wait64;
                    let callee = self.cb.fn_atomic_wait64;
                    let r = self.emit_call_or_invoke(fty, callee, &mut args);
                    self.push(r);
                }
                Operator::MemoryAtomicNotify { memarg } => {
                    let count = self.pop()?;
                    let addr = self.pop()?;
                    let ea = if memarg.offset == 0 {
                        addr
                    } else {
                        LLVMBuildAdd(
                            self.b(),
                            addr,
                            LLVMConstInt(self.cb.ty_i32, memarg.offset, 0),
                            EMPTY,
                        )
                    };
                    let mut args = [ea, count];
                    let fty = self.cb.ty_fn_atomic_notify;
                    let callee = self.cb.fn_atomic_notify;
                    let r = self.emit_call_or_invoke(fty, callee, &mut args);
                    self.push(r);
                }
                Operator::I32AtomicLoad { memarg } => {
                    self.emit_atomic_load(&memarg, self.cb.ty_i32, 4, None)?;
                }
                Operator::I64AtomicLoad { memarg } => {
                    self.emit_atomic_load(&memarg, self.cb.ty_i64, 8, None)?;
                }
                Operator::I32AtomicLoad8U { memarg } => {
                    self.emit_atomic_load(&memarg, self.cb.ty_i8, 1, Some(self.cb.ty_i32))?;
                }
                Operator::I32AtomicLoad16U { memarg } => {
                    self.emit_atomic_load(&memarg, self.cb.ty_i16, 2, Some(self.cb.ty_i32))?;
                }
                Operator::I64AtomicLoad8U { memarg } => {
                    self.emit_atomic_load(&memarg, self.cb.ty_i8, 1, Some(self.cb.ty_i64))?;
                }
                Operator::I64AtomicLoad16U { memarg } => {
                    self.emit_atomic_load(&memarg, self.cb.ty_i16, 2, Some(self.cb.ty_i64))?;
                }
                Operator::I64AtomicLoad32U { memarg } => {
                    self.emit_atomic_load(&memarg, self.cb.ty_i32, 4, Some(self.cb.ty_i64))?;
                }
                Operator::I32AtomicStore { memarg } => self.emit_atomic_store(&memarg, None, 4)?,
                Operator::I64AtomicStore { memarg } => self.emit_atomic_store(&memarg, None, 8)?,
                Operator::I32AtomicStore8 { memarg } | Operator::I64AtomicStore8 { memarg } => {
                    self.emit_atomic_store(&memarg, Some(self.cb.ty_i8), 1)?;
                }
                Operator::I32AtomicStore16 { memarg } | Operator::I64AtomicStore16 { memarg } => {
                    self.emit_atomic_store(&memarg, Some(self.cb.ty_i16), 2)?;
                }
                Operator::I64AtomicStore32 { memarg } => {
                    self.emit_atomic_store(&memarg, Some(self.cb.ty_i32), 4)?;
                }

                // Atomic RMWs
                Operator::I32AtomicRmwAdd { memarg } => {
                    self.emit_atomic_rmw(&memarg, LLVMAtomicRMWBinOpAdd, None, self.cb.ty_i32, 4)?;
                }
                Operator::I32AtomicRmwSub { memarg } => {
                    self.emit_atomic_rmw(&memarg, LLVMAtomicRMWBinOpSub, None, self.cb.ty_i32, 4)?;
                }
                Operator::I32AtomicRmwAnd { memarg } => {
                    self.emit_atomic_rmw(&memarg, LLVMAtomicRMWBinOpAnd, None, self.cb.ty_i32, 4)?;
                }
                Operator::I32AtomicRmwOr { memarg } => {
                    self.emit_atomic_rmw(&memarg, LLVMAtomicRMWBinOpOr, None, self.cb.ty_i32, 4)?;
                }
                Operator::I32AtomicRmwXor { memarg } => {
                    self.emit_atomic_rmw(&memarg, LLVMAtomicRMWBinOpXor, None, self.cb.ty_i32, 4)?;
                }
                Operator::I32AtomicRmwXchg { memarg } => {
                    self.emit_atomic_rmw(&memarg, LLVMAtomicRMWBinOpXchg, None, self.cb.ty_i32, 4)?;
                }
                Operator::I32AtomicRmw8AddU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpAdd,
                        Some(self.cb.ty_i8),
                        self.cb.ty_i32,
                        1,
                    )?;
                }
                Operator::I32AtomicRmw8SubU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpSub,
                        Some(self.cb.ty_i8),
                        self.cb.ty_i32,
                        1,
                    )?;
                }
                Operator::I32AtomicRmw8AndU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpAnd,
                        Some(self.cb.ty_i8),
                        self.cb.ty_i32,
                        1,
                    )?;
                }
                Operator::I32AtomicRmw8OrU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpOr,
                        Some(self.cb.ty_i8),
                        self.cb.ty_i32,
                        1,
                    )?;
                }
                Operator::I32AtomicRmw8XorU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpXor,
                        Some(self.cb.ty_i8),
                        self.cb.ty_i32,
                        1,
                    )?;
                }
                Operator::I32AtomicRmw8XchgU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpXchg,
                        Some(self.cb.ty_i8),
                        self.cb.ty_i32,
                        1,
                    )?;
                }
                Operator::I32AtomicRmw16AddU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpAdd,
                        Some(self.cb.ty_i16),
                        self.cb.ty_i32,
                        2,
                    )?;
                }
                Operator::I32AtomicRmw16SubU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpSub,
                        Some(self.cb.ty_i16),
                        self.cb.ty_i32,
                        2,
                    )?;
                }
                Operator::I32AtomicRmw16AndU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpAnd,
                        Some(self.cb.ty_i16),
                        self.cb.ty_i32,
                        2,
                    )?;
                }
                Operator::I32AtomicRmw16OrU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpOr,
                        Some(self.cb.ty_i16),
                        self.cb.ty_i32,
                        2,
                    )?;
                }
                Operator::I32AtomicRmw16XorU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpXor,
                        Some(self.cb.ty_i16),
                        self.cb.ty_i32,
                        2,
                    )?;
                }
                Operator::I32AtomicRmw16XchgU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpXchg,
                        Some(self.cb.ty_i16),
                        self.cb.ty_i32,
                        2,
                    )?;
                }
                Operator::I64AtomicRmwAdd { memarg } => {
                    self.emit_atomic_rmw(&memarg, LLVMAtomicRMWBinOpAdd, None, self.cb.ty_i64, 8)?;
                }
                Operator::I64AtomicRmwSub { memarg } => {
                    self.emit_atomic_rmw(&memarg, LLVMAtomicRMWBinOpSub, None, self.cb.ty_i64, 8)?;
                }
                Operator::I64AtomicRmwAnd { memarg } => {
                    self.emit_atomic_rmw(&memarg, LLVMAtomicRMWBinOpAnd, None, self.cb.ty_i64, 8)?;
                }
                Operator::I64AtomicRmwOr { memarg } => {
                    self.emit_atomic_rmw(&memarg, LLVMAtomicRMWBinOpOr, None, self.cb.ty_i64, 8)?;
                }
                Operator::I64AtomicRmwXor { memarg } => {
                    self.emit_atomic_rmw(&memarg, LLVMAtomicRMWBinOpXor, None, self.cb.ty_i64, 8)?;
                }
                Operator::I64AtomicRmwXchg { memarg } => {
                    self.emit_atomic_rmw(&memarg, LLVMAtomicRMWBinOpXchg, None, self.cb.ty_i64, 8)?;
                }
                Operator::I64AtomicRmw8AddU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpAdd,
                        Some(self.cb.ty_i8),
                        self.cb.ty_i64,
                        1,
                    )?;
                }
                Operator::I64AtomicRmw8SubU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpSub,
                        Some(self.cb.ty_i8),
                        self.cb.ty_i64,
                        1,
                    )?;
                }
                Operator::I64AtomicRmw8AndU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpAnd,
                        Some(self.cb.ty_i8),
                        self.cb.ty_i64,
                        1,
                    )?;
                }
                Operator::I64AtomicRmw8OrU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpOr,
                        Some(self.cb.ty_i8),
                        self.cb.ty_i64,
                        1,
                    )?;
                }
                Operator::I64AtomicRmw8XorU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpXor,
                        Some(self.cb.ty_i8),
                        self.cb.ty_i64,
                        1,
                    )?;
                }
                Operator::I64AtomicRmw8XchgU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpXchg,
                        Some(self.cb.ty_i8),
                        self.cb.ty_i64,
                        1,
                    )?;
                }
                Operator::I64AtomicRmw16AddU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpAdd,
                        Some(self.cb.ty_i16),
                        self.cb.ty_i64,
                        2,
                    )?;
                }
                Operator::I64AtomicRmw16SubU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpSub,
                        Some(self.cb.ty_i16),
                        self.cb.ty_i64,
                        2,
                    )?;
                }
                Operator::I64AtomicRmw16AndU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpAnd,
                        Some(self.cb.ty_i16),
                        self.cb.ty_i64,
                        2,
                    )?;
                }
                Operator::I64AtomicRmw16OrU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpOr,
                        Some(self.cb.ty_i16),
                        self.cb.ty_i64,
                        2,
                    )?;
                }
                Operator::I64AtomicRmw16XorU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpXor,
                        Some(self.cb.ty_i16),
                        self.cb.ty_i64,
                        2,
                    )?;
                }
                Operator::I64AtomicRmw16XchgU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpXchg,
                        Some(self.cb.ty_i16),
                        self.cb.ty_i64,
                        2,
                    )?;
                }
                Operator::I64AtomicRmw32AddU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpAdd,
                        Some(self.cb.ty_i32),
                        self.cb.ty_i64,
                        4,
                    )?;
                }
                Operator::I64AtomicRmw32SubU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpSub,
                        Some(self.cb.ty_i32),
                        self.cb.ty_i64,
                        4,
                    )?;
                }
                Operator::I64AtomicRmw32AndU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpAnd,
                        Some(self.cb.ty_i32),
                        self.cb.ty_i64,
                        4,
                    )?;
                }
                Operator::I64AtomicRmw32OrU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpOr,
                        Some(self.cb.ty_i32),
                        self.cb.ty_i64,
                        4,
                    )?;
                }
                Operator::I64AtomicRmw32XorU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpXor,
                        Some(self.cb.ty_i32),
                        self.cb.ty_i64,
                        4,
                    )?;
                }
                Operator::I64AtomicRmw32XchgU { memarg } => {
                    self.emit_atomic_rmw(
                        &memarg,
                        LLVMAtomicRMWBinOpXchg,
                        Some(self.cb.ty_i32),
                        self.cb.ty_i64,
                        4,
                    )?;
                }
                Operator::I32AtomicRmwCmpxchg { memarg } => {
                    self.emit_atomic_cmpxchg(&memarg, None, self.cb.ty_i32, 4)?;
                }
                Operator::I32AtomicRmw8CmpxchgU { memarg } => {
                    self.emit_atomic_cmpxchg(&memarg, Some(self.cb.ty_i8), self.cb.ty_i32, 1)?;
                }
                Operator::I32AtomicRmw16CmpxchgU { memarg } => {
                    self.emit_atomic_cmpxchg(&memarg, Some(self.cb.ty_i16), self.cb.ty_i32, 2)?;
                }
                Operator::I64AtomicRmwCmpxchg { memarg } => {
                    self.emit_atomic_cmpxchg(&memarg, None, self.cb.ty_i64, 8)?;
                }
                Operator::I64AtomicRmw8CmpxchgU { memarg } => {
                    self.emit_atomic_cmpxchg(&memarg, Some(self.cb.ty_i8), self.cb.ty_i64, 1)?;
                }
                Operator::I64AtomicRmw16CmpxchgU { memarg } => {
                    self.emit_atomic_cmpxchg(&memarg, Some(self.cb.ty_i16), self.cb.ty_i64, 2)?;
                }
                Operator::I64AtomicRmw32CmpxchgU { memarg } => {
                    self.emit_atomic_cmpxchg(&memarg, Some(self.cb.ty_i32), self.cb.ty_i64, 4)?;
                }

                // ---- i32 Operations -------------------------------------------------------
                Operator::I32Eqz => {
                    let v = self.pop()?;
                    let c = LLVMBuildICmp(
                        self.b(),
                        LLVMIntEQ,
                        v,
                        LLVMConstInt(self.cb.ty_i32, 0, 0),
                        EMPTY,
                    );
                    self.push(LLVMBuildZExt(self.b(), c, self.cb.ty_i32, EMPTY));
                }
                Operator::I32Eq => self.emit_icmp(LLVMIntEQ)?,
                Operator::I32Ne => self.emit_icmp(LLVMIntNE)?,
                Operator::I32LtS => self.emit_icmp(LLVMIntSLT)?,
                Operator::I32LtU => self.emit_icmp(LLVMIntULT)?,
                Operator::I32GtS => self.emit_icmp(LLVMIntSGT)?,
                Operator::I32GtU => self.emit_icmp(LLVMIntUGT)?,
                Operator::I32LeS => self.emit_icmp(LLVMIntSLE)?,
                Operator::I32LeU => self.emit_icmp(LLVMIntULE)?,
                Operator::I32GeS => self.emit_icmp(LLVMIntSGE)?,
                Operator::I32GeU => self.emit_icmp(LLVMIntUGE)?,

                Operator::I32Clz => {
                    let v = self.pop()?;
                    let (decl, fty) = self.cb.intrinsic("llvm.ctlz", &mut [self.cb.ty_i32]);
                    let mut args = [v, LLVMConstInt(self.cb.ty_i1, 0, 0)];
                    self.push(LLVMBuildCall2(
                        self.b(),
                        fty,
                        decl,
                        args.as_mut_ptr(),
                        2,
                        EMPTY,
                    ));
                }
                Operator::I32Ctz => {
                    let v = self.pop()?;
                    let (decl, fty) = self.cb.intrinsic("llvm.cttz", &mut [self.cb.ty_i32]);
                    let mut args = [v, LLVMConstInt(self.cb.ty_i1, 0, 0)];
                    self.push(LLVMBuildCall2(
                        self.b(),
                        fty,
                        decl,
                        args.as_mut_ptr(),
                        2,
                        EMPTY,
                    ));
                }
                Operator::I32Popcnt => {
                    let v = self.pop()?;
                    let r = self.call_unary_intrinsic("llvm.ctpop", self.cb.ty_i32, v);
                    self.push(r);
                }
                Operator::I32Add => self.emit_binop(LLVMBuildAdd)?,
                Operator::I32Sub => self.emit_binop(LLVMBuildSub)?,
                Operator::I32Mul => self.emit_binop(LLVMBuildMul)?,
                Operator::I32DivS => self.emit_div_rem(self.cb.ty_i32, true, false)?,
                Operator::I32DivU => self.emit_div_rem(self.cb.ty_i32, false, false)?,
                Operator::I32RemS => self.emit_div_rem(self.cb.ty_i32, true, true)?,
                Operator::I32RemU => self.emit_div_rem(self.cb.ty_i32, false, true)?,
                Operator::I32And => self.emit_binop(LLVMBuildAnd)?,
                Operator::I32Or => self.emit_binop(LLVMBuildOr)?,
                Operator::I32Xor => self.emit_binop(LLVMBuildXor)?,
                Operator::I32Shl => self.emit_shift(self.cb.ty_i32, 31, LLVMBuildShl)?,
                Operator::I32ShrS => self.emit_shift(self.cb.ty_i32, 31, LLVMBuildAShr)?,
                Operator::I32ShrU => self.emit_shift(self.cb.ty_i32, 31, LLVMBuildLShr)?,
                Operator::I32Rotl => self.emit_rot(self.cb.ty_i32, true)?,
                Operator::I32Rotr => self.emit_rot(self.cb.ty_i32, false)?,

                // ---- i64 Operations -------------------------------------------------------
                Operator::I64Eqz => {
                    let v = self.pop()?;
                    let c = LLVMBuildICmp(
                        self.b(),
                        LLVMIntEQ,
                        v,
                        LLVMConstInt(self.cb.ty_i64, 0, 0),
                        EMPTY,
                    );
                    self.push(LLVMBuildZExt(self.b(), c, self.cb.ty_i32, EMPTY));
                }
                Operator::I64Eq => self.emit_icmp(LLVMIntEQ)?,
                Operator::I64Ne => self.emit_icmp(LLVMIntNE)?,
                Operator::I64LtS => self.emit_icmp(LLVMIntSLT)?,
                Operator::I64LtU => self.emit_icmp(LLVMIntULT)?,
                Operator::I64GtS => self.emit_icmp(LLVMIntSGT)?,
                Operator::I64GtU => self.emit_icmp(LLVMIntUGT)?,
                Operator::I64LeS => self.emit_icmp(LLVMIntSLE)?,
                Operator::I64LeU => self.emit_icmp(LLVMIntULE)?,
                Operator::I64GeS => self.emit_icmp(LLVMIntSGE)?,
                Operator::I64GeU => self.emit_icmp(LLVMIntUGE)?,

                Operator::I64Clz => {
                    let v = self.pop()?;
                    let (decl, fty) = self.cb.intrinsic("llvm.ctlz", &mut [self.cb.ty_i64]);
                    let mut args = [v, LLVMConstInt(self.cb.ty_i1, 0, 0)];
                    self.push(LLVMBuildCall2(
                        self.b(),
                        fty,
                        decl,
                        args.as_mut_ptr(),
                        2,
                        EMPTY,
                    ));
                }
                Operator::I64Ctz => {
                    let v = self.pop()?;
                    let (decl, fty) = self.cb.intrinsic("llvm.cttz", &mut [self.cb.ty_i64]);
                    let mut args = [v, LLVMConstInt(self.cb.ty_i1, 0, 0)];
                    self.push(LLVMBuildCall2(
                        self.b(),
                        fty,
                        decl,
                        args.as_mut_ptr(),
                        2,
                        EMPTY,
                    ));
                }
                Operator::I64Popcnt => {
                    let v = self.pop()?;
                    let r = self.call_unary_intrinsic("llvm.ctpop", self.cb.ty_i64, v);
                    self.push(r);
                }
                Operator::I64Add => self.emit_binop(LLVMBuildAdd)?,
                Operator::I64Sub => self.emit_binop(LLVMBuildSub)?,
                Operator::I64Mul => self.emit_binop(LLVMBuildMul)?,
                Operator::I64DivS => self.emit_div_rem(self.cb.ty_i64, true, false)?,
                Operator::I64DivU => self.emit_div_rem(self.cb.ty_i64, false, false)?,
                Operator::I64RemS => self.emit_div_rem(self.cb.ty_i64, true, true)?,
                Operator::I64RemU => self.emit_div_rem(self.cb.ty_i64, false, true)?,
                Operator::I64And => self.emit_binop(LLVMBuildAnd)?,
                Operator::I64Or => self.emit_binop(LLVMBuildOr)?,
                Operator::I64Xor => self.emit_binop(LLVMBuildXor)?,
                Operator::I64Shl => self.emit_shift(self.cb.ty_i64, 63, LLVMBuildShl)?,
                Operator::I64ShrS => self.emit_shift(self.cb.ty_i64, 63, LLVMBuildAShr)?,
                Operator::I64ShrU => self.emit_shift(self.cb.ty_i64, 63, LLVMBuildLShr)?,
                Operator::I64Rotl => self.emit_rot(self.cb.ty_i64, true)?,
                Operator::I64Rotr => self.emit_rot(self.cb.ty_i64, false)?,

                // ---- f32 Operations -------------------------------------------------------
                Operator::F32Eq => self.emit_fcmp(LLVMRealOEQ)?,
                Operator::F32Ne => self.emit_fcmp(LLVMRealUNE)?,
                Operator::F32Lt => self.emit_fcmp(LLVMRealOLT)?,
                Operator::F32Gt => self.emit_fcmp(LLVMRealOGT)?,
                Operator::F32Le => self.emit_fcmp(LLVMRealOLE)?,
                Operator::F32Ge => self.emit_fcmp(LLVMRealOGE)?,
                Operator::F32Abs => {
                    let v = self.pop()?;
                    self.push(self.call_unary_intrinsic("llvm.fabs", self.cb.ty_f32, v));
                }
                Operator::F32Neg => {
                    let v = self.pop()?;
                    self.push(LLVMBuildFNeg(self.b(), v, EMPTY));
                }
                Operator::F32Ceil => {
                    let v = self.pop()?;
                    self.push(self.call_unary_intrinsic("llvm.ceil", self.cb.ty_f32, v));
                }
                Operator::F32Floor => {
                    let v = self.pop()?;
                    self.push(self.call_unary_intrinsic("llvm.floor", self.cb.ty_f32, v));
                }
                Operator::F32Trunc => {
                    let v = self.pop()?;
                    self.push(self.call_unary_intrinsic("llvm.trunc", self.cb.ty_f32, v));
                }
                Operator::F32Nearest => {
                    let v = self.pop()?;
                    self.push(self.call_unary_intrinsic("llvm.roundeven", self.cb.ty_f32, v));
                }
                Operator::F32Sqrt => {
                    let v = self.pop()?;
                    let r = self.call_unary_intrinsic("llvm.sqrt", self.cb.ty_f32, v);
                    if self.cb.fast_math_f32 {
                        LLVMSetFastMathFlags(r, LLVMFastMathSqrtF32);
                    }
                    self.push(r);
                }
                Operator::F32Add => {
                    let r = self.pop()?;
                    let l = self.pop()?;
                    let v = LLVMBuildFAdd(self.b(), l, r, EMPTY);
                    self.apply_f32_contract(v);
                    self.push(v);
                }
                Operator::F32Sub => {
                    let r = self.pop()?;
                    let l = self.pop()?;
                    let v = LLVMBuildFSub(self.b(), l, r, EMPTY);
                    self.apply_f32_contract(v);
                    self.push(v);
                }
                Operator::F32Mul => {
                    let r = self.pop()?;
                    let l = self.pop()?;
                    let v = LLVMBuildFMul(self.b(), l, r, EMPTY);
                    self.apply_f32_contract(v);
                    self.push(v);
                }
                Operator::F32Div => {
                    let r = self.pop()?;
                    let l = self.pop()?;
                    let v = LLVMBuildFDiv(self.b(), l, r, EMPTY);
                    self.apply_f32_fmf(v);
                    self.push(v);
                }
                Operator::F32Min => {
                    let r = self.pop()?;
                    let l = self.pop()?;
                    let v = self.call_binary_intrinsic("llvm.minimum", self.cb.ty_f32, l, r);
                    if self.cb.fast_math_f32 {
                        LLVMSetFastMathFlags(v, LLVMFastMathMinMaxF32);
                    }
                    self.push(v);
                }
                Operator::F32Max => {
                    let r = self.pop()?;
                    let l = self.pop()?;
                    let v = self.call_binary_intrinsic("llvm.maximum", self.cb.ty_f32, l, r);
                    if self.cb.fast_math_f32 {
                        LLVMSetFastMathFlags(v, LLVMFastMathMinMaxF32);
                    }
                    self.push(v);
                }
                Operator::F32Copysign => {
                    let r = self.pop()?;
                    let l = self.pop()?;
                    self.push(self.call_binary_intrinsic("llvm.copysign", self.cb.ty_f32, l, r));
                }

                // ---- f64 Operations (strict IEEE for Luau semantics) ----------------------
                Operator::F64Eq => self.emit_fcmp(LLVMRealOEQ)?,
                Operator::F64Ne => self.emit_fcmp(LLVMRealUNE)?,
                Operator::F64Lt => self.emit_fcmp(LLVMRealOLT)?,
                Operator::F64Gt => self.emit_fcmp(LLVMRealOGT)?,
                Operator::F64Le => self.emit_fcmp(LLVMRealOLE)?,
                Operator::F64Ge => self.emit_fcmp(LLVMRealOGE)?,
                Operator::F64Abs => {
                    let v = self.pop()?;
                    self.push(self.call_unary_intrinsic("llvm.fabs", self.cb.ty_f64, v));
                }
                Operator::F64Neg => {
                    let v = self.pop()?;
                    self.push(LLVMBuildFNeg(self.b(), v, EMPTY));
                }
                Operator::F64Ceil => {
                    let v = self.pop()?;
                    self.push(self.call_unary_intrinsic("llvm.ceil", self.cb.ty_f64, v));
                }
                Operator::F64Floor => {
                    let v = self.pop()?;
                    self.push(self.call_unary_intrinsic("llvm.floor", self.cb.ty_f64, v));
                }
                Operator::F64Trunc => {
                    let v = self.pop()?;
                    self.push(self.call_unary_intrinsic("llvm.trunc", self.cb.ty_f64, v));
                }
                Operator::F64Nearest => {
                    let v = self.pop()?;
                    self.push(self.call_unary_intrinsic("llvm.roundeven", self.cb.ty_f64, v));
                }
                Operator::F64Sqrt => {
                    let v = self.pop()?;
                    self.push(self.call_unary_intrinsic("llvm.sqrt", self.cb.ty_f64, v));
                }
                Operator::F64Add => self.emit_binop(LLVMBuildFAdd)?,
                Operator::F64Sub => self.emit_binop(LLVMBuildFSub)?,
                Operator::F64Mul => self.emit_binop(LLVMBuildFMul)?,
                Operator::F64Div => self.emit_binop(LLVMBuildFDiv)?,
                Operator::F64Min => {
                    let r = self.pop()?;
                    let l = self.pop()?;
                    self.push(self.call_binary_intrinsic("llvm.minimum", self.cb.ty_f64, l, r));
                }
                Operator::F64Max => {
                    let r = self.pop()?;
                    let l = self.pop()?;
                    self.push(self.call_binary_intrinsic("llvm.maximum", self.cb.ty_f64, l, r));
                }
                Operator::F64Copysign => {
                    let r = self.pop()?;
                    let l = self.pop()?;
                    self.push(self.call_binary_intrinsic("llvm.copysign", self.cb.ty_f64, l, r));
                }

                // ---- Conversions & Sign Extensions ----------------------------------------
                Operator::I32WrapI64 => {
                    let v = self.pop()?;
                    self.push(LLVMBuildTrunc(self.b(), v, self.cb.ty_i32, EMPTY));
                }
                Operator::I64ExtendI32S => {
                    let v = self.pop()?;
                    self.push(LLVMBuildSExt(self.b(), v, self.cb.ty_i64, EMPTY));
                }
                Operator::I64ExtendI32U => {
                    let v = self.pop()?;
                    self.push(LLVMBuildZExt(self.b(), v, self.cb.ty_i64, EMPTY));
                }
                Operator::I32Extend8S => {
                    let v = self.pop()?;
                    let t = LLVMBuildTrunc(self.b(), v, self.cb.ty_i8, EMPTY);
                    self.push(LLVMBuildSExt(self.b(), t, self.cb.ty_i32, EMPTY));
                }
                Operator::I32Extend16S => {
                    let v = self.pop()?;
                    let t = LLVMBuildTrunc(self.b(), v, self.cb.ty_i16, EMPTY);
                    self.push(LLVMBuildSExt(self.b(), t, self.cb.ty_i32, EMPTY));
                }
                Operator::I64Extend8S => {
                    let v = self.pop()?;
                    let t = LLVMBuildTrunc(self.b(), v, self.cb.ty_i8, EMPTY);
                    self.push(LLVMBuildSExt(self.b(), t, self.cb.ty_i64, EMPTY));
                }
                Operator::I64Extend16S => {
                    let v = self.pop()?;
                    let t = LLVMBuildTrunc(self.b(), v, self.cb.ty_i16, EMPTY);
                    self.push(LLVMBuildSExt(self.b(), t, self.cb.ty_i64, EMPTY));
                }
                Operator::I64Extend32S => {
                    let v = self.pop()?;
                    let t = LLVMBuildTrunc(self.b(), v, self.cb.ty_i32, EMPTY);
                    self.push(LLVMBuildSExt(self.b(), t, self.cb.ty_i64, EMPTY));
                }

                // Trapping float -> int conversions
                Operator::I32TruncF32S => self.emit_trunc_trap(
                    self.cb.ty_f32,
                    self.cb.ty_i32,
                    true,
                    -2147483648.0,
                    2147483648.0,
                )?,
                Operator::I32TruncF32U => {
                    self.emit_trunc_trap(
                        self.cb.ty_f32,
                        self.cb.ty_i32,
                        false,
                        -1.0,
                        4294967296.0,
                    )?;
                }
                Operator::I32TruncF64S => self.emit_trunc_trap(
                    self.cb.ty_f64,
                    self.cb.ty_i32,
                    true,
                    -2147483649.0,
                    2147483648.0,
                )?,
                Operator::I32TruncF64U => {
                    self.emit_trunc_trap(
                        self.cb.ty_f64,
                        self.cb.ty_i32,
                        false,
                        -1.0,
                        4294967296.0,
                    )?;
                }
                Operator::I64TruncF32S => self.emit_trunc_trap(
                    self.cb.ty_f32,
                    self.cb.ty_i64,
                    true,
                    -9223372036854775808.0,
                    9223372036854775808.0,
                )?,
                Operator::I64TruncF32U => self.emit_trunc_trap(
                    self.cb.ty_f32,
                    self.cb.ty_i64,
                    false,
                    -1.0,
                    18446744073709551616.0,
                )?,
                Operator::I64TruncF64S => self.emit_trunc_trap(
                    self.cb.ty_f64,
                    self.cb.ty_i64,
                    true,
                    -9223372036854775808.0,
                    9223372036854775808.0,
                )?,
                Operator::I64TruncF64U => self.emit_trunc_trap(
                    self.cb.ty_f64,
                    self.cb.ty_i64,
                    false,
                    -1.0,
                    18446744073709551616.0,
                )?,

                // Saturating float -> int conversions
                Operator::I32TruncSatF32S => {
                    let v = self.pop()?;
                    self.push(self.call_trunc_sat(true, self.cb.ty_i32, self.cb.ty_f32, v));
                }
                Operator::I32TruncSatF32U => {
                    let v = self.pop()?;
                    self.push(self.call_trunc_sat(false, self.cb.ty_i32, self.cb.ty_f32, v));
                }
                Operator::I32TruncSatF64S => {
                    let v = self.pop()?;
                    self.push(self.call_trunc_sat(true, self.cb.ty_i32, self.cb.ty_f64, v));
                }
                Operator::I32TruncSatF64U => {
                    let v = self.pop()?;
                    self.push(self.call_trunc_sat(false, self.cb.ty_i32, self.cb.ty_f64, v));
                }
                Operator::I64TruncSatF32S => {
                    let v = self.pop()?;
                    self.push(self.call_trunc_sat(true, self.cb.ty_i64, self.cb.ty_f32, v));
                }
                Operator::I64TruncSatF32U => {
                    let v = self.pop()?;
                    self.push(self.call_trunc_sat(false, self.cb.ty_i64, self.cb.ty_f32, v));
                }
                Operator::I64TruncSatF64S => {
                    let v = self.pop()?;
                    self.push(self.call_trunc_sat(true, self.cb.ty_i64, self.cb.ty_f64, v));
                }
                Operator::I64TruncSatF64U => {
                    let v = self.pop()?;
                    self.push(self.call_trunc_sat(false, self.cb.ty_i64, self.cb.ty_f64, v));
                }

                // Int -> float & float <-> float & reinterpret
                Operator::F32ConvertI32S | Operator::F32ConvertI64S => {
                    let v = self.pop()?;
                    self.push(LLVMBuildSIToFP(self.b(), v, self.cb.ty_f32, EMPTY));
                }
                Operator::F32ConvertI32U | Operator::F32ConvertI64U => {
                    let v = self.pop()?;
                    self.push(LLVMBuildUIToFP(self.b(), v, self.cb.ty_f32, EMPTY));
                }
                Operator::F64ConvertI32S | Operator::F64ConvertI64S => {
                    let v = self.pop()?;
                    self.push(LLVMBuildSIToFP(self.b(), v, self.cb.ty_f64, EMPTY));
                }
                Operator::F64ConvertI32U | Operator::F64ConvertI64U => {
                    let v = self.pop()?;
                    self.push(LLVMBuildUIToFP(self.b(), v, self.cb.ty_f64, EMPTY));
                }
                Operator::F32DemoteF64 => {
                    let v = self.pop()?;
                    self.push(LLVMBuildFPTrunc(self.b(), v, self.cb.ty_f32, EMPTY));
                }
                Operator::F64PromoteF32 => {
                    let v = self.pop()?;
                    self.push(LLVMBuildFPExt(self.b(), v, self.cb.ty_f64, EMPTY));
                }
                Operator::I32ReinterpretF32 => {
                    let v = self.pop()?;
                    self.push(LLVMBuildBitCast(self.b(), v, self.cb.ty_i32, EMPTY));
                }
                Operator::I64ReinterpretF64 => {
                    let v = self.pop()?;
                    self.push(LLVMBuildBitCast(self.b(), v, self.cb.ty_i64, EMPTY));
                }
                Operator::F32ReinterpretI32 => {
                    let v = self.pop()?;
                    self.push(LLVMBuildBitCast(self.b(), v, self.cb.ty_f32, EMPTY));
                }
                Operator::F64ReinterpretI64 => {
                    let v = self.pop()?;
                    self.push(LLVMBuildBitCast(self.b(), v, self.cb.ty_f64, EMPTY));
                }

                // ---- Reference types (minimal support) ------------------------------------
                Operator::RefNull { .. } => {
                    self.push(LLVMConstPointerNull(self.cb.ty_ptr));
                }
                Operator::RefIsNull => {
                    let v = self.pop()?;
                    let c = LLVMBuildICmp(
                        self.b(),
                        LLVMIntEQ,
                        v,
                        LLVMConstPointerNull(self.cb.ty_ptr),
                        EMPTY,
                    );
                    self.push(LLVMBuildZExt(self.b(), c, self.cb.ty_i32, EMPTY));
                }

                // ---- SIMD128 --------------------------------------------------------------
                other => self.translate_simd_op(other)?,
            }
        }
        Ok(())
    }

    // ---- Scalar Helper Emitters -----------------------------------------------------------

    unsafe fn emit_load(
        &mut self,
        memarg: &MemArg,
        load_ty: LLVMTypeRef,
        width: u64,
        ext: Option<(LLVMTypeRef, bool)>,
    ) -> Result<()> {
        unsafe {
            let addr = self.pop()?;
            let ptr = self.mem_ptr(addr, memarg, width);
            let loaded = LLVMBuildLoad2(self.b(), load_ty, ptr, EMPTY);
            LLVMSetAlignment(loaded, 1);
            let v = match ext {
                None => loaded,
                Some((dst, true)) => LLVMBuildSExt(self.b(), loaded, dst, EMPTY),
                Some((dst, false)) => LLVMBuildZExt(self.b(), loaded, dst, EMPTY),
            };
            self.push(v);
            Ok(())
        }
    }

    unsafe fn emit_store(
        &mut self,
        memarg: &MemArg,
        trunc_ty: Option<LLVMTypeRef>,
        width: u64,
    ) -> Result<()> {
        unsafe {
            let val = self.pop()?;
            let addr = self.pop()?;
            let ptr = self.mem_ptr(addr, memarg, width);
            let stored = match trunc_ty {
                None => val,
                Some(ty) => LLVMBuildTrunc(self.b(), val, ty, EMPTY),
            };
            let st = LLVMBuildStore(self.b(), stored, ptr);
            LLVMSetAlignment(st, 1);
            Ok(())
        }
    }

    unsafe fn emit_atomic_load(
        &mut self,
        memarg: &MemArg,
        load_ty: LLVMTypeRef,
        width: u64,
        zext_to: Option<LLVMTypeRef>,
    ) -> Result<()> {
        unsafe {
            let addr = self.pop()?;
            let ptr = self.atomic_mem_ptr(addr, memarg, width);
            let loaded = LLVMBuildLoad2(self.b(), load_ty, ptr, EMPTY);
            LLVMSetAlignment(loaded, width as c_uint);
            LLVMSetOrdering(loaded, LLVMAtomicOrderingSequentiallyConsistent);
            let v = match zext_to {
                None => loaded,
                Some(dst) => LLVMBuildZExt(self.b(), loaded, dst, EMPTY),
            };
            self.push(v);
            Ok(())
        }
    }

    unsafe fn emit_atomic_store(
        &mut self,
        memarg: &MemArg,
        trunc_ty: Option<LLVMTypeRef>,
        width: u64,
    ) -> Result<()> {
        unsafe {
            let val = self.pop()?;
            let addr = self.pop()?;
            let ptr = self.atomic_mem_ptr(addr, memarg, width);
            let stored = match trunc_ty {
                None => val,
                Some(ty) => LLVMBuildTrunc(self.b(), val, ty, EMPTY),
            };
            let st = LLVMBuildStore(self.b(), stored, ptr);
            LLVMSetAlignment(st, width as c_uint);
            LLVMSetOrdering(st, LLVMAtomicOrderingSequentiallyConsistent);
            Ok(())
        }
    }

    unsafe fn emit_atomic_rmw(
        &mut self,
        memarg: &MemArg,
        op: i32,
        narrow_ty: Option<LLVMTypeRef>,
        result_ty: LLVMTypeRef,
        width: u64,
    ) -> Result<()> {
        unsafe {
            let val = self.pop()?;
            let addr = self.pop()?;
            let ptr = self.atomic_mem_ptr(addr, memarg, width);
            let operand = match narrow_ty {
                None => val,
                Some(ty) => LLVMBuildTrunc(self.b(), val, ty, EMPTY),
            };
            let old = LLVMBuildAtomicRMW(
                self.b(),
                op,
                ptr,
                operand,
                LLVMAtomicOrderingSequentiallyConsistent,
                0,
            );
            let res = if narrow_ty.is_some() {
                LLVMBuildZExt(self.b(), old, result_ty, EMPTY)
            } else {
                old
            };
            self.push(res);
            Ok(())
        }
    }

    unsafe fn emit_atomic_cmpxchg(
        &mut self,
        memarg: &MemArg,
        narrow_ty: Option<LLVMTypeRef>,
        result_ty: LLVMTypeRef,
        width: u64,
    ) -> Result<()> {
        unsafe {
            let repl = self.pop()?;
            let expected = self.pop()?;
            let addr = self.pop()?;
            let ptr = self.atomic_mem_ptr(addr, memarg, width);
            let (exp_v, repl_v) = match narrow_ty {
                None => (expected, repl),
                Some(ty) => (
                    LLVMBuildTrunc(self.b(), expected, ty, EMPTY),
                    LLVMBuildTrunc(self.b(), repl, ty, EMPTY),
                ),
            };
            let pair = LLVMBuildAtomicCmpXchg(
                self.b(),
                ptr,
                exp_v,
                repl_v,
                LLVMAtomicOrderingSequentiallyConsistent,
                LLVMAtomicOrderingSequentiallyConsistent,
                0,
            );
            let old = LLVMBuildExtractValue(self.b(), pair, 0, EMPTY);
            let res = if narrow_ty.is_some() {
                LLVMBuildZExt(self.b(), old, result_ty, EMPTY)
            } else {
                old
            };
            self.push(res);
            Ok(())
        }
    }

    unsafe fn emit_icmp(&mut self, pred: i32) -> Result<()> {
        unsafe {
            let r = self.pop()?;
            let l = self.pop()?;
            let c = LLVMBuildICmp(self.b(), pred, l, r, EMPTY);
            self.push(LLVMBuildZExt(self.b(), c, self.cb.ty_i32, EMPTY));
            Ok(())
        }
    }

    unsafe fn emit_fcmp(&mut self, pred: i32) -> Result<()> {
        unsafe {
            let r = self.pop()?;
            let l = self.pop()?;
            let c = LLVMBuildFCmp(self.b(), pred, l, r, EMPTY);
            self.push(LLVMBuildZExt(self.b(), c, self.cb.ty_i32, EMPTY));
            Ok(())
        }
    }

    unsafe fn emit_binop(
        &mut self,
        f: unsafe fn(
            LLVMBuilderRef,
            LLVMValueRef,
            LLVMValueRef,
            *const std::ffi::c_char,
        ) -> LLVMValueRef,
    ) -> Result<()> {
        unsafe {
            let r = self.pop()?;
            let l = self.pop()?;
            self.push(f(self.b(), l, r, EMPTY));
            Ok(())
        }
    }

    unsafe fn emit_shift(
        &mut self,
        ty: LLVMTypeRef,
        mask: u64,
        f: unsafe fn(
            LLVMBuilderRef,
            LLVMValueRef,
            LLVMValueRef,
            *const std::ffi::c_char,
        ) -> LLVMValueRef,
    ) -> Result<()> {
        unsafe {
            let r = self.pop()?;
            let l = self.pop()?;
            let m = LLVMBuildAnd(self.b(), r, LLVMConstInt(ty, mask, 0), EMPTY);
            self.push(f(self.b(), l, m, EMPTY));
            Ok(())
        }
    }

    unsafe fn emit_rot(&mut self, ty: LLVMTypeRef, left: bool) -> Result<()> {
        unsafe {
            let r = self.pop()?;
            let l = self.pop()?;
            let name = if left { "llvm.fshl" } else { "llvm.fshr" };
            let (decl, fty) = self.cb.intrinsic(name, &mut [ty]);
            let mut args = [l, l, r];
            self.push(LLVMBuildCall2(
                self.b(),
                fty,
                decl,
                args.as_mut_ptr(),
                3,
                EMPTY,
            ));
            Ok(())
        }
    }

    unsafe fn emit_div_rem(&mut self, ty: LLVMTypeRef, signed: bool, is_rem: bool) -> Result<()> {
        unsafe {
            let r = self.pop()?;
            let l = self.pop()?;
            let zero = LLVMConstInt(ty, 0, 0);
            let is_zero = LLVMBuildICmp(self.b(), LLVMIntEQ, r, zero, EMPTY);
            self.emit_trap_if(is_zero, TRAP_INT_DIV_BY_ZERO);

            if !signed {
                let res = if is_rem {
                    LLVMBuildURem(self.b(), l, r, EMPTY)
                } else {
                    LLVMBuildUDiv(self.b(), l, r, EMPTY)
                };
                self.push(res);
                return Ok(());
            }

            let neg1 = LLVMConstInt(ty, u64::MAX, 1);
            let min_val = if ty == self.cb.ty_i32 {
                LLVMConstInt(ty, 0x8000_0000, 0)
            } else {
                LLVMConstInt(ty, 0x8000_0000_0000_0000, 0)
            };
            let is_neg1 = LLVMBuildICmp(self.b(), LLVMIntEQ, r, neg1, EMPTY);
            let is_min = LLVMBuildICmp(self.b(), LLVMIntEQ, l, min_val, EMPTY);
            let is_ovf = LLVMBuildAnd(self.b(), is_neg1, is_min, EMPTY);

            if is_rem {
                // In Wasm, `INT_MIN % -1` returns 0 (does NOT trap!).
                let slot = self.alloc_slots(&[if ty == self.cb.ty_i32 {
                    WValType::I32
                } else {
                    WValType::I64
                }])[0];
                let ovf_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                let norm_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                let merge_bb = LLVMAppendBasicBlockInContext(self.cb.ctx, self.func, EMPTY);
                LLVMBuildCondBr(self.b(), is_ovf, ovf_bb, norm_bb);
                LLVMPositionBuilderAtEnd(self.b(), ovf_bb);
                LLVMBuildStore(self.b(), zero, slot);
                LLVMBuildBr(self.b(), merge_bb);
                LLVMPositionBuilderAtEnd(self.b(), norm_bb);
                let rem = LLVMBuildSRem(self.b(), l, r, EMPTY);
                LLVMBuildStore(self.b(), rem, slot);
                LLVMBuildBr(self.b(), merge_bb);
                LLVMPositionBuilderAtEnd(self.b(), merge_bb);
                self.push(LLVMBuildLoad2(self.b(), ty, slot, EMPTY));
            } else {
                self.emit_trap_if(is_ovf, TRAP_INT_OVERFLOW);
                self.push(LLVMBuildSDiv(self.b(), l, r, EMPTY));
            }
            Ok(())
        }
    }

    unsafe fn emit_trunc_trap(
        &mut self,
        src_ty: LLVMTypeRef,
        dst_ty: LLVMTypeRef,
        signed: bool,
        min_excl_or_incl: f64,
        max_excl: f64,
    ) -> Result<()> {
        unsafe {
            let v = self.pop()?;
            // NaN check
            let is_nan = LLVMBuildFCmp(self.b(), LLVMRealUNO, v, v, EMPTY);
            self.emit_trap_if(is_nan, TRAP_INVALID_CONVERSION);

            // Range check (note: for f32->i32 signed, -2147483648.0 is exact and valid; for
            // f64->i32 signed, > -2147483649.0 is valid; for unsigned, > -1.0 is valid).
            let low_c = LLVMConstReal(src_ty, min_excl_or_incl);
            let high_c = LLVMConstReal(src_ty, max_excl);
            let low_pred = if signed && (src_ty == self.cb.ty_f32 || dst_ty == self.cb.ty_i64) {
                LLVMRealOLT // v < -2^31 or v < -2^63 traps
            } else {
                LLVMRealOLE // v <= -1.0 or v <= -2147483649.0 traps
            };
            let too_low = LLVMBuildFCmp(self.b(), low_pred, v, low_c, EMPTY);
            let too_high = LLVMBuildFCmp(self.b(), LLVMRealOGE, v, high_c, EMPTY);
            let bad = LLVMBuildOr(self.b(), too_low, too_high, EMPTY);
            self.emit_trap_if(bad, TRAP_INT_OVERFLOW);

            let res = if signed {
                LLVMBuildFPToSI(self.b(), v, dst_ty, EMPTY)
            } else {
                LLVMBuildFPToUI(self.b(), v, dst_ty, EMPTY)
            };
            self.push(res);
            Ok(())
        }
    }
}
