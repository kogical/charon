//! charon-abi: fingerprint web client builds and track ABI drift between them.
//!
//! The scheduled CI job (`.github/workflows/abi-watch.yml`) and the `abi-*` just recipes use it.
//! It's a separate binary so CI builds it without wasmtime, wgpu or the audio stack.
//! See `docs/webclient/version-drift.md`.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use charon_webclient::abi::{AbiDiff, Change, Fingerprint, em_asm_hash, read_wasm_abi};
use clap::{Args, Parser, Subcommand};
use serde::{Deserialize, Serialize};

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

/// A downloaded build: `WebClient.wasm` plus its `WebClient.js`.
#[derive(Debug, Args)]
struct Build {
    /// Path to `WebClient.wasm`.
    #[arg(long)]
    wasm: PathBuf,
    /// Path to the matching `WebClient.js` (for the `EM_ASM` table).
    #[arg(long)]
    js: PathBuf,
    /// `clientVersionUpload` of the build (`version-...`).
    #[arg(long)]
    version: String,
    /// Human version (`0.749.0.7491426`), if known.
    #[arg(long)]
    client_version: Option<String>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print a build's ABI fingerprint as JSON.
    Fingerprint {
        #[command(flatten)]
        build: Build,
    },
    /// Compare a build against the baseline; prints `likely-compatible` or `abi-changed`.
    Check {
        #[command(flatten)]
        build: Build,
        /// Baseline fingerprint (the last verified build).
        #[arg(long, default_value = "compat/baseline.json")]
        baseline: PathBuf,
        /// Write a Markdown report (the body of the GitHub issue) here.
        #[arg(long)]
        report: Option<PathBuf>,
        /// Record the result in this `versions.json`.
        #[arg(long, requires = "date")]
        record: Option<PathBuf>,
        /// Date of the check (`YYYY-MM-DD`), stored with `--record`.
        #[arg(long)]
        date: Option<String>,
        /// Issue URL to store with `--record`.
        #[arg(long)]
        issue: Option<String>,
    },
    /// Make a build the new baseline and mark it verified (after running a game on it).
    Baseline {
        #[command(flatten)]
        build: Build,
        #[arg(long, default_value = "compat/baseline.json")]
        baseline: PathBuf,
        #[arg(long, default_value = "compat/versions.json")]
        versions: PathBuf,
        /// Date of the verification (`YYYY-MM-DD`).
        #[arg(long)]
        date: String,
    },
}

/// How far a build is trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Status {
    /// Someone ran a game on it.
    Verified,
    /// Same fingerprint as the verified baseline.
    LikelyCompatible,
    /// Fingerprint differs from the baseline; see the linked issue.
    AbiChanged,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::LikelyCompatible => "likely-compatible",
            Self::AbiChanged => "abi-changed",
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_version: Option<String>,
    status: Status,
    /// Date of the check.
    checked: String,
    /// Baseline the build was compared against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    against: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    issue: Option<String>,
}

/// `compat/versions.json`: every build the watcher has seen, newest first.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Versions {
    /// Version of `compat/baseline.json`.
    baseline: String,
    versions: Vec<Entry>,
}

