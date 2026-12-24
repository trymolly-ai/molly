mod random;

use std::path::{Path, PathBuf};

use browser_shared::files::System::{self, Linux, Mac, Windows};
use browser_shared::files::{content_type, decoded, is_local, may_read, may_show, path_of, safe_name};
use random::Random;

#[test]
fn a_file_address_becomes_its_path() {
    for (url, system, path) in [
        ("file:///home/ana/a%20b.mp4", Linux, "/home/ana/a b.mp4"),
        ("FILE:///home/ana/x/../a.mp3?t=2", Mac, "/home/ana/a.mp3"),
        (" file:///a//b/./c#x ", Linux, "/a/b/c"),
        ("file:///a/%2e%2e/b", Linux, "/b"),
        ("file:///a%3fb%23c%25d", Linux, "/a?b#c%d"),
        ("file:///", Linux, "/"),
        ("file:///C:/Users/ana/a.mp4", Windows, "C:/Users/ana/a.mp4"),
        (r"file:///C:\Users\ana\a.mp4", Windows, "C:/Users/ana/a.mp4"),
        ("file:///C:/Users/ana/%E6%A1%9C.mp4", Windows, "C:/Users/ana/桜.mp4"),
    ] {
        assert_eq!(path_of(url, system), Some(PathBuf::from(path)), "{url}");
    }
    let everywhere = [
        "file:///../a",
        "file:///a/../../b",
        "file:///a%2fb",
        "file:///a%5Cb",
        "file:///a%zz",
        "file:///a%2",
        "file:///a%00b",
        "file:///a%0ab",
        "file:///a%ff",
        "file://server/share/a.mp4",
        "file:////server/share/a",
        r"file:///\server\a",
        r"file://\\server\a",
        "file:/a",
        "file:a",
        "file://",
        "https://x.test/a.mp4",
        "/a",
        "",
        "file://localhost/a",
    ];
    for url in everywhere {
        for system in [Mac, Windows, Linux] {
            assert_eq!(path_of(url, system), None, "{url} on {system:?}");
        }
    }
    for url in [
        "file:///C:/a.txt:hidden",
        "file:///C:/a.txt%3Ahidden",
        "file:///C:/NUL",
        "file:///C:/a./b",
        "file:///C:/a%20/b",
        "file:///C:/..%20/b",
        "file:///etc/x",
        "file:///C:",
        "file:///C:/../x",
        "file:///CC:/x",
        "file:///C%7C/x",
        "file:///",
    ] {
        let found = path_of(url, Windows);
        assert!(found.is_none() || url == "file:///C:" && found == Some("C:/".into()), "{url}: {found:?}");
    }
}

#[test]
fn a_path_survives_its_address() {
    let mut random = Random::new();
    for _ in 0..50_000 {
        let part = |random: &mut Random| {
            random.text(&["a", "b c", ".", "é", "桜", "%41", "?", "#", "&", "+", "x.html"], 5).replace(['/', '\\'], "_")
        };
        let parts: Vec<String> = (0..3)
            .map(|_| part(&mut random))
            .filter(|p| !matches!(&**p, "" | "." | "..") && !p.contains(char::is_control))
            .collect();
        let path = format!("/{}", parts.join("/"));
        let url: String =
            path.bytes()
                .map(|b| {
                    if b.is_ascii_alphanumeric() || b == b'/' { char::from(b).to_string() } else { format!("%{b:02X}") }
                })
                .collect();
        assert_eq!(path_of(&format!("file://{url}"), Linux), Some(PathBuf::from(&path)));
    }
}

