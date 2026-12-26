use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use browser_shared::files::{Folder, page_folder, save_place};

/// A folder of its own for one test, under its true path, gone afterwards.
struct Place(PathBuf);

impl Place {
    fn new() -> Place {
        static N: AtomicU32 = AtomicU32::new(0);
        let name = format!("molly-files-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
        let place = std::env::temp_dir().join(name);
        fs::create_dir_all(place.join("home/site")).unwrap();
        let place = place.canonicalize().unwrap();
        // Windows answers with `\\?\`, which nobody types.
        Place(place.to_str().unwrap().trim_start_matches(r"\\?\").into())
    }

    fn at(&self, path: &str) -> PathBuf {
        path.split('/').fold(self.0.clone(), |place, part| place.join(part))
    }

    fn write(&self, path: &str, text: &str) {
        fs::create_dir_all(self.at(path).parent().unwrap()).unwrap();
        fs::write(self.at(path), text).unwrap();
    }

    fn shown(&self, folder: &Path) -> Option<PathBuf> {
        page_folder(folder, Some(&self.at("home")))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read(folder: &Folder, name: &str, opened: bool) -> io::Result<String> {
    let mut text = String::new();
    folder.file(name, opened)?.read_to_string(&mut text)?;
    Ok(text)
}

/// A link to a folder. On Windows a junction, which needs no special rights.
fn link(to: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(at)
            .arg(to)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(at.symlink_metadata().is_ok(), "{} wasn't made", at.display());
}

#[test]
fn a_page_reads_what_is_beside_it() {
    let place = Place::new();
    for (name, text) in [
        ("index.html", "page"),
        ("img/a b.png", "picture"),
        (".notes.html", "dot"),
        ("deep/er/x.js", "script"),
        (".env", "secret"),
        ("keys/server.PEM", "secret"),
    ] {
        place.write(&format!("home/site/{name}"), text);
    }
    place.write("home/other.txt", "outside");
    let folder = Folder::open(&place.shown(&place.at("home/site")).unwrap()).unwrap();
    for (name, text) in [("index.html", "page"), ("img/a b.png", "picture"), ("deep/er/x.js", "script")] {
        assert_eq!(read(&folder, name, false).unwrap(), text);
    }
    assert_eq!(read(&folder, ".notes.html", true).unwrap(), "dot");
    for name in [
        ".notes.html",
        ".env",
        "keys/server.PEM",
        "../other.txt",
        "img/../../other.txt",
        "img",
        "",
        "none.txt",
        "index.html/x",
    ] {
        assert!(folder.file(name, false).is_err(), "{name}");
    }
    assert!(folder.file("img", true).is_err() && folder.file("deep/er/x.js", true).is_err());
}

#[test]
fn a_page_never_reads_through_a_link() {
    let place = Place::new();
    place.write("home/private/x.txt", "outside");
    place.write("home/site/real/x.txt", "inside");
    link(&place.at("home/private"), &place.at("home/site/out"));
    link(&place.at("home/site/real"), &place.at("home/site/in"));
    let folder = Folder::open(&place.at("home/site")).unwrap();
    assert_eq!(read(&folder, "real/x.txt", false).unwrap(), "inside");
    for name in ["out/x.txt", "in/x.txt", "out", "in"] {
        assert!(folder.file(name, false).is_err(), "{name}");
    }
    assert!(folder.file("out", true).is_err());
}

#[test]
fn a_folder_is_only_opened_under_its_true_path() {
    let place = Place::new();
    link(&place.at("home/site"), &place.at("home/link"));
    assert!(Folder::open(&place.at("home/link")).is_err());
    assert_eq!(place.shown(&place.at("home/link")), Some(place.at("home/site")));
    place.write("home/file", "");
    for path in ["home/file", "home/none"] {
        assert!(Folder::open(&place.at(path)).is_err() && place.shown(&place.at(path)).is_none(), "{path}");
    }
    assert!(Folder::open(Path::new("home")).is_err());
}

#[test]
fn a_link_doesnt_make_a_wide_folder_fit() {
    let place = Place::new();
    fs::create_dir_all(place.at("home/Documents/site")).unwrap();
    for (to, at) in [
        ("home", "home/a"),
        ("home/Documents", "home/b"),
        ("home/Documents/site", "home/c"),
        ("home/c", "home/d"),
        ("home/loop2", "home/loop1"),
        ("home/loop1", "home/loop2"),
    ] {
        // A junction is only made to a folder that's there.
        if cfg!(windows) && to.contains("loop") {
            continue;
        }
        link(&place.at(to), &place.at(at));
    }
    for folder in ["home", "home/a", "home/b", "home/Documents", "home/loop1", ""] {
        assert_eq!(place.shown(&if folder.is_empty() { place.0.clone() } else { place.at(folder) }), None, "{folder}");
    }
    for folder in ["home/c", "home/d", "home/a/Documents/site"] {
        assert_eq!(place.shown(&place.at(folder)), Some(place.at("home/Documents/site")), "{folder}");
    }
    // The same when it's the home folder that's reached through a link.
    link(&place.at("home"), &place.at("linked-home"));
    assert_eq!(page_folder(&place.at("home"), Some(&place.at("linked-home"))), None);
    assert_eq!(page_folder(&place.at("home/site"), Some(&place.at("linked-home"))), Some(place.at("home/site")));
    assert_eq!(page_folder(&place.at("home/site"), None), None);
    assert_eq!(page_folder(&place.at("home/site"), Some(&place.at("no-home"))), None);
}

#[test]
fn a_folder_in_the_old_ones_place_isnt_read() {
    let place = Place::new();
    place.write("home/site/x.txt", "old");
    place.write("home/other/x.txt", "new");
    let folder = Folder::open(&place.at("home/site")).unwrap();
    fs::rename(place.at("home/site"), place.at("home/moved")).unwrap();
    assert!(folder.file("x.txt", false).is_err());
    fs::rename(place.at("home/other"), place.at("home/site")).unwrap();
    assert!(folder.file("x.txt", false).is_err());
    assert_eq!(read(&Folder::open(&place.at("home/site")).unwrap(), "x.txt", false).unwrap(), "new");
}

#[test]
fn a_download_goes_into_a_folder_of_this_computer() {
    let place = Place::new();
    for folder in ["home/Downloads/folder", "home/profile/Default"] {
        fs::create_dir_all(place.at(folder)).unwrap();
    }
    place.write("home/Downloads/there.txt", "");
    link(&place.at("home/Downloads"), &place.at("home/link"));
    link(&place.at("home/profile"), &place.at("home/profile-link"));
    link(&place.at("home/site"), &place.at("home/Downloads/linked"));
    let profile = place.at("home/profile");
    let save = |path: &str| save_place(&place.at(path), &[&profile]);
    for (path, found) in [
        ("home/Downloads/a.txt", "home/Downloads/a.txt"),
        ("home/Downloads/there.txt", "home/Downloads/there.txt"),
        ("home/link/a.txt", "home/Downloads/a.txt"),
        ("home/Downloads/.a", "home/Downloads/.a"),
        ("home/profile2.txt", "home/profile2.txt"),
    ] {
        assert_eq!(save(path), Some(place.at(found)), "{path}");
    }
    for path in [
        "home/Downloads/folder",
        "home/Downloads/linked",
        "home/none/a.txt",
        "home/Downloads/there.txt/a",
        "home/profile/Cookies",
        "home/profile/Default/Cookies",
        "home/profile-link/Cookies",
        "home/Downloads/a\u{202e}b",
        "home/Downloads/../profile/a",
        "home/Downloads/",
    ] {
        assert_eq!(save(path), None, "{path}");
    }
    assert_eq!(save_place(Path::new("a.txt"), &[]), None);
    // Kept out under a link's name too, and before it's there.
    assert_eq!(save_place(&place.at("home/profile/a"), &[&place.at("home/profile-link")]), None);
    assert_eq!(save_place(&place.at("home/site/a"), &[&place.at("home/none"), &place.at("home/SITE")]), None);
}

#[cfg(unix)]
mod unix {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::AtomicBool;
    use std::thread;

    use super::*;

    #[test]
    fn pipes_sockets_and_linked_files_fail_at_once() {
        let place = Place::new();
        place.write("home/secret.txt", "outside");
        symlink(place.at("home/secret.txt"), place.at("home/site/link.txt")).unwrap();
        symlink("/etc/passwd", place.at("home/site/passwd.txt")).unwrap();
        symlink("nowhere", place.at("home/site/dangling")).unwrap();
        let pipe = CString::new(place.at("home/site/pipe").as_os_str().as_bytes()).unwrap();
        // SAFETY: the name ends with a zero.
        #[allow(unsafe_code)]
        let made = unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) };
        assert_eq!(made, 0);
        // Relative, since a socket's path has to be short: it may not fit, and then there's none to test.
        let socket = UnixListener::bind(place.at("home/site/socket"));
        let folder = Folder::open(&place.at("home/site")).unwrap();
        for name in ["link.txt", "passwd.txt", "dangling", "pipe", "socket"] {
            for opened in [false, true] {
                assert!(folder.file(name, opened).is_err(), "{name}");
            }
            assert_eq!(save_place(&place.at("home/site").join(name), &[]), None, "{name}");
        }
        drop(socket);
    }

    #[test]
    fn links_are_followed_from_where_they_are() {
        let place = Place::new();
        fs::create_dir_all(place.at("home/a/b")).unwrap();
        for (to, at) in [
            ("../site", "home/a/up"),
            ("a/up", "home/twice"),
            ("a/../site", "home/odd"),
            ("//server/share", "home/server"),
            ("/etc", "home/etc"),
            ("/", "home/root"),
            ("/net/x", "home/net"),
            ("b/", "home/a/slash"),
        ] {
            symlink(to, place.at(at)).unwrap();
        }
        assert_eq!(place.shown(&place.at("home/a/up")), Some(place.at("home/site")));
        assert_eq!(place.shown(&place.at("home/twice")), Some(place.at("home/site")));
        assert_eq!(place.shown(&place.at("home/a/slash")), Some(place.at("home/a/b")));
        for folder in ["odd", "server", "etc", "etc/ssl", "root", "net"] {
            assert_eq!(place.shown(&place.at("home").join(folder)), None, "{folder}");
        }
        for n in 1..=9 {
            symlink(if n == 1 { "site".into() } else { format!("n{}", n - 1) }, place.at(&format!("home/n{n}")))
                .unwrap();
        }
        assert_eq!(place.shown(&place.at("home/n8")), Some(place.at("home/site")));
        assert_eq!(place.shown(&place.at("home/n9")), None);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_way_through_a_folder_that_cant_be_listed_still_works() {
        use std::os::unix::fs::PermissionsExt;

        let place = Place::new();
        place.write("home/site/x.txt", "x");
        fs::set_permissions(place.at("home"), fs::Permissions::from_mode(0o111)).unwrap();
        let folder = Folder::open(&place.at("home/site"));
        fs::set_permissions(place.at("home"), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(read(&folder.unwrap(), "x.txt", false).unwrap(), "x");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_file_replaced_while_its_opened_isnt_taken_for_another() {
        let place = Place::new();
        place.write("home/site/x.txt (deleted)", "x");
        let folder = Folder::open(&place.at("home/site")).unwrap();
        assert!(folder.file("x.txt (deleted)", false).is_err());
    }

    /// While a page reads, someone swaps its folder, a folder in it and the file itself for links.
    #[test]
    fn nothing_swapped_in_meanwhile_is_ever_read() {
        const ROUNDS: usize = 10_000;
        let place = Place::new();
        place.write("home/site/sub/x.txt", "inside");
        place.write("home/away/sub/x.txt", "outside");
        place.write("home/away/x.txt", "outside");
        for (to, at) in
            [("away", "home/site-link"), ("../away/sub", "home/sub-link"), ("../../away/sub/x.txt", "home/x-link")]
        {
            symlink(to, place.at(at)).unwrap();
        }
        let folder = Folder::open(&place.at("home/site")).unwrap();
        let done = AtomicBool::new(false);
        let (mut read_well, mut failed, mut wrong) = (0, 0, Vec::new());
        thread::scope(|scope| {
            // One swap at a time and always undone, or a rename could itself go through a link.
            scope.spawn(|| {
                let kept = place.at("home/kept");
                while !done.load(Ordering::Relaxed) {
                    for (thing, link) in [("site/sub/x.txt", "x-link"), ("site/sub", "sub-link"), ("site", "site-link")]
                    {
                        let (thing, link) = (place.at("home").join(thing), place.at("home").join(link));
                        fs::rename(&thing, &kept).unwrap();
                        fs::rename(&link, &thing).unwrap();
                        thread::yield_now();
                        fs::rename(&thing, &link).unwrap();
                        fs::rename(&kept, &thing).unwrap();
                    }
                }
            });
            for _ in 0..ROUNDS {
                match read(&folder, "sub/x.txt", false) {
                    Ok(text) if text == "inside" => read_well += 1,
                    Ok(text) => wrong.push(text),
                    Err(_) => failed += 1,
                }
                let shown = place.shown(&place.at("home/site"));
                if let Some(shown) = shown.filter(|shown| {
                    !["home/site", "home/away", "home/kept"].iter().any(|known| *shown == place.at(known))
                }) {
                    wrong.push(format!("{shown:?}"));
                }
            }
            done.store(true, Ordering::Relaxed);
        });
        assert!(wrong.is_empty(), "{wrong:?}");
        assert!(
            read_well > 0 && failed > 0,
            "{read_well} read, {failed} failed: the swaps have to hit some and miss some"
        );
    }
}

#[cfg(windows)]
mod windows {
    use super::*;

    #[test]
    fn other_names_of_a_file_dont_get_round_the_rules() {
        let place = Place::new();
        for name in ["index.html", ".env", "a long name.pem"] {
            place.write(&format!("home/site/{name}"), "text");
        }
        let folder = Folder::open(&place.at("home/site")).unwrap();
        assert_eq!(read(&folder, "INDEX.HTML", false).unwrap(), "text");
        for name in
            ["index.html::$DATA", "index.html:x", "nul", "index.html.", "index.html ", "ENV~1", "ALONGN~1.PEM", ".ENV"]
        {
            assert!(folder.file(name, false).is_err(), "{name}");
        }
    }

    #[test]
    fn servers_and_missing_drives_are_refused() {
        let place = Place::new();
        for folder in [r"\\localhost\c$\Users", r"\\?\C:\x", r"C:\", r"C:\Windows"] {
            assert_eq!(place.shown(Path::new(folder)), None, "{folder}");
        }
        assert!(Folder::open(Path::new(r"\\localhost\c$")).is_err());
    }
}
