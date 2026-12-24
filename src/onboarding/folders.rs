//! What this computer already knows, so a first run starts filled in: the account's name, and the
//! folders Claude Code and Codex last worked in. Read from local files; only names and paths are
//! taken, and nothing leaves the computer.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use crate::project_folders::{Drives, Found, find};

/// Enough to recognise yesterday's work without a list to scroll.
const MOST: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub struct Recent {
    pub path: String,
    pub name: String,
}

/// The name on this computer's account, when it has one.
pub fn account_name() -> Option<String> {
    let name = if cfg!(target_os = "macos") {
        let out =
            std::process::Command::new("/usr/bin/id").arg("-F").output().ok().filter(|out| out.status.success())?;
        String::from_utf8(out.stdout).ok()?
    } else if cfg!(target_os = "linux") {
        let user = std::env::var("USER").ok()?;
        gecos(&std::fs::read_to_string("/etc/passwd").ok()?, &user)?
    } else {
        return None;
    };
    let name = name.trim();
    (!name.is_empty() && name.chars().count() <= 40).then(|| name.to_owned())
}

/// The full name in a passwd file's comment field.
fn gecos(passwd: &str, user: &str) -> Option<String> {
    let line = passwd.lines().find(|line| line.split(':').next() == Some(user))?;
    line.split(':').nth(4)?.split(',').next().map(str::to_owned)
}

/// Folders the agents on this computer last worked in, newest first. Some are long gone.
pub fn worked_in(home: &Path) -> Vec<Recent> {
    let claude =
        std::env::var_os("CLAUDE_CONFIG_DIR").map_or_else(|| home.to_owned(), PathBuf::from).join(".claude.json");
    let codex = std::env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), PathBuf::from).join("config.toml");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let mut found = claude_folders(&read(&claude));
    found.extend(codex_folders(&read(&codex)).into_iter().map(|path| (path, 0)));
    projects(found, home)
}

fn projects(mut found: Vec<(String, u64)>, home: &Path) -> Vec<Recent> {
    found.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
    let mut seen = HashSet::new();
    found
        .into_iter()
        .filter(|(path, _)| is_project(Path::new(path), home) && seen.insert(path.clone()))
        .filter_map(|(path, _)| {
            let name = Path::new(&path).file_name()?.to_string_lossy().into_owned();
            Some(Recent { path, name })
        })
        .collect()
}

/// What a look at folders came to. One it couldn't tell about is in neither: its drive is
/// unplugged, or macOS keeps Molly out of it.
#[derive(Debug, Default)]
pub struct Looked {
    pub there: HashSet<String>,
    pub gone: HashSet<String>,
}

/// Looks for `known` folders, and for the newest few of `found` that are there. Only asks whether
/// each is a folder and never reads one. `may_ask` includes the places macOS asks about first.
pub fn look(found: &[Recent], known: &[String], home: &Path, may_ask: bool) -> Looked {
    let mut looked = Looked::default();
    let mut check = |path: &str| {
        let folder = Path::new(path);
        if asks(folder, home) && !may_ask {
            return false;
        }
        let there = match find(folder, None, Drives::here) {
            Found::There => true,
            Found::Gone => false,
            Found::Away(_) | Found::Unsure => return false,
        };
        if there { &mut looked.there } else { &mut looked.gone }.insert(path.to_owned());
        there
    };
    for path in known {
        check(path);
    }
    // Older ones aren't looked at, so none is asked about for nothing.
    let _ = found.iter().filter(|r| check(&r.path)).take(MOST).count();
    looked
}

/// The folders to list: those `shown` that are still there, and the newest of `found` to fill the
/// gaps. A `fresh` list starts over from the newest, and keeps only what was picked by hand.
pub fn listed(found: &[Recent], shown: &[Recent], there: &HashSet<String>, fresh: bool) -> Vec<Recent> {
    let place = |path: &str| found.iter().position(|r| r.path == path);
    let mut rows: Vec<Recent> =
        shown.iter().filter(|r| there.contains(&r.path) && !(fresh && place(&r.path).is_some())).cloned().collect();
    let room = MOST.saturating_sub(rows.iter().filter(|r| place(&r.path).is_some()).count());
    let next: Vec<Recent> =
        found.iter().filter(|r| there.contains(&r.path) && !rows.contains(r)).take(room).cloned().collect();
    rows.extend(next);
    rows.sort_by_key(|r| place(&r.path).unwrap_or(usize::MAX));
    rows
}

