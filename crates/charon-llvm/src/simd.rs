//! Complete WebAssembly SIMD128 → LLVM vector IR translation.
//!
//! All `v128` values live on the operand stack and in locals canonically as `<16 x i8>`,
//! bitcast (zero-cost) to `<8 x i16>`, `<4 x i32>`, `<2 x i64>`, `<4 x float>`, or `<2 x double>`.

use std::ffi::c_uint;

use anyhow::{Result, bail};
use wasmparser::{MemArg, Operator};

use crate::llvm_sys::{
    EMPTY, LLVMBuildAShr, LLVMBuildAdd, LLVMBuildAnd, LLVMBuildBitCast, LLVMBuildCall2,
    LLVMBuildExtractElement, LLVMBuildFAdd, LLVMBuildFCmp, LLVMBuildFDiv, LLVMBuildFMul,
    LLVMBuildFNeg, LLVMBuildFPExt, LLVMBuildFPTrunc, LLVMBuildFSub, LLVMBuildICmp,
    LLVMBuildInsertElement, LLVMBuildLShr, LLVMBuildLoad2, LLVMBuildMul, LLVMBuildNeg,
    LLVMBuildNot, LLVMBuildOr, LLVMBuildSExt, LLVMBuildSIToFP, LLVMBuildSelect, LLVMBuildShl,
    LLVMBuildShuffleVector, LLVMBuildStore, LLVMBuildSub, LLVMBuildTrunc, LLVMBuildUIToFP,
    LLVMBuildXor, LLVMBuildZExt, LLVMBuilderRef, LLVMConstInt, LLVMConstNull, LLVMConstVector,
    LLVMFastMathMinMaxF32, LLVMFastMathSqrtF32, LLVMGetUndef, LLVMIntEQ, LLVMIntNE, LLVMIntSGE,
    LLVMIntSGT, LLVMIntSLE, LLVMIntSLT, LLVMIntTypeInContext, LLVMIntUGE, LLVMIntUGT, LLVMIntULE,
    LLVMIntULT, LLVMRealOEQ, LLVMRealOGE, LLVMRealOGT, LLVMRealOLE, LLVMRealOLT, LLVMRealUNE,
    LLVMSetAlignment, LLVMSetFastMathFlags, LLVMTypeRef, LLVMValueRef, LLVMVectorType,
};
use crate::translate::FuncTranslator;

impl FuncTranslator<'_, '_> {
    #[inline]
    unsafe fn as_vec(&self, v: LLVMValueRef, ty: LLVMTypeRef) -> LLVMValueRef {
        if ty == self.cb.ty_v16i8 {
            v
        } else {
            unsafe { LLVMBuildBitCast(self.b(), v, ty, EMPTY) }
        }
    }

    #[inline]
    unsafe fn to_v128(&self, v: LLVMValueRef) -> LLVMValueRef {
        unsafe { LLVMBuildBitCast(self.b(), v, self.cb.ty_v16i8, EMPTY) }
    }

    unsafe fn push_v128(&mut self, v: LLVMValueRef) {
        let canon = unsafe { self.to_v128(v) };
        self.push(canon);
    }

    unsafe fn pop_vec(&mut self, ty: LLVMTypeRef) -> Result<LLVMValueRef> {
        let v = self.pop()?;
        Ok(unsafe { self.as_vec(v, ty) })
    }

    unsafe fn splat_scalar(
        &self,
        elem: LLVMValueRef,
        vec_ty: LLVMTypeRef,
        lanes: u32,
    ) -> LLVMValueRef {
        unsafe {
            let undef = LLVMGetUndef(vec_ty);
            let ins = LLVMBuildInsertElement(
                self.b(),
                undef,
                elem,
                LLVMConstInt(self.cb.ty_i32, 0, 0),
                EMPTY,
            );
            let mut zeros: Vec<LLVMValueRef> = (0..lanes)
                .map(|_| LLVMConstInt(self.cb.ty_i32, 0, 0))
                .collect();
            let mask = LLVMConstVector(zeros.as_mut_ptr(), lanes as c_uint);
            LLVMBuildShuffleVector(self.b(), ins, undef, mask, EMPTY)
        }
    }

    unsafe fn make_shuffle_mask(&self, indices: &[u32]) -> LLVMValueRef {
        unsafe {
            let mut vals: Vec<LLVMValueRef> = indices
                .iter()
                .map(|&i| LLVMConstInt(self.cb.ty_i32, u64::from(i), 0))
                .collect();
            LLVMConstVector(vals.as_mut_ptr(), vals.len() as c_uint)
        }
    }

    unsafe fn vec_icmp(&mut self, vec_ty: LLVMTypeRef, pred: i32) -> Result<()> {
        unsafe {
            let r = self.pop_vec(vec_ty)?;
            let l = self.pop_vec(vec_ty)?;
            let cmp = LLVMBuildICmp(self.b(), pred, l, r, EMPTY);
            let mask = LLVMBuildSExt(self.b(), cmp, vec_ty, EMPTY);
            self.push_v128(mask);
            Ok(())
        }
    }

    unsafe fn vec_fcmp(
        &mut self,
        fvec_ty: LLVMTypeRef,
        ivec_ty: LLVMTypeRef,
        pred: i32,
    ) -> Result<()> {
        unsafe {
            let r = self.pop_vec(fvec_ty)?;
            let l = self.pop_vec(fvec_ty)?;
            let cmp = LLVMBuildFCmp(self.b(), pred, l, r, EMPTY);
            let mask = LLVMBuildSExt(self.b(), cmp, ivec_ty, EMPTY);
            self.push_v128(mask);
            Ok(())
        }
    }

    unsafe fn vec_binop(
        &mut self,
        vec_ty: LLVMTypeRef,
        f: unsafe fn(
            LLVMBuilderRef,
            LLVMValueRef,
            LLVMValueRef,
            *const std::ffi::c_char,
        ) -> LLVMValueRef,
    ) -> Result<()> {
        unsafe {
            let r = self.pop_vec(vec_ty)?;
            let l = self.pop_vec(vec_ty)?;
            let res = f(self.b(), l, r, EMPTY);
            self.push_v128(res);
            Ok(())
        }
    }

    unsafe fn vec_f32_binop(
        &mut self,
        f: unsafe fn(
            LLVMBuilderRef,
            LLVMValueRef,
            LLVMValueRef,
            *const std::ffi::c_char,
        ) -> LLVMValueRef,
        contract: bool,
    ) -> Result<()> {
        unsafe {
            let r = self.pop_vec(self.cb.ty_v4f32)?;
            let l = self.pop_vec(self.cb.ty_v4f32)?;
            let res = f(self.b(), l, r, EMPTY);
            if contract {
                self.apply_f32_contract(res);
            } else {
                self.apply_f32_fmf(res);
            }
            self.push_v128(res);
            Ok(())
        }
    }

    unsafe fn vec_unary_intr(&mut self, vec_ty: LLVMTypeRef, name: &str) -> Result<()> {
        unsafe {
            let v = self.pop_vec(vec_ty)?;
            let r = self.call_unary_intrinsic(name, vec_ty, v);
            self.push_v128(r);
            Ok(())
        }
    }

    unsafe fn vec_binary_intr(&mut self, vec_ty: LLVMTypeRef, name: &str) -> Result<()> {
        unsafe {
            let r = self.pop_vec(vec_ty)?;
            let l = self.pop_vec(vec_ty)?;
            let res = self.call_binary_intrinsic(name, vec_ty, l, r);
            self.push_v128(res);
            Ok(())
        }
    }

    unsafe fn vec_abs_int(&mut self, vec_ty: LLVMTypeRef) -> Result<()> {
        unsafe {
            let v = self.pop_vec(vec_ty)?;
            let (decl, fty) = self.cb.intrinsic("llvm.abs", &mut [vec_ty]);
            let mut args = [v, LLVMConstInt(self.cb.ty_i1, 0, 0)];
            let r = LLVMBuildCall2(self.b(), fty, decl, args.as_mut_ptr(), 2, EMPTY);
            self.push_v128(r);
            Ok(())
        }
    }

