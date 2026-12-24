//! Third-party notices for a packaged build.
//!
//! [`collect`] walks the dependency graph `cargo metadata` reports for one target, from the root
//! package through normal dependencies only (dev and build dependencies don't ship), and checks
//! every crate's licence expression against [`ALLOWED`]. [`render`] then writes each distinct
//! licence text once, after the crates and copyright lines it covers. Path crates (the app and
//! the crates vendored into its repo) are walked through but not listed: their notices come in as
//! extra files.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// The SPDX licences a shipped crate may use. Anything else fails the build until someone checks it.
pub const ALLOWED: &[&str] = &[
    "0BSD",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "BSL-1.0",
    "CC0-1.0",
    "CDLA-Permissive-2.0",
    "ISC",
    "MIT",
    "MIT-0",
    "MPL-2.0",
    "OFL-1.1",
    "Unicode-3.0",
    "Unicode-DFS-2016",
    "Unlicense",
    "Zlib",
];

/// The SPDX exceptions allowed after `WITH`.
pub const ALLOWED_EXCEPTIONS: &[&str] = &["LLVM-exception"];

/// Larger files are not licence texts.
const MAX_TEXT: u64 = 512 * 1024;

/// A shipped crate and the licence files found for it.
#[derive(Debug, Clone)]
pub struct Crate {
    pub name: String,
    pub version: String,
    pub license: String,
    /// Where its source lives: the repository URL, else its cargo source.
    pub origin: String,
    /// `(file name, contents)` of its licence, copying and notice files.
    pub texts: Vec<(String, String)>,
    /// `(path, contents)` of licences for assets it bundles (fonts, for example).
    pub assets: Vec<(String, String)>,
}

/// Everything [`render`] needs.
#[derive(Debug, Default)]
pub struct Graph {
    pub crates: Vec<Crate>,
    /// `(repository, file name, contents)`: a git dependency's own third-party notices.
    pub repo_notices: Vec<(String, String, String)>,
}