/// Somewhere a person works: under their home, and not a hidden folder, a worktree or the home
/// folder's own places.
fn is_project(folder: &Path, home: &Path) -> bool {
    let Ok(inside) = folder.strip_prefix(home) else { return false };
    let parts: Vec<_> = inside.components().collect();
    let named = |part: &Component| part.as_os_str().to_string_lossy().into_owned();
    let place = parts.len() == 1
        && matches!(named(&parts[0]).as_str(), "Desktop" | "Documents" | "Downloads" | "Library" | "Applications");
    !parts.is_empty()
        && !place
        && named(&parts[0]) != "Library"
        && parts.iter().all(|part| {
            matches!(part, Component::Normal(_)) && !named(part).starts_with('.') && !named(part).contains("worktree")
        })
}

/// macOS may ask the person before an app looks inside these three, a question that only makes
/// sense once the list of folders is on screen. A link on the way could lead into one.
fn asks(folder: &Path, home: &Path) -> bool {
    let Ok(inside) = folder.strip_prefix(home) else { return false };
    let mut at = home.to_owned();
    // From the top, so nothing past a link is touched.
    cfg!(target_os = "macos")
        && (["Desktop", "Documents", "Downloads"].iter().any(|place| inside.starts_with(place))
            || inside.components().any(|part| {
                at.push(part);
                at.is_symlink()
            }))
}

/// Claude Code's own list, with when each was last opened.
fn claude_folders(json: &str) -> Vec<(String, u64)> {
    #[derive(serde::Deserialize)]
    struct Config {
        #[serde(default)]
        projects: std::collections::HashMap<String, Project>,
    }
    #[derive(serde::Deserialize)]
    struct Project {
        #[serde(default, rename = "lastStartTime")]
        at: Option<u64>,
    }
    let Ok(config) = serde_json::from_str::<Config>(json) else { return Vec::new() };
    config.projects.into_iter().map(|(path, project)| (path, project.at.unwrap_or(0))).collect()
}

