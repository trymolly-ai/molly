//! The workspace rail's git, file and shell work. Each runs as a background job and
//! lands on the next poll; results for a project or file the user has since left are dropped.

use std::io::{BufReader, Read};
use std::path::Path;
use std::time::Instant;

use rune_kit::diff::FileDiff;

use crate::state::Molly;

use crate::patch_preview::{self, FILE_LINES as UNTRACKED_LINES, MAX_FILES};

/// How much of an untracked file the Changes tab shows as added.
const UNTRACKED_BYTES: u64 = patch_preview::FILE_BYTES as u64;

enum AddedFile {
    Text(String, bool),
    Binary,
    Unavailable,
}

fn read_added(path: &Path) -> AddedFile {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return AddedFile::Unavailable };
    if meta.is_symlink() {
        // A link is the path it holds, as git keeps it. What it leads to isn't part of the change.
        return std::fs::read_link(path)
            .map_or(AddedFile::Unavailable, |to| AddedFile::Text(to.to_string_lossy().into_owned(), false));
    }
    if !meta.is_file() {
        return AddedFile::Unavailable;
    }
    let Ok(file) = std::fs::File::open(path) else { return AddedFile::Unavailable };
    let mut buf = Vec::new();
    if BufReader::new(file).take(UNTRACKED_BYTES + 1).read_to_end(&mut buf).is_err() {
        return AddedFile::Unavailable;
    }
    if buf.contains(&0) {
        return AddedFile::Binary;
    }
    let more = buf.len() as u64 > UNTRACKED_BYTES;
    // Only its start was read, so its last line may not be whole.
    if more {
        buf.truncate(memchr::memrchr(b'\n', &buf).map_or(0, |end| end + 1));
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.split_inclusive('\n').peekable();
    let mut head = String::new();
    for _ in 0..UNTRACKED_LINES {
        let Some(line) =
            lines.next_if(|l| l.lines().next().unwrap_or_default().len() < patch_preview::LINE_BYTES as usize)
        else {
            break;
        };
        head.push_str(line);
    }
    AddedFile::Text(head, more || lines.next().is_some())
}

fn git(dir: &str, args: &[&str], deadline: Instant) -> Result<Option<String>, String> {
    let out =
        crate::git_process::run_until(crate::agent::git_command().args(args).current_dir(dir), None, None, deadline)?;
    Ok(out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned()))
}

/// The largest file read to show the lines around its changes.
const WHOLE_BYTES: u64 = 4 << 20;

/// The text of the file at `path`, from the root of `dir`'s repository.
fn read_whole(dir: &str, path: &str) -> Option<String> {
    let top = git(dir, &["rev-parse", "--show-toplevel"], Instant::now() + crate::git_process::TIMEOUT).ok()??;
    let full = Path::new(crate::agent::git_path_line(&top)).join(path);
    std::fs::symlink_metadata(&full).ok().filter(|m| m.is_file() && m.len() <= WHOLE_BYTES)?;
    Some(String::from_utf8_lossy(&std::fs::read(full).ok()?).into_owned())
}

type Changes = (String, Vec<FileDiff>, usize, Vec<String>);

/// The branch, and every change against HEAD as diff files: git's patch for tracked files
/// (staged too, renames found) and each untracked file as wholly added.
pub(crate) fn read_changes(dir: &str, commit: Option<&str>, deadline: Instant) -> Result<Changes, String> {
    if let Some(commit) = commit {
        let (branch, preview) = crate::checkpoints::read_turn(dir, commit, deadline)?;
        return Ok((branch, preview.files, preview.total, preview.partial));
    }
    let failed = "Couldn’t read Git changes.";
    let (branch, mut preview, paths) = if let Some(branch) = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"], deadline)?
    {
        let patch = patch_preview::tracked(dir, &["HEAD"], &[], deadline)?;
        let paths =
            git(dir, &["ls-files", "--others", "--exclude-standard", "--full-name", "-z", "--", ":/"], deadline)?
                .ok_or(failed)?;
        (branch, patch, paths)
    } else {
        // Before the first commit the baseline is empty, including for files already staged.
        let branch =
            git(dir, &["symbolic-ref", "--short", "HEAD"], deadline)?.ok_or("Couldn’t open a Git repository here.")?;
        let paths = git(
            dir,
            &["ls-files", "--cached", "--others", "--exclude-standard", "--full-name", "-z", "--", ":/"],
            deadline,
        )?
        .ok_or(failed)?;
        (branch, patch_preview::Preview::default(), paths)
    };
    // New files are the whole repository's, as git's patch and a commit are, however deep the folder is.
    let top = git(dir, &["rev-parse", "--show-toplevel"], deadline)?.ok_or(failed)?;
    let top = Path::new(crate::agent::git_path_line(&top));
    // One that ends in a slash is a repository inside this one, whose changes are its own.
    let new = || paths.split('\0').filter(|p| !p.is_empty() && !p.ends_with('/'));
    preview.total += new().count();
    for path in new().take(MAX_FILES - preview.files.len()) {
        let (full, path) = (top.join(path), &path.to_owned());
        if !preview.room() {
            preview.partial.push(format!("{path} is left out, with this much changed"));
            let mut file = FileDiff::from_texts(path.clone(), "", "");
            file.status = rune_kit::diff::FileStatus::Added;
            file.old_path = None;
            preview.files.push(file);
            continue;
        }
        let (text, binary) = match read_added(&full) {
            AddedFile::Text(text, cut) => {
                if cut {
                    preview.partial.push(patch_preview::only_start(path));
                }
                (text, false)
            }
            AddedFile::Binary => (String::new(), true),
            AddedFile::Unavailable => {
                preview.partial.push(format!("{path} can’t be read"));
                (String::new(), false)
            }
        };
        preview.charge(text.len(), text.lines().count());
        let mut f = FileDiff::from_texts(path.clone(), "", &text);
        f.status = rune_kit::diff::FileStatus::Added;
        f.old_path = None;
        f.binary = binary;
        preview.files.push(f);
    }
    Ok((branch.trim().to_owned(), preview.files, preview.total, preview.partial))
}