    unsafe fn vec_shift(
        &mut self,
        vec_ty: LLVMTypeRef,
        elem_ty: LLVMTypeRef,
        lanes: u32,
        mask_val: u64,
        f: unsafe fn(
            LLVMBuilderRef,
            LLVMValueRef,
            LLVMValueRef,
            *const std::ffi::c_char,
        ) -> LLVMValueRef,
    ) -> Result<()> {
        unsafe {
            let shift_i32 = self.pop()?;
            let vec = self.pop_vec(vec_ty)?;
            let masked = LLVMBuildAnd(
                self.b(),
                shift_i32,
                LLVMConstInt(self.cb.ty_i32, mask_val, 0),
                EMPTY,
            );
            let lane_amt = if elem_ty == self.cb.ty_i64 {
                LLVMBuildZExt(self.b(), masked, self.cb.ty_i64, EMPTY)
            } else if elem_ty == self.cb.ty_i32 {
                masked
            } else {
                LLVMBuildTrunc(self.b(), masked, elem_ty, EMPTY)
            };
            let amt_vec = self.splat_scalar(lane_amt, vec_ty, lanes);
            let res = f(self.b(), vec, amt_vec, EMPTY);
            self.push_v128(res);
            Ok(())
        }
    }

    unsafe fn vec_all_true(&mut self, vec_ty: LLVMTypeRef, lanes: u32) -> Result<()> {
        unsafe {
            let v = self.pop_vec(vec_ty)?;
            let zero = LLVMConstNull(vec_ty);
            let nz = LLVMBuildICmp(self.b(), LLVMIntNE, v, zero, EMPTY);
            let bits_ty = LLVMIntTypeInContext(self.cb.ctx, lanes as c_uint);
            let bits = LLVMBuildBitCast(self.b(), nz, bits_ty, EMPTY);
            let all = LLVMBuildICmp(
                self.b(),
                LLVMIntEQ,
                bits,
                LLVMConstInt(bits_ty, u64::MAX, 1),
                EMPTY,
            );
            self.push(LLVMBuildZExt(self.b(), all, self.cb.ty_i32, EMPTY));
            Ok(())
        }
    }

    unsafe fn vec_bitmask(&mut self, vec_ty: LLVMTypeRef, lanes: u32) -> Result<()> {
        unsafe {
            let v = self.pop_vec(vec_ty)?;
            let zero = LLVMConstNull(vec_ty);
            let neg = LLVMBuildICmp(self.b(), LLVMIntSLT, v, zero, EMPTY);
            let bits_ty = LLVMIntTypeInContext(self.cb.ctx, lanes as c_uint);
            let bits = LLVMBuildBitCast(self.b(), neg, bits_ty, EMPTY);
            self.push(LLVMBuildZExt(self.b(), bits, self.cb.ty_i32, EMPTY));
            Ok(())
        }
    }

    unsafe fn vec_avgr_u(
        &mut self,
        vec_ty: LLVMTypeRef,
        wide_vec_ty: LLVMTypeRef,
        wide_elem_ty: LLVMTypeRef,
        lanes: u32,
    ) -> Result<()> {
        unsafe {
            let r = self.pop_vec(vec_ty)?;
            let l = self.pop_vec(vec_ty)?;
            let lw = LLVMBuildZExt(self.b(), l, wide_vec_ty, EMPTY);
            let rw = LLVMBuildZExt(self.b(), r, wide_vec_ty, EMPTY);
            let one = self.splat_scalar(LLVMConstInt(wide_elem_ty, 1, 0), wide_vec_ty, lanes);
            let sum = LLVMBuildAdd(self.b(), LLVMBuildAdd(self.b(), lw, rw, EMPTY), one, EMPTY);
            let avg = LLVMBuildLShr(self.b(), sum, one, EMPTY);
            let res = LLVMBuildTrunc(self.b(), avg, vec_ty, EMPTY);
            self.push_v128(res);
            Ok(())
        }
    }

    unsafe fn vec_extend_half(
        &mut self,
        src_ty: LLVMTypeRef,
        dst_ty: LLVMTypeRef,
        half_lanes: u32,
        high: bool,
        signed: bool,
    ) -> Result<()> {
        unsafe {
            let v = self.pop_vec(src_ty)?;
            let start = if high { half_lanes } else { 0 };
            let idxs: Vec<u32> = (start..start + half_lanes).collect();
            let mask = self.make_shuffle_mask(&idxs);
            let half = LLVMBuildShuffleVector(self.b(), v, LLVMGetUndef(src_ty), mask, EMPTY);
            let res = if signed {
                LLVMBuildSExt(self.b(), half, dst_ty, EMPTY)
            } else {
                LLVMBuildZExt(self.b(), half, dst_ty, EMPTY)
            };
            self.push_v128(res);
            Ok(())
        }
    }

    unsafe fn vec_extmul_half(
        &mut self,
        src_ty: LLVMTypeRef,
        dst_ty: LLVMTypeRef,
        half_lanes: u32,
        high: bool,
        signed: bool,
    ) -> Result<()> {
        unsafe {
            let r = self.pop_vec(src_ty)?;
            let l = self.pop_vec(src_ty)?;
            let start = if high { half_lanes } else { 0 };
            let idxs: Vec<u32> = (start..start + half_lanes).collect();
            let mask = self.make_shuffle_mask(&idxs);
            let lh = LLVMBuildShuffleVector(self.b(), l, LLVMGetUndef(src_ty), mask, EMPTY);
            let rh = LLVMBuildShuffleVector(self.b(), r, LLVMGetUndef(src_ty), mask, EMPTY);
            let (le, re) = if signed {
                (
                    LLVMBuildSExt(self.b(), lh, dst_ty, EMPTY),
                    LLVMBuildSExt(self.b(), rh, dst_ty, EMPTY),
                )
            } else {
                (
                    LLVMBuildZExt(self.b(), lh, dst_ty, EMPTY),
                    LLVMBuildZExt(self.b(), rh, dst_ty, EMPTY),
                )
            };
            let prod = LLVMBuildMul(self.b(), le, re, EMPTY);
            self.push_v128(prod);
            Ok(())
        }
    }

    unsafe fn vec_narrow(
        &mut self,
        src_ty: LLVMTypeRef,
        src_elem_ty: LLVMTypeRef,
        src_lanes: u32,
        dst_ty: LLVMTypeRef,
        min_v: i64,
        max_v: i64,
    ) -> Result<()> {
        unsafe {
            let r = self.pop_vec(src_ty)?;
            let l = self.pop_vec(src_ty)?;
            let total = src_lanes * 2;
            let idxs: Vec<u32> = (0..total).collect();
            let mask = self.make_shuffle_mask(&idxs);
            let wide = LLVMBuildShuffleVector(self.b(), l, r, mask, EMPTY);
            let wide_ty = LLVMVectorType(src_elem_ty, total as c_uint);
            let min_c =
                self.splat_scalar(LLVMConstInt(src_elem_ty, min_v as u64, 1), wide_ty, total);
            let max_c =
                self.splat_scalar(LLVMConstInt(src_elem_ty, max_v as u64, 1), wide_ty, total);
            let clamped_lo = self.call_binary_intrinsic("llvm.smax", wide_ty, wide, min_c);
            let clamped = self.call_binary_intrinsic("llvm.smin", wide_ty, clamped_lo, max_c);
            let res = LLVMBuildTrunc(self.b(), clamped, dst_ty, EMPTY);
            self.push_v128(res);
            Ok(())
        }
    }

    unsafe fn vec_extadd_pairwise(
        &mut self,
        src_ty: LLVMTypeRef,
        dst_ty: LLVMTypeRef,
        src_lanes: u32,
        signed: bool,
    ) -> Result<()> {
        unsafe {
            let v = self.pop_vec(src_ty)?;
            let even: Vec<u32> = (0..src_lanes).step_by(2).collect();
            let odd: Vec<u32> = (1..src_lanes).step_by(2).collect();
            let ev = LLVMBuildShuffleVector(
                self.b(),
                v,
                LLVMGetUndef(src_ty),
                self.make_shuffle_mask(&even),
                EMPTY,
            );
            let od = LLVMBuildShuffleVector(
                self.b(),
                v,
                LLVMGetUndef(src_ty),
                self.make_shuffle_mask(&odd),
                EMPTY,
            );
            let (eve, ode) = if signed {
                (
                    LLVMBuildSExt(self.b(), ev, dst_ty, EMPTY),
                    LLVMBuildSExt(self.b(), od, dst_ty, EMPTY),
                )
            } else {
                (
                    LLVMBuildZExt(self.b(), ev, dst_ty, EMPTY),
                    LLVMBuildZExt(self.b(), od, dst_ty, EMPTY),
                )
            };
            self.push_v128(LLVMBuildAdd(self.b(), eve, ode, EMPTY));
            Ok(())
        }
    }

