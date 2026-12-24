//! Writes the third-party notices for one target of a cargo workspace.
//!
//!   third-party-notices --target <triple> --out <file> [--manifest-path <Cargo.toml>]
//!       [--package <name>] [--product <name>] [--notice <file>]... [--offline]
//!
//! Each `--notice` file is copied in first under its file name. Exits 1, writing nothing, when a
//! shipped crate's licence isn't on the allowed list or has no licence text.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("third-party-notices: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut manifest = PathBuf::from("Cargo.toml");
    let mut target = None;
    let mut out = None;
    let mut package = None;
    let mut product = "This software".to_owned();
    let mut notices = Vec::new();
    let mut offline = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--manifest-path" => manifest = PathBuf::from(value()?),
            "--target" => target = Some(value()?),
            "--out" => out = Some(PathBuf::from(value()?)),
            "--package" => package = Some(value()?),
            "--product" => product = value()?,
            "--notice" => notices.push(PathBuf::from(value()?)),
            "--offline" => offline = true,
            _ => return Err(format!("unknown argument {arg}")),
        }
    }
    let target = target.ok_or("pass --target <triple>")?;
    let out = out.ok_or("pass --out <file>")?;
    let mut extras = Vec::new();
    for path in notices {
        let text = std::fs::read_to_string(&path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
        let heading = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        extras.push((heading, text));
    }
    let meta = third_party_notices::cargo_metadata(&manifest, &target, offline)?;
    let graph = third_party_notices::collect(&meta, package.as_deref())?;
    let text = third_party_notices::render(&product, &graph, &extras)?;
    std::fs::write(&out, text).map_err(|e| format!("can't write {}: {e}", out.display()))?;
    eprintln!("third-party-notices: {} crates -> {}", graph.crates.len(), out.display());
    Ok(())
}
