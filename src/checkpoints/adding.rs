//! `git add` for a checkpoint. It reads every file Git doesn't know yet, which takes minutes in
//! a very large project, so what one checkpoint read is kept for the next, and one that's
//! stopped leaves nothing behind.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use super::*;
use crate::git_process::Cancel;

/// How long a checkpoint may take, and what ends it sooner.
#[derive(Clone)]
pub(crate) struct Allow {
    pub(super) limit: Duration,
    pub(super) cancel: Cancel,
}

impl Default for Allow {
    fn default() -> Allow {
        Allow { limit: crate::git_process::COPY_LIMIT, cancel: Cancel::default() }
    }
}

impl Allow {
    pub(super) fn short() -> Allow {
        Allow { limit: crate::git_process::TIMEOUT, ..Allow::default() }
    }

    /// Runs `git add` with `args`. What it saves goes into a folder of its own first: a `git add`
    /// that's stopped leaves the part it had of a large file, and does so every time.
    pub(super) fn add(&self, dir: &Path, args: &[&str], index: &Path, input: Option<&[u8]>) -> Result<(), String> {
        let objects = Objects::new(dir)?;
        let mut cmd = git_in(dir, args, Some(index));
        cmd.env("GIT_OBJECT_DIRECTORY", &objects.own)
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", as_listed(&objects.real)?);
        let deadline = Instant::now() + self.limit;
        let out = over_again(index, || crate::git_process::run_until(&mut cmd, input, Some(&self.cancel), deadline));
        // The files it finished count, so trying again goes on from there.
        let kept = objects.keep();
        let (ok, _, err) = said(&out?);
        if !ok {
            return Err(err);
        }
        kept.map_err(|e| format!("Couldn’t save the files: {e}"))
    }
}

/// Git removes a folder by this name in time, should Molly be closed before it does.
const OWN: &str = "tmp_objdir-molly-";
/// No `git add` of Molly's runs this long.
const LEFT: Duration = Duration::from_secs(60 * 60);

struct Objects {
    real: PathBuf,
    own: PathBuf,
}

impl Objects {
    fn new(dir: &Path) -> Result<Objects, String> {
        let real = git_with(dir, &["rev-parse", "--git-path", "objects"], None, None)?;
        let real = std::path::absolute(dir.join(crate::agent::git_path_line(&real))).map_err(|e| e.to_string())?;
        for entry in std::fs::read_dir(&real).into_iter().flatten().flatten() {
            let old =
                || entry.metadata().and_then(|m| m.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|age| age > LEFT));
            if entry.file_name().to_string_lossy().starts_with(OWN) && old() {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
        let own = real.join(format!("{OWN}{}", uuid::Uuid::now_v7().simple()));
        std::fs::create_dir(&own).map_err(|e| format!("Couldn’t write in {}: {e}", real.display()))?;
        Ok(Objects { real, own })
    }

    /// Moves what's whole to the repository. A pack counts once its index is there, so that goes last.
    fn keep(&self) -> io::Result<()> {
        for folder in std::fs::read_dir(&self.own)? {
            let folder = folder?;
            let name = folder.file_name();
            if !folder.file_type()?.is_dir() || name == "info" {
                continue;
            }
            let to = self.real.join(&name);
            // Git gave the folder the rights this repository asks for.
            if name != "pack" && !to.exists() && std::fs::rename(folder.path(), &to).is_ok() {
                continue;
            }
            std::fs::create_dir_all(&to)?;
            let mut files: Vec<PathBuf> =
                std::fs::read_dir(folder.path())?.map(|f| f.map(|f| f.path())).collect::<Result<_, _>>()?;
            files.retain(|f| f.file_name().is_some_and(|n| !n.to_string_lossy().starts_with("tmp_")));
            files.sort_by_key(|f| f.extension().is_some_and(|e| e == "idx"));
            for file in files {
                let there = to.join(file.file_name().unwrap());
                if !there.exists() {
                    std::fs::rename(&file, &there)?;
                }
            }
        }
        Ok(())
    }
}

impl Drop for Objects {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.own);
    }
}