#[test]
fn a_file_is_what_its_ending_says() {
    for (name, kind) in [
        ("a.html", "text/html; charset=utf-8"),
        ("A.HTM", "text/html; charset=utf-8"),
        ("a.css", "text/css; charset=utf-8"),
        ("a.b.mjs", "text/javascript; charset=utf-8"),
        ("a.js.map", "application/json; charset=utf-8"),
        ("a.svg", "image/svg+xml"),
        ("a.jpeg", "image/jpeg"),
        ("a.ico", "image/x-icon"),
        ("a.woff2", "font/woff2"),
        ("a.wasm", "application/wasm"),
        ("a.webm", "video/webm"),
        ("a.ogv", "video/ogg"),
        ("a.mp3", "audio/mpeg"),
        ("a.wav", "audio/wav"),
        ("a.m4v", "video/mp4"),
        ("a.pdf", "application/pdf"),
        ("a.log", "text/plain; charset=utf-8"),
        ("a.yml", "text/yaml; charset=utf-8"),
        ("a.xml", "application/xml; charset=utf-8"),
        ("html", "application/octet-stream"),
        ("a.", "application/octet-stream"),
        ("a.html/b", "application/octet-stream"),
        ("", "application/octet-stream"),
    ] {
        assert_eq!(content_type(name), kind, "{name}");
    }
}

#[test]
fn a_download_gets_a_name_that_hides_nothing() {
    let long = format!("{}.exe", "a".repeat(300));
    for (name, safe) in [
        ("report.pdf", "report.pdf"),
        ("../../.bashrc", ".._.._.bashrc"),
        (r"a/b\c.txt", "a_b_c.txt"),
        ("", "file"),
        (".", "file"),
        ("..", "file"),
        (". .", "file"),
        ("name. . ", "name"),
        ("  a.txt", "a.txt"),
        ("NUL", "_NUL"),
        ("con.txt", "_con.txt"),
        ("COM1.log", "_COM1.log"),
        ("com¹", "_com¹"),
        ("console.txt", "console.txt"),
        ("com10", "com10"),
        ("x\u{202e}gpj.exe", "xgpj.exe"),
        ("a\r\nb\0c", "a__b_c"),
        ("a:b*c?d\"e<f>g|h", "a_b_c_d_e_f_g_h"),
        (&long, &long[long.len() - 120..]),
    ] {
        assert_eq!(safe_name(name), safe, "{name:?}");
    }
}

#[test]
fn a_safe_name_is_one_on_every_system_and_stays_so() {
    let mut random = Random::new();
    let pieces = [
        "a",
        ".",
        " ",
        "NUL",
        "com1",
        ".exe",
        "桜",
        "é",
        "/",
        "\\",
        ":",
        "\u{202e}",
        "\0",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "桜桜桜桜桜桜桜桜桜桜桜桜桜桜桜桜桜桜桜",
    ];
    for round in 0..100_000 {
        let most = if round % 100 == 0 { 400 } else { 12 };
        let name = random.text(&pieces, most);
        let safe = safe_name(&name);
        assert_eq!(safe_name(&safe), safe, "{name:?}");
        assert!(!safe.is_empty() && safe.chars().count() <= 120 && safe.len() <= 240, "{name:?}");
        assert!(
            is_local(&format!("C:\\{safe}"), Windows) && is_local(&format!("/{safe}"), Linux),
            "{name:?} became {safe:?}"
        );
        assert!(may_read(&safe, true, Windows), "{name:?} became {safe:?}");
    }
}

#[test]
fn a_name_that_hides_a_separator_isnt_decoded() {
    assert_eq!(decoded("a%20b%C3%A9").as_deref(), Some("a bé"));
    for name in ["a%2fb", "a%2Fb", "a%5cb", "%00", "%0a", "%c2%80", "%", "%4", "%gg", "%ff", "%+1"] {
        assert_eq!(decoded(name), None, "{name}");
    }
    // Once only: what comes out isn't decoded again.
    assert_eq!(decoded("%252e").as_deref(), Some("%2e"));
}