const REFRESH_WAKE: rune::WakeKey = rune::WakeKey::new(0x5c4e_d020);
/// How often the Changes or Files tab rereads while it's on screen, in seconds.
pub const CHANGES_EVERY: f64 = 5.0;
/// How long the folder's shell stays quiet after output before git is read again, in seconds.
pub const SHELL_QUIET: f64 = 1.0;

/// What keeps Changes and the Git button current with work done outside Molly: window focus, a
/// timer while Changes or Files shows, and the folder's shell going quiet after output (`git pull`).
#[derive(Default)]
pub struct AutoRefresh {
    /// The newest Changes read that came back (shown or dropped).
    pub landed: u64,
    pub total_files: usize,
    pub partial: Vec<String>,
    pub root: Option<String>,
    pub error: Option<String>,
    /// When Changes or Files last read (frame clock), while it's on screen.
    last: Option<f64>,
    /// Changes was on screen at the last poll.
    pub(crate) shown: bool,
    /// Changes came back on screen, and its first read since is on its way: what it had may be
    /// from before an agent's work.
    pub returning: bool,
    /// The folder's shell wrote something, or an agent's tool finished, since the last poll.
    pub shell_output: bool,
    /// When that last happened (frame clock), until git is read again.
    shell_since: Option<f64>,
    /// A reread was asked for while one was on its way: it runs once that one lands, so the
    /// newest state always shows.
    again: bool,
}

impl Molly {
    /// The Changes tab is on screen.
    pub fn changes_visible(&self) -> bool {
        self.route == crate::state::Route::Chat
            && self.rail.is_open()
            && self.rail_tab == crate::state::RailTab::Changes
    }

    /// A Changes read is on its way.
    pub fn changes_reading(&self) -> bool {
        self.auto_refresh.landed < self.rail_req
    }

    /// Rereads what work outside Molly may have changed: Changes when it shows, else the git
    /// state the Git button reads. Skipped while a read is already on its way. The Files tab
    /// rereads too when it shows; its list of files waits until someone looks for one.
    pub(crate) fn refresh_outside_changes(&mut self) {
        self.browser.refresh_files();
        // What was last read is still there once the drive is back.
        if self.tools_away().is_some() {
            return;
        }
        self.files_watch.stale = true;
        if self.files_shown() {
            self.refresh_files_view();
        }
        if self.changes_visible() {
            self.refresh_rail_diff();
        } else if !self.git_reading() {
            self.refresh_git();
        }
    }

    /// The window became active: something may have changed while it wasn't.
    pub fn window_activated(&mut self) {
        self.project_folders.look_soon();
        if self.workspace_root().is_none() {
            // A chat without a project has pages too.
            self.browser.refresh_files();
            return;
        }
        self.refresh_outside_changes();
        // The timer counts from the next poll.
        self.auto_refresh.last = None;
    }

    /// `sync_auto_refresh` from `poll`, waking for the next look. Never in headless renders.
    pub fn poll_auto_refresh(&mut self, now: f64, tx: &mut rune::Tx) {
        if rune::is_headless() {
            return;
        }
        self.sync_git_for_answer();
        match self.sync_auto_refresh(now) {
            Some(wait) => tx.wake_after_key(REFRESH_WAKE, std::time::Duration::from_secs_f64(wait.max(0.05))),
            None => tx.cancel_wake(REFRESH_WAKE),
        }
    }