/// A folder as Git's list of them takes it, where a separator in a name would split it.
fn as_listed(folder: &Path) -> Result<std::ffi::OsString, String> {
    let separator = if cfg!(windows) { ';' } else { ':' };
    match folder.to_str() {
        Some(text) if text.contains(separator) || text.starts_with('"') => Ok(quoted(text).into()),
        _ => Ok(folder.into()),
    }
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The index a slow checkpoint ended with: the next one reads only what changed since.
struct Known {
    dir: String,
    /// The repository's own index then. Git's answer depends on what that one tracks.
    real: Option<(SystemTime, u64)>,
    /// What it tracks although it's ignored. An ignored file no one asked for has no place here.
    ignored: String,
    index: Vec<u8>,
    at: SystemTime,
    /// The plain folders its files are in, and the repositories it holds as one entry. Git takes both
    /// from an index as they are, so a folder that became a repository since would go on as plain files.
    folders: Vec<PathBuf>,
    repositories: Vec<PathBuf>,
}

impl Known {
    /// Whether what was a plain folder still is one, and what was a repository too.
    fn holds(&self) -> bool {
        !self.folders.iter().any(|f| has_git(f)) && self.repositories.iter().all(|r| has_git(r))
    }
}

/// Only what took this long is worth the memory, and only for the last few projects.
const SLOW: Duration = Duration::from_millis(300);
const PROJECTS: usize = 3;
static KNOWN: Mutex<VecDeque<Known>> = Mutex::new(VecDeque::new());

fn ignored(dir: &str, index: &Path) -> Result<String, String> {
    git_with(Path::new(dir), &["ls-files", "-ci", "--exclude-standard", "-z", "--", "."], Some(index), None)
}

impl TempIndex {
    /// Starts from what the last slow checkpoint knew, if the repository's index is still the same.
    fn recall(&self, dir: &str) -> Option<String> {
        let known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
        let known = known.iter().find(|k| k.dir == dir && k.real == self.real && k.holds())?;
        std::fs::write(&self.path, &known.index).ok()?;
        // Git looks again at files as new as the index.
        File::options().write(true).open(&self.path).and_then(|f| f.set_modified(known.at)).ok()?;
        Some(known.ignored.clone())
    }

    fn remember(&self, dir: &str) {
        let known = || {
            let top = toplevel(dir).ok()?;
            let args = ["ls-files", "--stage", "--full-name", "-z", "--", "."];
            let listed = git_with(Path::new(dir), &args, Some(&self.path), None).ok()?;
            let (mut folders, mut repositories) = (HashSet::new(), Vec::new());
            for (entry, path) in listed.split('\0').filter_map(|e| e.split_once('\t')) {
                if entry.starts_with("160000 ") {
                    repositories.push(top.join(path));
                }
                // A folder that's in there already brought the ones above it.
                for folder in Path::new(path).ancestors().skip(1).filter(|f| *f != Path::new("")) {
                    if !folders.insert(folder) {
                        break;
                    }
                }
            }
            // A submodule that was never fetched has nothing in its folder.
            repositories.retain(|r| has_git(r));
            Some(Known {
                // One whose files the outer repository tracks is in there as it should be.
                folders: folders.into_iter().map(|f| top.join(f)).filter(|f| !has_git(f)).collect(),
                repositories,
                ignored: ignored(dir, &self.path).ok()?,
                at: self.path.metadata().and_then(|m| m.modified()).ok()?,
                index: std::fs::read(&self.path).ok()?,
                dir: dir.to_owned(),
                real: self.real,
            })
        };
        let Some(new) = known() else { return };
        let mut all = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|k| k.dir != dir);
        all.push_front(new);
        all.truncate(PROJECTS);
    }
}