    unsafe fn vec_load_extend(
        &mut self,
        memarg: &MemArg,
        elem_ty: LLVMTypeRef,
        lanes: u32,
        dst_ty: LLVMTypeRef,
        signed: bool,
    ) -> Result<()> {
        unsafe {
            let addr = self.pop()?;
            let ptr = self.mem_ptr(addr, memarg, 8);
            let small_ty = LLVMVectorType(elem_ty, lanes as c_uint);
            let loaded = LLVMBuildLoad2(self.b(), small_ty, ptr, EMPTY);
            LLVMSetAlignment(loaded, 1);
            let ext = if signed {
                LLVMBuildSExt(self.b(), loaded, dst_ty, EMPTY)
            } else {
                LLVMBuildZExt(self.b(), loaded, dst_ty, EMPTY)
            };
            self.push_v128(ext);
            Ok(())
        }
    }

    unsafe fn vec_load_splat(
        &mut self,
        memarg: &MemArg,
        elem_ty: LLVMTypeRef,
        width: u64,
        vec_ty: LLVMTypeRef,
        lanes: u32,
    ) -> Result<()> {
        unsafe {
            let addr = self.pop()?;
            let ptr = self.mem_ptr(addr, memarg, width);
            let val = LLVMBuildLoad2(self.b(), elem_ty, ptr, EMPTY);
            LLVMSetAlignment(val, 1);
            let splat = self.splat_scalar(val, vec_ty, lanes);
            self.push_v128(splat);
            Ok(())
        }
    }

    unsafe fn vec_load_lane(
        &mut self,
        memarg: &MemArg,
        lane: u8,
        elem_ty: LLVMTypeRef,
        width: u64,
        vec_ty: LLVMTypeRef,
    ) -> Result<()> {
        unsafe {
            let vec = self.pop_vec(vec_ty)?;
            let addr = self.pop()?;
            let ptr = self.mem_ptr(addr, memarg, width);
            let val = LLVMBuildLoad2(self.b(), elem_ty, ptr, EMPTY);
            LLVMSetAlignment(val, 1);
            let res = LLVMBuildInsertElement(
                self.b(),
                vec,
                val,
                LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                EMPTY,
            );
            self.push_v128(res);
            Ok(())
        }
    }

    unsafe fn vec_store_lane(
        &mut self,
        memarg: &MemArg,
        lane: u8,
        width: u64,
        vec_ty: LLVMTypeRef,
    ) -> Result<()> {
        unsafe {
            let vec = self.pop_vec(vec_ty)?;
            let addr = self.pop()?;
            let ptr = self.mem_ptr(addr, memarg, width);
            let elem = LLVMBuildExtractElement(
                self.b(),
                vec,
                LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                EMPTY,
            );
            let st = LLVMBuildStore(self.b(), elem, ptr);
            LLVMSetAlignment(st, 1);
            Ok(())
        }
    }

