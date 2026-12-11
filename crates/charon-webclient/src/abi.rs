//! ABI fingerprint of a web client build, and diffs between two of them.
//!
//! The host depends on more than import names: import and export signatures, the layout of the
//! module's globals and the `EM_ASM` blocks in `WebClient.js` all have to match what it was
//! written against. A [`Fingerprint`] captures those as plain text (signatures, and hashes for the
//! `EM_ASM` sources), so it can be committed and compared without keeping the binary.
//!
//! Only the sections before the code section are read, so fingerprinting the 104 MB module takes
//! a few milliseconds and never compiles anything. See `docs/webclient/version-drift.md`.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::io::Read;

use serde::{Deserialize, Serialize};
use wasmparser::{
    Chunk, CompositeInnerType, ExternalKind, FuncType, GlobalType, MemoryType, Parser, Payload,
    TableType, TypeRef,
};

/// Errors from fingerprinting.
#[derive(Debug, thiserror::Error)]
pub enum AbiError {
    #[error("reading wasm: {0}")]
    Io(#[from] std::io::Error),
    #[error("parsing wasm: {0}")]
    Wasm(#[from] wasmparser::BinaryReaderError),
    #[error("wasm references missing {0} {1}")]
    MissingIndex(&'static str, u32),
    #[error("type {0} is not a function type")]
    NotAFunction(u32),
    #[error("parsing fingerprint JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// What the host relies on in one web client build.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    /// `clientVersionUpload`, e.g. `version-aef21dbbee1e453e`.
    pub version: String,
    /// Human version, e.g. `0.749.0.7491426`, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_version: Option<String>,
    /// `module.name` → type, e.g. `env.js_fetch_file` → `fn(i32, i32) -> i32`.
    pub imports: BTreeMap<String, String>,
    /// Export name → type.
    pub exports: BTreeMap<String, String>,
    /// Types of the globals the module defines, by index (`mut i32`).
    pub globals: Vec<String>,
    /// Sorted FNV-1a 64 hashes of every `EM_ASM` block source in `WebClient.js`.
    pub em_asm: Vec<String>,
}

/// Imports, exports and globals read from a module.
#[derive(Debug, Default)]
pub struct WasmAbi {
    pub imports: BTreeMap<String, String>,
    pub exports: BTreeMap<String, String>,
    pub globals: Vec<String>,
}

impl Fingerprint {
    /// Build a fingerprint from the module's ABI and the `EM_ASM` sources of the matching
    /// `WebClient.js` (the values of [`crate::parse_asm_consts`]).
    #[must_use]
    pub fn new<'a>(
        version: impl Into<String>,
        wasm: WasmAbi,
        em_asm_sources: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let mut em_asm: Vec<String> = em_asm_sources.into_iter().map(em_asm_hash).collect();
        em_asm.sort();
        Self {
            version: version.into(),
            client_version: None,
            imports: wasm.imports,
            exports: wasm.exports,
            globals: wasm.globals,
            em_asm,
        }
    }

    /// Parse a fingerprint written by [`Self::to_json`].
    pub fn from_json(s: &str) -> Result<Self, AbiError> {
        Ok(serde_json::from_str(s)?)
    }

    /// Pretty JSON with a trailing newline.
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).unwrap_or_default();
        s.push('\n');
        s
    }
}

