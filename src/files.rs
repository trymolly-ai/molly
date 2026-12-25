//! The Files tab's work: the folder tree, an index of every file for the filter, and the open
//! file's preview. Disk reads beyond one folder level run as background jobs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use rune::TextEdit;

use crate::state::{Molly, RailTab, Route};

/// Most files the filter searches (the index of a very large tree stops here).
pub const INDEX_LIMIT: usize = 50_000;
/// Most matches the filter lists.
pub const MATCH_LIMIT: usize = 200;

/// The file open in the Files tab.
pub struct Preview {
    pub path: String,
    pub name: String,
    /// Its folder, relative to the workspace (empty at the root).
    pub dir: String,
    pub edit: TextEdit,
    pub state: PreviewState,
    /// The line a link pointed at (from 1): the caret starts there and the line is lit.
    pub line: Option<usize>,
    /// The line asked for, whether or not the file has it.
    asked: Option<usize>,
    /// A line of the part shown, once earlier or later lines were asked for.
    page: Option<usize>,
    /// The line to bring back into view in that part.
    place: Option<usize>,
    /// Its changed lines, first and how many, when it was opened for what changed.
    changed: Option<Vec<(usize, usize)>>,
    /// Which of the file's lines `edit` holds.
    pub first: usize,
    pub total: Option<usize>,
    pub shortened: bool,
    /// The version on disk that shows, and how many came before it.
    stamp: Option<crate::file_kinds::Stamp>,
    pub version: u8,
    pub kind: crate::file_kinds::FileKind,
    /// What draws the file: itself, a converted copy, or a Quick Look thumbnail.
    pub image: Option<String>,
    /// The picture's size in pixels, when macOS reports it.
    pub pixels: Option<(u32, u32)>,
    pub bytes: Option<u64>,
    /// An SVG shows its source instead of the picture.
    pub show_code: bool,
}

/// The lines of the file at `path` that differ from its last commit, each run as its first line
/// and how many. Where lines were only taken out, none. A file that's new all through has none:
/// marking every line would say nothing.
fn changed_lines(path: &Path) -> Vec<(usize, usize)> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return Vec::new() };
    let mut git = crate::agent::git_command();
    git.args(["diff", "HEAD", "--unified=0", "--no-color", "--no-ext-diff", "--no-textconv", "--"])
        .arg(Path::new(".").join(name))
        .current_dir(dir)
        .env("GIT_OPTIONAL_LOCKS", "0");
    let Ok(out) = crate::git_process::run(&mut git) else { return Vec::new() };
    if !out.status.success() {
        return Vec::new();
    }
    changed_in(&String::from_utf8_lossy(&out.stdout))
}

fn changed_in(patch: &str) -> Vec<(usize, usize)> {
    if patch.lines().take_while(|l| !l.starts_with("@@")).any(|l| l == "--- /dev/null") {
        return Vec::new();
    }
    patch
        .lines()
        .filter_map(|l| l.strip_prefix("@@ -"))
        .filter_map(|l| {
            let new = l.split_once(" +")?.1.split(' ').next()?;
            let (first, count) = new.split_once(',').unwrap_or((new, "1"));
            Some((first.parse::<usize>().ok()?.max(1), count.parse().ok()?))
        })
        .collect()
}

/// `--scene review-file`: a changed file, opened from the answer that names it.
pub fn changed_scene(s: &mut Molly, path: &str, text: &str, changed: Vec<(usize, usize)>) {
    s.rail_tree_root = s.workspace_root();
    let path = &format!("{}/{path}", s.workspace_root().unwrap_or_default());
    s.open_rail_file(path);
    // What reading it from this machine would say is dropped.
    s.rail_preview_req += 1;
    if !s.rail.is_open() {
        s.rail.toggle();
    }
    s.rail_tab = RailTab::Files;
    s.rail_alone = Some(path.to_owned());
    if let Some(p) = &mut s.rail_preview {
        (p.edit, p.state, p.changed) = (TextEdit::new(text), PreviewState::Text { missing_line: None }, Some(changed));
        p.total = Some(text.lines().count());
    }
    s.load_file_diff();
}

