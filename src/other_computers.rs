//! Paths to files on other computers. On Windows a path can name one (`\\server\folder`), and only
//! looking whether a file is there already gets in touch with that computer. A path that comes from
//! an agent's words or a page is looked up only on this computer, in the chat's own folder or in a
//! trusted one, wherever that is.

use std::path::Path;

/// Whether `path` is on another computer, outside the chat's `folder` and every trusted one. Asked
/// before anything looks for the file, and doesn't look for it itself.
pub fn outside(path: &Path, folder: Option<&Path>) -> bool {
    if !cfg!(windows) {
        return false;
    }
    let Some(path) = shared(&path.to_string_lossy()) else { return false };
    let own = |dir: &Path| within(&path, &dir.to_string_lossy());
    // Some workplaces keep a person's own folders on a server.
    let kept = [rune::dirs::home(), crate::shown::shown_dir(), crate::agent::pasted_dir()];
    let known = folder.is_some_and(own)
        || kept.into_iter().flatten().any(|dir| own(&dir))
        // The chat's folder may be a part of a repository.
        || crate::trust::folders().iter().any(|dir| own(dir))
        // A folder on a connected drive (`Z:\shop`) can also be written by its computer's name.
        || folder.is_some_and(|dir| dir.canonicalize().is_ok_and(|dir| own(&dir)));
    !known
}

/// Whether both are on the same other computer and `path` is in `folder`, by their text alone.
pub fn inside(path: &Path, folder: &Path) -> bool {
    cfg!(windows) && shared(&path.to_string_lossy()).is_some_and(|path| within(&path, &folder.to_string_lossy()))
}

/// The names in `path` when it's on another computer: the computer, its shared folder, and the way
/// from there. `None` for one on this computer. Empty for one Molly can't tell about, which is
/// never within a folder.
fn shared(path: &str) -> Option<Vec<String>> {
    let path = path.trim().replace('/', "\\");
    let device = [r"\\?\", r"\\.\", r"\??\"].iter().find_map(|start| path.strip_prefix(start));
    let rest = match device {
        Some(rest) => {
            let (first, rest) = rest.split_once('\\').unwrap_or((rest, ""));
            // Whether `..` counts here depends on how it's written.
            let plain = !rest.split('\\').any(up);
            match first.as_bytes() {
                [b'A'..=b'Z' | b'a'..=b'z', b':'] if plain => return None,
                _ if plain && first.eq_ignore_ascii_case("UNC") => rest,
                _ => return Some(Vec::new()),
            }
        }
        None => path.strip_prefix(r"\\")?,
    };
    let mut names: Vec<String> = Vec::new();
    for name in rest.split('\\').filter(|name| !matches!(*name, "" | ".")) {
        if !up(name) {
            names.push(name.to_ascii_lowercase());
        } else if names.len() > 2 {
            names.pop();
        }
    }
    Some(names)
}

/// A step to the folder above. Windows overlooks dots and spaces at a name's end.
fn up(name: &str) -> bool {
    name.starts_with("..") && name.trim_end_matches(['.', ' ']).is_empty()
}

/// Whether the file with these names, from `shared`, is in `folder` on that computer.
fn within(names: &[String], folder: &str) -> bool {
    shared(folder).is_some_and(|folder| folder.len() >= 2 && names.starts_with(&folder))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_in(path: &str, folder: &str) -> bool {
        shared(path).is_some_and(|names| within(&names, folder))
    }

    #[test]
    fn a_path_on_this_computer_is_known() {
        for path in [
            "",
            "a.txt",
            "src/a.rs",
            r"..\a.txt",
            "/home/ann/a.txt",
            r"\a.txt",
            r"C:\shop\a.txt",
            "C:/shop/../a.txt",
            r"C:\shop\\a.txt",
            r"\\?\C:\shop\a.txt",
        ] {
            assert_eq!(shared(path), None, "{path}");
        }
    }

    #[test]
    fn a_path_on_another_computer_is_known_however_its_written() {
        for path in [
            r"\\nas\work\shop\a.txt",
            "//nas/work/shop/a.txt",
            r"\/NAS\Work/shop\.\a.txt",
            r"\\nas\work\old\..\shop\a.txt",
            r"\\nas\work\..\..\shop\a.txt",
            r"\\?\UNC\nas\work\shop\a.txt",
            "//?/unc/nas/work/shop/a.txt",
            r"\\.\UNC\nas\work\shop\a.txt",
            r"\??\UNC\nas\work\shop\a.txt",
        ] {
            assert_eq!(shared(path), Some(["nas", "work", "shop", "a.txt"].map(str::to_owned).to_vec()), "{path}");
        }
        for path in [r"\\?\Volume\a.txt", r"\\.\C:\..\a.txt", r"\\?\UNC\nas\work\..\a.txt", r"\\?\"] {
            assert_eq!(shared(path), Some(Vec::new()), "{path}");
        }
    }

    #[test]
    fn a_shared_project_keeps_its_own_files() {
        let folder = r"\\nas\work\shop";
        for path in
            [r"\\nas\work\shop", r"\\NAS\work\Shop\src\a.rs", "//nas/work/shop/a.rs", r"\\?\UNC\nas\work\shop\a.rs"]
        {
            assert!(is_in(path, folder) && is_in(path, r"\\?\UNC\nas\work\shop\"), "{path}");
        }
        for path in [r"\\nas\work\shop2\a.rs", r"\\nas\work\shop\..\a.rs", r"\\nas2\work\shop\a.rs", r"\\?\Volume\a.rs"]
        {
            assert!(!is_in(path, folder), "{path}");
        }
        assert!(!is_in(folder, r"C:\shop") && !is_in(folder, r"\\nas") && !is_in(folder, ""));
    }

    #[test]
    fn only_windows_paths_name_other_computers() {
        let (path, folder) = (Path::new(r"\\nas\work\shop\a.rs"), Path::new(r"\\nas\work\shop"));
        assert_eq!(outside(path, None), cfg!(windows));
        assert!(!outside(path, Some(folder)));
        assert!(!outside(&std::env::temp_dir().join("a.rs"), None));
    }

    #[cfg(windows)]
    #[test]
    fn a_trusted_repository_is_open_to_the_chats_in_a_part_of_it() {
        crate::trust::tests_trust(r"\\?\UNC\nas\work\shop");
        let part = Some(Path::new(r"\\nas\work\shop\app"));
        assert!(!outside(Path::new(r"\\nas\work\shop\docs\a.md"), part));
        for path in [r"\\nas\work\shop2\a.md", r"\\nas\work\shop\..\a.md", r"\\other\work\shop\a.md"] {
            assert!(outside(Path::new(path), None), "{path}");
        }
    }
}