/// The folders Codex was told to trust: `[projects."/path"]`.
fn codex_folders(toml: &str) -> Vec<String> {
    toml.lines()
        .filter_map(|line| {
            let path = line.trim().strip_prefix("[projects.")?.strip_suffix(']')?;
            let quote = path.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let path = path.strip_prefix(quote)?.strip_suffix(quote)?;
            Some(if quote == '"' { path.replace("\\\\", "\\") } else { path.to_owned() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_folders_are_the_newest_real_projects() {
        let home = Path::new("/Users/ada");
        let claude = r#"{"numStartups": 9, "projects": {
            "/Users/ada": {"lastStartTime": 99},
            "/Users/ada/Documents": {"lastStartTime": 98},
            "/Users/ada/.config/thing": {"lastStartTime": 97},
            "/Users/ada/code/site/.claude/worktrees/fix": {"lastStartTime": 96},
            "/private/tmp/scratch": {"lastStartTime": 95},
            "/Users/ada/code/gone": {"lastStartTime": 94},
            "/Users/ada/code/site": {"lastStartTime": 20},
            "/Users/ada/code/engine": {"lastStartTime": 30},
            "/Users/ada/code/notes": {"allowedTools": []}
        }}"#;
        let codex = "model = \"gpt\"\n[projects.\"/Users/ada/code/site\"]\ntrust_level = \"trusted\"\n[projects.'/Users/ada/code/api']\n";
        let mut found = claude_folders(claude);
        found.extend(codex_folders(codex).into_iter().map(|path| (path, 0)));
        let names: Vec<_> = projects(found, home).into_iter().map(|p| p.name).collect();
        assert_eq!(&names[..3], ["gone", "engine", "site"], "newest first, each once");
        let mut rest = names[3..].to_vec();
        rest.sort_unstable();
        assert_eq!(rest, ["api", "notes"]);
    }

    /// A home folder with these projects in it, and all of them as `found` would list them.
    fn home(name: &str, projects: &[&str]) -> (PathBuf, Vec<Recent>) {
        let home = std::env::temp_dir().join(format!("molly-home-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let found = projects
            .iter()
            .map(|project| {
                std::fs::create_dir_all(home.join(project)).unwrap();
                Recent {
                    path: home.join(project).to_string_lossy().into_owned(),
                    name: project.rsplit('/').next().unwrap().into(),
                }
            })
            .collect();
        (home, found)
    }

    fn names(rows: &[Recent]) -> Vec<&str> {
        rows.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn only_folders_that_are_there_are_listed_and_the_next_one_fills_a_gap() {
        let (home, found) = home("gaps", &["code/a", "code/b", "code/c", "code/d", "code/e", "code/f", "code/g"]);
        let remove = |name: &str| std::fs::remove_dir_all(home.join("code").join(name)).unwrap();
        remove("b");
        let looked = look(&found, &[], &home, true);
        let rows = listed(&found, &[], &looked.there, true);
        assert_eq!(names(&rows), ["a", "c", "d", "e", "f"]);
        assert!(
            !looked.there.contains(&found[6].path) && !looked.gone.contains(&found[6].path),
            "five are enough to look for"
        );

        // One goes while the list is on screen, beside a folder picked by hand.
        let picked = Recent { path: home.join("elsewhere").to_string_lossy().into_owned(), name: "elsewhere".into() };
        std::fs::create_dir_all(&picked.path).unwrap();
        remove("d");
        let shown: Vec<_> = rows.into_iter().chain([picked.clone()]).collect();
        let known: Vec<_> = shown.iter().map(|r| r.path.clone()).collect();
        let looked = look(&found, &known, &home, true);
        assert!(looked.gone.contains(&found[3].path));
        assert_eq!(names(&listed(&found, &shown, &looked.there, false)), ["a", "c", "e", "f", "g", "elsewhere"]);

        // A file is not a folder to work in.
        std::fs::remove_dir(&picked.path).unwrap();
        std::fs::write(&picked.path, "").unwrap();
        assert!(look(&[], std::slice::from_ref(&picked.path), &home, true).gone.contains(&picked.path));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn places_macos_asks_about_wait_for_the_step_and_then_take_their_turn() {
        let (home, found) = home("asks", &["Desktop/site", "code/a", "code/b", "code/c", "code/d", "code/e"]);
        let missing = Recent { path: home.join("Documents/old").to_string_lossy().into_owned(), name: "old".into() };
        let found: Vec<_> = [missing.clone()].into_iter().chain(found).collect();
        let early = look(&found, std::slice::from_ref(&missing.path), &home, false);
        assert!(early.gone.is_empty() && !early.there.contains(&found[1].path), "not looked at yet");
        let rows = listed(&found, &[], &early.there, true);
        assert_eq!(names(&rows), ["a", "b", "c", "d", "e"]);
        let looked = look(&found, &[], &home, true);
        assert_eq!(names(&listed(&found, &rows, &looked.there, true)), ["site", "a", "b", "c", "d"]);
        assert!(looked.gone.contains(&missing.path));

        // One that only leads there waits too.
        std::os::unix::fs::symlink(home.join("Desktop"), home.join("work")).unwrap();
        let linked = home.join("work/site").to_string_lossy().into_owned();
        assert!(!look(&[], std::slice::from_ref(&linked), &home, false).there.contains(&linked));
        assert!(look(&[], std::slice::from_ref(&linked), &home, true).there.contains(&linked));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_damaged_config_lists_nothing() {
        assert!(claude_folders("{\"projects\": [").is_empty());
        assert!(codex_folders("[projects.").is_empty());
    }

    #[test]
    fn the_account_name_comes_from_the_comment_field() {
        let passwd = "root:x:0:0:root:/root:/bin/sh\nada:x:1000:1000:Ada Lovelace,,,:/home/ada:/bin/zsh\n";
        assert_eq!(gecos(passwd, "ada").as_deref(), Some("Ada Lovelace"));
        assert_eq!(gecos(passwd, "grace"), None);
    }
}