#[test]
fn paths_to_other_computers_and_devices_arent_local() {
    let long = format!("/{}", "a/".repeat(2048));
    for path in ["/home/ana/a.txt", "/run/user/1000/x", "/network-notes", "/", "/a:b", "/a "] {
        assert!(is_local(path, Linux) && is_local(path, Mac), "{path}");
    }
    for path in [r"C:\Users\ana", "c:/a/b", r"C:\console.txt", r"C:\com10", r"C:\"] {
        assert!(is_local(path, Windows), "{path}");
    }
    for path in [
        "",
        "a",
        "./a",
        "~/a",
        "//server/share",
        r"\\server\share",
        r"/\server",
        r"\/server",
        "file:///a",
        "FILE:/a",
        "/a/../b",
        "/..",
        "/a\nb",
        "/a\u{85}",
        "/a\u{202e}b",
        "/\u{feff}a",
        &long,
        r"\\?\C:\a",
        r"\\.\C:\a",
        r"\??\C:\a",
        "//?/C:/a",
        "//./pipe/x",
    ] {
        for system in [Mac, Windows, Linux] {
            assert!(!is_local(path, system), "{path:?} on {system:?}");
        }
    }
    for path in [
        "/net",
        "/net/server/x",
        "/NET/x",
        "/./net/x",
        "/Network/Servers",
        "/misc/x",
        "/afs/x",
        "/run/user/1000/gvfs",
        "/run/user/1000/gvfs/smb-share",
    ] {
        assert!(!is_local(path, Linux) && !is_local(path, Mac), "{path}");
    }
    for path in [
        "/home/ana",
        "C:",
        "C:a",
        r"C:foo\bar",
        r"C:\a:b",
        r"C:\a.txt::$DATA",
        r"C:\nul",
        r"C:\a\Com1 .log",
        r"C:\aux.",
        r"C:\a.\b",
        r"C:\a \b",
        r"C:\CONIN$",
        r"C:\LPT².x",
        r"C:\a\..\b",
        r"C:\a?",
        "é:\\a",
    ] {
        assert!(!is_local(path, Windows), "{path}");
    }
}

#[test]
fn a_page_gets_its_own_folder_and_no_wide_one() {
    let check = |system: System, home: &str, shown: &[&str], refused: &[&str]| {
        for folder in shown {
            assert!(may_show(folder, home, system), "{folder} on {system:?}");
        }
        for folder in refused {
            assert!(!may_show(folder, home, system), "{folder} on {system:?}");
        }
    };
    let shown = [
        "/home/ana/site",
        "/home/ana/site/",
        "/home/ana/Documents/site",
        "/srv/site",
        "/tmp/x",
        "/home/ana/.cache/molly/pages/1",
        "/var/home/bob/x",
        "/home/anabel",
    ];
    let refused = [
        "/",
        "/home",
        "/home/ana",
        "/home/ana/",
        "/home/ana/Documents",
        "/home/ana/Downloads",
        "/home/ana/Desktop",
        "/home/ana/documents",
        "/var",
        "/var/home",
        "/Users",
        "/HOME",
        "/etc",
        "/etc/nginx",
        "/usr/share/doc",
        "/proc/self/cwd",
        "/root/x",
        "/dev/shm/x",
        "/sys",
        "/boot",
        "/bin",
        "/sbin/x",
        "/ETC/x",
        "site",
        "",
        "/home/ana/../bob",
        "//server/share",
        "/home/ana//site",
        "/home/./ana/site",
        "/net/x/y",
    ];
    check(Linux, "/home/ana", &shown, &refused);
    check(Linux, "/srv/people/ana", &["/srv/people/ana/x", "/srv/other"], &["/srv", "/srv/people", "/srv/people/ana"]);
    check(
        Mac,
        "/Users/ana",
        &[
            "/Users/ana/site",
            "/Users/ana/Library/Caches/molly/pages/1",
            "/Users/ana/Documents/site",
            "/private/var/folders/a/b/T/x",
            "/private/tmp/x",
            "/Volumes/Disk/site",
        ],
        &[
            "/users/ANA/documents",
            "/Users/ANA",
            "/Users",
            "/Users/ana/Library",
            "/Library/x",
            "/System/x",
            "/private/etc/x",
            "/private/var",
            "/private",
            "/var",
        ],
    );
    check(
        Windows,
        r"C:\Users\ana",
        &[
            r"C:\code\site",
            "C:/code/site",
            r"C:\Users\ana\site",
            r"C:\Users\ana\AppData\Local\molly\pages\1",
            r"C:\Users\ana\OneDrive\site",
            r"D:\site",
            r"D:\Users\ana",
        ],
        &[
            r"C:\",
            r"D:\",
            r"C:\Users",
            r"C:\USERS\",
            r"c:\windows\temp",
            r"C:\Program Files (x86)\x",
            r"C:\ProgramData",
            r"\\srv\share\x",
            "C:site",
            r"\\?\UNC\srv\x",
            r"\\?\C:\code",
            r"c:\users\ANA",
            r"C:\Users\ana\Documents",
            r"C:\Users\ana\AppData",
            r"C:\Users\ana\AppData\Local",
            r"C:\Users\ana\appdata\roaming",
            r"C:\Users\ana\OneDrive",
            r"C:\Users\ana\OneDrive\Documents",
            r"C:\Users\ana\OneDrive - Work\Desktop",
            r"C:\code\\site",
            r"C:\code\.\site",
            r"C:\NUL\x",
        ],
    );
    // A home that can't be told, or on a server.
    assert!(!may_show("/srv/site", "", Linux) && !may_show(r"C:\code\site", r"\\srv\home\ana", Windows));
}