/// Runs `cargo metadata` for `manifest`, keeping only dependencies built for `target`.
pub fn cargo_metadata(manifest: &Path, target: &str, offline: bool) -> Result<Value, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut cmd = Command::new(cargo);
    cmd.args(["metadata", "--format-version", "1", "--locked", "--filter-platform", target])
        .arg("--manifest-path")
        .arg(manifest);
    if offline {
        cmd.arg("--offline");
    }
    let out = cmd.output().map_err(|e| format!("couldn't run cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo metadata failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("cargo metadata printed JSON it can't read: {e}"))
}

/// The crates `package` (or the metadata's root package) ships, with their licence files.
/// Fails listing every crate without a licence, or with one outside [`ALLOWED`].
pub fn collect(meta: &Value, package: Option<&str>) -> Result<Graph, String> {
    let packages: HashMap<&str, &Value> = meta["packages"]
        .as_array()
        .ok_or("cargo metadata lists no packages")?
        .iter()
        .filter_map(|p| Some((p["id"].as_str()?, p)))
        .collect();
    let nodes: HashMap<&str, &Value> = meta["resolve"]["nodes"]
        .as_array()
        .ok_or("cargo metadata has no dependency graph")?
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let root = match package {
        Some(name) => packages
            .values()
            .find(|p| p["name"] == name && p["source"].is_null())
            .and_then(|p| p["id"].as_str())
            .ok_or_else(|| format!("no workspace package named {name}"))?,
        None => meta["resolve"]["root"].as_str().ok_or("no root package: pass --package")?,
    };

    // Normal dependencies only: a dev or build dependency isn't in the shipped binary.
    let mut seen = HashSet::from([root]);
    let mut queue = VecDeque::from([root]);
    let mut shipped = Vec::new();
    while let Some(id) = queue.pop_front() {
        let Some(node) = nodes.get(id) else { continue };
        for dep in node["deps"].as_array().into_iter().flatten() {
            let normal = dep["dep_kinds"].as_array().is_some_and(|kinds| kinds.iter().any(|k| k["kind"].is_null()));
            let Some(dep_id) = dep["pkg"].as_str() else { continue };
            if normal && seen.insert(dep_id) {
                queue.push_back(dep_id);
                shipped.push(dep_id);
            }
        }
    }

    let mut graph = Graph::default();
    let mut errors = Vec::new();
    let mut roots_done = HashSet::new();
    for id in shipped {
        let Some(p) = packages.get(id) else { continue };
        // A path crate is the app's own or vendored into it: its notice comes in separately.
        let Some(source) = p["source"].as_str() else { continue };
        let name = p["name"].as_str().unwrap_or_default().to_owned();
        let version = p["version"].as_str().unwrap_or_default().to_owned();
        let license = p["license"].as_str().unwrap_or_default().trim().to_owned();
        if license.is_empty() {
            errors.push(format!("{name} {version} declares no SPDX licence"));
            continue;
        }
        if let Err(e) = check_license(&license) {
            errors.push(format!("{name} {version}: {e}"));
            continue;
        }
        let manifest = PathBuf::from(p["manifest_path"].as_str().unwrap_or_default());
        let dir = manifest.parent().map(Path::to_path_buf).unwrap_or_default();
        let git = source.starts_with("git+");
        let mut texts = licence_files(&dir);
        if let Some(file) = p["license_file"].as_str() {
            let path = dir.join(file);
            if let Some(t) = read_text(&path) {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                if !texts.iter().any(|(n, _)| *n == name) {
                    texts.push((name, t));
                }
            }
        }
        // A crate inside a git repo keeps its licence at the repo's root.
        let checkout = if git { checkout_root(&dir) } else { None };
        if let Some(top) = checkout.as_deref()
            && texts.is_empty()
            && dir != top
        {
            for d in dir.ancestors().skip(1) {
                texts = licence_files(d);
                if !texts.is_empty() || d == top {
                    break;
                }
            }
        }
        if let Some(root) = checkout
            && roots_done.insert(root.clone())
        {
            let repo = repo_name(source);
            for (file, text) in repo_notice_files(&root) {
                graph.repo_notices.push((repo.clone(), file, text));
            }
        }
        let origin = p["repository"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| if source.starts_with("registry+") { "crates.io".to_owned() } else { repo_url(source) });
        graph.crates.push(Crate { name, version, license, origin, texts, assets: asset_licences(&dir) });
    }
    if errors.is_empty() {
        graph.crates.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
        Ok(graph)
    } else {
        errors.sort();
        Err(format!(
            "these shipped crates need a licence check (allowed: {}):\n  {}",
            ALLOWED.join(", "),
            errors.join("\n  ")
        ))
    }
}

/// The repository URL of a cargo git source (`git+https://…?rev=…#…`).
fn repo_url(source: &str) -> String {
    let url = source.trim_start_matches("git+");
    url.split(['?', '#']).next().unwrap_or(url).trim_end_matches(".git").to_owned()
}

/// `owner/repo` (or the URL) of a cargo git source.
fn repo_name(source: &str) -> String {
    let url = repo_url(source);
    url.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("github.com/").to_owned()
}

/// The top of the git checkout `dir` sits in.
fn checkout_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().take(8).find(|d| d.join(".cargo-ok").exists() || d.join(".git").exists()).map(Path::to_path_buf)
}

fn read_text(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_TEXT {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).replace("\r\n", "\n"))
}

fn is_licence_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let ext = n.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    ["license", "licence", "copying", "notice", "unlicense", "copyright"].iter().any(|p| n.starts_with(p))
        && !["rs", "toml", "json", "yml", "yaml", "sh", "py", "html", "htm", "js", "ts", "c", "h"].contains(&ext)
}

/// `(file name, contents)` of the licence files directly in `dir`, by name.
fn licence_files(dir: &Path) -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<(String, String)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !is_licence_name(&name) {
                return None;
            }
            Some((name, read_text(&e.path())?))
        })
        .collect();
    files.sort();
    files
}

/// A repo's own list of what it bundles, such as Rune's `THIRD_PARTY_NOTICES.md`.
fn repo_notice_files(root: &Path) -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir(root) else { return Vec::new() };
    let mut files: Vec<(String, String)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let n = name.to_ascii_lowercase().replace(['-', '_'], "");
            if !n.starts_with("thirdpartynotices") {
                return None;
            }
            Some((name, read_text(&e.path())?))
        })
        .collect();
    files.sort();
    files
}