impl Preview {
    /// The lines to mark as changed.
    pub fn marked(&self) -> impl Iterator<Item = u32> + '_ {
        self.changed.iter().flatten().flat_map(|(first, count)| *first..first + count).map(|n| n as u32)
    }

    /// Whether the viewer draws the file as a picture rather than as text.
    pub fn shows_picture(&self) -> bool {
        self.image.is_some() && (self.edit.text.is_empty() || !self.show_code)
    }

    /// `PNG image · 1200 × 800 · 240 KB`, as far as it's known.
    pub fn summary(&self) -> String {
        let mut parts = vec![self.kind.label(&self.name)];
        if let Some((w, h)) = self.pixels {
            parts.push(format!("{w} × {h}"));
        }
        if let Some(bytes) = self.bytes {
            parts.push(crate::file_kinds::size_label(bytes));
        }
        parts.join(" · ")
    }

    /// The last line shown.
    pub fn last(&self) -> usize {
        self.first + self.edit.text.lines().count().saturating_sub(1)
    }

    pub fn has_earlier(&self) -> bool {
        self.first > 1
    }

    pub fn has_later(&self) -> bool {
        self.total.is_none_or(|total| total > self.last())
    }

    /// What the preview leaves out, or that the line asked for isn't there.
    pub fn note(&self) -> Option<String> {
        use crate::file_kinds::grouped;
        let PreviewState::Text { missing_line } = self.state else { return None };
        let last = self.last();
        let missing = missing_line.map(|n| match self.total {
            Some(_) => format!("No line {} in this file", grouped(n)),
            None => format!("Line {} is too far into this file to show", grouped(n)),
        });
        let part = (self.first > 1 || self.total != Some(last)).then(|| {
            let lines = format!("Lines {}–{}", grouped(self.first), grouped(last));
            self.total.map_or_else(
                || format!("{lines} of a very large file"),
                |total| format!("{lines} of {}", grouped(total)),
            )
        });
        let shortened = self.shortened.then(|| "Long lines are shortened".to_owned());
        let parts: Vec<String> = [missing, part, shortened].into_iter().flatten().collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

impl Preview {
    /// Takes what was read of the file, with the caret on the line asked for.
    fn show(&mut self, loaded: crate::file_kinds::Loaded) {
        use crate::file_kinds::Read;
        self.kind = loaded.kind;
        self.bytes = loaded.bytes;
        self.stamp = loaded.stamp;
        (self.image, self.pixels) = (None, None);
        let part = match loaded.read {
            Read::Visual { image, text, pixels } => {
                (self.image, self.pixels) = (image, pixels);
                // A link to a line of an SVG opens its source.
                self.show_code = self.asked.is_some();
                self.state = PreviewState::Visual;
                text
            }
            Read::Text(part) => Some(part),
            Read::Unreadable(why) => {
                self.state = PreviewState::Failed(why);
                None
            }
        };
        self.line = self.asked.filter(|l| part.as_ref().is_some_and(|p| p.has(*l)));
        if part.is_some() {
            self.state =
                PreviewState::Text { missing_line: self.asked.filter(|_| self.line.is_none() && self.page.is_none()) };
        }
        let part = part.unwrap_or_default();
        (self.first, self.total, self.shortened) = (part.first.max(1), part.total, part.shortened);
        self.edit = TextEdit::new(part.text);
        if let Some(l) = self.line {
            self.edit.set_caret(line_start(&self.edit.text, l + 1 - self.first));
        }
    }
}

/// Keeps the Files tab in step with the disk, and with the folder in view.
#[derive(Default)]
pub struct FilesWatch {
    /// The list of files may be out of date: it's read again once someone looks for a file.
    pub stale: bool,
    /// The filter or an @ mention was in use at the last poll.
    looking: bool,
    /// Reads on their way.
    listing: bool,
    checking: bool,
    /// The file (and the line asked for) that was open in each folder left.
    open: std::collections::HashMap<String, (String, Option<usize>)>,
    /// Comments not sent yet, by file.
    pub notes: std::collections::HashMap<String, crate::files_note::FileNote>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PreviewState {
    Loading,
    Text {
        missing_line: Option<usize>,
    },
    /// A picture, or a file with no view of its own (an archive, audio, a binary), shown by what
    /// it is and what opens it.
    Visual,
    Failed(&'static str),
}

/// Every file under `root`, relative: git's list when it's a repository (tracked and untracked,
/// ignoring what `.gitignore` ignores), else a walk that skips the usual build folders.
fn index_files(root: &Path) -> (Vec<String>, Option<&'static str>) {
    let mut files = Vec::new();
    let issue = list_files(root, "", 0, &mut files);
    files.sort_unstable();
    (files, issue)
}

/// Adds the files under `root` to `files`, each after `prefix`.
fn list_files(root: &Path, prefix: &str, depth: usize, files: &mut Vec<String>) -> Option<&'static str> {
    let mut issue = None;
    if let Some(listed) = git_files(root) {
        for rel in listed {
            if files.len() >= INDEX_LIMIT {
                break;
            }
            let rel = rel.trim_end_matches('/');
            let path = root.join(rel);
            // Git still lists a deleted file until that's staged.
            let Ok(kind) = std::fs::symlink_metadata(&path).map(|m| m.file_type()) else { continue };
            if kind.is_dir() {
                // A repository inside this one, or a submodule (one that isn't set up is empty).
                if depth < 8 && path.join(".git").exists() {
                    issue = list_files(&path, &format!("{prefix}{rel}/"), depth + 1, files).or(issue);
                }
            } else if kind.is_file() || path.is_file() {
                files.push(format!("{prefix}{rel}"));
            }
        }
        return issue;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            issue = Some(if dir == root {
                "Can’t read this folder. Check its location and permissions."
            } else {
                "Some folders couldn’t be searched. Check their permissions."
            });
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name();
            if crate::state::hidden_from_tree(&name.to_string_lossy()) {
                continue;
            }
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(p),
                // A link to a folder isn't followed: it may lead back here.
                Ok(t) if t.is_file() || t.is_symlink() && p.is_file() => {
                    if let Ok(rel) = p.strip_prefix(root) {
                        // With /, as git lists them, on Windows too.
                        files
                            .push(format!("{prefix}{}", rel.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")));
                    }
                }
                _ => {}
            }
            if files.len() >= INDEX_LIMIT {
                return issue;
            }
        }
    }
    issue
}

/// Git's list for `root`. `None` when it isn't in a repository, or git lists nothing: that's
/// also its answer for a folder that the repository around it ignores.
fn git_files(root: &Path) -> Option<Vec<String>> {
    let mut git = crate::agent::git_command();
    git.args(["ls-files", "--cached", "--others", "--exclude-standard", "-z"]).current_dir(root);
    if !crate::trust::lets_git_run(&git) {
        return None;
    }
    let out = git.stdin(Stdio::null()).stderr(Stdio::null()).output().ok().filter(|o| o.status.success())?;
    let mut files: Vec<String> = out
        .stdout
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    files.sort_unstable();
    // A file in a merge conflict is listed once for each side.
    files.dedup();
    (!files.is_empty()).then_some(files)
}

/// `text` for comparing: lowercase, and with accents and letters joined the same way whether
/// they were typed or came from a file name (macOS can store `é` as `e` and an accent).
fn fold(text: &str) -> String {
    let lower = text.to_lowercase();
    if lower.is_ascii() {
        return lower;
    }
    icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize(&lower).into_owned()
}

/// Immutable for one checkout scan. The worker folds names and orders by the
/// two tie-breakers once. Files and @ mentions share the last ranked page.
#[derive(Default)]
pub struct FileIndex {
    paths: Vec<String>,
    ranked: Vec<(usize, String, usize)>,
    page: std::cell::RefCell<(String, Vec<usize>, usize)>,
    /// The last [`Self::search`] that needed slips forgiven.
    near: std::cell::RefCell<(String, Vec<usize>)>,
    /// The paths of each file name, for an answer that names one.
    names: HashMap<String, Vec<usize>>,
}

impl FromIterator<String> for FileIndex {
    fn from_iter<T: IntoIterator<Item = String>>(files: T) -> Self {
        let paths: Vec<_> = files.into_iter().collect();
        let mut ranked: Vec<_> = paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let lower = fold(path);
                let name = lower.rfind('/').map_or(0, |at| at + 1);
                (i, lower, name)
            })
            .collect();
        ranked.sort_unstable_by_key(|&(i, _, _)| (paths[i].len(), &paths[i]));
        let mut names: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, path) in paths.iter().enumerate() {
            names.entry(split_path(path).0.to_owned()).or_default().push(i);
        }
        Self { paths, ranked, names, ..Default::default() }
    }
}