/// An index of the folder's files as they are now, ignored ones left out.
pub(super) fn index_of(dir: &str, allow: &Allow) -> Result<TempIndex, String> {
    let args = ["add", "--no-warn-embedded-repo", "-A", "--", "."];
    let idx = TempIndex::new(Some(dir))?;
    let began = Instant::now();
    let add = |idx: &TempIndex| allow.add(Path::new(dir), &args, &idx.path, None);
    if let Some(before) = idx.recall(dir) {
        if add(&idx).is_ok() && ignored(dir, &idx.path).is_ok_and(|now| now == before) {
            if began.elapsed() > SLOW {
                idx.remember(dir);
            }
            return Ok(idx);
        }
        if allow.cancel.cancelled() {
            return Err("Git was stopped.".to_owned());
        }
        KNOWN.lock().unwrap_or_else(|e| e.into_inner()).retain(|k| k.dir != dir);
        return index_of(dir, allow);
    }
    if let Err(e) = add(&idx) {
        if allow.cancel.cancelled() || !add_unborn(dir, &idx.path)? {
            return Err(e);
        }
        add(&idx)?;
    }
    if began.elapsed() > SLOW {
        idx.remember(dir);
    }
    Ok(idx)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{PREFIX, Repo, nest};
    use super::*;

    fn left(r: &Repo) -> usize {
        let count = |dir: &str| {
            std::fs::read_dir(r.0.join(dir))
                .into_iter()
                .flatten()
                .flatten()
                .filter(|f| f.file_name().to_string_lossy().starts_with("tmp_"))
                .count()
        };
        count(".git/objects") + count(".git/objects/pack")
    }

    #[test]
    fn a_checkpoint_cut_short_keeps_what_it_finished_and_leaves_nothing_else() {
        let r = Repo::new("cut-short");
        // Git puts a file past this size straight into a pack.
        r.run(&["config", "core.bigFileThreshold", "1m"]);
        r.write("a.txt", "small\n");
        let small = r.run(&["hash-object", "a.txt"]);
        let has = |id: &str| git(r.d(), &["cat-file", "-e", id.trim()]).is_ok();
        let big = File::create(r.0.join("b.bin")).unwrap();
        big.set_len(6_000_000_000).unwrap();
        drop(big);
        let short = Allow { limit: Duration::from_millis(1500), ..Allow::default() };
        assert_eq!(write_tree(r.d(), &[], &short).unwrap_err(), "Git took too long, so Molly stopped it.");
        assert_eq!(left(&r), 0);
        assert!(has(&small), "the next try goes on from here");

        let allow = Allow::default();
        let cancel = allow.cancel.clone();
        std::thread::scope(|s| {
            let work = s.spawn(|| write_tree(r.d(), &[], &allow));
            std::thread::sleep(Duration::from_millis(500));
            cancel.cancel();
            assert_eq!(work.join().unwrap().unwrap_err(), "Git was stopped.");
        });
        assert_eq!(left(&r), 0);

        std::fs::write(r.0.join("b.bin"), vec![7; 3_000_000]).unwrap();
        let tree = write_tree(r.d(), &[], &Allow::default()).unwrap();
        assert_eq!(git(r.d(), &["cat-file", "-s", &format!("{tree}:b.bin")]).unwrap().trim(), "3000000");
        r.run(&["fsck", "--strict"]);
        assert_eq!(left(&r), 0);
    }

    #[test]
    fn what_one_checkpoint_knew_never_changes_what_the_next_one_saves() {
        let r = Repo::new("known");
        let fresh = || {
            KNOWN.lock().unwrap().retain(|k| k.dir != r.d());
            write_tree(r.d(), &[], &Allow::default()).unwrap()
        };
        r.write("made/one.txt", "1\n");
        r.write("two.txt", "2\n");
        let steps: [&dyn Fn(); 9] = [
            &|| r.write("made/one.txt", "changed\n"),
            &|| r.write("made/new.txt", "new\n"),
            &|| std::fs::remove_file(r.0.join("two.txt")).unwrap(),
            // An agent that ignores what it installed.
            &|| r.write(".gitignore", "made/\n"),
            &|| {
                r.run(&["add", "-f", "made/one.txt"]);
            },
            &|| {
                r.run(&["rm", "-q", "--cached", "made/one.txt"]);
            },
            &|| r.write(".gitignore", ""),
            // A folder of files becomes a repository, and is a plain folder again.
            &|| nest(&r, "made", true),
            &|| std::fs::remove_dir_all(r.0.join("made/.git")).unwrap(),
        ];
        for (n, step) in steps.iter().enumerate() {
            index_of(r.d(), &Allow::default()).unwrap().remember(r.d());
            step();
            let known = write_tree(r.d(), &[], &Allow::default()).unwrap();
            assert_eq!(known, fresh(), "after step {n}");
        }
    }

    #[test]
    fn a_repository_that_was_there_already_does_not_end_what_a_checkpoint_knew() {
        let r = Repo::new("known-kept");
        for folder in ["tracked", "stray", "own"] {
            r.write(&format!("{folder}/a.txt"), "a\n");
        }
        r.run(&["add", "tracked"]);
        r.run(&["commit", "-qm", "files"]);
        nest(&r, "tracked", true);
        nest(&r, "own", true);
        std::fs::create_dir(r.0.join("stray/.git")).unwrap();
        index_of(r.d(), &Allow::default()).unwrap().remember(r.d());
        let recalled = || TempIndex::new(Some(r.d())).unwrap().recall(r.d()).is_some();
        assert!(recalled());
        nest(&r, "stray", true);
        assert!(!recalled(), "Git would go on taking it for a plain folder");
    }

    #[test]
    fn a_separator_in_a_folders_name_does_not_split_it() {
        assert_eq!(quoted(r#"C:\a;b"c"#), r#""C:\\a;b\"c""#);
        #[cfg(unix)]
        {
            let r = Repo::new("with:colon");
            let tree = write_tree(r.d(), &[], &Allow::default()).unwrap();
            r.write("a.txt", "changed\n");
            assert_ne!(write_tree(r.d(), &[], &Allow::default()).unwrap(), tree);
        }
    }

    /// The checkpoint was slow, so the next one started from what it knew: `site` was a plain folder then.
    #[test]
    fn a_folder_that_became_a_repository_since_a_slow_checkpoint_is_left_alone() {
        for commit in [true, false] {
            let r = Repo::new(&format!("known-nested-{commit}"));
            r.write("site/index.html", "old\n");
            let cp = snapshot(r.d(), PREFIX, &Allow::default()).unwrap();
            index_of(r.d(), &Allow::default()).unwrap().remember(r.d());
            nest(&r, "site", commit);
            r.write("site/index.html", "newer\n");
            r.write("site/new.txt", "new\n");
            r.write("kept.txt", "changed\n");
            let done = restore(r.d(), PREFIX, &cp).unwrap().expect("files differ");
            assert_eq!(done.error, None);
            assert!(done.nested.is_some_and(|said| said.starts_with("site is its own Git repository")));
            assert_eq!(r.read("site/index.html").as_deref(), Some("newer\n"));
            assert_eq!(r.read("site/new.txt").as_deref(), Some("new\n"));
            assert_eq!(r.read("kept.txt").as_deref(), Some("one\ntwo\n"));
        }
    }
}