    /// Called from `poll` with the frame clock: rereads Changes or Files every [`CHANGES_EVERY`] seconds
    /// while it shows, and git once the folder's shell has been quiet [`SHELL_QUIET`] seconds
    /// after output. Returns how long until the next look, if one is due.
    pub fn sync_auto_refresh(&mut self, now: f64) -> Option<f64> {
        let a = &mut self.auto_refresh;
        if std::mem::take(&mut a.shell_output) {
            a.shell_since = Some(now);
        }
        let mut wait: Option<f64> = None;
        if let Some(since) = self.auto_refresh.shell_since {
            let left = SHELL_QUIET - (now - since);
            if left <= 0.0 {
                self.auto_refresh.shell_since = None;
                self.agent_watch.shell_quiet = true;
                self.project_folders.look_soon();
                self.refresh_outside_changes();
                if self.changes_visible() {
                    self.auto_refresh.last = Some(now);
                }
            } else {
                wait = Some(left);
            }
        }
        if !self.rail.is_open() {
            self.git.committed = None;
        }
        if !self.changes_visible() || self.git.committed.is_some() {
            self.checkpoints.undo_here = false;
        }
        let (files, changes) = (self.files_shown(), self.changes_visible() && self.workspace_root().is_some());
        let shown = std::mem::replace(&mut self.auto_refresh.shown, changes);
        if changes && !shown {
            self.auto_refresh.returning = true;
            // Its tab started one already.
            if !self.changes_reading() {
                self.refresh_rail_diff();
            }
        }
        if !(files || changes) || self.workspace_root().is_none() {
            self.auto_refresh.last = None;
            return wait;
        }
        if files && self.auto_refresh.last.is_none() {
            self.refresh_files_view();
        }
        let last = *self.auto_refresh.last.get_or_insert(now);
        let mut left = CHANGES_EVERY - (now - last);
        if left <= 0.0 {
            if files {
                self.refresh_files_view();
            } else if !self.changes_reading() {
                self.refresh_rail_diff();
            }
            self.auto_refresh.last = Some(now);
            left = CHANGES_EVERY;
        }
        Some(wait.map_or(left, |w| w.min(left)))
    }

    /// Rereads the branch, changed files and their diffs in the background. Files the person
    /// folded stay folded.
    pub fn refresh_rail_diff(&mut self) {
        let root = self.workspace_root();
        let target = self.turn_target();
        if self.auto_refresh.root != root || self.checkpoints.shown != target {
            self.auto_refresh.root = root;
            self.checkpoints.shown = target.clone();
            self.reset_changes(None);
        }
        if self.changes_reading() {
            self.auto_refresh.again = true;
            return;
        }
        self.refresh_git();
        let Some(dir) = self.workspace_root().filter(|d| self.project_folders.there(d)) else {
            self.reset_changes(Some("The project folder isn’t available.".into()));
            return;
        };
        self.rail_req += 1;
        let req = self.rail_req;
        if !self.try_spawn_job(move || {
            // It may have gone since the last look at the project's folder.
            let read = match crate::project_folders::missing(&dir) {
                Some(why) => Err(why.into()),
                None => read_changes(&dir, target.as_deref(), Instant::now() + crate::git_process::TIMEOUT),
            };
            Box::new(move |s: &mut Molly| s.finish_changes_read(req, &dir, target.as_deref(), read))
        }) {
            self.auto_refresh.landed = req;
            self.reset_changes(Some("Molly couldn’t start reading changes.".into()));
        }
    }

    fn finish_changes_read(&mut self, req: u64, dir: &str, target: Option<&str>, read: Result<Changes, String>) {
        self.auto_refresh.landed = self.auto_refresh.landed.max(req);
        self.auto_refresh.returning = false;
        if self.rail_req == req
            && self.workspace_root().as_deref() == Some(dir)
            && self.turn_target().as_deref() == target
        {
            match read {
                Ok((branch, files, total, partial)) => self.land_changes(req, dir, branch, files, total, partial),
                Err(why) => self.reset_changes(Some(why)),
            }
        }
        self.reread_if_asked();
    }

    pub(crate) fn reset_changes(&mut self, error: Option<String>) {
        self.auto_refresh.error = error;
        self.auto_refresh.total_files = 0;
        self.auto_refresh.partial.clear();
        self.rail_branch.clear();
        self.rail_diffs.set_files(Vec::new());
        // The comment is about lines it holds itself, and can still go to the chat.
        if self.diff_note.as_ref().is_some_and(|n| !n.edit.text.trim().is_empty()) {
            crate::rail::refresh_diff_note(self);
        } else {
            crate::rail::close_diff_note(self);
        }
    }

    /// Once the read on its way has landed, runs the reread asked for meanwhile.
    fn reread_if_asked(&mut self) {
        if !self.changes_reading() && std::mem::take(&mut self.auto_refresh.again) {
            self.refresh_rail_diff();
        }
    }

