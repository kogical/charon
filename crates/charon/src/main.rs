//! charon: run the web client natively.

use std::io::Write as _;
use std::path::PathBuf;

use anyhow::Context as _;
use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Summarise a downloaded `WebClient.fsindex.txt`.
    Fsindex {
        /// Path to the index file.
        path: PathBuf,
    },
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    match Cli::parse().command {
        Command::Fsindex { path } => fsindex(&path),
    }
}

fn fsindex(path: &std::path::Path) -> anyhow::Result<()> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let entries = charon_webclient::parse_fsindex(&data)?;
    let total: u64 = entries.iter().map(|e| e.size).sum();
    let mut out = std::io::stdout().lock();
    writeln!(out, "{} assets, {total} bytes", entries.len())?;
    let mut largest: Vec<_> = entries.iter().collect();
    largest.sort_by_key(|e| std::cmp::Reverse(e.size));
    for e in largest.iter().take(10) {
        writeln!(out, "{:>12}  {}", e.size, e.path)?;
    }
    Ok(())
}
