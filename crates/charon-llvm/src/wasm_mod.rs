//! Parsed WebAssembly module metadata and function body slices.

use std::collections::HashMap;
use std::ops::Range;

use anyhow::{Context as _, Result, bail};
use wasmparser::{
    CompositeInnerType, ElementItems, ElementKind, ExternalKind, Operator, Parser, Payload,
    TypeRef, ValType,
};

/// Simplified value type supported by our AOT backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WValType {
    I32,
    I64,
    F32,
    F64,
    V128,
    /// `exnref` / `funcref` / `externref` — represented as a 64-bit opaque pointer (`ptr`).
    Ref,
}

impl WValType {
    pub fn from_parser(vt: ValType) -> Result<Self> {
        Ok(match vt {
            ValType::I32 => Self::I32,
            ValType::I64 => Self::I64,
            ValType::F32 => Self::F32,
            ValType::F64 => Self::F64,
            ValType::V128 => Self::V128,
            ValType::Ref(_) => Self::Ref,
        })
    }
}

/// Canonical function signature.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FuncSig {
    pub params: Vec<WValType>,
    pub results: Vec<WValType>,
}

/// Imported function metadata.
#[derive(Debug, Clone)]
pub struct FuncImport {
    pub module: String,
    pub name: String,
    pub type_idx: u32,
    pub canon_type_id: u32,
}

/// Global definition with constant initial value (stored as raw 64-bit bits).
#[derive(Debug, Clone)]
pub struct GlobalDef {
    pub val_type: WValType,
    pub mutable: bool,
    pub init_bits: u64,
}

/// Exception tag definition.
#[derive(Debug, Clone)]
pub struct TagDef {
    pub type_idx: u32,
    pub param_types: Vec<WValType>,
}

/// Passive or active data segment.
#[derive(Debug, Clone)]
pub struct DataSeg {
    pub active_offset: Option<u32>,
    pub data_range: Range<usize>,
}

/// Static complexity features for a defined Wasm function, used to select `-O3` hot functions.
#[derive(Debug, Clone, Default)]
pub struct FuncStats {
    pub op_count: u32,
    /// FNV-1a of opcodes alone. A match affects optimization priority only.
    pub opcode_hash: u64,
    pub simd_ops: u32,
    pub fp_ops: u32,
    pub loop_count: u32,
    pub max_br_table: u32,
    pub has_eh: bool,
    /// Direct calls to this function from loops elsewhere in the module.
    pub loop_call_sites: u32,
}

/// Parsed Wasm module ready for streaming chunked compilation.
#[derive(Debug)]
pub struct ParsedModule {
    /// Original Wasm binary bytes (referenced by `body_ranges` and `data_segs`).
    pub wasm_bytes: Vec<u8>,
    /// All module types by `type_idx`.
    pub types: Vec<FuncSig>,
    /// Canonical deduplicated type ID per `type_idx` (for Wasm `call_indirect` structural matching).
    pub canon_type_ids: Vec<u32>,
    /// Function imports (indices `0..func_imports.len()`).
    pub func_imports: Vec<FuncImport>,
    /// Type index for every function (`func_imports.len() + defined_funcs.len()`).
    pub func_types: Vec<u32>,
    /// Byte ranges in `wasm_bytes` for each defined function body (`FunctionBody`).
    pub body_ranges: Vec<Range<usize>>,
    /// Memory initial/max pages and whether it is imported/shared.
    pub mem_initial_pages: u32,
    pub mem_max_pages: Option<u32>,
    pub mem_shared: bool,
    /// Indirect function table size and initial entries (`Option<func_idx>`).
    pub table_len: u32,
    pub table_entries: Vec<Option<u32>>,
    /// Globals.
    pub globals: Vec<GlobalDef>,
    /// Exception tags.
    pub tags: Vec<TagDef>,
    /// Exported functions: `(name, func_idx)`.
    pub exported_funcs: Vec<(String, u32)>,
    /// Start function index, if present.
    pub start_func: Option<u32>,
    /// Data segments (active and passive).
    pub data_segs: Vec<DataSeg>,
}

