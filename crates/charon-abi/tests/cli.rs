//! End-to-end run of the `charon-abi` binary, the way the hourly `abi-watch` workflow uses it:
//! record a baseline, check an identical build, then check a build whose ABI changed.

#![allow(clippy::unwrap_used, reason = "test helpers; a failure should panic")]

use std::path::{Path, PathBuf};
use std::process::Command;

const WAT: &str = r#"(module
    (import "env" "memory" (memory 16 32 shared))
    (import "env" "f" (func (param i32 i64) (result i32)))
    (func (export "main") (param f32)))"#;

const JS: &str = "var Gr={1000:()=>1,2000:e=>{f(e)}};function f(){}";

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("charon-abi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn build(&self, name: &str, wat: &str, js: &str) -> [String; 6] {
        let wasm = self.0.join(format!("{name}.wasm"));
        let js_path = self.0.join(format!("{name}.js"));
        std::fs::write(&wasm, wat::parse_str(wat).unwrap()).unwrap();
        std::fs::write(&js_path, js).unwrap();
        [
            "--wasm".into(),
            path(&wasm),
            "--js".into(),
            path(&js_path),
            "--version".into(),
            format!("version-{name}"),
        ]
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn path(p: &Path) -> String {
    p.to_str().unwrap().to_owned()
}

/// Runs the binary and returns its stdout; panics with stderr if it failed.
fn run(args: &[String]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_charon-abi"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "charon-abi {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn args(cmd: &str, build: [String; 6], rest: &[&str]) -> Vec<String> {
    let mut v = vec![cmd.to_owned()];
    v.extend(build);
    v.extend(rest.iter().map(|s| (*s).to_owned()));
    v
}

#[test]
fn baseline_then_check_detects_drift() {
    let dir = Dir::new("drift");
    let baseline = path(&dir.0.join("baseline.json"));
    let versions = path(&dir.0.join("versions.json"));
    let report = path(&dir.0.join("report.md"));

    let base = dir.build("a", WAT, JS);
    run(&args(
        "baseline",
        base.clone(),
        &[
            "--baseline",
            &baseline,
            "--versions",
            &versions,
            "--date",
            "2026-12-11",
        ],
    ));
    let recorded: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&versions).unwrap()).unwrap();
    assert_eq!(recorded["baseline"], "version-a");
    assert_eq!(recorded["versions"][0]["status"], "verified");

    // The fingerprint command prints the same JSON the baseline holds.
    assert_eq!(
        run(&args("fingerprint", base.clone(), &[])),
        std::fs::read_to_string(&baseline).unwrap()
    );

    // Same ABI under a new version name.
    let same = dir.build("b", WAT, JS);
    let status = run(&args("check", same, &["--baseline", &baseline]));
    assert_eq!(status.trim(), "likely-compatible");

    // A changed import signature and a new EM_ASM block.
    let changed = dir.build(
        "c",
        &WAT.replace("(param i32 i64)", "(param i32)"),
        &JS.replace("2000:", "3000:()=>2,2000:"),
    );
    let status = run(&args(
        "check",
        changed,
        &[
            "--baseline",
            &baseline,
            "--report",
            &report,
            "--record",
            &versions,
            "--date",
            "2026-12-12",
        ],
    ));
    assert_eq!(status.trim(), "abi-changed");
    let md = std::fs::read_to_string(&report).unwrap();
    assert!(md.contains("### Breaking"), "{md}");
    assert!(md.contains("`env.f`"), "{md}");
    assert!(md.contains("()=>2"), "{md}");

    let recorded: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&versions).unwrap()).unwrap();
    assert_eq!(
        recorded["baseline"], "version-a",
        "check must not move the baseline"
    );
    assert_eq!(recorded["versions"][0]["version"], "version-c");
    assert_eq!(recorded["versions"][0]["status"], "abi-changed");
    assert_eq!(recorded["versions"][0]["against"], "version-a");
}

#[test]
fn check_refuses_a_js_without_em_asm_table() {
    let dir = Dir::new("nojs");
    let build = dir.build("a", WAT, "var a={1:2};");
    let out = Command::new(env!("CARGO_BIN_EXE_charon-abi"))
        .args(args("fingerprint", build, &[]))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no EM_ASM table"));
}

#[test]
fn committed_compat_files_parse() {
    // The workflow commits these every hour; a hand edit that breaks them would stop it.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../compat");
    let base = charon_webclient::abi::Fingerprint::from_json(
        &std::fs::read_to_string(root.join("baseline.json")).unwrap(),
    )
    .unwrap();
    let versions: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("versions.json")).unwrap())
            .unwrap();
    assert_eq!(versions["baseline"], base.version.as_str());
    let entries = versions["versions"].as_array().unwrap();
    assert!(
        entries
            .iter()
            .any(|e| e["version"] == base.version.as_str() && e["status"] == "verified"),
        "the baseline build must be recorded as verified"
    );
    for e in entries {
        let v = e["version"].as_str().unwrap();
        assert!(
            v.len() == 24 && v.starts_with("version-"),
            "odd version {v}"
        );
        assert!(
            ["verified", "likely-compatible", "abi-changed"]
                .contains(&e["status"].as_str().unwrap())
        );
    }
}