    pub fn toggle_diff_wrap(&mut self) {
        self.settings.diff_line_wrap = !self.settings.diff_line_wrap;
        self.rail_diffs.set_wrap(self.settings.diff_line_wrap);
    }

    /// A wide rail shows the diff side by side, a narrow one stacked. True when that changed.
    pub fn sync_diff_mode(&mut self, width: f32) -> bool {
        use rune_kit::diff::DiffMode;
        let want = if width >= crate::theme::RAIL_SPLIT_W { DiffMode::Split } else { DiffMode::Unified };
        let changed = self.rail_diffs.mode() != want;
        if changed {
            self.rail_diffs.set_mode(want);
        }
        changed
    }

    /// Shows a Changes read, unless a newer one started or the folder changed since, or it
    /// found what's already shown.
    pub(crate) fn land_changes(
        &mut self,
        req: u64,
        dir: &str,
        branch: String,
        mut files: Vec<FileDiff>,
        total: usize,
        partial: Vec<String>,
    ) {
        self.auto_refresh.landed = self.auto_refresh.landed.max(req);
        if self.rail_req != req || self.workspace_root().as_deref() != Some(dir) {
            return;
        }
        self.auto_refresh.error = None;
        self.auto_refresh.total_files = total;
        self.auto_refresh.partial = partial;
        files.sort_by_key(crate::reviewed::nobody_reads);
        self.streamer.parts = crate::streamer::parts(&files);
        crate::streamer::name_parts(&mut files, &self.streamer.parts, self.settings.streamer_mode);
        // Nothing changed (most timed rereads): keep the selection and what's unfolded.
        if self.rail_branch == branch && self.rail_diffs.files() == files.as_slice() {
            return;
        }
        self.streamer.changed =
            files.iter().filter(|f| crate::streamer::in_change(f)).map(|f| f.path().to_owned()).collect();
        self.rail_branch = branch;
        self.set_changes(files);
    }

    fn set_changes(&mut self, files: Vec<FileDiff>) {
        let changed_since = self.note_changed_files(&files);
        let st = &mut self.rail_diffs;
        let folded: std::collections::HashSet<String> =
            (0..st.files().len()).filter(|&i| st.collapsed(i)).map(|i| st.files()[i].path().to_owned()).collect();
        let fold_all = if st.files().is_empty() { files.len() >= 5 } else { folded.len() == st.files().len() };
        // A file whose patch was cut short would show its later changes as unchanged lines.
        let cut = |path: &str| {
            self.auto_refresh.partial.iter().any(|p| p.strip_prefix(path).is_some_and(|rest| rest.starts_with(" · ")))
        };
        let fold = |file: &FileDiff| (fold_all || folded.contains(file.path())) && !changed_since.contains(file.path());
        st.set_patches(files, fold, |file| !cut(file.path()));
        crate::rail::refresh_diff_note(self);
        self.find_in_changes();
    }

    /// Reads the file of the diff whose unchanged lines were asked for. Both scopes end at the file
    /// as it is on disk.
    pub(crate) fn read_around(&mut self, file: usize) {
        let Some(path) = self.rail_diffs.files().get(file).map(|f| f.path().to_owned()) else { return };
        let Some(dir) = self.auto_refresh.root.clone() else { return };
        let whole = path.clone();
        let asked = self.try_spawn_job(move || {
            let text = read_whole(&dir, &whole);
            Box::new(move |s: &mut Molly| {
                // What shows by now may be another diff: only a text its patch fits is taken.
                if let Some(i) = s.rail_diffs.file_index(&path) {
                    s.rail_diffs.set_text(i, text.as_deref());
                }
            })
        });
        if !asked {
            self.rail_diffs.set_text(file, None);
        }
    }

