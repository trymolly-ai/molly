//! Small line diffs for the timeline: an agent's proposed edit (old and new text) becomes
//! `+`/`-`/context lines with three lines of context, like a unified diff without headers.

use crate::thread::FileDiff;

const CONTEXT: usize = 3;
const MAX_LINES: usize = 400;
/// Above this many cells the LCS table costs too much time and memory for a preview; fall
/// back to "all removed, all added".
const MAX_CELLS: usize = 1_000_000;

pub fn file_diff(path: &str, old: &str, new: &str) -> FileDiff {
    FileDiff {
        path: path.to_owned(),
        patch: lines(old, new),
    }
}

/// A diff from an already-unified patch (Codex sends these): headers dropped, hunks kept.
pub fn from_unified(path: &str, patch: &str) -> FileDiff {
    let mut out = Vec::new();
    let mut in_hunk = false;
    for line in patch.lines() {
        if line.starts_with("@@") {
            if !out.is_empty() {
                out.push("…".to_owned());
            }
            in_hunk = true;
            continue;
        }
        // File headers come before the first hunk; inside one, `---` is a removed `--` line.
        if !in_hunk && (line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") || line.starts_with("index ")) {
            continue;
        }
        out.push(line.to_owned());
    }
    FileDiff {
        path: path.to_owned(),
        patch: cap(out),
    }
}

fn cap(mut out: Vec<String>) -> String {
    if out.len() > MAX_LINES {
        let more = out.len() - MAX_LINES;
        out.truncate(MAX_LINES);
        out.push(format!("… {more} more lines"));
    }
    out.join("\n")
}

fn lines(old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    // Trim the common head and tail so the table only covers what changed.
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (am, bm) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);

    let mut ops: Vec<(char, &str)> = Vec::new();
    for l in &a[..head] {
        ops.push((' ', l));
    }
    if am.len() * bm.len() > MAX_CELLS {
        ops.extend(am.iter().map(|l| ('-', *l)));
        ops.extend(bm.iter().map(|l| ('+', *l)));
    } else {
        ops.extend(lcs_ops(am, bm));
    }
    for l in &a[a.len() - tail..] {
        ops.push((' ', l));
    }

    // Keep changed lines and CONTEXT lines around them; mark gaps with `…`. Two linear passes
    // find each line's distance to the nearest change.
    let n = ops.len();
    let mut near = vec![false; n];
    let mut last = None;
    for (i, (kind, _)) in ops.iter().enumerate() {
        if *kind != ' ' {
            last = Some(i);
        }
        near[i] = last.is_some_and(|c| i - c <= CONTEXT);
    }
    last = None;
    for i in (0..n).rev() {
        if ops[i].0 != ' ' {
            last = Some(i);
        }
        near[i] |= last.is_some_and(|c| c - i <= CONTEXT);
    }
    let mut out = Vec::new();
    let mut more = 0usize;
    let mut skipped = false;
    for (i, (kind, text)) in ops.iter().enumerate() {
        if !near[i] {
            skipped = true;
            continue;
        }
        if out.len() >= MAX_LINES {
            more += 1;
            continue;
        }
        if skipped && !out.is_empty() {
            out.push("…".to_owned());
        }
        skipped = false;
        out.push(format!("{kind}{text}"));
    }
    if more > 0 {
        out.push(format!("… {more} more lines"));
    }
    out.join("\n")
}

fn lcs_ops<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<(char, &'a str)> {
    let (n, m) = (a.len(), b.len());
    let mut t = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            t[at(i, j)] = if a[i] == b[j] {
                t[at(i + 1, j + 1)] + 1
            } else {
                t[at(i + 1, j)].max(t[at(i, j + 1)])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut ops = Vec::new();
    while i < n && j < m {
        if a[i] == b[j] {
            ops.push((' ', a[i]));
            i += 1;
            j += 1;
        } else if t[at(i + 1, j)] >= t[at(i, j + 1)] {
            ops.push(('-', a[i]));
            i += 1;
        } else {
            ops.push(('+', b[j]));
            j += 1;
        }
    }
    ops.extend(a[i..].iter().map(|l| ('-', *l)));
    ops.extend(b[j..].iter().map(|l| ('+', *l)));
    ops
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffs_keep_context_around_changes() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj";
        let new = "a\nb\nc\nd\nE\nf\ng\nh\ni\nj";
        assert_eq!(lines(old, new), " b\n c\n d\n-e\n+E\n f\n g\n h");
        assert_eq!(lines("", "x\ny"), "+x\n+y");
        let d = from_unified("f.rs", "--- a/f.rs\n+++ b/f.rs\n@@ -1 +1 @@\n-a\n+b\n@@ -9 +9 @@\n c\n-d");
        assert_eq!(d.patch, "-a\n+b\n…\n c\n-d");
        assert_eq!(d.stats(), (1, 2));
    }

    #[test]
    fn huge_rewrites_stay_fast_and_capped() {
        let old: String = (0..60_000).map(|i| format!("old {i}\n")).collect();
        let new: String = (0..60_000).map(|i| format!("new {i}\n")).collect();
        let started = std::time::Instant::now();
        let patch = lines(&old, &new);
        assert!(started.elapsed() < std::time::Duration::from_secs(1), "{:?}", started.elapsed());
        assert_eq!(patch.lines().count(), MAX_LINES + 1);
        assert!(patch.ends_with("… 119600 more lines"), "{}", patch.lines().last().unwrap());
    }
}