impl FileIndex {
    pub fn len(&self) -> usize {
        self.paths.len()
    }
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The one file `path` names, by its whole path or the end of it.
    pub fn named(&self, path: &str) -> Option<&str> {
        let all = self.names.get(split_path(path).0)?;
        crate::reply_links::only(all.iter().map(|&i| self.paths[i].as_str()), path)
    }

    pub fn mentions(&self, query: &str) -> Vec<String> {
        if query.is_empty() {
            return self.paths.iter().take(8).cloned().collect();
        }
        self.search_page(query).0.into_iter().map(str::to_owned).collect()
    }

    pub fn search_page(&self, query: &str) -> (Vec<&str>, usize) {
        let q = fold(query.trim());
        if q.is_empty() {
            return (Vec::new(), 0);
        }
        let mut page = self.page.borrow_mut();
        if page.0 != q {
            let finders: Vec<_> = q.split_whitespace().map(memchr::memmem::Finder::new).collect();
            let has = |text: &[u8]| finders.iter().all(|f| f.find(text).is_some());
            let mut buckets = [Vec::new(), Vec::new(), Vec::new()];
            let mut total = 0;
            for (id, path, name) in &self.ranked {
                let bytes = path.as_bytes();
                let rank = if bytes[*name..].starts_with(q.as_bytes()) {
                    0
                } else if has(&bytes[*name..]) {
                    1
                } else if has(bytes) {
                    2
                } else {
                    continue;
                };
                total += 1;
                if buckets[rank].len() < MATCH_LIMIT {
                    buckets[rank].push(*id);
                }
            }
            *page = (q, buckets.into_iter().flatten().take(MATCH_LIMIT).collect(), total);
        }
        (page.1.iter().map(|&i| self.paths[i].as_str()).collect(), page.2)
    }