    pub(crate) unsafe fn translate_simd_op(&mut self, op: Operator<'_>) -> Result<()> {
        unsafe {
            match op {
                // ---- Loads & Stores -------------------------------------------------------
                Operator::V128Load { memarg } => {
                    let addr = self.pop()?;
                    let ptr = self.mem_ptr(addr, &memarg, 16);
                    let v = LLVMBuildLoad2(self.b(), self.cb.ty_v16i8, ptr, EMPTY);
                    LLVMSetAlignment(v, 1);
                    self.push(v);
                }
                Operator::V128Store { memarg } => {
                    let val = self.pop()?;
                    let addr = self.pop()?;
                    let ptr = self.mem_ptr(addr, &memarg, 16);
                    let st = LLVMBuildStore(self.b(), val, ptr);
                    LLVMSetAlignment(st, 1);
                }
                Operator::V128Load8x8S { memarg } => {
                    self.vec_load_extend(&memarg, self.cb.ty_i8, 8, self.cb.ty_v8i16, true)?;
                }
                Operator::V128Load8x8U { memarg } => {
                    self.vec_load_extend(&memarg, self.cb.ty_i8, 8, self.cb.ty_v8i16, false)?;
                }
                Operator::V128Load16x4S { memarg } => {
                    self.vec_load_extend(&memarg, self.cb.ty_i16, 4, self.cb.ty_v4i32, true)?;
                }
                Operator::V128Load16x4U { memarg } => {
                    self.vec_load_extend(&memarg, self.cb.ty_i16, 4, self.cb.ty_v4i32, false)?;
                }
                Operator::V128Load32x2S { memarg } => {
                    self.vec_load_extend(&memarg, self.cb.ty_i32, 2, self.cb.ty_v2i64, true)?;
                }
                Operator::V128Load32x2U { memarg } => {
                    self.vec_load_extend(&memarg, self.cb.ty_i32, 2, self.cb.ty_v2i64, false)?;
                }
                Operator::V128Load8Splat { memarg } => {
                    self.vec_load_splat(&memarg, self.cb.ty_i8, 1, self.cb.ty_v16i8, 16)?;
                }
                Operator::V128Load16Splat { memarg } => {
                    self.vec_load_splat(&memarg, self.cb.ty_i16, 2, self.cb.ty_v8i16, 8)?;
                }
                Operator::V128Load32Splat { memarg } => {
                    self.vec_load_splat(&memarg, self.cb.ty_i32, 4, self.cb.ty_v4i32, 4)?;
                }
                Operator::V128Load64Splat { memarg } => {
                    self.vec_load_splat(&memarg, self.cb.ty_i64, 8, self.cb.ty_v2i64, 2)?;
                }
                Operator::V128Load32Zero { memarg } => {
                    let addr = self.pop()?;
                    let ptr = self.mem_ptr(addr, &memarg, 4);
                    let val = LLVMBuildLoad2(self.b(), self.cb.ty_i32, ptr, EMPTY);
                    LLVMSetAlignment(val, 1);
                    let zero = LLVMConstNull(self.cb.ty_v4i32);
                    let res = LLVMBuildInsertElement(
                        self.b(),
                        zero,
                        val,
                        LLVMConstInt(self.cb.ty_i32, 0, 0),
                        EMPTY,
                    );
                    self.push_v128(res);
                }
                Operator::V128Load64Zero { memarg } => {
                    let addr = self.pop()?;
                    let ptr = self.mem_ptr(addr, &memarg, 8);
                    let val = LLVMBuildLoad2(self.b(), self.cb.ty_i64, ptr, EMPTY);
                    LLVMSetAlignment(val, 1);
                    let zero = LLVMConstNull(self.cb.ty_v2i64);
                    let res = LLVMBuildInsertElement(
                        self.b(),
                        zero,
                        val,
                        LLVMConstInt(self.cb.ty_i32, 0, 0),
                        EMPTY,
                    );
                    self.push_v128(res);
                }
                Operator::V128Load8Lane { memarg, lane } => {
                    self.vec_load_lane(&memarg, lane, self.cb.ty_i8, 1, self.cb.ty_v16i8)?;
                }
                Operator::V128Load16Lane { memarg, lane } => {
                    self.vec_load_lane(&memarg, lane, self.cb.ty_i16, 2, self.cb.ty_v8i16)?;
                }
                Operator::V128Load32Lane { memarg, lane } => {
                    self.vec_load_lane(&memarg, lane, self.cb.ty_i32, 4, self.cb.ty_v4i32)?;
                }
                Operator::V128Load64Lane { memarg, lane } => {
                    self.vec_load_lane(&memarg, lane, self.cb.ty_i64, 8, self.cb.ty_v2i64)?;
                }
                Operator::V128Store8Lane { memarg, lane } => {
                    self.vec_store_lane(&memarg, lane, 1, self.cb.ty_v16i8)?;
                }
                Operator::V128Store16Lane { memarg, lane } => {
                    self.vec_store_lane(&memarg, lane, 2, self.cb.ty_v8i16)?;
                }
                Operator::V128Store32Lane { memarg, lane } => {
                    self.vec_store_lane(&memarg, lane, 4, self.cb.ty_v4i32)?;
                }
                Operator::V128Store64Lane { memarg, lane } => {
                    self.vec_store_lane(&memarg, lane, 8, self.cb.ty_v2i64)?;
                }

                // ---- Const / Shuffle / Swizzle / Splat ------------------------------------
                Operator::V128Const { value } => {
                    let bytes = value.bytes();
                    let mut elems: [LLVMValueRef; 16] = [std::ptr::null_mut(); 16];
                    for (i, &b) in bytes.iter().enumerate() {
                        elems[i] = LLVMConstInt(self.cb.ty_i8, u64::from(b), 0);
                    }
                    self.push(LLVMConstVector(elems.as_mut_ptr(), 16));
                }
                Operator::I8x16Shuffle { lanes } => {
                    let r = self.pop()?;
                    let l = self.pop()?;
                    let idxs: Vec<u32> = lanes.iter().map(|&b| u32::from(b)).collect();
                    let mask = self.make_shuffle_mask(&idxs);
                    self.push(LLVMBuildShuffleVector(self.b(), l, r, mask, EMPTY));
                }
                Operator::I8x16Swizzle => {
                    let idx_v = self.pop()?;
                    let src_v = self.pop()?;
                    // Lane-by-lane lookup (index >= 16 yields 0); LLVM optimizes to `pshufb` when
                    // profitable.
                    let mut out = LLVMConstNull(self.cb.ty_v16i8);
                    let c16 = LLVMConstInt(self.cb.ty_i8, 16, 0);
                    let c0 = LLVMConstInt(self.cb.ty_i8, 0, 0);
                    let c15 = LLVMConstInt(self.cb.ty_i8, 15, 0);
                    for i in 0u64..16 {
                        let lane_c = LLVMConstInt(self.cb.ty_i32, i, 0);
                        let raw_idx = LLVMBuildExtractElement(self.b(), idx_v, lane_c, EMPTY);
                        let in_range = LLVMBuildICmp(self.b(), LLVMIntULT, raw_idx, c16, EMPTY);
                        let safe_idx = LLVMBuildAnd(self.b(), raw_idx, c15, EMPTY);
                        let safe_i32 = LLVMBuildZExt(self.b(), safe_idx, self.cb.ty_i32, EMPTY);
                        let picked = LLVMBuildExtractElement(self.b(), src_v, safe_i32, EMPTY);
                        let val = LLVMBuildSelect(self.b(), in_range, picked, c0, EMPTY);
                        out = LLVMBuildInsertElement(self.b(), out, val, lane_c, EMPTY);
                    }
                    self.push(out);
                }
                Operator::I8x16Splat => {
                    let v = LLVMBuildTrunc(self.b(), self.pop()?, self.cb.ty_i8, EMPTY);
                    let s = self.splat_scalar(v, self.cb.ty_v16i8, 16);
                    self.push(s);
                }
                Operator::I16x8Splat => {
                    let v = LLVMBuildTrunc(self.b(), self.pop()?, self.cb.ty_i16, EMPTY);
                    let s = self.splat_scalar(v, self.cb.ty_v8i16, 8);
                    self.push_v128(s);
                }
                Operator::I32x4Splat => {
                    let v = self.pop()?;
                    let s = self.splat_scalar(v, self.cb.ty_v4i32, 4);
                    self.push_v128(s);
                }
                Operator::I64x2Splat => {
                    let v = self.pop()?;
                    let s = self.splat_scalar(v, self.cb.ty_v2i64, 2);
                    self.push_v128(s);
                }
                Operator::F32x4Splat => {
                    let v = self.pop()?;
                    let s = self.splat_scalar(v, self.cb.ty_v4f32, 4);
                    self.push_v128(s);
                }
                Operator::F64x2Splat => {
                    let v = self.pop()?;
                    let s = self.splat_scalar(v, self.cb.ty_v2f64, 2);
                    self.push_v128(s);
                }

                // ---- Extract / Replace Lane -----------------------------------------------
                Operator::I8x16ExtractLaneS { lane } => {
                    let v = self.pop()?;
                    let e = LLVMBuildExtractElement(
                        self.b(),
                        v,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push(LLVMBuildSExt(self.b(), e, self.cb.ty_i32, EMPTY));
                }
                Operator::I8x16ExtractLaneU { lane } => {
                    let v = self.pop()?;
                    let e = LLVMBuildExtractElement(
                        self.b(),
                        v,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push(LLVMBuildZExt(self.b(), e, self.cb.ty_i32, EMPTY));
                }
                Operator::I8x16ReplaceLane { lane } => {
                    let val = LLVMBuildTrunc(self.b(), self.pop()?, self.cb.ty_i8, EMPTY);
                    let v = self.pop()?;
                    let r = LLVMBuildInsertElement(
                        self.b(),
                        v,
                        val,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push(r);
                }
                Operator::I16x8ExtractLaneS { lane } => {
                    let v = self.pop_vec(self.cb.ty_v8i16)?;
                    let e = LLVMBuildExtractElement(
                        self.b(),
                        v,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push(LLVMBuildSExt(self.b(), e, self.cb.ty_i32, EMPTY));
                }
                Operator::I16x8ExtractLaneU { lane } => {
                    let v = self.pop_vec(self.cb.ty_v8i16)?;
                    let e = LLVMBuildExtractElement(
                        self.b(),
                        v,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push(LLVMBuildZExt(self.b(), e, self.cb.ty_i32, EMPTY));
                }
                Operator::I16x8ReplaceLane { lane } => {
                    let val = LLVMBuildTrunc(self.b(), self.pop()?, self.cb.ty_i16, EMPTY);
                    let v = self.pop_vec(self.cb.ty_v8i16)?;
                    let r = LLVMBuildInsertElement(
                        self.b(),
                        v,
                        val,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push_v128(r);
                }
                Operator::I32x4ExtractLane { lane } => {
                    let v = self.pop_vec(self.cb.ty_v4i32)?;
                    let e = LLVMBuildExtractElement(
                        self.b(),
                        v,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push(e);
                }
                Operator::I32x4ReplaceLane { lane } => {
                    let val = self.pop()?;
                    let v = self.pop_vec(self.cb.ty_v4i32)?;
                    let r = LLVMBuildInsertElement(
                        self.b(),
                        v,
                        val,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push_v128(r);
                }
                Operator::I64x2ExtractLane { lane } => {
                    let v = self.pop_vec(self.cb.ty_v2i64)?;
                    let e = LLVMBuildExtractElement(
                        self.b(),
                        v,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push(e);
                }
                Operator::I64x2ReplaceLane { lane } => {
                    let val = self.pop()?;
                    let v = self.pop_vec(self.cb.ty_v2i64)?;
                    let r = LLVMBuildInsertElement(
                        self.b(),
                        v,
                        val,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push_v128(r);
                }
                Operator::F32x4ExtractLane { lane } => {
                    let v = self.pop_vec(self.cb.ty_v4f32)?;
                    let e = LLVMBuildExtractElement(
                        self.b(),
                        v,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push(e);
                }
                Operator::F32x4ReplaceLane { lane } => {
                    let val = self.pop()?;
                    let v = self.pop_vec(self.cb.ty_v4f32)?;
                    let r = LLVMBuildInsertElement(
                        self.b(),
                        v,
                        val,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push_v128(r);
                }
                Operator::F64x2ExtractLane { lane } => {
                    let v = self.pop_vec(self.cb.ty_v2f64)?;
                    let e = LLVMBuildExtractElement(
                        self.b(),
                        v,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push(e);
                }
                Operator::F64x2ReplaceLane { lane } => {
                    let val = self.pop()?;
                    let v = self.pop_vec(self.cb.ty_v2f64)?;
                    let r = LLVMBuildInsertElement(
                        self.b(),
                        v,
                        val,
                        LLVMConstInt(self.cb.ty_i32, u64::from(lane), 0),
                        EMPTY,
                    );
                    self.push_v128(r);
                }

                // ---- Bitwise V128 ---------------------------------------------------------
                Operator::V128Not => {
                    let v = self.pop_vec(self.cb.ty_v2i64)?;
                    self.push_v128(LLVMBuildNot(self.b(), v, EMPTY));
                }
                Operator::V128And => self.vec_binop(self.cb.ty_v2i64, LLVMBuildAnd)?,
                Operator::V128AndNot => {
                    let r = self.pop_vec(self.cb.ty_v2i64)?;
                    let l = self.pop_vec(self.cb.ty_v2i64)?;
                    let nr = LLVMBuildNot(self.b(), r, EMPTY);
                    self.push_v128(LLVMBuildAnd(self.b(), l, nr, EMPTY));
                }
                Operator::V128Or => self.vec_binop(self.cb.ty_v2i64, LLVMBuildOr)?,
                Operator::V128Xor => self.vec_binop(self.cb.ty_v2i64, LLVMBuildXor)?,
                Operator::V128Bitselect => {
                    let mask = self.pop_vec(self.cb.ty_v2i64)?;
                    let v2 = self.pop_vec(self.cb.ty_v2i64)?;
                    let v1 = self.pop_vec(self.cb.ty_v2i64)?;
                    let nmask = LLVMBuildNot(self.b(), mask, EMPTY);
                    let a = LLVMBuildAnd(self.b(), v1, mask, EMPTY);
                    let b = LLVMBuildAnd(self.b(), v2, nmask, EMPTY);
                    self.push_v128(LLVMBuildOr(self.b(), a, b, EMPTY));
                }
                Operator::V128AnyTrue => {
                    let v = self.pop()?;
                    let i = LLVMBuildBitCast(self.b(), v, self.cb.ty_i128, EMPTY);
                    let c = LLVMBuildICmp(
                        self.b(),
                        LLVMIntNE,
                        i,
                        LLVMConstInt(self.cb.ty_i128, 0, 0),
                        EMPTY,
                    );
                    self.push(LLVMBuildZExt(self.b(), c, self.cb.ty_i32, EMPTY));
                }

                // ---- i8x16 ----------------------------------------------------------------
                Operator::I8x16Eq => self.vec_icmp(self.cb.ty_v16i8, LLVMIntEQ)?,
                Operator::I8x16Ne => self.vec_icmp(self.cb.ty_v16i8, LLVMIntNE)?,
                Operator::I8x16LtS => self.vec_icmp(self.cb.ty_v16i8, LLVMIntSLT)?,
                Operator::I8x16LtU => self.vec_icmp(self.cb.ty_v16i8, LLVMIntULT)?,
                Operator::I8x16GtS => self.vec_icmp(self.cb.ty_v16i8, LLVMIntSGT)?,
                Operator::I8x16GtU => self.vec_icmp(self.cb.ty_v16i8, LLVMIntUGT)?,
                Operator::I8x16LeS => self.vec_icmp(self.cb.ty_v16i8, LLVMIntSLE)?,
                Operator::I8x16LeU => self.vec_icmp(self.cb.ty_v16i8, LLVMIntULE)?,
                Operator::I8x16GeS => self.vec_icmp(self.cb.ty_v16i8, LLVMIntSGE)?,
                Operator::I8x16GeU => self.vec_icmp(self.cb.ty_v16i8, LLVMIntUGE)?,
                Operator::I8x16Abs => self.vec_abs_int(self.cb.ty_v16i8)?,
                Operator::I8x16Neg => {
                    let v = self.pop()?;
                    self.push(LLVMBuildNeg(self.b(), v, EMPTY));
                }
                Operator::I8x16Popcnt => self.vec_unary_intr(self.cb.ty_v16i8, "llvm.ctpop")?,
                Operator::I8x16AllTrue => self.vec_all_true(self.cb.ty_v16i8, 16)?,
                Operator::I8x16Bitmask => self.vec_bitmask(self.cb.ty_v16i8, 16)?,
                Operator::I8x16NarrowI16x8S => {
                    self.vec_narrow(
                        self.cb.ty_v8i16,
                        self.cb.ty_i16,
                        8,
                        self.cb.ty_v16i8,
                        -128,
                        127,
                    )?;
                }
                Operator::I8x16NarrowI16x8U => {
                    self.vec_narrow(
                        self.cb.ty_v8i16,
                        self.cb.ty_i16,
                        8,
                        self.cb.ty_v16i8,
                        0,
                        255,
                    )?;
                }
                Operator::I8x16Shl => {
                    self.vec_shift(self.cb.ty_v16i8, self.cb.ty_i8, 16, 7, LLVMBuildShl)?;
                }
                Operator::I8x16ShrS => {
                    self.vec_shift(self.cb.ty_v16i8, self.cb.ty_i8, 16, 7, LLVMBuildAShr)?;
                }
                Operator::I8x16ShrU => {
                    self.vec_shift(self.cb.ty_v16i8, self.cb.ty_i8, 16, 7, LLVMBuildLShr)?;
                }
                Operator::I8x16Add => self.vec_binop(self.cb.ty_v16i8, LLVMBuildAdd)?,
                Operator::I8x16AddSatS => {
                    self.vec_binary_intr(self.cb.ty_v16i8, "llvm.sadd.sat")?;
                }
                Operator::I8x16AddSatU => {
                    self.vec_binary_intr(self.cb.ty_v16i8, "llvm.uadd.sat")?;
                }
                Operator::I8x16Sub => self.vec_binop(self.cb.ty_v16i8, LLVMBuildSub)?,
                Operator::I8x16SubSatS => {
                    self.vec_binary_intr(self.cb.ty_v16i8, "llvm.ssub.sat")?;
                }
                Operator::I8x16SubSatU => {
                    self.vec_binary_intr(self.cb.ty_v16i8, "llvm.usub.sat")?;
                }
                Operator::I8x16MinS => self.vec_binary_intr(self.cb.ty_v16i8, "llvm.smin")?,
                Operator::I8x16MinU => self.vec_binary_intr(self.cb.ty_v16i8, "llvm.umin")?,
                Operator::I8x16MaxS => self.vec_binary_intr(self.cb.ty_v16i8, "llvm.smax")?,
                Operator::I8x16MaxU => self.vec_binary_intr(self.cb.ty_v16i8, "llvm.umax")?,
                Operator::I8x16AvgrU => {
                    let wide = LLVMVectorType(self.cb.ty_i16, 16);
                    self.vec_avgr_u(self.cb.ty_v16i8, wide, self.cb.ty_i16, 16)?;
                }

                // ---- i16x8 ----------------------------------------------------------------
                Operator::I16x8Eq => self.vec_icmp(self.cb.ty_v8i16, LLVMIntEQ)?,
                Operator::I16x8Ne => self.vec_icmp(self.cb.ty_v8i16, LLVMIntNE)?,
                Operator::I16x8LtS => self.vec_icmp(self.cb.ty_v8i16, LLVMIntSLT)?,
                Operator::I16x8LtU => self.vec_icmp(self.cb.ty_v8i16, LLVMIntULT)?,
                Operator::I16x8GtS => self.vec_icmp(self.cb.ty_v8i16, LLVMIntSGT)?,
                Operator::I16x8GtU => self.vec_icmp(self.cb.ty_v8i16, LLVMIntUGT)?,
                Operator::I16x8LeS => self.vec_icmp(self.cb.ty_v8i16, LLVMIntSLE)?,
                Operator::I16x8LeU => self.vec_icmp(self.cb.ty_v8i16, LLVMIntULE)?,
                Operator::I16x8GeS => self.vec_icmp(self.cb.ty_v8i16, LLVMIntSGE)?,
                Operator::I16x8GeU => self.vec_icmp(self.cb.ty_v8i16, LLVMIntUGE)?,
                Operator::I16x8ExtAddPairwiseI8x16S => {
                    self.vec_extadd_pairwise(self.cb.ty_v16i8, self.cb.ty_v8i16, 16, true)?;
                }
                Operator::I16x8ExtAddPairwiseI8x16U => {
                    self.vec_extadd_pairwise(self.cb.ty_v16i8, self.cb.ty_v8i16, 16, false)?;
                }
                Operator::I16x8Abs => self.vec_abs_int(self.cb.ty_v8i16)?,
                Operator::I16x8Neg => {
                    let v = self.pop_vec(self.cb.ty_v8i16)?;
                    self.push_v128(LLVMBuildNeg(self.b(), v, EMPTY));
                }
                Operator::I16x8Q15MulrSatS => {
                    let r = self.pop_vec(self.cb.ty_v8i16)?;
                    let l = self.pop_vec(self.cb.ty_v8i16)?;
                    let wty = LLVMVectorType(self.cb.ty_i32, 8);
                    let lw = LLVMBuildSExt(self.b(), l, wty, EMPTY);
                    let rw = LLVMBuildSExt(self.b(), r, wty, EMPTY);
                    let prod = LLVMBuildMul(self.b(), lw, rw, EMPTY);
                    let bias = self.splat_scalar(LLVMConstInt(self.cb.ty_i32, 0x4000, 0), wty, 8);
                    let sh = self.splat_scalar(LLVMConstInt(self.cb.ty_i32, 15, 0), wty, 8);
                    let rounded = LLVMBuildAShr(
                        self.b(),
                        LLVMBuildAdd(self.b(), prod, bias, EMPTY),
                        sh,
                        EMPTY,
                    );
                    let max_v = self.splat_scalar(LLVMConstInt(self.cb.ty_i32, 32767, 0), wty, 8);
                    let clamped = self.call_binary_intrinsic("llvm.smin", wty, rounded, max_v);
                    self.push_v128(LLVMBuildTrunc(self.b(), clamped, self.cb.ty_v8i16, EMPTY));
                }
                Operator::I16x8AllTrue => self.vec_all_true(self.cb.ty_v8i16, 8)?,
                Operator::I16x8Bitmask => self.vec_bitmask(self.cb.ty_v8i16, 8)?,
                Operator::I16x8NarrowI32x4S => {
                    self.vec_narrow(
                        self.cb.ty_v4i32,
                        self.cb.ty_i32,
                        4,
                        self.cb.ty_v8i16,
                        -32768,
                        32767,
                    )?;
                }
                Operator::I16x8NarrowI32x4U => {
                    self.vec_narrow(
                        self.cb.ty_v4i32,
                        self.cb.ty_i32,
                        4,
                        self.cb.ty_v8i16,
                        0,
                        65535,
                    )?;
                }
                Operator::I16x8ExtendLowI8x16S => {
                    self.vec_extend_half(self.cb.ty_v16i8, self.cb.ty_v8i16, 8, false, true)?;
                }
                Operator::I16x8ExtendHighI8x16S => {
                    self.vec_extend_half(self.cb.ty_v16i8, self.cb.ty_v8i16, 8, true, true)?;
                }
                Operator::I16x8ExtendLowI8x16U => {
                    self.vec_extend_half(self.cb.ty_v16i8, self.cb.ty_v8i16, 8, false, false)?;
                }
                Operator::I16x8ExtendHighI8x16U => {
                    self.vec_extend_half(self.cb.ty_v16i8, self.cb.ty_v8i16, 8, true, false)?;
                }
                Operator::I16x8Shl => {
                    self.vec_shift(self.cb.ty_v8i16, self.cb.ty_i16, 8, 15, LLVMBuildShl)?;
                }
                Operator::I16x8ShrS => {
                    self.vec_shift(self.cb.ty_v8i16, self.cb.ty_i16, 8, 15, LLVMBuildAShr)?;
                }
                Operator::I16x8ShrU => {
                    self.vec_shift(self.cb.ty_v8i16, self.cb.ty_i16, 8, 15, LLVMBuildLShr)?;
                }
                Operator::I16x8Add => self.vec_binop(self.cb.ty_v8i16, LLVMBuildAdd)?,
                Operator::I16x8AddSatS => {
                    self.vec_binary_intr(self.cb.ty_v8i16, "llvm.sadd.sat")?;
                }
                Operator::I16x8AddSatU => {
                    self.vec_binary_intr(self.cb.ty_v8i16, "llvm.uadd.sat")?;
                }
                Operator::I16x8Sub => self.vec_binop(self.cb.ty_v8i16, LLVMBuildSub)?,
                Operator::I16x8SubSatS => {
                    self.vec_binary_intr(self.cb.ty_v8i16, "llvm.ssub.sat")?;
                }
                Operator::I16x8SubSatU => {
                    self.vec_binary_intr(self.cb.ty_v8i16, "llvm.usub.sat")?;
                }
                Operator::I16x8Mul => self.vec_binop(self.cb.ty_v8i16, LLVMBuildMul)?,
                Operator::I16x8MinS => self.vec_binary_intr(self.cb.ty_v8i16, "llvm.smin")?,
                Operator::I16x8MinU => self.vec_binary_intr(self.cb.ty_v8i16, "llvm.umin")?,
                Operator::I16x8MaxS => self.vec_binary_intr(self.cb.ty_v8i16, "llvm.smax")?,
                Operator::I16x8MaxU => self.vec_binary_intr(self.cb.ty_v8i16, "llvm.umax")?,
                Operator::I16x8AvgrU => {
                    let wide = LLVMVectorType(self.cb.ty_i32, 8);
                    self.vec_avgr_u(self.cb.ty_v8i16, wide, self.cb.ty_i32, 8)?;
                }
                Operator::I16x8ExtMulLowI8x16S => {
                    self.vec_extmul_half(self.cb.ty_v16i8, self.cb.ty_v8i16, 8, false, true)?;
                }
                Operator::I16x8ExtMulHighI8x16S => {
                    self.vec_extmul_half(self.cb.ty_v16i8, self.cb.ty_v8i16, 8, true, true)?;
                }
                Operator::I16x8ExtMulLowI8x16U => {
                    self.vec_extmul_half(self.cb.ty_v16i8, self.cb.ty_v8i16, 8, false, false)?;
                }
                Operator::I16x8ExtMulHighI8x16U => {
                    self.vec_extmul_half(self.cb.ty_v16i8, self.cb.ty_v8i16, 8, true, false)?;
                }

                // ---- i32x4 ----------------------------------------------------------------
                Operator::I32x4Eq => self.vec_icmp(self.cb.ty_v4i32, LLVMIntEQ)?,
                Operator::I32x4Ne => self.vec_icmp(self.cb.ty_v4i32, LLVMIntNE)?,
                Operator::I32x4LtS => self.vec_icmp(self.cb.ty_v4i32, LLVMIntSLT)?,
                Operator::I32x4LtU => self.vec_icmp(self.cb.ty_v4i32, LLVMIntULT)?,
                Operator::I32x4GtS => self.vec_icmp(self.cb.ty_v4i32, LLVMIntSGT)?,
                Operator::I32x4GtU => self.vec_icmp(self.cb.ty_v4i32, LLVMIntUGT)?,
                Operator::I32x4LeS => self.vec_icmp(self.cb.ty_v4i32, LLVMIntSLE)?,
                Operator::I32x4LeU => self.vec_icmp(self.cb.ty_v4i32, LLVMIntULE)?,
                Operator::I32x4GeS => self.vec_icmp(self.cb.ty_v4i32, LLVMIntSGE)?,
                Operator::I32x4GeU => self.vec_icmp(self.cb.ty_v4i32, LLVMIntUGE)?,
                Operator::I32x4ExtAddPairwiseI16x8S => {
                    self.vec_extadd_pairwise(self.cb.ty_v8i16, self.cb.ty_v4i32, 8, true)?;
                }
                Operator::I32x4ExtAddPairwiseI16x8U => {
                    self.vec_extadd_pairwise(self.cb.ty_v8i16, self.cb.ty_v4i32, 8, false)?;
                }
                Operator::I32x4Abs => self.vec_abs_int(self.cb.ty_v4i32)?,
                Operator::I32x4Neg => {
                    let v = self.pop_vec(self.cb.ty_v4i32)?;
                    self.push_v128(LLVMBuildNeg(self.b(), v, EMPTY));
                }
                Operator::I32x4AllTrue => self.vec_all_true(self.cb.ty_v4i32, 4)?,
                Operator::I32x4Bitmask => self.vec_bitmask(self.cb.ty_v4i32, 4)?,
                Operator::I32x4ExtendLowI16x8S => {
                    self.vec_extend_half(self.cb.ty_v8i16, self.cb.ty_v4i32, 4, false, true)?;
                }
                Operator::I32x4ExtendHighI16x8S => {
                    self.vec_extend_half(self.cb.ty_v8i16, self.cb.ty_v4i32, 4, true, true)?;
                }
                Operator::I32x4ExtendLowI16x8U => {
                    self.vec_extend_half(self.cb.ty_v8i16, self.cb.ty_v4i32, 4, false, false)?;
                }
                Operator::I32x4ExtendHighI16x8U => {
                    self.vec_extend_half(self.cb.ty_v8i16, self.cb.ty_v4i32, 4, true, false)?;
                }
                Operator::I32x4Shl => {
                    self.vec_shift(self.cb.ty_v4i32, self.cb.ty_i32, 4, 31, LLVMBuildShl)?;
                }
                Operator::I32x4ShrS => {
                    self.vec_shift(self.cb.ty_v4i32, self.cb.ty_i32, 4, 31, LLVMBuildAShr)?;
                }
                Operator::I32x4ShrU => {
                    self.vec_shift(self.cb.ty_v4i32, self.cb.ty_i32, 4, 31, LLVMBuildLShr)?;
                }
                Operator::I32x4Add => self.vec_binop(self.cb.ty_v4i32, LLVMBuildAdd)?,
                Operator::I32x4Sub => self.vec_binop(self.cb.ty_v4i32, LLVMBuildSub)?,
                Operator::I32x4Mul => self.vec_binop(self.cb.ty_v4i32, LLVMBuildMul)?,
                Operator::I32x4MinS => self.vec_binary_intr(self.cb.ty_v4i32, "llvm.smin")?,
                Operator::I32x4MinU => self.vec_binary_intr(self.cb.ty_v4i32, "llvm.umin")?,
                Operator::I32x4MaxS => self.vec_binary_intr(self.cb.ty_v4i32, "llvm.smax")?,
                Operator::I32x4MaxU => self.vec_binary_intr(self.cb.ty_v4i32, "llvm.umax")?,
                Operator::I32x4DotI16x8S => {
                    let r = self.pop_vec(self.cb.ty_v8i16)?;
                    let l = self.pop_vec(self.cb.ty_v8i16)?;
                    let wty = LLVMVectorType(self.cb.ty_i32, 8);
                    let lw = LLVMBuildSExt(self.b(), l, wty, EMPTY);
                    let rw = LLVMBuildSExt(self.b(), r, wty, EMPTY);
                    let prod = LLVMBuildMul(self.b(), lw, rw, EMPTY);
                    let even = LLVMBuildShuffleVector(
                        self.b(),
                        prod,
                        LLVMGetUndef(wty),
                        self.make_shuffle_mask(&[0, 2, 4, 6]),
                        EMPTY,
                    );
                    let odd = LLVMBuildShuffleVector(
                        self.b(),
                        prod,
                        LLVMGetUndef(wty),
                        self.make_shuffle_mask(&[1, 3, 5, 7]),
                        EMPTY,
                    );
                    self.push_v128(LLVMBuildAdd(self.b(), even, odd, EMPTY));
                }
                Operator::I32x4ExtMulLowI16x8S => {
                    self.vec_extmul_half(self.cb.ty_v8i16, self.cb.ty_v4i32, 4, false, true)?;
                }
                Operator::I32x4ExtMulHighI16x8S => {
                    self.vec_extmul_half(self.cb.ty_v8i16, self.cb.ty_v4i32, 4, true, true)?;
                }
                Operator::I32x4ExtMulLowI16x8U => {
                    self.vec_extmul_half(self.cb.ty_v8i16, self.cb.ty_v4i32, 4, false, false)?;
                }
                Operator::I32x4ExtMulHighI16x8U => {
                    self.vec_extmul_half(self.cb.ty_v8i16, self.cb.ty_v4i32, 4, true, false)?;
                }
                Operator::I32x4TruncSatF32x4S => {
                    let v = self.pop_vec(self.cb.ty_v4f32)?;
                    let r = self.call_trunc_sat(true, self.cb.ty_v4i32, self.cb.ty_v4f32, v);
                    self.push_v128(r);
                }
                Operator::I32x4TruncSatF32x4U => {
                    let v = self.pop_vec(self.cb.ty_v4f32)?;
                    let r = self.call_trunc_sat(false, self.cb.ty_v4i32, self.cb.ty_v4f32, v);
                    self.push_v128(r);
                }
                Operator::I32x4TruncSatF64x2SZero => {
                    let v = self.pop_vec(self.cb.ty_v2f64)?;
                    let v2i32 = LLVMVectorType(self.cb.ty_i32, 2);
                    let lo = self.call_trunc_sat(true, v2i32, self.cb.ty_v2f64, v);
                    let zero = LLVMConstNull(v2i32);
                    let res = LLVMBuildShuffleVector(
                        self.b(),
                        lo,
                        zero,
                        self.make_shuffle_mask(&[0, 1, 2, 3]),
                        EMPTY,
                    );
                    self.push_v128(res);
                }
                Operator::I32x4TruncSatF64x2UZero => {
                    let v = self.pop_vec(self.cb.ty_v2f64)?;
                    let v2i32 = LLVMVectorType(self.cb.ty_i32, 2);
                    let lo = self.call_trunc_sat(false, v2i32, self.cb.ty_v2f64, v);
                    let zero = LLVMConstNull(v2i32);
                    let res = LLVMBuildShuffleVector(
                        self.b(),
                        lo,
                        zero,
                        self.make_shuffle_mask(&[0, 1, 2, 3]),
                        EMPTY,
                    );
                    self.push_v128(res);
                }

                // ---- i64x2 ----------------------------------------------------------------
                Operator::I64x2Eq => self.vec_icmp(self.cb.ty_v2i64, LLVMIntEQ)?,
                Operator::I64x2Ne => self.vec_icmp(self.cb.ty_v2i64, LLVMIntNE)?,
                Operator::I64x2LtS => self.vec_icmp(self.cb.ty_v2i64, LLVMIntSLT)?,
                Operator::I64x2GtS => self.vec_icmp(self.cb.ty_v2i64, LLVMIntSGT)?,
                Operator::I64x2LeS => self.vec_icmp(self.cb.ty_v2i64, LLVMIntSLE)?,
                Operator::I64x2GeS => self.vec_icmp(self.cb.ty_v2i64, LLVMIntSGE)?,
                Operator::I64x2Abs => self.vec_abs_int(self.cb.ty_v2i64)?,
                Operator::I64x2Neg => {
                    let v = self.pop_vec(self.cb.ty_v2i64)?;
                    self.push_v128(LLVMBuildNeg(self.b(), v, EMPTY));
                }
                Operator::I64x2AllTrue => self.vec_all_true(self.cb.ty_v2i64, 2)?,
                Operator::I64x2Bitmask => self.vec_bitmask(self.cb.ty_v2i64, 2)?,
                Operator::I64x2ExtendLowI32x4S => {
                    self.vec_extend_half(self.cb.ty_v4i32, self.cb.ty_v2i64, 2, false, true)?;
                }
                Operator::I64x2ExtendHighI32x4S => {
                    self.vec_extend_half(self.cb.ty_v4i32, self.cb.ty_v2i64, 2, true, true)?;
                }
                Operator::I64x2ExtendLowI32x4U => {
                    self.vec_extend_half(self.cb.ty_v4i32, self.cb.ty_v2i64, 2, false, false)?;
                }
                Operator::I64x2ExtendHighI32x4U => {
                    self.vec_extend_half(self.cb.ty_v4i32, self.cb.ty_v2i64, 2, true, false)?;
                }
                Operator::I64x2Shl => {
                    self.vec_shift(self.cb.ty_v2i64, self.cb.ty_i64, 2, 63, LLVMBuildShl)?;
                }
                Operator::I64x2ShrS => {
                    self.vec_shift(self.cb.ty_v2i64, self.cb.ty_i64, 2, 63, LLVMBuildAShr)?;
                }
                Operator::I64x2ShrU => {
                    self.vec_shift(self.cb.ty_v2i64, self.cb.ty_i64, 2, 63, LLVMBuildLShr)?;
                }
                Operator::I64x2Add => self.vec_binop(self.cb.ty_v2i64, LLVMBuildAdd)?,
                Operator::I64x2Sub => self.vec_binop(self.cb.ty_v2i64, LLVMBuildSub)?,
                Operator::I64x2Mul => self.vec_binop(self.cb.ty_v2i64, LLVMBuildMul)?,
                Operator::I64x2ExtMulLowI32x4S => {
                    self.vec_extmul_half(self.cb.ty_v4i32, self.cb.ty_v2i64, 2, false, true)?;
                }
                Operator::I64x2ExtMulHighI32x4S => {
                    self.vec_extmul_half(self.cb.ty_v4i32, self.cb.ty_v2i64, 2, true, true)?;
                }
                Operator::I64x2ExtMulLowI32x4U => {
                    self.vec_extmul_half(self.cb.ty_v4i32, self.cb.ty_v2i64, 2, false, false)?;
                }
                Operator::I64x2ExtMulHighI32x4U => {
                    self.vec_extmul_half(self.cb.ty_v4i32, self.cb.ty_v2i64, 2, true, false)?;
                }

                // ---- f32x4 ----------------------------------------------------------------
                Operator::F32x4Eq => {
                    self.vec_fcmp(self.cb.ty_v4f32, self.cb.ty_v4i32, LLVMRealOEQ)?;
                }
                Operator::F32x4Ne => {
                    self.vec_fcmp(self.cb.ty_v4f32, self.cb.ty_v4i32, LLVMRealUNE)?;
                }
                Operator::F32x4Lt => {
                    self.vec_fcmp(self.cb.ty_v4f32, self.cb.ty_v4i32, LLVMRealOLT)?;
                }
                Operator::F32x4Gt => {
                    self.vec_fcmp(self.cb.ty_v4f32, self.cb.ty_v4i32, LLVMRealOGT)?;
                }
                Operator::F32x4Le => {
                    self.vec_fcmp(self.cb.ty_v4f32, self.cb.ty_v4i32, LLVMRealOLE)?;
                }
                Operator::F32x4Ge => {
                    self.vec_fcmp(self.cb.ty_v4f32, self.cb.ty_v4i32, LLVMRealOGE)?;
                }
                Operator::F32x4Ceil => self.vec_unary_intr(self.cb.ty_v4f32, "llvm.ceil")?,
                Operator::F32x4Floor => self.vec_unary_intr(self.cb.ty_v4f32, "llvm.floor")?,
                Operator::F32x4Trunc => self.vec_unary_intr(self.cb.ty_v4f32, "llvm.trunc")?,
                Operator::F32x4Nearest => {
                    self.vec_unary_intr(self.cb.ty_v4f32, "llvm.roundeven")?;
                }
                Operator::F32x4Abs => self.vec_unary_intr(self.cb.ty_v4f32, "llvm.fabs")?,
                Operator::F32x4Neg => {
                    let v = self.pop_vec(self.cb.ty_v4f32)?;
                    self.push_v128(LLVMBuildFNeg(self.b(), v, EMPTY));
                }
                Operator::F32x4Sqrt => {
                    let v = self.pop_vec(self.cb.ty_v4f32)?;
                    let r = self.call_unary_intrinsic("llvm.sqrt", self.cb.ty_v4f32, v);
                    if self.cb.fast_math_f32 {
                        LLVMSetFastMathFlags(r, LLVMFastMathSqrtF32);
                    }
                    self.push_v128(r);
                }
                Operator::F32x4Add => self.vec_f32_binop(LLVMBuildFAdd, true)?,
                Operator::F32x4Sub => self.vec_f32_binop(LLVMBuildFSub, true)?,
                Operator::F32x4Mul => self.vec_f32_binop(LLVMBuildFMul, true)?,
                Operator::F32x4Div => self.vec_f32_binop(LLVMBuildFDiv, false)?,
                Operator::F32x4Min => {
                    let r = self.pop_vec(self.cb.ty_v4f32)?;
                    let l = self.pop_vec(self.cb.ty_v4f32)?;
                    let v = self.call_binary_intrinsic("llvm.minimum", self.cb.ty_v4f32, l, r);
                    if self.cb.fast_math_f32 {
                        LLVMSetFastMathFlags(v, LLVMFastMathMinMaxF32);
                    }
                    self.push_v128(v);
                }
                Operator::F32x4Max => {
                    let r = self.pop_vec(self.cb.ty_v4f32)?;
                    let l = self.pop_vec(self.cb.ty_v4f32)?;
                    let v = self.call_binary_intrinsic("llvm.maximum", self.cb.ty_v4f32, l, r);
                    if self.cb.fast_math_f32 {
                        LLVMSetFastMathFlags(v, LLVMFastMathMinMaxF32);
                    }
                    self.push_v128(v);
                }
                Operator::F32x4PMin => {
                    let b = self.pop_vec(self.cb.ty_v4f32)?;
                    let a = self.pop_vec(self.cb.ty_v4f32)?;
                    let cmp = LLVMBuildFCmp(self.b(), LLVMRealOLT, b, a, EMPTY);
                    self.apply_f32_fmf(cmp);
                    self.push_v128(LLVMBuildSelect(self.b(), cmp, b, a, EMPTY));
                }
                Operator::F32x4PMax => {
                    let b = self.pop_vec(self.cb.ty_v4f32)?;
                    let a = self.pop_vec(self.cb.ty_v4f32)?;
                    let cmp = LLVMBuildFCmp(self.b(), LLVMRealOLT, a, b, EMPTY);
                    self.apply_f32_fmf(cmp);
                    self.push_v128(LLVMBuildSelect(self.b(), cmp, b, a, EMPTY));
                }
                Operator::F32x4ConvertI32x4S => {
                    let v = self.pop_vec(self.cb.ty_v4i32)?;
                    self.push_v128(LLVMBuildSIToFP(self.b(), v, self.cb.ty_v4f32, EMPTY));
                }
                Operator::F32x4ConvertI32x4U => {
                    let v = self.pop_vec(self.cb.ty_v4i32)?;
                    self.push_v128(LLVMBuildUIToFP(self.b(), v, self.cb.ty_v4f32, EMPTY));
                }
                Operator::F32x4DemoteF64x2Zero => {
                    let v = self.pop_vec(self.cb.ty_v2f64)?;
                    let v2f32 = LLVMVectorType(self.cb.ty_f32, 2);
                    let lo = LLVMBuildFPTrunc(self.b(), v, v2f32, EMPTY);
                    let zero = LLVMConstNull(v2f32);
                    let res = LLVMBuildShuffleVector(
                        self.b(),
                        lo,
                        zero,
                        self.make_shuffle_mask(&[0, 1, 2, 3]),
                        EMPTY,
                    );
                    self.push_v128(res);
                }

                // ---- f64x2 ----------------------------------------------------------------
                Operator::F64x2Eq => {
                    self.vec_fcmp(self.cb.ty_v2f64, self.cb.ty_v2i64, LLVMRealOEQ)?;
                }
                Operator::F64x2Ne => {
                    self.vec_fcmp(self.cb.ty_v2f64, self.cb.ty_v2i64, LLVMRealUNE)?;
                }
                Operator::F64x2Lt => {
                    self.vec_fcmp(self.cb.ty_v2f64, self.cb.ty_v2i64, LLVMRealOLT)?;
                }
                Operator::F64x2Gt => {
                    self.vec_fcmp(self.cb.ty_v2f64, self.cb.ty_v2i64, LLVMRealOGT)?;
                }
                Operator::F64x2Le => {
                    self.vec_fcmp(self.cb.ty_v2f64, self.cb.ty_v2i64, LLVMRealOLE)?;
                }
                Operator::F64x2Ge => {
                    self.vec_fcmp(self.cb.ty_v2f64, self.cb.ty_v2i64, LLVMRealOGE)?;
                }
                Operator::F64x2Ceil => self.vec_unary_intr(self.cb.ty_v2f64, "llvm.ceil")?,
                Operator::F64x2Floor => self.vec_unary_intr(self.cb.ty_v2f64, "llvm.floor")?,
                Operator::F64x2Trunc => self.vec_unary_intr(self.cb.ty_v2f64, "llvm.trunc")?,
                Operator::F64x2Nearest => {
                    self.vec_unary_intr(self.cb.ty_v2f64, "llvm.roundeven")?;
                }
                Operator::F64x2Abs => self.vec_unary_intr(self.cb.ty_v2f64, "llvm.fabs")?,
                Operator::F64x2Neg => {
                    let v = self.pop_vec(self.cb.ty_v2f64)?;
                    self.push_v128(LLVMBuildFNeg(self.b(), v, EMPTY));
                }
                Operator::F64x2Sqrt => self.vec_unary_intr(self.cb.ty_v2f64, "llvm.sqrt")?,
                Operator::F64x2Add => self.vec_binop(self.cb.ty_v2f64, LLVMBuildFAdd)?,
                Operator::F64x2Sub => self.vec_binop(self.cb.ty_v2f64, LLVMBuildFSub)?,
                Operator::F64x2Mul => self.vec_binop(self.cb.ty_v2f64, LLVMBuildFMul)?,
                Operator::F64x2Div => self.vec_binop(self.cb.ty_v2f64, LLVMBuildFDiv)?,
                Operator::F64x2Min => self.vec_binary_intr(self.cb.ty_v2f64, "llvm.minimum")?,
                Operator::F64x2Max => self.vec_binary_intr(self.cb.ty_v2f64, "llvm.maximum")?,
                Operator::F64x2PMin => {
                    let b = self.pop_vec(self.cb.ty_v2f64)?;
                    let a = self.pop_vec(self.cb.ty_v2f64)?;
                    let cmp = LLVMBuildFCmp(self.b(), LLVMRealOLT, b, a, EMPTY);
                    self.push_v128(LLVMBuildSelect(self.b(), cmp, b, a, EMPTY));
                }
                Operator::F64x2PMax => {
                    let b = self.pop_vec(self.cb.ty_v2f64)?;
                    let a = self.pop_vec(self.cb.ty_v2f64)?;
                    let cmp = LLVMBuildFCmp(self.b(), LLVMRealOLT, a, b, EMPTY);
                    self.push_v128(LLVMBuildSelect(self.b(), cmp, b, a, EMPTY));
                }
                Operator::F64x2ConvertLowI32x4S => {
                    let v = self.pop_vec(self.cb.ty_v4i32)?;
                    let lo = LLVMBuildShuffleVector(
                        self.b(),
                        v,
                        LLVMGetUndef(self.cb.ty_v4i32),
                        self.make_shuffle_mask(&[0, 1]),
                        EMPTY,
                    );
                    self.push_v128(LLVMBuildSIToFP(self.b(), lo, self.cb.ty_v2f64, EMPTY));
                }
                Operator::F64x2ConvertLowI32x4U => {
                    let v = self.pop_vec(self.cb.ty_v4i32)?;
                    let lo = LLVMBuildShuffleVector(
                        self.b(),
                        v,
                        LLVMGetUndef(self.cb.ty_v4i32),
                        self.make_shuffle_mask(&[0, 1]),
                        EMPTY,
                    );
                    self.push_v128(LLVMBuildUIToFP(self.b(), lo, self.cb.ty_v2f64, EMPTY));
                }
                Operator::F64x2PromoteLowF32x4 => {
                    let v = self.pop_vec(self.cb.ty_v4f32)?;
                    let lo = LLVMBuildShuffleVector(
                        self.b(),
                        v,
                        LLVMGetUndef(self.cb.ty_v4f32),
                        self.make_shuffle_mask(&[0, 1]),
                        EMPTY,
                    );
                    self.push_v128(LLVMBuildFPExt(self.b(), lo, self.cb.ty_v2f64, EMPTY));
                }

                other => bail!("unsupported wasm opcode: {other:?}"),
            }
        }
        Ok(())
    }
}