/// Licences shipped beside a crate's bundled assets (`assets/`, three levels deep).
fn asset_licences(dir: &Path) -> Vec<(String, String)> {
    fn walk(base: &Path, dir: &Path, depth: usize, out: &mut Vec<(String, String)>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let path = e.path();
            if path.is_dir() {
                if depth > 0 {
                    walk(base, &path, depth - 1, out);
                }
                continue;
            }
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            let named = n.contains("license") || n.contains("licence") || n.contains("notice") || n == "ofl.txt";
            if named && let Some(text) = read_text(&path) {
                let rel = path
                    .strip_prefix(base)
                    .unwrap_or(&path)
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((rel, text));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &dir.join("assets"), 2, &mut out);
    out.sort();
    out
}

/// An SPDX licence expression.
#[derive(Debug, PartialEq)]
enum Expr {
    Id(String),
    With(String, String),
    And(Vec<Expr>),
    Or(Vec<Expr>),
}

fn parse(expr: &str) -> Result<Expr, String> {
    // Old crates write `MIT/Apache-2.0` for `MIT OR Apache-2.0`.
    let spaced = expr.replace('/', " OR ").replace('(', " ( ").replace(')', " ) ");
    let tokens: Vec<&str> = spaced.split_whitespace().collect();
    let mut pos = 0;
    let e = parse_or(&tokens, &mut pos)?;
    if pos != tokens.len() {
        return Err(format!("can't read the licence expression \"{expr}\""));
    }
    Ok(e)
}

fn parse_or(t: &[&str], pos: &mut usize) -> Result<Expr, String> {
    let mut parts = vec![parse_and(t, pos)?];
    while t.get(*pos).is_some_and(|w| w.eq_ignore_ascii_case("OR")) {
        *pos += 1;
        parts.push(parse_and(t, pos)?);
    }
    Ok(if parts.len() == 1 { parts.remove(0) } else { Expr::Or(parts) })
}

fn parse_and(t: &[&str], pos: &mut usize) -> Result<Expr, String> {
    let mut parts = vec![parse_with(t, pos)?];
    while t.get(*pos).is_some_and(|w| w.eq_ignore_ascii_case("AND")) {
        *pos += 1;
        parts.push(parse_with(t, pos)?);
    }
    Ok(if parts.len() == 1 { parts.remove(0) } else { Expr::And(parts) })
}

fn parse_with(t: &[&str], pos: &mut usize) -> Result<Expr, String> {
    let atom = match t.get(*pos) {
        Some(&"(") => {
            *pos += 1;
            let inner = parse_or(t, pos)?;
            if t.get(*pos) != Some(&")") {
                return Err("unbalanced parentheses in a licence expression".to_owned());
            }
            *pos += 1;
            return Ok(inner);
        }
        Some(w) if !is_operator(w) && *w != ")" => {
            *pos += 1;
            w.trim_end_matches('+').to_owned()
        }
        _ => return Err("a licence expression is missing a licence".to_owned()),
    };
    if t.get(*pos).is_some_and(|w| w.eq_ignore_ascii_case("WITH")) {
        *pos += 1;
        match t.get(*pos) {
            Some(exc) if !is_operator(exc) && *exc != "(" && *exc != ")" => {
                *pos += 1;
                return Ok(Expr::With(atom, (*exc).to_owned()));
            }
            _ => return Err("a licence expression is missing its WITH exception".to_owned()),
        }
    }
    Ok(Expr::Id(atom))
}

fn is_operator(w: &str) -> bool {
    ["AND", "OR", "WITH"].iter().any(|op| w.eq_ignore_ascii_case(op))
}

fn allowed(e: &Expr) -> bool {
    match e {
        Expr::Id(id) => ALLOWED.contains(&id.as_str()),
        Expr::With(id, exc) => ALLOWED.contains(&id.as_str()) && ALLOWED_EXCEPTIONS.contains(&exc.as_str()),
        Expr::And(parts) => parts.iter().all(allowed),
        Expr::Or(parts) => parts.iter().any(allowed),
    }
}

fn ids(e: &Expr, out: &mut Vec<String>) {
    match e {
        Expr::Id(id) => out.push(id.clone()),
        Expr::With(id, exc) => {
            out.push(format!("{id} WITH {exc}"));
            out.push(id.clone());
        }
        Expr::And(parts) | Expr::Or(parts) => parts.iter().for_each(|p| ids(p, out)),
    }
}

/// Ok when `expr` can be met using only [`ALLOWED`] licences.
pub fn check_license(expr: &str) -> Result<(), String> {
    let e = parse(expr)?;
    if allowed(&e) { Ok(()) } else { Err(format!("\"{expr}\" isn't on the allowed licence list")) }
}

/// Whether `line` names a copyright holder (as opposed to a licence's own wording about one).
fn is_copyright_line(line: &str) -> bool {
    let l = line.trim().to_lowercase();
    if ["[yyyy]", "{yyyy}", "<year>", "[year]", "<copyright"].iter().any(|p| l.contains(p)) {
        return false;
    }
    if let Some(rest) = l.strip_prefix("(c)") {
        return rest.trim_start().starts_with(|c: char| c.is_ascii_digit());
    }
    if l.starts_with('©') {
        return true;
    }
    l.starts_with("copyright") && (l.contains("(c)") || l.contains('©') || l.chars().any(|c| c.is_ascii_digit()))
}

/// Splits a licence file into its copyright lines and the licence text itself.
fn split_copyright(text: &str) -> (Vec<String>, String) {
    let mut holders = Vec::new();
    let mut body = Vec::new();
    for line in text.lines() {
        if is_copyright_line(line) {
            holders.push(line.trim().to_owned());
        } else {
            body.push(line.trim_end());
        }
    }
    (holders, body.join("\n").trim_matches('\n').to_owned())
}

/// What kind of licence a text is, by its wording.
fn classify(body: &str) -> &'static str {
    let l = body.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    if l.contains("apache license") && l.contains("version 2.0") && l.len() > 4000 {
        if l.contains("llvm exceptions") { "Apache-2.0 WITH LLVM-exception" } else { "Apache-2.0" }
    } else if l.contains("mozilla public license") && l.contains("2.0") && l.len() > 4000 {
        "MPL-2.0"
    } else if l.contains("unicode license v3") {
        "Unicode-3.0"
    } else if l.contains("unicode, inc. license agreement") {
        "Unicode-DFS-2016"
    } else if l.contains("sil open font license") {
        "OFL-1.1"
    } else if l.contains("boost software license") {
        "BSL-1.0"
    } else if l.contains("community data license agreement") {
        "CDLA-Permissive-2.0"
    } else if l.contains("free and unencumbered software released into the public domain") {
        "Unlicense"
    } else if l.contains("permission is hereby granted, free of charge") {
        if l.contains("above copyright notice and this permission notice shall be included") { "MIT" } else { "MIT-0" }
    } else if l.contains("redistribution and use in source and binary forms") {
        if l.contains("neither the name") { "BSD-3-Clause" } else { "BSD-2-Clause" }
    } else if l.contains("permission to use, copy, modify, and/or distribute this software")
        || l.contains("permission to use, copy, modify, and distribute this software")
    {
        if l.contains("provided that the above copyright notice") { "ISC" } else { "0BSD" }
    } else if l.contains("provided 'as-is'") || l.contains("provided \"as-is\"") {
        "Zlib"
    } else if l.contains("cc0") {
        "CC0-1.0"
    } else {
        "Notice"
    }
}