/// Stable hash of one `EM_ASM` block source, as stored in [`Fingerprint::em_asm`].
#[must_use]
pub fn em_asm_hash(src: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in src.trim().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Read the imports, exports and globals of a wasm module from `reader`.
///
/// Stops at the code section, so for a file only its first few megabytes are read.
#[allow(clippy::too_many_lines)] // one arm per section
pub fn read_wasm_abi(mut reader: impl Read) -> Result<WasmAbi, AbiError> {
    let mut types: Vec<Option<FuncType>> = Vec::new();
    let mut funcs: Vec<u32> = Vec::new(); // type index per function (imports first)
    let mut tables: Vec<String> = Vec::new();
    let mut memories: Vec<String> = Vec::new();
    let mut globals: Vec<String> = Vec::new();
    let mut tags: Vec<u32> = Vec::new();
    let mut defined_globals = Vec::new();
    let mut abi = WasmAbi::default();

    let mut buf = Vec::new();
    let mut parser = Parser::new(0);
    let mut eof = false;
    loop {
        let (payload, consumed) = match parser.parse(&buf, eof)? {
            Chunk::NeedMoreData(hint) => {
                let len = buf.len();
                let want = hint.max(64 << 10);
                buf.resize(len + want, 0);
                let n = reader.read(&mut buf[len..])?;
                buf.truncate(len + n);
                eof = n == 0;
                continue;
            }
            Chunk::Parsed { consumed, payload } => (payload, consumed),
        };
        match payload {
            Payload::TypeSection(r) => {
                for group in r {
                    for sub in group?.into_types() {
                        types.push(match sub.composite_type.inner {
                            CompositeInnerType::Func(f) => Some(f),
                            _ => None,
                        });
                    }
                }
            }
            Payload::ImportSection(r) => {
                for imp in r.into_imports() {
                    let imp = imp?;
                    let ty = match imp.ty {
                        TypeRef::Func(t) | TypeRef::FuncExact(t) => {
                            funcs.push(t);
                            func_sig(&types, t)?
                        }
                        TypeRef::Table(t) => {
                            tables.push(table_str(&t));
                            tables[tables.len() - 1].clone()
                        }
                        TypeRef::Memory(m) => {
                            memories.push(memory_str(&m));
                            memories[memories.len() - 1].clone()
                        }
                        TypeRef::Global(g) => {
                            globals.push(global_str(&g));
                            globals[globals.len() - 1].clone()
                        }
                        TypeRef::Tag(t) => {
                            tags.push(t.func_type_idx);
                            format!("tag {}", func_sig(&types, t.func_type_idx)?)
                        }
                    };
                    abi.imports
                        .insert(format!("{}.{}", imp.module, imp.name), ty);
                }
            }
            Payload::FunctionSection(r) => {
                for t in r {
                    funcs.push(t?);
                }
            }
            Payload::TableSection(r) => {
                for t in r {
                    tables.push(table_str(&t?.ty));
                }
            }
            Payload::MemorySection(r) => {
                for m in r {
                    memories.push(memory_str(&m?));
                }
            }
            Payload::TagSection(r) => {
                for t in r {
                    tags.push(t?.func_type_idx);
                }
            }
            Payload::GlobalSection(r) => {
                for g in r {
                    let s = global_str(&g?.ty);
                    globals.push(s.clone());
                    defined_globals.push(s);
                }
            }
            Payload::ExportSection(r) => {
                for e in r {
                    let e = e?;
                    let get = |v: &[String], what| {
                        v.get(e.index as usize)
                            .cloned()
                            .ok_or(AbiError::MissingIndex(what, e.index))
                    };
                    let ty = match e.kind {
                        ExternalKind::Func | ExternalKind::FuncExact => {
                            let t = *funcs
                                .get(e.index as usize)
                                .ok_or(AbiError::MissingIndex("function", e.index))?;
                            func_sig(&types, t)?
                        }
                        ExternalKind::Table => get(&tables, "table")?,
                        ExternalKind::Memory => get(&memories, "memory")?,
                        ExternalKind::Global => get(&globals, "global")?,
                        ExternalKind::Tag => {
                            let t = *tags
                                .get(e.index as usize)
                                .ok_or(AbiError::MissingIndex("tag", e.index))?;
                            format!("tag {}", func_sig(&types, t)?)
                        }
                    };
                    abi.exports.insert(e.name.to_owned(), ty);
                }
            }
            // Everything the host depends on comes before the code section.
            Payload::CodeSectionStart { .. } | Payload::End(_) => break,
            _ => {}
        }
        buf.drain(..consumed);
    }
    abi.globals = defined_globals;
    Ok(abi)
}

fn func_sig(types: &[Option<FuncType>], idx: u32) -> Result<String, AbiError> {
    let f = types
        .get(idx as usize)
        .ok_or(AbiError::MissingIndex("type", idx))?
        .as_ref()
        .ok_or(AbiError::NotAFunction(idx))?;
    let list = |v: &[wasmparser::ValType]| {
        v.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let results = match f.results() {
        [] => "()".to_owned(),
        [one] => one.to_string(),
        many => format!("({})", list(many)),
    };
    Ok(format!("fn({}) -> {results}", list(f.params())))
}

fn limits(min: u64, max: Option<u64>) -> String {
    match max {
        Some(max) => format!("{min}..{max}"),
        None => format!("{min}.."),
    }
}

fn table_str(t: &TableType) -> String {
    format!("table {} {}", t.element_type, limits(t.initial, t.maximum))
}

fn memory_str(m: &MemoryType) -> String {
    format!(
        "memory{}{} {}",
        if m.shared { " shared" } else { "" },
        if m.memory64 { " i64" } else { "" },
        limits(m.initial, m.maximum)
    )
}

fn global_str(g: &GlobalType) -> String {
    format!("{}{}", if g.mutable { "mut " } else { "" }, g.content_type)
}

/// One added, removed or changed item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub name: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.old, &self.new) {
            (None, Some(new)) => write!(f, "+ {}: {new}", self.name),
            (Some(old), None) => write!(f, "- {}: {old}", self.name),
            (Some(old), Some(new)) => write!(f, "~ {}: {old} → {new}", self.name),
            (None, None) => write!(f, "? {}", self.name),
        }
    }
}

