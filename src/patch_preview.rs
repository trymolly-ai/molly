//! Bound Git's stdout before Rune computes word pairs or allocates rows. Keep reading
//! past a cut file so later files, errors and the total remain accurate.

use rune_kit::diff::FileDiff;
use std::io::{self, BufRead, BufReader, Read};
use std::time::Instant;

pub const MAX_FILES: usize = 400;
pub const FILE_LINES: usize = 5000;
pub const FILE_BYTES: usize = 512 * 1024;
pub const LINE_BYTES: u64 = 32 * 1024;
const PATCH_BYTES: usize = 8 * 1024 * 1024;
const PATCH_LINES: usize = 60_000;

#[derive(Default)]
pub struct Preview {
    pub files: Vec<FileDiff>,
    pub total: usize,
    pub partial: Vec<String>,
    bytes: usize,
    lines: usize,
}

/// What Changes says of a file it cut short.
pub(crate) fn only_start(path: &str) -> String {
    format!("Only the start of {path} is shown")
}

impl Preview {
    pub fn room(&self) -> bool {
        self.bytes < PATCH_BYTES && self.lines < PATCH_LINES
    }

    pub fn charge(&mut self, bytes: usize, lines: usize) {
        self.bytes += bytes;
        self.lines += lines;
    }

    fn finish_file(&mut self, patch: &mut Vec<u8>, cut: bool) {
        if patch.is_empty() {
            return;
        }
        let parsed = rune_kit::diff::parse(&String::from_utf8_lossy(patch));
        if let Some(file) = parsed.into_iter().next() {
            if cut {
                self.partial.push(only_start(file.path()));
            }
            self.files.push(file);
        }
        patch.clear();
    }
}

fn read(mut source: impl BufRead) -> io::Result<Preview> {
    let mut preview = Preview::default();
    let mut line = Vec::new();
    let mut patch = Vec::new();
    let mut count = 0;
    let mut cut = false;
    let header = memchr::memmem::Finder::new(b"\ndiff --git ");
    loop {
        // Once a file is cut only headers matter. Stay at line boundaries:
        // leave a split header for read_until, even in a one-byte buffer.
        if cut || preview.total > MAX_FILES {
            let buf = source.fill_buf()?;
            if buf.is_empty() {
                break;
            }
            if !buf.starts_with(b"diff --git ") && !b"diff --git ".starts_with(buf) {
                if let Some(n) = header.find(buf).or_else(|| memchr::memrchr(b'\n', buf)) {
                    source.consume(n + 1);
                } else {
                    source.skip_until(b'\n')?;
                }
                continue;
            }
        }
        line.clear();
        let n = source.by_ref().take(LINE_BYTES).read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        let oversize = n == LINE_BYTES as usize && !line.ends_with(b"\n");
        if oversize {
            source.skip_until(b'\n')?;
        }
        if line.starts_with(b"diff --git ") {
            preview.finish_file(&mut patch, cut);
            preview.total += 1;
            count = 0;
            cut = false;
        }
        if preview.total == 0 || preview.total > MAX_FILES || cut {
            continue;
        }
        // Always retain the file header. Once a line is omitted the rest of the file
        // cannot be shown with trustworthy line numbers.
        if count > 0 && (!preview.room() || count >= FILE_LINES || patch.len() + n > FILE_BYTES || oversize) {
            cut = true;
            continue;
        }
        patch.extend_from_slice(&line);
        preview.charge(n, 1);
        cut |= oversize;
        count += 1;
    }
    preview.finish_file(&mut patch, cut);
    Ok(preview)
}

pub fn tracked(dir: &str, revisions: &[&str], scope: &[&str], deadline: Instant) -> Result<Preview, String> {
    let mut cmd = crate::agent::git_command();
    // Git's defaults, said since people set these for their terminal. Up to 3 unchanged lines between
    // changes are shown, though: a line saying they're left out takes as much room.
    cmd.args([
        "-c",
        "diff.autoRefreshIndex=false",
        "-c",
        "diff.suppressBlankEmpty=false",
        "diff",
        "--no-relative",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "-M",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "-U3",
        "--inter-hunk-context=3",
        "--submodule=short",
    ])
    .args(revisions)
    .arg("--")
    .args(scope)
    .current_dir(dir)
    .env("GIT_OPTIONAL_LOCKS", "0")
    .env_remove("GIT_INDEX_FILE");
    for _ in 0..crate::git_process::TRIES {
        let (status, preview) =
            crate::git_process::run_streaming(&mut cmd, deadline, |stdout| read(BufReader::new(stdout)))?;
        if status.success() {
            return Ok(preview);
        }
        if !crate::git_process::crashed(status) {
            break;
        }
    }
    Err("Couldn’t read the Git patch.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    // 4cc90a5. A line exactly at the byte limit includes its newline.
    proptest::proptest! {
        #[test]
        fn truncation_is_local_to_each_file(
            offsets in proptest::collection::vec(-3isize..4, 1..9), chunk in 7..2048usize
        ) {
            let mut patch = String::new();
            for (i, offset) in offsets.iter().enumerate() {
                let len = LINE_BYTES as isize + offset - 2;
                let body = "x".repeat(len as usize);
                patch.push_str(&format!("diff --git a/f{i} b/f{i}\n--- a/f{i}\n+++ b/f{i}\n@@ -0,0 +1,2 @@\n+{body}\n+last\n"));
            }
            let result = read(BufReader::with_capacity(chunk, patch.as_bytes())).unwrap();
            assert_eq!(result.total, offsets.len());
            assert_eq!(result.files.len(), offsets.len());
            assert_eq!(result.partial.len(), offsets.iter().filter(|&&n| n > 0).count());
            for (i, file) in result.files.iter().enumerate() {
                assert_eq!(file.path(), format!("f{i}"));
                assert_eq!(file.additions(), if offsets[i] > 0 { 0 } else { 2 });
            }
        }
    }

    #[test]
    fn huge_lines_and_file_counts_preserve_the_next_file_and_real_total() {
        let mut patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -0,0 +1,2 @@\n+small\n+".to_owned();
        patch.push_str(&"x".repeat(2_000_000));
        patch.push('\n');
        for i in 0..MAX_FILES + 30 {
            patch.push_str(&format!("diff --git a/f{i} b/f{i}\n--- a/f{i}\n+++ b/f{i}\n@@ -0,0 +1 @@\n+ok\n"));
        }
        let p = read(BufReader::with_capacity(31, patch.as_bytes())).unwrap();
        assert_eq!(p.files.len(), MAX_FILES);
        assert_eq!(p.total, MAX_FILES + 31);
        assert_eq!(p.partial.len(), 1);
        assert_eq!(p.files[0].additions(), 1);
        assert_eq!(p.files[1].path(), "f0");
        assert_eq!(p.files[1].additions(), 1);
        assert!(p.bytes < 100_000);
    }
}

#[test]
#[ignore = "manual large patch timing"]
fn measure_large_patch() {
    let body = "+a line of source text\n".repeat(500_000);
    let patch = format!(
        "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -0,0 +1,500000 @@\n{body}diff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -0,0 +1 @@\n+last\n"
    );
    let mut samples = Vec::new();
    for _ in 0..11 {
        let start = std::time::Instant::now();
        let preview = read(BufReader::new(patch.as_bytes())).unwrap();
        samples.push(start.elapsed().as_micros());
        assert_eq!((preview.total, preview.partial.len(), preview.files[1].additions()), (2, 1, 1));
    }
    samples.sort_unstable();
    eprintln!("500k-line patch us median {} p90 {}", samples[5], samples[9]);
}