struct Group {
    label: &'static str,
    body: String,
    users: Vec<String>,
}

const RULE: &str = "--------------------------------------------------------------------------------";

/// The notices file: `extras` (`(heading, contents)`, such as a vendored repo's licence) first,
/// then each git dependency's own notices, bundled asset licences, the crate list, and every
/// licence text once. Fails if a crate ships no licence text and none of its licences' texts
/// came with another crate.
pub fn render(product: &str, g: &Graph, extras: &[(String, String)]) -> Result<String, String> {
    let mut groups: Vec<Group> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    let mut crate_groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut fileless = Vec::new();
    for (ci, c) in g.crates.iter().enumerate() {
        let who = format!("{} {}", c.name, c.version);
        // A file of copyright lines alone (a COPYRIGHT file) applies to all the crate's texts.
        let mut shared: Vec<String> = Vec::new();
        let mut parts = Vec::new();
        for (_, text) in &c.texts {
            let (holders, body) = split_copyright(text);
            if body.trim().is_empty() {
                shared.extend(holders);
            } else {
                parts.push((holders, body));
            }
        }
        if parts.is_empty() {
            fileless.push((ci, shared));
            continue;
        }
        // A file that only names the licences ("MIT OR Apache-2.0") isn't a licence text: the
        // crate also needs one of its licences' full texts, as a crate without files does.
        if parts.iter().all(|(_, body)| classify(body) == "Notice") {
            let mut holders = shared.clone();
            for h in parts.iter().flat_map(|(hs, _)| hs) {
                if !holders.contains(h) {
                    holders.push(h.clone());
                }
            }
            fileless.push((ci, holders));
        }
        for (holders, body) in parts {
            let key = body.split_whitespace().collect::<Vec<_>>().join(" ");
            let gi = *by_key.entry(key).or_insert_with(|| {
                groups.push(Group { label: classify(&body), body, users: Vec::new() });
                groups.len() - 1
            });
            let mut lines: Vec<String> = Vec::new();
            for h in shared.iter().chain(&holders) {
                if !lines.contains(h) {
                    lines.push(h.clone());
                }
            }
            let entry = if lines.is_empty() { who.clone() } else { format!("{who}: {}", lines.join("; ")) };
            if !groups[gi].users.contains(&entry) {
                groups[gi].users.push(entry);
            }
            crate_groups.entry(ci).or_default().push(gi);
        }
    }
    let mut missing = Vec::new();
    for (ci, holders) in fileless {
        let c = &g.crates[ci];
        let mut names = Vec::new();
        if let Ok(e) = parse(&c.license) {
            ids(&e, &mut names);
        }
        // The fullest text of a licence the crate may be used under.
        let best = groups
            .iter()
            .enumerate()
            .filter(|(_, gr)| names.iter().any(|n| n == gr.label))
            .max_by_key(|(_, gr)| gr.body.len())
            .map(|(i, _)| i);
        match best {
            Some(gi) => {
                let label = groups[gi].label;
                let who = if holders.is_empty() {
                    format!("{} {}", c.name, c.version)
                } else {
                    format!("{} {}: {}", c.name, c.version, holders.join("; "))
                };
                groups[gi].users.push(format!("{who} (ships no licence text; used under {label})"));
                crate_groups.entry(ci).or_default().push(gi);
            }
            None => missing.push(format!("{} {} ({})", c.name, c.version, c.license)),
        }
    }
    if !missing.is_empty() {
        return Err(format!("no licence text found for:\n  {}", missing.join("\n  ")));
    }

    // Number the texts by kind so the same licences sit together.
    let mut order: Vec<usize> = (0..groups.len()).collect();
    order.sort_by_key(|&i| (groups[i].label, i));
    let number: HashMap<usize, usize> = order.iter().enumerate().map(|(n, &i)| (i, n + 1)).collect();

    let mut out = String::new();
    out.push_str("THIRD-PARTY NOTICES\n\n");
    out.push_str(&format!(
        "{product} includes the open-source software below. Each licence text appears once, after \
         the crates and copyright lines it covers.\n"
    ));
    for (heading, text) in extras {
        out.push_str(&format!("\n{RULE}\n{heading}\n{RULE}\n\n{}\n", text.trim_end()));
    }
    for (repo, file, text) in &g.repo_notices {
        out.push_str(&format!("\n{RULE}\n{repo}: {file}\n{RULE}\n\n{}\n", text.trim_end()));
    }
    let mut seen_assets = HashSet::new();
    for c in &g.crates {
        for (path, text) in &c.assets {
            if seen_assets.insert(text.split_whitespace().collect::<Vec<_>>().join(" ")) {
                out.push_str(&format!(
                    "\n{RULE}\nBundled with {} {}: {path}\n{RULE}\n\n{}\n",
                    c.name,
                    c.version,
                    text.trim_end()
                ));
            }
        }
    }
    out.push_str(&format!("\n{RULE}\nRust crates ({})\n{RULE}\n\n", g.crates.len()));
    for (ci, c) in g.crates.iter().enumerate() {
        let mut refs: Vec<usize> = crate_groups.get(&ci).into_iter().flatten().map(|gi| number[gi]).collect();
        refs.sort_unstable();
        refs.dedup();
        let refs = refs.iter().map(|n| format!("[{n}]")).collect::<Vec<_>>().join(" ");
        out.push_str(&format!("{} {}  {}  {}  {refs}\n", c.name, c.version, c.license, c.origin));
    }
    out.push_str(&format!("\n{RULE}\nLicence texts\n{RULE}\n"));
    for &gi in &order {
        let gr = &groups[gi];
        out.push_str(&format!("\n[{}] {}\n\nUsed by:\n", number[&gi], gr.label));
        for u in &gr.users {
            out.push_str(&format!("  {u}\n"));
        }
        out.push_str(&format!("\n{}\n\n{RULE}\n", gr.body));
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