    /// [`Self::search_page`], or when no path has `query`, the files whose names nearly do.
    pub fn search(&self, query: &str) -> (Vec<&str>, usize) {
        let exact = self.search_page(query);
        if exact.1 > 0 {
            return exact;
        }
        let q = fold(query.trim());
        let wanted = crate::fuzzy::Query::new(&q);
        if !wanted.forgives() {
            return exact;
        }
        let mut near = self.near.borrow_mut();
        if near.0 != q {
            let ids = self
                .ranked
                .iter()
                .filter(|(_, path, name)| wanted.nearly(&path[*name..], ""))
                .map(|(id, _, _)| *id)
                .take(MATCH_LIMIT)
                .collect();
            *near = (q, ids);
        }
        (near.1.iter().map(|&i| self.paths[i].as_str()).collect(), near.1.len())
    }
}

/// `path`'s file name and its folder, for a row.
pub fn split_path(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some((dir, name)) => (name, dir),
        None => (path, ""),
    }
}

/// Where a link in a reply leads.
#[derive(Debug, PartialEq)]
pub enum LinkTarget {
    /// A web page, a mail address or another app's link: opened as any link is.
    External(String),
    /// A file on this machine, with the line (and column) the link points at, counted from 1.
    File { path: PathBuf, line: Option<usize>, col: Option<usize> },
    /// Nothing to open: an empty link, a link within the page, or a relative path in a chat
    /// with no folder to resolve it against.
    Unresolved,
}

/// A link's scheme (`https`, `mailto`), when it has one. `src/a.rs:12` and `C:\a.rs` have none.
fn scheme(href: &str) -> Option<&str> {
    let (name, rest) = href.split_once(':')?;
    let mut chars = name.chars();
    let starts = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    if !starts || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    // A Windows drive (`C:\`, `C:/`), or a file's position (`a.rs:12`), isn't a scheme.
    if name.len() == 1 && rest.starts_with(['/', '\\']) {
        return None;
    }
    if !rest.is_empty() && rest.split(':').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    Some(name)
}

/// A number of 1 or more.
fn position(s: &str) -> Option<usize> {
    s.parse::<usize>().ok().filter(|n| *n > 0)
}

/// `path:line` or `path:line:col` split into its parts.
pub(crate) fn split_position(path: &str) -> (&str, Option<usize>, Option<usize>) {
    let is_num = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let Some((head, last)) = path.rsplit_once(':').filter(|(h, l)| !h.is_empty() && is_num(l)) else {
        return (path, None, None);
    };
    match head.rsplit_once(':').filter(|(h, l)| !h.is_empty() && is_num(l)) {
        Some((file, line)) => (file, position(line), position(last)),
        None => (head, position(last), None),
    }
}

/// A `#L12` or `#L12C3` fragment (GitHub's way of pointing at a line).
fn fragment_position(fragment: &str) -> Option<(usize, Option<usize>)> {
    let rest = fragment.strip_prefix(['L', 'l'])?;
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let n = digits(rest);
    let line = position(&rest[..n])?;
    let col = rest[n..].strip_prefix(['C', 'c']).and_then(|c| position(&c[..digits(c)]));
    Some((line, col))
}

/// `a/./b/../c` as `a/c`, without touching the disk.
fn tidy(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Where a link in a reply leads: web, mail and other apps' links go out as they are; a
/// `file://` link, an absolute, `~/` or relative path (with an optional `:line[:col]` or `#L12`)
/// is a file, relative ones resolved against the chat's `folder`. Reads nothing from disk.
pub fn resolve_link(href: &str, folder: Option<&Path>, home: Option<&Path>) -> LinkTarget {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return LinkTarget::Unresolved;
    }
    let file_url = href.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("file:"));
    let raw = if file_url {
        let rest = &href[5..];
        let rest = match rest.strip_prefix("//") {
            Some(r) => r.strip_prefix("localhost").unwrap_or(r),
            None => rest,
        };
        // `file:///C:/a.rs` names `C:/a.rs`.
        let b = rest.as_bytes();
        if b.len() > 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' { &rest[1..] } else { rest }
    } else {
        if scheme(href).is_some() {
            return LinkTarget::External(href.to_owned());
        }
        href
    };
    let (raw, fragment) = match raw.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (raw, None),
    };
    let raw = raw.split_once('?').map_or(raw, |(p, _)| p);
    let decoded = crate::percent::decode(raw);
    let (path, mut line, mut col) = split_position(&decoded);
    if line.is_none()
        && let Some((l, c)) = fragment.and_then(fragment_position)
    {
        (line, col) = (Some(l), c);
    }
    if path.is_empty() {
        return LinkTarget::Unresolved;
    }
    let full = if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        match home {
            Some(h) => h.join(rest),
            None => return LinkTarget::Unresolved,
        }
    } else if Path::new(path).is_absolute() || path.starts_with('/') {
        PathBuf::from(path)
    } else {
        match folder {
            Some(f) => f.join(path),
            None => return LinkTarget::Unresolved,
        }
    };
    LinkTarget::File { path: tidy(&full), line, col }
}

/// Said of a link to a file that isn't there, or isn't Molly's to look for.
const NOT_HERE: &str = "That file isn't in this chat's folder";

/// The byte where 1-based `line` starts in `text` (its end when it has fewer lines).
fn line_start(text: &str, line: usize) -> usize {
    if line <= 1 {
        return 0;
    }
    text.match_indices('\n').nth(line - 2).map_or(text.len(), |(i, _)| i + 1)
}