impl ParsedModule {
    /// Parse a WebAssembly binary without decoding function bodies yet (fast ~50 ms on 99 MB).
    pub fn parse(wasm_bytes: Vec<u8>) -> Result<Self> {
        let mut types: Vec<FuncSig> = Vec::new();
        let mut canon_map: HashMap<FuncSig, u32> = HashMap::new();
        let mut canon_type_ids: Vec<u32> = Vec::new();
        let mut func_imports: Vec<FuncImport> = Vec::new();
        let mut func_types: Vec<u32> = Vec::new();
        let mut body_ranges: Vec<Range<usize>> = Vec::new();
        let mut mem_initial_pages = 0u32;
        let mut mem_max_pages = None;
        let mut mem_shared = false;
        let mut table_len = 0u32;
        let mut table_entries: Vec<Option<u32>> = Vec::new();
        let mut globals: Vec<GlobalDef> = Vec::new();
        let mut tags: Vec<TagDef> = Vec::new();
        let mut exported_funcs: Vec<(String, u32)> = Vec::new();
        let mut start_func: Option<u32> = None;
        let mut data_segs: Vec<DataSeg> = Vec::new();

        for payload in Parser::new(0).parse_all(&wasm_bytes) {
            match payload.context("parse wasm payload")? {
                Payload::TypeSection(reader) => {
                    for rec_group in reader {
                        for sub_ty in rec_group.context("read rec group")?.into_types() {
                            let sig = match sub_ty.composite_type.inner {
                                CompositeInnerType::Func(ft) => {
                                    let params = ft
                                        .params()
                                        .iter()
                                        .copied()
                                        .map(WValType::from_parser)
                                        .collect::<Result<Vec<_>>>()?;
                                    let results = ft
                                        .results()
                                        .iter()
                                        .copied()
                                        .map(WValType::from_parser)
                                        .collect::<Result<Vec<_>>>()?;
                                    FuncSig { params, results }
                                }
                                _ => bail!("unsupported non-func composite type"),
                            };
                            let next_id = canon_map.len() as u32;
                            let canon_id = *canon_map.entry(sig.clone()).or_insert(next_id);
                            types.push(sig);
                            canon_type_ids.push(canon_id);
                        }
                    }
                }
                Payload::ImportSection(reader) => {
                    for imp in reader.into_imports() {
                        let imp = imp.context("read import")?;
                        match imp.ty {
                            TypeRef::Func(type_idx) => {
                                let canon_type_id = canon_type_ids[type_idx as usize];
                                func_imports.push(FuncImport {
                                    module: imp.module.to_owned(),
                                    name: imp.name.to_owned(),
                                    type_idx,
                                    canon_type_id,
                                });
                                func_types.push(type_idx);
                            }
                            TypeRef::Memory(m) => {
                                mem_initial_pages = m.initial as u32;
                                mem_max_pages = m.maximum.map(|v| v as u32);
                                mem_shared = m.shared;
                            }
                            TypeRef::Table(t) => {
                                table_len = t.initial as u32;
                                table_entries = vec![None; table_len as usize];
                            }
                            other => bail!("unsupported import kind: {other:?}"),
                        }
                    }
                }
                Payload::FunctionSection(reader) => {
                    for type_idx in reader {
                        func_types.push(type_idx.context("read func type")?);
                    }
                }
                Payload::TableSection(reader) => {
                    for tbl in reader {
                        let tbl = tbl.context("read table")?;
                        if table_len == 0 {
                            table_len = tbl.ty.initial as u32;
                            table_entries = vec![None; table_len as usize];
                        }
                    }
                }
                Payload::MemorySection(reader) => {
                    for m in reader {
                        let m = m.context("read memory")?;
                        mem_initial_pages = m.initial as u32;
                        mem_max_pages = m.maximum.map(|v| v as u32);
                        mem_shared = m.shared;
                    }
                }
                Payload::TagSection(reader) => {
                    for tag in reader {
                        let tag = tag.context("read tag")?;
                        let param_types = types[tag.func_type_idx as usize].params.clone();
                        tags.push(TagDef {
                            type_idx: tag.func_type_idx,
                            param_types,
                        });
                    }
                }
                Payload::GlobalSection(reader) => {
                    for g in reader {
                        let g = g.context("read global")?;
                        let val_type = WValType::from_parser(g.ty.content_type)?;
                        let init_bits = eval_const_expr(&g.init_expr)?;
                        globals.push(GlobalDef {
                            val_type,
                            mutable: g.ty.mutable,
                            init_bits,
                        });
                    }
                }
                Payload::ExportSection(reader) => {
                    for exp in reader {
                        let exp = exp.context("read export")?;
                        if exp.kind == ExternalKind::Func {
                            exported_funcs.push((exp.name.to_owned(), exp.index));
                        }
                    }
                }
                Payload::StartSection { func, .. } => {
                    start_func = Some(func);
                }
                Payload::ElementSection(reader) => {
                    for elem in reader {
                        let elem = elem.context("read elem")?;
                        if let ElementKind::Active {
                            table_index,
                            offset_expr,
                        } = elem.kind
                        {
                            if table_index.unwrap_or(0) != 0 {
                                bail!("only table 0 is supported");
                            }
                            let base = eval_const_expr(&offset_expr)? as usize;
                            match elem.items {
                                ElementItems::Functions(fr) => {
                                    for (i, fidx) in fr.into_iter().enumerate() {
                                        let fidx = fidx.context("read elem func")?;
                                        let slot = base + i;
                                        if slot < table_entries.len() {
                                            table_entries[slot] = Some(fidx);
                                        }
                                    }
                                }
                                ElementItems::Expressions(_, er) => {
                                    for (i, expr) in er.into_iter().enumerate() {
                                        let expr = expr.context("read elem expr")?;
                                        let mut ops = expr.get_operators_reader();
                                        let fidx = match ops.read().context("elem expr op")? {
                                            Operator::RefFunc { function_index } => {
                                                Some(function_index)
                                            }
                                            Operator::RefNull { .. } => None,
                                            other => {
                                                bail!("unsupported elem init op: {other:?}")
                                            }
                                        };
                                        let slot = base + i;
                                        if slot < table_entries.len() {
                                            table_entries[slot] = fidx;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Payload::DataSection(reader) => {
                    for seg in reader {
                        let seg = seg.context("read data seg")?;
                        let active_offset = match seg.kind {
                            wasmparser::DataKind::Active {
                                memory_index,
                                offset_expr,
                            } => {
                                if memory_index != 0 {
                                    bail!("only memory 0 is supported");
                                }
                                Some(eval_const_expr(&offset_expr)? as u32)
                            }
                            wasmparser::DataKind::Passive => None,
                        };
                        let base_ptr = wasm_bytes.as_ptr() as usize;
                        let start = if seg.data.is_empty() {
                            0
                        } else {
                            seg.data.as_ptr() as usize - base_ptr
                        };
                        data_segs.push(DataSeg {
                            active_offset,
                            data_range: start..start + seg.data.len(),
                        });
                    }
                }
                Payload::CodeSectionEntry(body) => {
                    let r = body.range();
                    body_ranges.push(r.start as usize..r.end as usize);
                }
                _ => {}
            }
        }

        Ok(Self {
            wasm_bytes,
            types,
            canon_type_ids,
            func_imports,
            func_types,
            body_ranges,
            mem_initial_pages,
            mem_max_pages,
            mem_shared,
            table_len,
            table_entries,
            globals,
            tags,
            exported_funcs,
            start_func,
            data_segs,
        })
    }

    #[must_use]
    pub fn num_imports(&self) -> usize {
        self.func_imports.len()
    }

    #[must_use]
    pub fn num_defined(&self) -> usize {
        self.body_ranges.len()
    }

    #[must_use]
    pub fn func_sig(&self, func_idx: u32) -> &FuncSig {
        let tid = self.func_types[func_idx as usize] as usize;
        &self.types[tid]
    }

    #[must_use]
    pub fn func_canon_type(&self, func_idx: u32) -> u32 {
        let tid = self.func_types[func_idx as usize] as usize;
        self.canon_type_ids[tid]
    }

    /// Parse a single defined function body (`def_idx` in `0..num_defined()`).
    pub fn body(&self, def_idx: usize) -> Result<wasmparser::FunctionBody<'_>> {
        let range = self.body_ranges[def_idx].clone();
        let reader =
            wasmparser::BinaryReader::new(&self.wasm_bytes[range.clone()], range.start as u64);
        Ok(wasmparser::FunctionBody::new(reader))
    }

    /// Count calls inside loops in the same pass that measures each body. Only direct
    /// calls have a known target, and imported functions have no body to optimize.
    pub fn scan_module_stats(&self) -> Result<Vec<FuncStats>> {
        use rayon::prelude::*;
        use std::sync::atomic::{AtomicU32, Ordering};
        let sites: Vec<_> = (0..self.num_defined()).map(|_| AtomicU32::new(0)).collect();
        let mut stats = (0..self.num_defined())
            .into_par_iter()
            .map(|i| {
                self.scan_body(i, |callee| {
                    if let Some(site) = sites.get(callee) {
                        site.fetch_add(1, Ordering::Relaxed);
                    }
                })
            })
            .collect::<Result<Vec<_>>>()?;
        for (stat, count) in stats.iter_mut().zip(sites) {
            stat.loop_call_sites = count.into_inner();
        }
        Ok(stats)
    }

    /// Scan one body without module-wide caller information.
    pub fn scan_func_stats(&self, def_idx: usize) -> Result<FuncStats> {
        self.scan_body(def_idx, |_| {})
    }

    fn scan_body(&self, def_idx: usize, mut loop_call: impl FnMut(usize)) -> Result<FuncStats> {
        let body = self.body(def_idx)?;
        let mut reader = body.get_operators_reader()?;
        let mut depth = 0;
        let mut outer_loop = None;
        let mut stats = FuncStats {
            opcode_hash: 0xcbf29ce484222325,
            ..FuncStats::default()
        };
        while !reader.eof() {
            let start = reader.original_position() as usize;
            let op = reader.read()?;
            // Ignore immediates (addresses, function indices, constants, etc.).
            // Prefixed instructions also need the unsigned LEB subopcode.
            let bytes = &self.wasm_bytes[start..reader.original_position() as usize];
            let mut add_byte = |b: u8| {
                stats.opcode_hash = (stats.opcode_hash ^ u64::from(b)).wrapping_mul(0x100000001b3);
            };
            add_byte(bytes[0]);
            if bytes[0] >= 0xfb {
                for &b in &bytes[1..] {
                    add_byte(b);
                    if b < 0x80 {
                        break;
                    }
                }
            }
            stats.op_count += 1;
            match op {
                Operator::Loop { .. } => {
                    stats.loop_count += 1;
                    outer_loop.get_or_insert(depth);
                    depth += 1;
                }
                Operator::Block { .. } | Operator::If { .. } => depth += 1,
                Operator::TryTable { .. } => {
                    depth += 1;
                    stats.has_eh = true;
                }
                Operator::End if depth > 0 => {
                    depth -= 1;
                    if outer_loop == Some(depth) {
                        outer_loop = None;
                    }
                }
                Operator::Call { function_index } if outer_loop.is_some() => {
                    if let Some(callee) = (function_index as usize).checked_sub(self.num_imports())
                    {
                        loop_call(callee);
                    }
                }
                Operator::BrTable { targets } => {
                    stats.max_br_table = stats.max_br_table.max(targets.len());
                }
                Operator::Throw { .. } | Operator::ThrowRef => {
                    stats.has_eh = true;
                }
                Operator::F32Add
                | Operator::F32Sub
                | Operator::F32Mul
                | Operator::F32Div
                | Operator::F32Sqrt
                | Operator::F64Add
                | Operator::F64Sub
                | Operator::F64Mul
                | Operator::F64Div
                | Operator::F64Sqrt => {
                    stats.fp_ops += 1;
                }
                _ => {
                    // Fast range check for SIMD128 prefix ops via Debug-free discrimination:
                    if is_simd_op(&op) {
                        stats.simd_ops += 1;
                    }
                }
            }
        }
        Ok(stats)
    }
}

fn is_simd_op(op: &Operator<'_>) -> bool {
    matches!(
        op,
        Operator::V128Load { .. }
            | Operator::V128Store { .. }
            | Operator::V128Const { .. }
            | Operator::I8x16Shuffle { .. }
            | Operator::F32x4Add
            | Operator::F32x4Sub
            | Operator::F32x4Mul
            | Operator::F32x4Div
            | Operator::F32x4Sqrt
            | Operator::F32x4Min
            | Operator::F32x4Max
            | Operator::F32x4PMin
            | Operator::F32x4PMax
            | Operator::F32x4Splat
            | Operator::F32x4ExtractLane { .. }
            | Operator::F32x4ReplaceLane { .. }
            | Operator::F64x2Add
            | Operator::F64x2Sub
            | Operator::F64x2Mul
            | Operator::F64x2Div
            | Operator::I32x4Add
            | Operator::I32x4Sub
            | Operator::I32x4Mul
            | Operator::I16x8Add
            | Operator::I16x8Mul
            | Operator::I8x16Add
            | Operator::V128And
            | Operator::V128Or
            | Operator::V128Xor
            | Operator::V128Bitselect
    )
}

fn eval_const_expr(expr: &wasmparser::ConstExpr<'_>) -> Result<u64> {
    let mut r = expr.get_operators_reader();
    let v = match r.read().context("const expr op")? {
        Operator::I32Const { value } => u64::from(value as u32),
        Operator::I64Const { value } => value as u64,
        Operator::F32Const { value } => u64::from(value.bits()),
        Operator::F64Const { value } => value.bits(),
        Operator::RefNull { .. } => 0,
        other => bail!("unsupported const expr op: {other:?}"),
    };
    Ok(v)
}