/// Globals below this index have fixed meanings the host hard-codes (stack pointer, TLS base,
/// thread pointer, stack limits; `docs/host/threads-and-fibers.md`). Globals above it are
/// TLS-relative addresses the host never indexes, only copies into fibers, so adding or removing
/// a `mut i32` there is harmless.
pub const HOST_FIXED_GLOBALS: usize = 8;

/// Whether a global change only touches TLS-derived `mut i32` slots the host copies generically.
fn is_generic_global(c: &Change) -> bool {
    let idx = c
        .name
        .strip_prefix("global ")
        .and_then(|i| i.parse::<usize>().ok());
    let plain = |t: &Option<String>| t.as_deref().is_none_or(|t| t == "mut i32");
    idx.is_some_and(|i| i >= HOST_FIXED_GLOBALS) && plain(&c.old) && plain(&c.new)
}

/// Whether an export change only resizes a table. Emscripten exports `__indirect_function_table`
/// sized to the build's function count, so its limits change with almost every build. The host
/// looks the table up by name and indexes it with pointers the engine hands out, never by a fixed
/// size.
fn is_table_resize(c: &Change) -> bool {
    let elem = |t: &Option<String>| {
        t.as_deref()
            .and_then(|t| t.strip_prefix("table "))
            .and_then(|t| t.split_whitespace().next())
            .map(str::to_owned)
    };
    let (old, new) = (elem(&c.old), elem(&c.new));
    old.is_some() && old == new
}

/// Differences between a baseline fingerprint and a new one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AbiDiff {
    pub imports: Vec<Change>,
    pub exports: Vec<Change>,
    pub globals: Vec<Change>,
    /// Hashes of `EM_ASM` blocks only in the new build.
    pub em_asm_added: Vec<String>,
    /// Hashes of `EM_ASM` blocks only in the baseline.
    pub em_asm_removed: Vec<String>,
}