impl Molly {
    pub(crate) fn files_shown(&self) -> bool {
        matches!(self.route, Route::Chat) && self.rail.is_open() && self.rail_tab == RailTab::Files
    }

    /// Follows the folder in view, and rereads the list of files when it may be out of date and
    /// the filter, ⌘K or an @ mention in the composer uses it.
    pub fn sync_files(&mut self) -> bool {
        if self.route != Route::Chat {
            return false;
        }
        // The tree and the open file keep their places while their drive is away.
        if self.tools_away().is_some() && self.rail_tree_root == self.tools_folder() {
            return false;
        }
        if self.rail_tree_root != self.workspace_root() {
            self.change_files_root();
            return true;
        }
        // Fixture scenes bring their own list.
        if rune::is_headless() {
            return false;
        }
        let looking = self.files_shown() && !self.files_filter.text.trim().is_empty()
            || !self.mention_off && crate::pages::composer::mention_query(self).is_some()
            || self.overlay == Some(crate::state::Overlay::CommandPalette)
                && !self.palette_query.text.trim().is_empty();
        let was = std::mem::replace(&mut self.files_watch.looking, looking);
        self.files_watch.stale |= looking && !was;
        if looking && self.files_watch.stale && !self.files_watch.listing {
            self.read_files_index();
        }
        false
    }

    /// Shows the folder now in view: its tree and files, and the file that was open in it when
    /// it was left.
    pub(crate) fn change_files_root(&mut self) {
        let root = self.workspace_root();
        // A file already opened from the new folder stays.
        let keep = self.rail_tree_root.is_none()
            && self
                .rail_preview
                .as_ref()
                .is_some_and(|p| root.as_deref().is_some_and(|r| Path::new(&p.path).starts_with(r)));
        if !keep {
            self.rail_preview_req += 1;
            let open = self.rail_preview.take().map(|p| (p.path, p.asked));
            if let Some(left) = self.rail_tree_root.clone() {
                match open {
                    Some(open) => self.files_watch.open.insert(left, open),
                    None => self.files_watch.open.remove(&left),
                };
            }
        }
        self.files_index.clear();
        self.expanded_dirs.clear();
        self.rebuild_rail_tree();
        self.refresh_files_index();
        if !keep
            && let Some((path, line)) = root.and_then(|r| self.files_watch.open.get(&r).cloned())
            && Path::new(&path).is_file()
        {
            self.open_rail_file_at(&path, line);
        }
    }

    /// Rereads the list of every file under the folder in view, for the filter.
    pub fn refresh_files_index(&mut self) {
        self.files_index_issue = None;
        self.files_indexing = self.read_files_index();
    }

    /// `refresh_files_index`, with the list there is staying in use until the new one lands.
    fn read_files_index(&mut self) -> bool {
        self.files_index_req += 1;
        let req = self.files_index_req;
        self.files_watch.stale = false;
        let Some(root) = self.workspace_root() else {
            self.files_index.clear();
            self.files_watch.listing = false;
            return false;
        };
        self.files_watch.listing = true;
        self.files_indexing |= self.files_index.is_empty();
        let spawned = self.try_spawn_job(move || {
            let (files, issue) = index_files(Path::new(&root));
            let files = files.into_iter().collect();
            Box::new(move |s: &mut Molly| {
                if s.files_index_req == req {
                    s.files_watch.listing = false;
                    s.files_indexing = false;
                    s.files_index = files;
                    s.files_index_issue = issue;
                }
            })
        });
        if !spawned {
            self.files_watch.listing = false;
            self.files_index_issue = Some("Couldn’t list this folder’s files. Try again.");
        }
        self.files_watch.listing
    }

    /// Rereads the tree and the open file, if it changed on disk.
    pub(crate) fn refresh_files_view(&mut self) {
        self.rebuild_rail_tree();
        self.refresh_rail_preview();
    }

    /// Shows the open file as it is on disk now, keeping the place, the selection and a comment
    /// being written. Does nothing while the file is the version already shown.
    pub(crate) fn refresh_rail_preview(&mut self) {
        let Some(p) = self.rail_preview.as_ref().filter(|p| p.state != PreviewState::Loading) else { return };
        if self.files_watch.checking {
            return;
        }
        let (path, shown, page, req) = (PathBuf::from(&p.path), p.stamp, p.page, self.rail_preview_req);
        let line = page.or(p.asked);
        let marked = p.changed.is_some();
        self.files_watch.checking = true;
        if !self.try_spawn_job(move || {
            use crate::file_kinds::{Read, read, stamp};
            let loaded = (shown.is_none() || stamp(&path) != shown).then(|| {
                let loaded = read(&path, line);
                if !matches!(loaded.read, Read::Unreadable(_)) || shown.is_none() {
                    return loaded;
                }
                // Many editors save by swapping the file, which leaves a moment without one.
                std::thread::sleep(std::time::Duration::from_millis(100));
                read(&path, line)
            });
            let changed = loaded.as_ref().filter(|_| marked).map(|_| changed_lines(&path));
            Box::new(move |s: &mut Molly| {
                s.files_watch.checking = false;
                let same = s.rail_preview_req == req && s.rail_preview.as_ref().is_some_and(|p| p.page == page);
                if let Some(loaded) = loaded.filter(|_| same) {
                    if let Some(p) = &mut s.rail_preview {
                        p.changed = changed;
                    }
                    s.show_newer_file(loaded);
                }
            })
        }) {
            self.files_watch.checking = false;
        }
    }