#[test]
fn a_page_cant_ask_for_secrets_or_outside_its_folder() {
    for name in ["style.css", "img/a b.png", "keys/readme.txt", "a..b", "monkey.js", "public.key.html"] {
        for system in [Mac, Windows, Linux] {
            assert!(may_read(name, false, system), "{name}");
        }
    }
    let secrets = [
        ".env",
        ".git/config",
        "a/.ssh/x",
        "server.pem",
        "keys/server.PEM",
        "a.key",
        "a.pfx",
        "a.P12",
        "secrets.json",
        "SECRETS.yaml",
        "credentials",
        "aws/Credentials",
        "id_rsa",
        "ID_ED25519",
        "id_dsa",
        "id_ecdsa",
    ];
    for name in secrets {
        assert!(!may_read(name, false, Linux), "{name}");
        // The person may open one themselves, right in its folder.
        assert_eq!(may_read(name, true, Linux), !name.contains('/'), "{name}");
    }
    for name in
        ["", ".", "..", "../x", "a/../x", "a/./x", "a//x", "/x", "x/", r"a\b", "a\0", "a\n", "C:x", "C:/x", "c:"]
    {
        for opened in [false, true] {
            for system in [Mac, Windows, Linux] {
                assert!(!may_read(name, opened, system), "{name:?}");
            }
        }
    }
    for name in ["index.html::$DATA", "nul", "a/con.js", "style.css.", "style.css ", "a /b", "a?b"] {
        assert!(!may_read(name, true, Windows) && !may_read(name, false, Windows), "{name}");
    }
}

#[test]
fn whatever_the_name_it_stays_in_its_folder() {
    let mut random = Random::new();
    for _ in 0..200_000 {
        let name = random.text(&["a", "..", ".", "/", "\\", " ", "C:", ":", ".env", "nul", "b.html", "%2f"], 8);
        for system in [Mac, Windows, Linux] {
            if may_read(&name, false, system) {
                let inside = Path::new("/folder").join(&name);
                assert!(
                    inside.starts_with("/folder")
                        && inside.components().all(|part| !matches!(part, std::path::Component::ParentDir)),
                    "{name:?}"
                );
                assert!(!name.starts_with('.') && !name.contains("/."), "{name:?}");
            }
        }
    }
}
