//! Preflight check of a downloaded build against the ABI charon was verified with.
//!
//! Runs before the ~30 s compile. `compat/baseline.json` is embedded at build time; a build whose
//! fingerprint has breaking changes (see [`AbiDiff::breaking`]) is refused unless the user opts in
//! with `--allow-abi-drift`. See `docs/webclient/version-drift.md`.

use std::fmt::Write as _;
use std::path::Path;

use charon_webclient::abi::{AbiDiff, Fingerprint, read_wasm_abi};
use wasmtime::error::Context as _;

/// Fingerprint of the last verified build.
const BASELINE: &str = include_str!("../../../compat/baseline.json");

/// The embedded baseline fingerprint.
pub fn baseline() -> wasmtime::Result<Fingerprint> {
    Fingerprint::from_json(BASELINE).context("parsing embedded compat/baseline.json")
}

/// Compare the build at `wasm_path` (with the `EM_ASM` sources of its `WebClient.js`) against the
/// baseline. Breaking drift is an error unless `allow_drift`; anything else is logged.
pub fn preflight<'a>(
    version: &str,
    wasm_path: &Path,
    em_asm_sources: impl IntoIterator<Item = &'a str>,
    allow_drift: bool,
) -> wasmtime::Result<()> {
    let base = baseline()?;
    if base.version == version {
        tracing::debug!("{version} is the verified baseline");
        return Ok(());
    }
    let t = std::time::Instant::now();
    let file = std::fs::File::open(wasm_path)
        .with_context(|| format!("opening {}", wasm_path.display()))?;
    let wasm = read_wasm_abi(std::io::BufReader::new(file))
        .with_context(|| format!("reading the ABI of {}", wasm_path.display()))?;
    let fp = Fingerprint::new(version, wasm, em_asm_sources);
    let diff = AbiDiff::between(&base, &fp);
    tracing::info!(
        "ABI check vs verified {}: {} ({:?})",
        base.version,
        diff.summary(),
        t.elapsed()
    );
    if diff.is_empty() {
        return Ok(());
    }
    let breaking = diff.breaking();
    let mut details = String::new();
    for c in breaking.iter().take(20) {
        let _ = writeln!(details, "    {c}");
    }
    if breaking.len() > 20 {
        let _ = writeln!(details, "    … and {} more", breaking.len() - 20);
    }
    if breaking.is_empty() {
        tracing::warn!(
            "{version} differs from the verified build {} in minor ways ({}); it should still run",
            base.version,
            diff.summary()
        );
        return Ok(());
    }
    if allow_drift {
        tracing::warn!(
            "--allow-abi-drift: running {version} despite breaking ABI changes:\n{details}"
        );
        return Ok(());
    }
    wasmtime::bail!(
        "web client {version} changes the engine ABI charon was verified against ({}):\n{details}\
         Roblox shipped a client update that charon doesn't support yet.\n\
         - try it anyway: add --allow-abi-drift (expect stubbed imports and crashes)\n\
         - or run the verified build: --client-version {} (works while Roblox's CDN still serves it)",
        base.version,
        base.version
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn embedded_baseline_parses() {
        let b = super::baseline().unwrap();
        assert!(b.version.starts_with("version-"));
        assert!(!b.imports.is_empty() && !b.em_asm.is_empty());
    }
}