    /// Moves the part of a long file that shows back or on, keeping the line at that end in view.
    pub fn show_file_part(&mut self, earlier: bool) {
        use crate::file_kinds::{PREVIEW_LINES, Read, read};
        let Some(p) = &self.rail_preview else { return };
        let (first, last) = (p.first, p.last());
        let (line, place) = if earlier {
            // The first lines are read from the top, which would skip some when `first` is far past them.
            let least = if first > PREVIEW_LINES + 1 { PREVIEW_LINES + 1 } else { 1 };
            (first.saturating_sub(((last + 1 - first) / 3).max(1)).max(least), first)
        } else {
            (last + 1, last)
        };
        let (path, req) = (PathBuf::from(&p.path), self.rail_preview_req);
        self.spawn_job(move || {
            let loaded = read(&path, Some(line));
            Box::new(move |s: &mut Molly| {
                if s.rail_preview_req != req {
                    return;
                }
                let part = match &loaded.read {
                    Read::Text(part) | Read::Visual { text: Some(part), .. } => part,
                    _ => return s.refresh_rail_preview(),
                };
                let found = part.has(line);
                if !found && part.total.is_none() {
                    return s.notify("This file is too large to show more of it.");
                }
                let place = found.then(|| place.clamp(part.first, part.last()));
                let Some(p) = &mut s.rail_preview else { return };
                (p.page, p.place) = (found.then_some(line), place);
                s.show_newer_file(loaded);
                s.rail_reveal_line = true;
            })
        });
    }

    fn show_newer_file(&mut self, loaded: crate::file_kinds::Loaded) {
        let Some(p) = &mut self.rail_preview else { return };
        let before = (std::mem::take(&mut p.edit.text), p.state, p.first, p.total);
        let show_code = p.show_code;
        p.version = p.version.wrapping_add(1);
        p.show(loaded);
        p.show_code = show_code;
        if before == (p.edit.text.clone(), p.state, p.first, p.total) {
            return;
        }
        // Another part of a long file: a cursor left behind in the last one has no place here.
        let left = p.first != before.2
            && self.files_diff.cursor().is_some_and(|c| !(p.first..=p.last()).contains(&(c.at.line as usize)));
        let place = self.files_diff.place();
        self.load_file_diff();
        self.files_diff.set_selection(None);
        self.files_diff.put_back(place);
        if left {
            self.files_diff.set_cursor(None);
        }
    }

    /// Opens `file_path` in the viewer (read in the background).
    pub fn open_rail_file(&mut self, file_path: &str) {
        self.open_rail_file_at(file_path, None);
    }

    /// Opens `file_path` in the viewer at `line` (from 1), which shows lit once it's read.
    pub fn open_rail_file_at(&mut self, file_path: &str, line: Option<usize>) {
        self.open_rail_file_for(file_path, line, false);
    }

