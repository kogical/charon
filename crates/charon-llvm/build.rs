//! Build script for `charon-llvm`: fingerprints the compiler sources so cached shared objects
//! are rebuilt whenever the translator changes. libLLVM itself is loaded at runtime.

use std::hash::{Hash, Hasher};

fn main() {
    println!("cargo:rerun-if-changed=src");
    let mut files: Vec<_> = std::fs::read_dir("src")
        .expect("read src")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    files.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for f in files {
        f.file_name().hash(&mut h);
        std::fs::read(&f).expect("read source").hash(&mut h);
    }
    println!("cargo:rustc-env=CHARON_LLVM_SRC_HASH={:016x}", h.finish());
}