    pub(crate) fn toggle_streamer_mode(&mut self) {
        self.settings.streamer_mode = !self.settings.streamer_mode;
        if self.streamer.parts.is_empty() || self.rail_diffs.files().is_empty() {
            return;
        }
        let mut files = self.rail_diffs.files().to_vec();
        crate::streamer::name_parts(&mut files, &self.streamer.parts, self.settings.streamer_mode);
        self.set_changes(files);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune_kit::diff::FileStatus;

    fn git(dir: &str, args: &[&str]) -> Option<String> {
        super::git(dir, args, Instant::now() + crate::git_process::TIMEOUT).unwrap()
    }

    fn read_changes(dir: &str) -> Result<Changes, String> {
        super::read_changes(dir, None, Instant::now() + crate::git_process::TIMEOUT)
    }

    #[cfg(unix)]
    #[test]
    fn a_hung_diff_times_out_and_clears_the_reading_state() {
        use std::{os::unix::fs::OpenOptionsExt, time::Duration};

        let dir = std::env::temp_dir().join(format!("molly-changes-timeout-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&dir).unwrap();
        let d = dir.to_str().unwrap();
        let run = |args: &[&str]| assert!(git(d, args).is_some(), "git {args:?}");
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("kept.txt"), "before\n").unwrap();
        run(&["add", "."]);
        run(&[
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.email=molly@example.invalid",
            "-c",
            "user.name=Molly",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "start",
        ]);
        std::fs::write(dir.join("kept.txt"), "after\n").unwrap();
        // A pipe that nobody writes to, where only a diff looks: Git waits on it for as long as it's left to.
        let order = dir.join(".git/order");
        let name = std::ffi::CString::new(order.to_str().unwrap()).unwrap();
        // SAFETY: the path is a valid C string for the whole call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        run(&["config", "diff.orderFile", order.to_str().unwrap()]);
        // Opens only while someone reads the pipe.
        let reader = || std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&order);

        let start = Instant::now();
        let deadline = start + Duration::from_secs(2);
        let (timed_out, reached) = std::thread::scope(|scope| {
            let reached = scope.spawn(|| {
                loop {
                    match reader() {
                        // Held open until the time is up, or Git would read to the end and go on.
                        Ok(_held) => {
                            std::thread::sleep(
                                (deadline + Duration::from_secs(1)).saturating_duration_since(Instant::now()),
                            );
                            return true;
                        }
                        Err(_) if Instant::now() >= deadline => return false,
                        Err(_) => std::thread::sleep(Duration::from_millis(5)),
                    }
                }
            });
            (super::read_changes(d, None, deadline), reached.join().unwrap())
        });
        assert!(reached, "Git should reach the diff, not time out during setup");
        assert_eq!(reader().unwrap_err().raw_os_error(), Some(libc::ENXIO), "Git should be stopped, not left waiting");
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(timed_out.as_ref().err().map(String::as_str), Some("Git took too long, so Molly stopped it."));
        assert_eq!(
            super::git(d, &["ls-files", "--others", "-z"], Instant::now()).unwrap_err(),
            "Git took too long, so Molly stopped it."
        );

        let mut s = crate::tests::hermetic();
        s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: d.to_owned() });
        s.active_project = Some(1);
        s.rail_req = 1;
        assert!(s.changes_reading());
        s.finish_changes_read(1, d, None, timed_out);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!s.changes_reading());
        assert_eq!(s.auto_refresh.error.as_deref(), Some("Git took too long, so Molly stopped it."));
    }

    #[test]
    fn the_lines_around_a_change_open_from_the_file() {
        use rune_kit::diff::{Expand, LineRef, Side};
        let dir = std::env::temp_dir().join(format!("molly-changes-around-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        let d = dir.to_str().unwrap();
        let lines = |change: &str| {
            (1..=50).map(|n| if n == 25 { format!("{change}\n") } else { format!("line {n}\n") }).collect::<String>()
        };
        assert!(git(d, &["init", "-q", "-b", "main"]).is_some());
        std::fs::write(dir.join("inner/a.txt"), lines("old")).unwrap();
        assert!(git(d, &["add", "."]).is_some());
        assert!(
            git(
                d,
                &[
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "user.email=molly@example.invalid",
                    "-c",
                    "user.name=Molly",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "-qm",
                    "start"
                ]
            )
            .is_some()
        );
        std::fs::write(dir.join("inner/a.txt"), lines("new")).unwrap();

        // A project that is a folder inside the repository: paths are still from its root.
        let mut s = crate::tests::hermetic();
        s.projects.push(crate::state::Project {
            id: 1,
            name: "fixture".into(),
            path: dir.join("inner").to_string_lossy().into_owned(),
        });
        s.select_project(Some(1));
        s.auto_refresh.root = s.workspace_root();
        s.refresh_rail_diff();
        assert_eq!(s.rail_diffs.files().len(), 1);
        assert_eq!(s.rail_diffs.line_text(0, LineRef::new(Side::New, 1)), None);
        s.rail_diffs.expand(0, 0, Expand::All);
        assert_eq!(s.rail_diffs.text_wanted(), Some(0));
        s.read_around(0);
        assert_eq!(s.rail_diffs.line_text(0, LineRef::new(Side::New, 1)), Some("line 1"));
        assert_eq!((s.rail_diffs.hidden(0, 0), s.rail_diffs.hidden(0, 1)), (Some(0), Some(22)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn opening_changes_reads_them_and_never_says_there_are_none_meanwhile() {
        let dir = std::env::temp_dir().join(format!("molly-changes-opened-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&dir).unwrap();
        let d = dir.to_str().unwrap();
        assert!(git(d, &["init", "-q", "-b", "main"]).is_some());
        let mut s = crate::tests::hermetic();
        s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: d.to_owned() });
        s.select_project(Some(1));
        s.rail_tab = crate::state::RailTab::Changes;
        if s.rail.is_open() {
            s.rail.toggle();
        }
        s.sync_auto_refresh(0.0);
        assert!(s.rail_diffs.files().is_empty() && s.rail_branch == "main");

        // An agent works while the panel is closed.
        std::fs::write(dir.join("new.txt"), "from the agent").unwrap();
        s.rail.toggle();
        s.defer_jobs();
        s.sync_auto_refresh(1.0);
        assert!(s.changes_reading(), "at once, not when the timer is next due");
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1440.0, 900.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        let says =
            |rt: &rune::Runtime<Molly>, words: &str| rt.elements().iter().any(|e| e.text.as_deref() == Some(words));
        assert!(says(&rt, "Reading changes") && !says(&rt, "No uncommitted changes"));
        rt.update(|s, _| s.finish_jobs());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(rt.state.rail_diffs.files()[0].path(), "new.txt");
        // Looking again a moment later is the timer's.
        rt.state.sync_auto_refresh(2.0);
        assert!(!rt.state.changes_reading() && !rt.state.auto_refresh.returning);
    }

    #[test]
    fn repeated_changes_refreshes_share_one_worker_and_one_reread() {
        let dir = std::env::temp_dir().join(format!("molly-changes-coalesce-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&dir).unwrap();
        let d = dir.to_str().unwrap();
        assert!(git(d, &["init", "-q", "-b", "main"]).is_some());
        std::fs::write(dir.join("new.txt"), "added while reading").unwrap();
        let mut s = crate::tests::hermetic();
        s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: d.to_owned() });
        s.active_project = Some(1);
        s.defer_jobs();
        s.refresh_rail_diff();
        let first = s.rail_req;
        for _ in 0..5 {
            s.refresh_rail_diff();
        }
        assert!(s.changes_reading());
        assert_eq!(s.rail_req, first);
        s.finish_jobs();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(s.rail_req, first + 1);
        assert!(!s.changes_reading());
        assert!(!s.auto_refresh.again);
        assert_eq!(s.rail_diffs.files()[0].path(), "new.txt");
    }

    #[test]
    fn added_changes_preserve_end_of_file_markers() {
        let dir = std::env::temp_dir().join(format!("molly-changes-eof-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_str().unwrap();
        assert!(git(d, &["init", "-q", "-b", "main"]).is_some());
        for (name, text) in [
            ("lf.txt", "line\n"),
            ("crlf.txt", "line\r\n"),
            ("unterminated.txt", "line"),
            ("truncated.txt", &"line\n".repeat(UNTRACKED_LINES + 1)),
        ] {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let (_, files, _, partial) = read_changes(d).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(partial, ["Only the start of truncated.txt is shown"]);
        for file in files {
            assert_eq!(
                file.hunks.last().unwrap().lines.last().unwrap().no_newline,
                file.path() == "unterminated.txt",
                "{}",
                file.path()
            );
        }
    }

    /// How someone likes Git to print a patch in their terminal is theirs, and Changes reads the
    /// same one whatever that is.
    #[test]
    fn changes_are_the_same_whatever_git_is_set_to() {
        let dir = std::env::temp_dir().join(format!("molly-changes-set-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(dir.join("a/é ü")).unwrap();
        let d = dir.to_str().unwrap();
        let run = |args: &[&str]| assert!(git(d, args).is_some(), "git {args:?}");
        run(&["init", "-q", "-b", "main"]);
        let body = |change: &str| format!("one\n\nthree\nfour\n{change}\nsix\n\neight\nnine\n");
        for name in ["a/é ü/kept.txt", "a/moved.txt"] {
            std::fs::write(dir.join(name), body("old")).unwrap();
        }
        run(&["init", "-q", "inner"]);
        let commit = |at: &str| {
            run(&[
                "-C",
                at,
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "user.email=molly@example.invalid",
                "-c",
                "user.name=Molly",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "start",
                "--allow-empty",
            ])
        };
        commit("inner");
        run(&["add", "."]);
        commit(".");
        commit("inner");
        std::fs::write(dir.join("a/é ü/kept.txt"), body("new")).unwrap();
        run(&["mv", "a/moved.txt", "b.txt"]);
        let shown = || {
            let (_, files, total, partial) = read_changes(d).unwrap();
            let files: Vec<_> = files
                .iter()
                .map(|f| {
                    (
                        f.path().to_owned(),
                        f.old_path.clone(),
                        f.status,
                        f.hunks
                            .iter()
                            .map(|h| h.lines.iter().map(|l| l.text.to_string()).collect())
                            .collect::<Vec<Vec<String>>>(),
                    )
                })
                .collect();
            (files, total, partial)
        };
        let plain = shown();
        assert_eq!(plain.0.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["a/é ü/kept.txt", "b.txt", "inner"]);
        let mut changed = Vec::new();
        for (key, value) in [
            ("diff.noprefix", "true"),
            ("diff.mnemonicPrefix", "true"),
            ("diff.srcPrefix", "old/"),
            ("diff.dstPrefix", "new/"),
            ("diff.suppressBlankEmpty", "true"),
            ("diff.submodule", "log"),
            ("diff.submodule", "diff"),
            ("diff.context", "0"),
            ("diff.interHunkContext", "9"),
            ("diff.renames", "false"),
            ("core.quotePath", "false"),
            ("color.ui", "always"),
            ("diff.colorMoved", "zebra"),
            ("diff.wordRegex", "."),
            ("diff.relative", "true"),
            ("status.showUntrackedFiles", "no"),
        ] {
            run(&["config", key, value]);
            if shown() != plain {
                changed.push(format!("{key} {value}"));
            }
            run(&["config", "--unset", key]);
        }
        assert_eq!(changed, [""; 0]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn changes_cover_edits_staged_files_untracked_text_and_binaries() {
        let dir = std::env::temp_dir().join(format!("molly-changes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_str().unwrap();
        let run = |args: &[&str]| assert!(git(d, args).is_some(), "git {args:?}");
        assert!(read_changes(d).is_err());
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.email", "molly@example.invalid"]);
        run(&["config", "user.name", "Molly"]);
        run(&["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.join("kept.txt"), "one\ntwo\n").unwrap();
        run(&["add", "."]);
        let (branch, initial, _, _) = read_changes(d).unwrap();
        assert_eq!(branch, "main");
        assert_eq!(initial.len(), 1);
        assert_eq!((initial[0].path(), initial[0].additions()), ("kept.txt", 2));
        run(&["commit", "-q", "-m", "start"]);

        std::fs::write(dir.join("kept.txt"), "one\nthree\n").unwrap();
        std::fs::write(dir.join("staged.txt"), "staged\n").unwrap();
        run(&["add", "staged.txt"]);
        std::fs::create_dir_all(dir.join("new dir")).unwrap();
        std::fs::write(dir.join("new dir/notes.md"), "a\nb\nc").unwrap();
        std::fs::write(dir.join("logo.bin"), [0u8, 1, 2, 3]).unwrap();

        let (branch, files, total, partial) = read_changes(d).unwrap();
        assert_eq!(branch, "main");
        let find = |p: &str| files.iter().find(|f| f.path() == p).unwrap_or_else(|| panic!("{p} missing"));
        let kept = find("kept.txt");
        assert_eq!((kept.status, kept.additions(), kept.deletions()), (FileStatus::Modified, 1, 1));
        assert_eq!(find("staged.txt").status, FileStatus::Added);
        let notes = find("new dir/notes.md");
        assert_eq!((notes.status, notes.additions(), notes.binary), (FileStatus::Added, 3, false));
        assert!(find("logo.bin").binary);
        assert_eq!(files.len(), 4);
        assert_eq!(total, 4);
        assert!(partial.is_empty());
        let long = dir.join("generated.js");
        std::fs::write(&long, format!("first\n{}\nlast", "x".repeat(100_000))).unwrap();
        assert!(matches!(read_added(&long), AddedFile::Text(head, true) if head == "first\n"));
        std::fs::remove_file(long).unwrap();
        // One too large to show whole shows its start, a large picture is still a picture, and a
        // link is where it leads, even to a folder or to nothing.
        let large = dir.join("large");
        std::fs::write(&large, "ten chars\n".repeat(UNTRACKED_BYTES as usize / 10 + 9)).unwrap();
        assert!(
            matches!(read_added(&large), AddedFile::Text(head, true) if head.starts_with("ten chars\n") && head.ends_with("chars\n"))
        );
        std::fs::write(&large, vec![0; UNTRACKED_BYTES as usize + 9]).unwrap();
        assert!(matches!(read_added(&large), AddedFile::Binary));
        std::fs::remove_file(large).unwrap();
        #[cfg(unix)]
        for to in ["kept.txt", "new dir", "nowhere"] {
            let link = dir.join("link");
            std::os::unix::fs::symlink(to, &link).unwrap();
            assert!(matches!(read_added(&link), AddedFile::Text(said, false) if said == to));
            std::fs::remove_file(link).unwrap();
        }
        std::fs::write(dir.join("lines.txt"), "x\n".repeat(UNTRACKED_LINES + 1)).unwrap();
        std::fs::write(dir.join("big.txt"), vec![b'z'; UNTRACKED_BYTES as usize + 1]).unwrap();
        let (_, files, _, partial) = read_changes(d).unwrap();
        assert_eq!(partial.len(), 2);
        assert!(!files.iter().find(|f| f.path() == "big.txt").unwrap().binary);
        std::fs::remove_file(dir.join("lines.txt")).unwrap();
        std::fs::remove_file(dir.join("big.txt")).unwrap();
        for i in 0..MAX_FILES {
            std::fs::write(dir.join(format!("change-{i}.txt")), "test").unwrap();
        }
        let (_, preview, total, _) = read_changes(d).unwrap();
        assert_eq!(preview.len(), MAX_FILES);
        assert_eq!(total, MAX_FILES + 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reading_changes_does_not_refresh_the_git_index() {
        let dir = std::env::temp_dir().join(format!("molly-changes-index-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_str().unwrap();
        let run = |args: &[&str]| assert!(git(d, args).is_some(), "git {args:?}");
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "diff.autoRefreshIndex", "true"]);
        let file = dir.join("restored.txt");
        std::fs::write(&file, "original\n").unwrap();
        run(&["add", "restored.txt"]);
        run(&[
            "-c",
            "user.email=molly@example.invalid",
            "-c",
            "user.name=Molly",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "start",
        ]);
        let index = dir.join(".git/index");
        let before = std::fs::read(&index).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
            .unwrap();
        let (_, files, _, _) = read_changes(d).unwrap();
        let after = std::fs::read(index).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(files.is_empty());
        assert!(before == after, "reading changes rewrote the index");
    }

    #[test]
    fn changes_follow_work_outside_molly() {
        use crate::git_actions::{Step, next_step};
        use crate::state::RailTab;
        let dir = std::env::temp_dir().join(format!("molly-auto-refresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_str().unwrap();
        let run = |args: &[&str]| assert!(git(d, args).is_some(), "git {args:?}");
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.email", "molly@example.invalid"]);
        run(&["config", "user.name", "Molly"]);
        run(&["config", "commit.gpgsign", "false"]);
        run(&["config", "core.hooksPath", "/dev/null"]);
        std::fs::write(dir.join("kept.txt"), "one\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "start"]);

        let mut s = crate::tests::hermetic();
        s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: d.to_owned() });
        s.select_project(Some(1));
        s.rail.toggle();
        s.rail_tab = RailTab::Changes;
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        rt.state.refresh_rail_diff();
        let paths = |s: &Molly| s.rail_diffs.files().iter().map(|f| f.path().to_owned()).collect::<Vec<_>>();
        assert!(paths(&rt.state).is_empty());
        assert_eq!(rt.state.git_status().and_then(next_step), None);

        // While Changes shows, it rereads every few seconds.
        assert_eq!(rt.state.sync_auto_refresh(0.0), Some(CHANGES_EVERY));
        std::fs::write(dir.join("outside.txt"), "made in Terminal\n").unwrap();
        assert_eq!(rt.state.sync_auto_refresh(2.0), Some(CHANGES_EVERY - 2.0));
        assert!(paths(&rt.state).is_empty(), "not yet");
        assert_eq!(rt.state.sync_auto_refresh(5.0), Some(CHANGES_EVERY));
        assert_eq!(paths(&rt.state), ["outside.txt"]);
        assert_eq!(rt.state.git_status().and_then(next_step), Some(Step::Commit));

        // Coming back to the window rereads at once.
        std::fs::write(dir.join("editor.txt"), "saved in an editor\n").unwrap();
        rt.state.window_activated();
        assert_eq!(paths(&rt.state), ["editor.txt", "outside.txt"]);

        // The folder's shell writing, then going quiet, rereads too.
        std::fs::write(dir.join("pulled.txt"), "git pull\n").unwrap();
        rt.state.auto_refresh.shell_output = true;
        let wait = rt.state.sync_auto_refresh(6.0).unwrap();
        assert!(wait <= SHELL_QUIET, "{wait}");
        assert_eq!(paths(&rt.state).len(), 2, "still writing");
        rt.state.sync_auto_refresh(6.0 + SHELL_QUIET);
        assert_eq!(paths(&rt.state).len(), 3);

        // Asked again while a read is still on its way (a slow git): the reread runs once that
        // read lands, instead of waiting for the timer.
        rt.state.rail_req += 1;
        std::fs::write(dir.join("agent.txt"), "an agent's edit\n").unwrap();
        rt.state.auto_refresh.shell_output = true;
        rt.state.sync_auto_refresh(7.0);
        rt.state.sync_auto_refresh(7.0 + SHELL_QUIET);
        assert_eq!(paths(&rt.state).len(), 3, "a read is on its way");
        let req = rt.state.rail_req;
        rt.state.land_changes(req, d, String::new(), Vec::new(), 0, Vec::new());
        rt.state.reread_if_asked();
        assert_eq!(paths(&rt.state).len(), 4, "the edit shows as soon as the old read is done");

        // Changes hidden: no timer; focus rereads only the git state.
        rt.state.rail_tab = RailTab::Terminal;
        assert_eq!(rt.state.sync_auto_refresh(20.0), None);
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "outside"]);
        rt.state.window_activated();
        assert_eq!(rt.state.git_status().and_then(next_step), None, "the Git button knows it's committed");
        assert_eq!(paths(&rt.state).len(), 4, "the hidden list waits for Changes");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