impl Versions {
    fn load(path: &Path) -> anyhow::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(s) => {
                serde_json::from_str(&s).with_context(|| format!("parsing {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    fn save(&self, path: &Path) -> anyhow::Result<()> {
        let mut s = serde_json::to_string_pretty(self)?;
        s.push('\n');
        std::fs::write(path, s).with_context(|| format!("writing {}", path.display()))
    }

    fn upsert(&mut self, entry: Entry) {
        self.versions.retain(|e| e.version != entry.version);
        self.versions.insert(0, entry);
    }
}

fn main() -> anyhow::Result<()> {
    let mut out = std::io::stdout().lock();
    match Cli::parse().command {
        Command::Fingerprint { build } => {
            let (fp, _) = fingerprint(&build)?;
            out.write_all(fp.to_json().as_bytes())?;
        }
        Command::Check {
            build,
            baseline,
            report,
            record,
            date,
            issue,
        } => {
            let base = load_fingerprint(&baseline)?;
            let (fp, sources) = fingerprint(&build)?;
            let diff = AbiDiff::between(&base, &fp);
            let status = if diff.is_empty() {
                Status::LikelyCompatible
            } else {
                Status::AbiChanged
            };
            if let Some(path) = report {
                std::fs::write(&path, report_markdown(&base, &fp, &diff, &sources))
                    .with_context(|| format!("writing {}", path.display()))?;
            }
            if let (Some(path), Some(date)) = (record, date) {
                let mut v = Versions::load(&path)?;
                v.upsert(Entry {
                    version: fp.version.clone(),
                    client_version: fp.client_version.clone(),
                    status,
                    checked: date,
                    against: Some(base.version.clone()),
                    summary: Some(diff.summary()),
                    issue,
                });
                v.save(&path)?;
            }
            eprintln!("{} vs {}: {}", fp.version, base.version, diff.summary());
            writeln!(out, "{}", status.as_str())?;
        }
        Command::Baseline {
            build,
            baseline,
            versions,
            date,
        } => {
            let (fp, _) = fingerprint(&build)?;
            std::fs::write(&baseline, fp.to_json())
                .with_context(|| format!("writing {}", baseline.display()))?;
            let mut v = Versions::load(&versions)?;
            v.baseline.clone_from(&fp.version);
            v.upsert(Entry {
                version: fp.version.clone(),
                client_version: fp.client_version.clone(),
                status: Status::Verified,
                checked: date,
                against: None,
                summary: None,
                issue: None,
            });
            v.save(&versions)?;
            eprintln!(
                "{} is the new baseline ({} imports, {} exports, {} EM_ASM blocks)",
                fp.version,
                fp.imports.len(),
                fp.exports.len(),
                fp.em_asm.len()
            );
        }
    }
    Ok(())
}

fn load_fingerprint(path: &Path) -> anyhow::Result<Fingerprint> {
    let s = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    Fingerprint::from_json(&s).with_context(|| format!("parsing {}", path.display()))
}

/// The build's fingerprint, and its `EM_ASM` sources by hash (for the report).
fn fingerprint(b: &Build) -> anyhow::Result<(Fingerprint, HashMap<String, String>)> {
    let wasm =
        std::fs::File::open(&b.wasm).with_context(|| format!("opening {}", b.wasm.display()))?;
    let abi = read_wasm_abi(std::io::BufReader::new(wasm))
        .with_context(|| format!("reading {}", b.wasm.display()))?;
    let js =
        std::fs::read_to_string(&b.js).with_context(|| format!("reading {}", b.js.display()))?;
    let asm = charon_webclient::parse_asm_consts(&js);
    anyhow::ensure!(
        !asm.is_empty(),
        "no EM_ASM table found in {}",
        b.js.display()
    );
    let mut fp = Fingerprint::new(&b.version, abi, asm.values().map(String::as_str));
    fp.client_version.clone_from(&b.client_version);
    let sources = asm
        .into_values()
        .map(|src| (em_asm_hash(&src), src))
        .collect();
    Ok((fp, sources))
}

fn version_label(fp: &Fingerprint) -> String {
    match &fp.client_version {
        Some(cv) => format!("`{}` ({cv})", fp.version),
        None => format!("`{}`", fp.version),
    }
}

fn change_table(s: &mut String, changes: &[&Change]) {
    s.push_str("| | Item | Baseline | New |\n|---|---|---|---|\n");
    for c in changes {
        let mark = match (&c.old, &c.new) {
            (None, _) => "added",
            (_, None) => "removed",
            _ => "changed",
        };
        let cell = |v: &Option<String>| {
            v.as_ref()
                .map_or_else(|| "—".to_owned(), |v| format!("`{v}`"))
        };
        let _ = writeln!(
            s,
            "| {mark} | `{}` | {} | {} |",
            c.name,
            cell(&c.old),
            cell(&c.new)
        );
    }
    s.push('\n');
}

/// Inline code span that survives backticks in the content.
fn code_span(src: &str) -> String {
    let one_line: String = src.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = one_line.chars().take(160).collect();
    if short.len() < one_line.len() {
        short.push('…');
    }
    format!("`` {} ``", short.replace("``", "` `"))
}

/// Body of the GitHub issue the watcher opens.
fn report_markdown(
    base: &Fingerprint,
    new: &Fingerprint,
    diff: &AbiDiff,
    sources: &HashMap<String, String>,
) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "Roblox published web client {}. Its engine ABI differs from the last verified build, {}.\n\n**Summary:** {}\n",
        version_label(new),
        version_label(base),
        diff.summary()
    );
    let breaking = diff.breaking();
    if !breaking.is_empty() {
        s.push_str(
            "### Breaking\n\nNew imports can only be stubbed (they return 0), changed signatures fail to link, \
             and the host calls exports and hard-codes global indices. `charon run` refuses this build \
             unless it gets `--allow-abi-drift`.\n\n",
        );
        change_table(&mut s, &breaking);
    }
    let minor = diff.minor();
    if !minor.is_empty() {
        s.push_str(
            "### Minor\n\nRemoved imports and new exports. Usually harmless, worth a look.\n\n",
        );
        change_table(&mut s, &minor);
    }
    if !diff.em_asm_added.is_empty() || !diff.em_asm_removed.is_empty() {
        let _ = writeln!(
            s,
            "### `EM_ASM` blocks\n\n`asmconst.rs` matches blocks by their source text, and an unmatched block returns 0. \
             {} block(s) are new or changed and {} baseline block(s) are gone.\n",
            diff.em_asm_added.len(),
            diff.em_asm_removed.len()
        );
        if !diff.em_asm_added.is_empty() {
            s.push_str("<details><summary>New or changed blocks</summary>\n\n");
            for h in &diff.em_asm_added {
                let src = sources
                    .get(h)
                    .map_or_else(String::new, |src| code_span(src));
                let _ = writeln!(s, "- `{h}` {src}");
            }
            s.push_str("\n</details>\n\n");
        }
    }
    let _ = writeln!(
        s,
        "### Next steps\n\n\
         1. Reproduce locally: `just abi-check {v}` (downloads the build into `.cache/`).\n\
         2. Port the changes in `charon-host` (see `docs/webclient/version-drift.md`).\n\
         3. Join a game on it (`just play <place> 0 --client-version {v} --allow-abi-drift`), then run `just abi-baseline {v}` and commit `compat/`.\n\n\
         <sub>Opened by the `abi-watch` workflow. Only signatures and hashes are stored; the binary was deleted after the check.</sub>",
        v = new.version
    );
    s
}
