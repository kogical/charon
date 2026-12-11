//! Direct WebAssembly → LLVM-23 AOT compiler and native runtime for charon.
//!
//! Translates WebAssembly bytecode directly into LLVM IR in bounded-RAM streaming chunks
//! (FastISel `-O0` for cold functions, `-O3 -mcpu=native` in `.text.hot` for hot functions),
//! with zero-cost Itanium DWARF exception handling for modern Wasm `try_table`/`throw_ref`,
//! guard-paged 8 GiB linear memory, and native Linux `futex` atomics.

#![allow(unsafe_code)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_lossless,
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::similar_names,
    clippy::missing_panics_doc,
    clippy::missing_errors_doc,
    clippy::unreadable_literal,
    clippy::doc_markdown,
    clippy::struct_excessive_bools,
    unreachable_pub,
    missing_debug_implementations,
    // Opcode lowering tables deliberately list each Wasm operator on its own arm.
    clippy::match_same_arms,
    // `#[repr(C)]` ABI structs keep explicit `_pad`/`_reserved` fields.
    clippy::pub_underscore_fields,
    clippy::used_underscore_items,
    // `extern "C"` entry points are called only by generated code; contracts are in their docs.
    clippy::missing_safety_doc,
    // Wasm atomics trap on misaligned addresses before reaching these casts.
    clippy::cast_ptr_alignment,
    clippy::fn_params_excessive_bools,
    clippy::unnecessary_wraps,
    clippy::items_after_statements,
    clippy::missing_fields_in_debug,
    clippy::needless_continue
)]

pub mod compiler;
pub mod eh;
mod hugetext;
mod llvm_sys;
pub mod profile;
pub mod runtime;
mod simd;
mod translate;
pub mod wasm_mod;

pub use compiler::{
    CompileConfig, CompileReport, cache_key, check_available, compile_module_to_so,
};
pub use eh::{catch_wasm, catch_wasm_any, raise_host_any, raise_host_error};
pub use profile::{load_hot_profile, maybe_start_profiler};
pub use runtime::{LinearMemory, LoadedModule};
pub use wasm_mod::{FuncImport, FuncSig, ParsedModule, WValType};