fn diff_maps(old: &BTreeMap<String, String>, new: &BTreeMap<String, String>) -> Vec<Change> {
    let mut out = Vec::new();
    for (k, o) in old {
        match new.get(k) {
            Some(n) if n == o => {}
            n => out.push(Change {
                name: k.clone(),
                old: Some(o.clone()),
                new: n.cloned(),
            }),
        }
    }
    for (k, n) in new {
        if !old.contains_key(k) {
            out.push(Change {
                name: k.clone(),
                old: None,
                new: Some(n.clone()),
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Multiset difference `a - b` of two sorted lists.
fn minus(a: &[String], b: &[String]) -> Vec<String> {
    let mut left: BTreeMap<&str, usize> = BTreeMap::new();
    for x in b {
        *left.entry(x).or_default() += 1;
    }
    a.iter()
        .filter(|x| match left.get_mut(x.as_str()) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        })
        .cloned()
        .collect()
}

impl AbiDiff {
    /// Compare `new` against `baseline`.
    #[must_use]
    pub fn between(baseline: &Fingerprint, new: &Fingerprint) -> Self {
        let n = baseline.globals.len().max(new.globals.len());
        let globals = (0..n)
            .filter_map(|i| {
                let (o, n) = (baseline.globals.get(i), new.globals.get(i));
                (o != n).then(|| Change {
                    name: format!("global {i}"),
                    old: o.cloned(),
                    new: n.cloned(),
                })
            })
            .collect();
        Self {
            imports: diff_maps(&baseline.imports, &new.imports),
            exports: diff_maps(&baseline.exports, &new.exports),
            globals,
            em_asm_added: minus(&new.em_asm, &baseline.em_asm),
            em_asm_removed: minus(&baseline.em_asm, &new.em_asm),
        }
    }

    /// No differences at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.imports.is_empty()
            && self.exports.is_empty()
            && self.globals.is_empty()
            && self.em_asm_added.is_empty()
            && self.em_asm_removed.is_empty()
    }

    /// Changes that will break the host:
    ///
    /// - a new import, which the host can only stub (returns 0);
    /// - an import whose signature changed, which fails to link;
    /// - a removed or changed export, which the host may call (a table that only changed size
    ///   is minor);
    /// - a change to a global the host hard-codes (below [`HOST_FIXED_GLOBALS`]), or one that
    ///   isn't a `mut i32`.
    #[must_use]
    pub fn breaking(&self) -> Vec<&Change> {
        let imports = self.imports.iter().filter(|c| c.new.is_some());
        let exports = self
            .exports
            .iter()
            .filter(|c| c.old.is_some() && !is_table_resize(c));
        let globals = self.globals.iter().filter(|c| !is_generic_global(c));
        imports.chain(exports).chain(globals).collect()
    }

    /// Changes that probably need a look but don't stop the host from running: removed imports,
    /// new exports, resized tables, added or removed TLS-derived globals. `EM_ASM` changes are counted separately.
    #[must_use]
    pub fn minor(&self) -> Vec<&Change> {
        let imports = self.imports.iter().filter(|c| c.new.is_none());
        let exports = self
            .exports
            .iter()
            .filter(|c| c.old.is_none() || is_table_resize(c));
        let globals = self.globals.iter().filter(|c| is_generic_global(c));
        imports.chain(exports).chain(globals).collect()
    }

    /// One-line summary, e.g. `2 breaking, 1 minor, EM_ASM +3/-3`.
    #[must_use]
    pub fn summary(&self) -> String {
        if self.is_empty() {
            return "no ABI changes".to_owned();
        }
        let mut s = format!(
            "{} breaking, {} minor",
            self.breaking().len(),
            self.minor().len()
        );
        if !self.em_asm_added.is_empty() || !self.em_asm_removed.is_empty() {
            let _ = write!(
                s,
                ", EM_ASM +{}/-{}",
                self.em_asm_added.len(),
                self.em_asm_removed.len()
            );
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAT: &str = r#"(module
        (import "env" "memory" (memory 16 32 shared))
        (import "env" "f" (func $f (param i32 i64) (result i32)))
        (global (mut i32) (i32.const 0))
        (global f64 (f64.const 1))
        (func $g (param f32))
        (export "g" (func $g))
        (export "f_again" (func $f)))"#;

    fn sample(wat: &str, asm: &[&str]) -> Fingerprint {
        let wasm = wat::parse_str(wat).unwrap();
        Fingerprint::new(
            "version-test",
            read_wasm_abi(&wasm[..]).unwrap(),
            asm.iter().copied(),
        )
    }

    #[test]
    fn reads_signatures() {
        let fp = sample(WAT, &["()=>1"]);
        assert_eq!(fp.imports["env.f"], "fn(i32, i64) -> i32");
        assert_eq!(fp.imports["env.memory"], "memory shared 16..32");
        assert_eq!(fp.exports["g"], "fn(f32) -> ()");
        assert_eq!(fp.exports["f_again"], "fn(i32, i64) -> i32");
        assert_eq!(fp.globals, ["mut i32", "f64"]);
        assert_eq!(fp.em_asm, [em_asm_hash("()=>1")]);
        assert_eq!(Fingerprint::from_json(&fp.to_json()).unwrap(), fp);
    }

    #[test]
    fn classifies_changes() {
        let base = sample(WAT, &["()=>1", "()=>2"]);
        let new = sample(
            &WAT.replace("(param i32 i64)", "(param i32)")
                .replace(r#"(export "g" (func $g))"#, "")
                .replace(
                    "(global (mut i32)",
                    r#"(import "env" "h" (func)) (global (mut i32)"#,
                ),
            &["()=>1", "()=>3"],
        );
        let d = AbiDiff::between(&base, &new);
        let breaking: Vec<String> = d.breaking().iter().map(ToString::to_string).collect();
        assert_eq!(
            breaking,
            [
                "~ env.f: fn(i32, i64) -> i32 → fn(i32) -> i32",
                "+ env.h: fn() -> ()",
                "~ f_again: fn(i32, i64) -> i32 → fn(i32) -> i32",
                "- g: fn(f32) -> ()",
            ]
        );
        assert_eq!(d.minor(), Vec::<&Change>::new());
        assert_eq!(d.em_asm_added, [em_asm_hash("()=>3")]);
        assert_eq!(d.em_asm_removed, [em_asm_hash("()=>2")]);
        assert_eq!(d.summary(), "4 breaking, 0 minor, EM_ASM +1/-1");
        assert!(AbiDiff::between(&base, &base).is_empty());
    }

    #[test]
    fn tls_derived_globals_are_minor() {
        let mut base = sample(WAT, &[]);
        base.globals = vec!["mut i32".to_owned(); 15];
        let mut new = base.clone();
        new.globals
            .extend(["mut i32".to_owned(), "mut i32".to_owned()]);
        let d = AbiDiff::between(&base, &new);
        assert_eq!(d.breaking(), Vec::<&Change>::new());
        assert_eq!(d.minor().len(), 2);

        // A fixed global changing type, or a non-i32 TLS global, still breaks.
        new.globals[3] = "mut i64".to_owned();
        new.globals.push("f64".to_owned());
        let d = AbiDiff::between(&base, &new);
        let breaking: Vec<String> = d.breaking().iter().map(ToString::to_string).collect();
        assert_eq!(
            breaking,
            ["~ global 3: mut i32 → mut i64", "+ global 17: f64"]
        );
    }

    #[test]
    fn table_resize_is_minor() {
        let table = |t: &str| {
            sample(
                &WAT.replace(
                    "(func $g (param f32))",
                    &format!("{t} (func $g (param f32))"),
                ),
                &[],
            )
        };
        let base = table(r#"(table (export "t") 10 10 funcref)"#);
        let d = AbiDiff::between(&base, &table(r#"(table (export "t") 9 9 funcref)"#));
        assert_eq!(d.breaking(), Vec::<&Change>::new());
        let minor: Vec<String> = d.minor().iter().map(ToString::to_string).collect();
        assert_eq!(minor, ["~ t: table funcref 10..10 → table funcref 9..9"]);

        // A different element type still breaks.
        let d = AbiDiff::between(&base, &table(r#"(table (export "t") 10 10 externref)"#));
        assert_eq!(d.breaking().len(), 1);
    }
}