    /// `changes`: with its changed lines marked, and at the first of them.
    fn open_rail_file_for(&mut self, file_path: &str, line: Option<usize>, changes: bool) {
        let path = file_path.to_owned();
        let root = self.workspace_root().unwrap_or_default();
        self.rail_preview_req += 1;
        let req = self.rail_preview_req;
        let p = Path::new(&path);
        self.rail_reveal_line = false;
        if std::mem::take(&mut self.browsing_compact_tree) {
            // The pressed row goes away with the tree; this brings the tree back.
            self.pending_focus = Some("files-tree-toggle");
        }
        // A comment box nothing was typed in closes with the file.
        self.file_note.take_if(|n| n.edit.text.trim().is_empty());
        self.rail_preview = Some(Preview {
            name: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone()),
            dir: p
                .parent()
                .and_then(|d| d.strip_prefix(&root).ok())
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: path.clone(),
            edit: TextEdit::default(),
            state: PreviewState::Loading,
            line: None,
            asked: line,
            page: None,
            place: None,
            changed: None,
            first: 1,
            total: None,
            shortened: false,
            stamp: None,
            version: 0,
            kind: crate::file_kinds::FileKind::of(&path),
            image: None,
            pixels: None,
            bytes: None,
            show_code: false,
        });
        self.load_file_diff();
        self.spawn_job(move || {
            let changed = changes.then(|| changed_lines(Path::new(&path)));
            let first = changed.as_ref().and_then(|c| c.first()).map(|c| c.0);
            let loaded = crate::file_kinds::read(Path::new(&path), line.or(first));
            Box::new(move |s: &mut Molly| {
                if s.rail_preview_req != req {
                    return;
                }
                if s.workspace_root().unwrap_or_default() != root {
                    s.rail_preview = None;
                    return;
                }
                let Some(preview) = &mut s.rail_preview else { return };
                preview.show(loaded);
                preview.changed = changed;
                if line.is_none()
                    && let Some(first) = first
                {
                    (preview.page, preview.place) =
                        ((first > crate::file_kinds::PREVIEW_LINES).then_some(first), Some(first));
                }
                s.rail_reveal_line = preview.line.is_some() || preview.place.is_some();
                s.load_file_diff();
            })
        });
    }

    /// Opens a file the agent changed beside its chat: a page as a page, anything else in Files.
    pub fn show_changed_file(&mut self, path: &str, tx: &mut rune::Tx) {
        if !Path::new(path).is_file() {
            return self.notify(crate::pages::attachments::FILE_GONE);
        }
        if crate::board::design::is_page_file(path.as_ref()) {
            return self.open_file(path, tx);
        }
        self.show_in_files(Path::new(path), None, true, tx);
    }

    fn show_in_files(&mut self, path: &Path, line: Option<usize>, changes: bool, tx: &mut rune::Tx) {
        self.route = Route::Chat;
        // Whoever has the tools open keeps them. Opened for a file, the panel is about that file.
        self.rail_alone =
            (!self.rail.is_open() || self.file_alone().is_some()).then(|| path.to_string_lossy().into_owned());
        if !self.rail.is_open() {
            self.rail.toggle();
        }
        self.rail_tab = RailTab::Files;
        // The tree follows the chat's folder first, so it doesn't drop the file opened next.
        self.sync_files();
        self.open_rail_file_for(&path.to_string_lossy(), line, changes);
        self.reveal_rail_line(tx);
    }

    /// The file the panel shows on its own, without the tools: one an answer opened it for.
    pub fn file_alone(&self) -> Option<&Preview> {
        self.rail_preview.as_ref().filter(|p| {
            self.rail_tab == RailTab::Files && self.rail_alone.as_ref() == Some(&p.path) && self.tools_away().is_none()
        })
    }

    /// The tree of files, beside the open one or in its place where there's no room for both.
    pub fn show_file_tree(&mut self) {
        (self.files_tree_open, self.browsing_compact_tree) = (true, true);
        self.pending_focus = Some("files-filter");
    }

    /// The panel's own key and shortcut: its tools, whatever file it last showed alone.
    pub fn toggle_tools(&mut self) {
        if !self.rail.is_open() {
            self.rail_alone = None;
        }
        self.rail.toggle();
    }

    /// Opens a link in chat `thread_id`'s reply: a file on this machine in the Files tab, at the
    /// line it names, and a page the agent made as a page; web, mail and other apps' links as links
    /// open.
    pub fn open_reply_link(&mut self, thread_id: usize, href: &str, tx: &mut rune::Tx) {
        let folder = self.chat_folder(thread_id).or_else(|| self.chat_folder_path(thread_id));
        let folder = folder.as_deref().map(Path::new);
        let message = match resolve_link(href, folder, rune::dirs::home().as_deref()) {
            LinkTarget::External(url) => return self.open_link(&url, tx),
            LinkTarget::File { path, .. } if crate::other_computers::outside(&path, folder) => NOT_HERE,
            LinkTarget::File { path, line: None, .. } if self.made_page(thread_id, &path) => {
                return self.open_file(&path.to_string_lossy(), tx);
            }
            LinkTarget::File { path, line, .. } if path.is_file() => return self.show_in_files(&path, line, false, tx),
            LinkTarget::File { .. } => NOT_HERE,
            // A link within the reply (`#usage`) has nowhere to go.
            LinkTarget::Unresolved if href.trim().is_empty() || href.trim_start().starts_with('#') => return,
            LinkTarget::Unresolved => "This chat has no folder to find that file in",
        };
        self.toast = Some(crate::state::Toast { message: message.into(), undo: false, open_chat: None, offer: None });
    }

    /// Brings the open file's linked line, or the place `show_file_part` keeps, into view once it
    /// has been read and is on screen (called each poll, since the read finishes in the background).
    pub fn reveal_rail_line(&mut self, tx: &mut rune::Tx) {
        if self.files_shown()
            && self.rail_preview.is_some()
            && std::mem::take(&mut self.rail_reveal_line)
            && let Some(n) = self.rail_preview.as_mut().and_then(|p| p.place.take().or(p.line))
        {
            self.files_diff.scroll_to_line(0, rune_kit::diff::LineRef::new(rune_kit::diff::Side::New, n as u32), tx);
        }
    }

    /// Opens a file ⌘K found in the Files tab, from whatever page is showing.
    pub fn show_indexed_file(&mut self, rel: &str) {
        if matches!(self.route, Route::Settings(_)) {
            self.leave_settings();
        }
        self.route = Route::Chat;
        self.overlay = None;
        self.rail_alone = None;
        if !self.rail.is_open() {
            self.rail.toggle();
        }
        self.rail_tab = RailTab::Files;
        self.sync_files();
        self.open_indexed_file(rel);
    }

    /// Opens a file from the filter's matches (relative to the folder in view).
    pub fn open_indexed_file(&mut self, rel: &str) {
        if let Some(root) = self.workspace_root() {
            // Explorer finds nothing at a path with both kinds of slash.
            let rel = rel.replace('/', std::path::MAIN_SEPARATOR_STR);
            let path = Path::new(&root).join(rel).to_string_lossy().into_owned();
            self.open_rail_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    proptest::proptest! {
        #[test]
        fn cached_pages_match_full_ranking_across_query_changes(
            paths in proptest::collection::vec("[aİéA/文.]{1,14}", 0..350)
        ) {
            let mut index: FileIndex = paths.iter().cloned().collect();
            for query in ["a", " A ", "İ", "文", "/", "a"] {
                let q = query.trim().to_lowercase();
                let mut matches: Vec<_> = paths.iter().filter_map(|p| {
                    let lower = p.to_lowercase();
                    let name = split_path(&lower).0;
                    lower.contains(&q).then_some((!name.contains(&q), !name.starts_with(&q), p.len(), p.as_str()))
                }).collect();
                matches.sort_unstable();
                let page = matches.iter().take(MATCH_LIMIT).map(|m| m.3).collect::<Vec<_>>();
                proptest::prop_assert_eq!(index.search_page(query), (page, matches.len()));
            }
            index.clear();
            proptest::prop_assert_eq!(index.search_page("a"), (vec![], 0));
        }
    }

    #[test]
    fn the_filter_ranks_names_before_paths() {
        let index: FileIndex =
            ["src/main.rs", "src/browser/main_view.rs", "docs/domain.md", "README.md", "src/state.rs"]
                .map(String::from)
                .into_iter()
                .collect();
        assert_eq!(index.mentions("main"), vec!["src/main.rs", "src/browser/main_view.rs", "docs/domain.md"]);
        assert_eq!(index.mentions("BROWSER"), vec!["src/browser/main_view.rs"]);
        assert!(index.mentions("  ").is_empty());
        assert_eq!(split_path("src/state.rs"), ("state.rs", "src"));
        assert_eq!(split_path("README.md"), ("README.md", ""));
    }

    #[test]
    fn reply_links_resolve_to_files_in_the_chats_folder_or_go_out() {
        let folder = Path::new("/work/app");
        let home = Path::new("/Users/me");
        let file = |path: &str, line: Option<usize>, col: Option<usize>| LinkTarget::File {
            path: PathBuf::from(path),
            line,
            col,
        };
        let r = |href: &str| resolve_link(href, Some(folder), Some(home));
        assert_eq!(r("src/a.rs:12"), file("/work/app/src/a.rs", Some(12), None));
        assert_eq!(r("./a.rs"), file("/work/app/a.rs", None, None));
        assert_eq!(r("/abs/a.rs:3:4"), file("/abs/a.rs", Some(3), Some(4)));
        assert_eq!(r("file:///abs/a.rs"), file("/abs/a.rs", None, None));
        assert_eq!(r("file:///abs/my%20file.rs#L7"), file("/abs/my file.rs", Some(7), None));
        assert_eq!(r("../lib/b.rs#L5C2"), file("/work/lib/b.rs", Some(5), Some(2)));
        assert_eq!(r("~/notes.md"), file("/Users/me/notes.md", None, None));
        assert_eq!(r("a.rs:0"), file("/work/app/a.rs", None, None), "line 0 points nowhere");
        assert_eq!(r("https://x"), LinkTarget::External("https://x".into()));
        assert_eq!(r("mailto:a@b.co"), LinkTarget::External("mailto:a@b.co".into()));
        assert_eq!(r("#usage"), LinkTarget::Unresolved);
        assert_eq!(r("  "), LinkTarget::Unresolved);
        assert_eq!(
            resolve_link("src/a.rs", None, Some(home)),
            LinkTarget::Unresolved,
            "a chat with no folder resolves no relative path"
        );
        assert_eq!(resolve_link("/abs/a.rs", None, None), file("/abs/a.rs", None, None));
    }

    #[test]
    fn a_line_starts_after_the_lines_before_it() {
        let text = "one\ntwo\nthree";
        assert_eq!(line_start(text, 1), 0);
        assert_eq!(line_start(text, 2), 4);
        assert_eq!(line_start(text, 3), 8);
        assert_eq!(line_start(text, 9), text.len());
    }

    #[cfg(windows)]
    #[test]
    fn a_file_found_by_its_name_has_a_path_explorer_can_read() {
        let mut s = crate::tests::hermetic();
        let root = std::env::temp_dir().join(format!("molly-slashes-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src").join("cart.rs"), "").unwrap();
        s.open_project_folder(&root);
        s.open_indexed_file("src/cart.rs");
        let path = s.rail_preview.as_ref().expect("the file opens").path.clone();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(path, root.join("src").join("cart.rs").to_string_lossy());
    }
}
