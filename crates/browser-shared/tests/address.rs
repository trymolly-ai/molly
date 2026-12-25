mod random;

use browser_shared::address::{Place, Refusal, app_link, may_download, may_load, origin, refusal, secure, site, typed};
use random::Random;

const PDF: &str = "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai";

#[test]
fn a_web_address_has_an_origin() {
    for (url, found) in [
        ("https://example.com/a?b#c", "https://example.com"),
        ("HTTP://Example.COM:8080", "http://example.com:8080"),
        ("  https://a.com\n", "https://a.com"),
        ("http://[::1]:3000/", "http://[::1]:3000"),
        ("http://[0:0::FFFF:127.0.0.1]", "http://[::ffff:7f00:1]"),
        ("http://example.com:/x", "http://example.com"),
        ("https://a.com:443", "https://a.com"),
        ("http://a.com:80/", "http://a.com"),
        ("https://a.com:80", "https://a.com:80"),
        ("https://example.com/@user", "https://example.com"),
        ("https://example.com?@user", "https://example.com"),
        ("http://a.com:0080", "http://a.com"),
        ("http://0x7f.1", "http://127.0.0.1"),
        ("http://a_b.example.com.", "http://a_b.example.com."),
    ] {
        assert_eq!(origin(url).as_deref(), Some(found), "{url}");
        assert_eq!(refusal(url), None, "{url}");
        assert_eq!(origin(found).as_deref(), Some(found));
    }
    assert_eq!(origin("https://münchen.de"), None);
    assert_eq!(refusal("https://münchen.de"), None);
}

#[test]
fn a_person_is_told_why_an_address_doesnt_open() {
    use Refusal::{Credentials, NotWeb};
    for (url, why) in [
        ("https://user:pw@example.com/", Credentials),
        ("https://good.com@evil.com/", Credentials),
        ("https://@a.com", Credentials),
        ("https://a@b@c.com", Credentials),
        ("https://user:pw@a.com:80", Credentials),
        ("https://", NotWeb),
        ("https:///path", NotWeb),
        ("http://exa mple.com", NotWeb),
        ("http://a.com:99999", NotWeb),
        ("http://a.com:+80", NotWeb),
        (r"http://good.com\@evil.com", NotWeb),
        (r"http://good.com\.evil.com", NotWeb),
        ("http:/a.com", NotWeb),
        ("http:a.com", NotWeb),
        ("http://a.com\t.evil.com", NotWeb),
        ("ht\ttp://a.com", NotWeb),
        ("http://good.com%2f.evil.com", NotWeb),
        ("http://%65vil.com", NotWeb),
        ("http://a.com\u{202e}moc.b", NotWeb),
        ("http://[::1", NotWeb),
        ("http://[::1]x", NotWeb),
        ("http://[fe80::1%25en0]", NotWeb),
        ("http://[a.com]", NotWeb),
        ("http://a:b:80", NotWeb),
        ("http://1.2.3.4.5", NotWeb),
        ("http://256.1.1.1", NotWeb),
        ("http://1.2.3.08", NotWeb),
        ("http://4294967296", NotWeb),
        ("", NotWeb),
        ("example.com", NotWeb),
        ("file:///etc/passwd", NotWeb),
        ("javascript:alert(1)", NotWeb),
        ("about:srcdoc", NotWeb),
        ("about:blankx", NotWeb),
        ("mailto:a@b.c", NotWeb),
        ("chrome://version", NotWeb),
        ("data:text/html,x", NotWeb),
    ] {
        assert_eq!(refusal(url), Some(why), "{url:?}");
        assert_eq!(origin(url), None, "{url:?}");
        assert!(!may_load(url, Place::Page), "{url:?}");
    }
    for url in ["about:blank", "ABOUT:blank", "about:blank#blocked", "about:blank?x"] {
        assert_eq!(refusal(url), None, "{url}");
    }
}

#[test]
fn each_place_loads_only_its_own_kinds() {
    let pdf = format!("{PDF}/index.html");
    // The address, then whether it may be a page, a frame, and part of a page.
    for (url, page, frame, part) in [
        ("https://a.com/", true, true, true),
        ("http://localhost:3000", true, true, true),
        ("http://192.168.1.4/", true, true, true),
        ("https://u:p@a.com/", false, false, true),
        ("about:blank", true, true, false),
        ("about:srcdoc", false, true, false),
        ("about:version", false, false, false),
        ("data:text/html,x", false, true, true),
        ("blob:https://a.com/1-2", false, true, true),
        ("blob:null/1-2", false, true, true),
        ("BLOB:https://a.com/1-2", false, true, true),
        (&pdf, false, true, true),
        (PDF, false, true, true),
        ("ws://a.com/x", false, false, true),
        ("wss://a.com:8080", false, false, true),
        ("ws://a b/", false, false, false),
        ("chrome://resources/js/x.js", false, false, true),
        ("chrome-untrusted://resources/x", false, false, true),
    ] {
        let loads = [Place::Page, Place::Frame, Place::Part].map(|place| may_load(url, place));
        assert_eq!(loads, [page, frame, part], "{url}");
    }
}

#[test]
fn nothing_else_loads_anywhere_however_its_wrapped() {
    let mut never: Vec<String> = [
        "file:///etc/passwd",
        "FILE:///x",
        "file:x",
        "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/x",
        "devtools://devtools/x",
        "ftp://a.com/x",
        "javascript:alert(1)",
        "vbscript:x",
        "mailto:a@b.c",
        "molly-page://x/index.html",
        "blob:",
        "blob:x",
        "blob:null",
        "data",
        "",
        ":",
        "//a.com",
        "unknown:x",
        "view-source:https://a.com",
        "filesystem:https://a.com/temporary/x",
        "blob:https://u:p@a.com/1",
    ]
    .map(String::from)
    .into();
    never.extend([format!("{PDF}.evil/x"), format!("{PDF}x/"), format!("{PDF}@a/"), format!("{PDF}:80/")]);
    for inner in ["file:///x", "molly-page://x/", "chrome://settings", &format!("{PDF}/x"), "FiLe:///x"] {
        for wrap in
            ["blob:", "filesystem:", "view-source:", " VIEW-SOURCE: ", "Blob:BLOB:", "blob: ", "view-source:blob:"]
        {
            never.push(format!("{wrap}{inner}"));
        }
    }
    for url in never {
        for place in [Place::Page, Place::Frame, Place::Part] {
            assert!(!may_load(&url, place), "{url:?} as {place:?}");
        }
        assert!(!may_download(&url) || url == "data", "{url:?}");
    }
    assert!(!may_load("chrome://settings", Place::Frame));
}

#[test]
fn downloads_come_from_the_web_or_the_page_itself() {
    for url in ["https://a.com/x.zip", "data:text/plain,x", "DATA:,x", "blob:null/1", "blob:http://a.com/1"] {
        assert!(may_download(url), "{url}");
    }
    for url in [
        "https://u:p@a.com/x",
        "file:///x",
        "blob:file:///x",
        "about:blank",
        "ftp://a.com/x",
        "wss://a.com",
        PDF,
        "chrome://x",
    ] {
        assert!(!may_download(url), "{url}");
    }
}

#[test]
fn only_https_and_this_computer_are_secure() {
    for origin in [
        "https://a.com",
        "http://localhost",
        "http://LOCALHOST:3000",
        "http://app.localhost",
        "http://localhost.",
        "http://127.0.0.1:80",
        "http://127.9.9.9",
        "http://127.1",
        "http://2130706433",
        "http://0x7f000001",
        "http://0177.0.0.1",
        "http://[::1]",
        "http://[::ffff:127.0.0.1]",
        "http://[::127.0.0.1]",
    ] {
        assert!(secure(origin), "{origin}");
    }
    for origin in [
        "http://a.com",
        "http://localhost.evil.com",
        "http://notlocalhost",
        "http://127.0.0.1.evil.com",
        "http://128.0.0.1",
        "http://192.168.1.4",
        "http://[::2]",
        "http://[::ffff:128.0.0.1]",
        "http://0.0.0.0",
        "http://localhost@evil.com",
        "http://u@localhost",
        "ws://localhost",
        "file://",
        "",
        "null",
    ] {
        assert!(!secure(origin), "{origin}");
    }
}

#[test]
fn typed_text_becomes_an_address_or_a_search() {
    for (text, address) in [
        ("example.com", "https://example.com"),
        ("  example.com/a  ", "https://example.com/a"),
        ("example.com:8443/x", "https://example.com:8443/x"),
        ("example.com?q=http://a", "https://example.com?q=http://a"),
        ("localhost", "http://localhost"),
        ("localhost:3000", "http://localhost:3000"),
        ("app.localhost:3000", "http://app.localhost:3000"),
        ("127.0.0.1", "http://127.0.0.1"),
        ("127.1:80", "http://127.1:80"),
        ("localhost:3000?for=ana@site.com", "http://localhost:3000?for=ana@site.com"),
        ("2130706433:3000", "http://2130706433:3000"),
        ("0x7f000001:3000", "http://0x7f000001:3000"),
        ("[::1]:5173", "http://[::1]:5173"),
        ("[::ffff:127.0.0.1]", "http://[::ffff:127.0.0.1]"),
        ("[2001:db8::1]", "https://[2001:db8::1]"),
        (":5173/app", "http://localhost:5173/app"),
        ("192.168.1.4", "https://192.168.1.4"),
        ("münchen.de", "https://münchen.de"),
        ("", "about:blank"),
        ("   ", "about:blank"),
        ("ABOUT:BLANK", "about:blank"),
    ] {
        assert_eq!(typed(text), address);
        assert_eq!(refusal(address), None, "{address}");
    }
    assert_eq!(typed("how do tides work"), "https://www.google.com/search?q=how%20do%20tides%20work");
    assert_eq!(typed("naïve -_.!~*'() &+%"), "https://www.google.com/search?q=na%C3%AFve%20-_.!~*'()%20%26%2B%25");
    for text in [
        "rust",
        "what is example.com",
        "a@b",
        "ana@example.com",
        "example..com",
        ".com",
        "example.",
        "https://",
        "https://exa mple.com",
        "2024",
        "0x7f000001",
        "localhost:99999",
        ":0",
        ":99999",
        ":",
        "foo:",
        "1.2.3.4.5",
        "[::1",
        "file: a list",
        "what is http://a.com",
        "about cats: a list",
        "?",
        "/",
        "a/b.c",
    ] {
        assert!(typed(text).starts_with("https://www.google.com/search?q="), "{text:?} became {}", typed(text));
    }
}

#[test]
fn what_only_the_person_should_know_is_refused_and_never_searched() {
    for text in [
        // Places on this computer and in the browser.
        "file:///etc/passwd",
        "file:///home/ana/my notes.txt",
        "file:/home/ana/my notes.txt",
        "file:x",
        "file://",
        "file://my server/x",
        r"C:\Users\ana\my notes.txt",
        "c:/Users/ana/key.txt",
        "filesystem:x",
        "BLOB:https://a.com/1",
        "about:srcdoc",
        "view-source:https://a.com",
        "chrome://version",
        "chrome:version",
        "chrome-extension://x/y",
        "chrome-error:x",
        "devtools://x",
        "molly-page://x",
        // What holds the thing itself.
        "data:text/html,x",
        "javascript:alert(1)",
        "vbscript:x",
        // People.
        "mailto:a@b.c",
        "tel:123",
        "SMS:+15105550101",
        "facetime:ana@example.com",
        // Servers that aren't for pages, and passwords.
        "wss://a.com",
        "ws:a.com/?key=1",
        "ftp://example.com",
        "ftp://me:pw@example.com/x",
        "https://me:pw@example.com",
        "https://me:my pw@example.com",
    ] {
        assert_eq!(typed(text), text);
        assert!(refusal(text).is_some(), "{text}");
    }
    assert_eq!(refusal("https://me:pw@example.com"), Some(Refusal::Credentials));
    // A host can be called like a scheme.
    for host in ["chrome-box:3000", "chrome-dev.example.com:8443", "ftp:8080", "data.example.com:80"] {
        assert!(typed(host).ends_with(&format!("://{host}")) && refusal(&typed(host)).is_none(), "{host}");
    }
    // Words with a colon are still words.
    for text in [
        "std::vec",
        "site:example.com",
        "cursor:pointer",
        "error:E0308",
        "chromecast:setup",
        "c:",
        "C: drive full",
        "data: a novel",
        "tel: who called",
    ] {
        assert!(typed(text).starts_with("https://www.google.com/search?q="), "{text:?} became {}", typed(text));
    }
}

#[test]
fn a_path_or_a_password_is_refused_and_never_searched() {
    for text in [
        "/home/ana/notes.txt",
        "/home/ana/my notes.txt",
        "/Users/ana",
        "/users/Ana/Tax 2026/a.pdf",
        "/var/home/ana/my notes.txt",
        "/Volumes/Backup/my notes.txt",
        "/run/media/ana/my disk/x",
        "/srv/client/plan.md",
        "/etc/passwd",
        "/r/home/x",
        "~/notes.txt",
        "~/my notes.txt",
        r"~\notes.txt",
        r"\\server\share",
        r"\\server\share\my notes.txt",
        r"\\?\C:\Users\ana\my notes.txt",
        "//server/share",
        "//server/share/my notes.txt",
        "https://me:p#ss@site.com",
    ] {
        assert_eq!(typed(text), text);
        assert_eq!(refusal(text), Some(Refusal::NotWeb), "{text}");
    }
    for text in [
        "me:password@site.com",
        "me:password@site.com/a/b",
        "me:p#s?s:w@rd@site.com",
        "me:password@server",
        "me:password@localhost:3000",
        "me:password@192.168.1.4",
        "me:password@[::1]:80",
        "https://me:password@site.com",
    ] {
        assert_eq!(typed(text), text);
        assert_eq!(refusal(text), Some(Refusal::Credentials), "{text}");
    }
    for text in [
        "/",
        "//",
        "~",
        "~/",
        r"\\",
        "/help",
        "/home",
        "/plugin install a/b",
        "/r/rust",
        "/r/rust/top",
        "/u/ana",
        "/usr/bin/env: No such file or directory",
        "/etc/hosts format",
        "~5 minutes",
        "~5/day",
        "and/or",
        "24/7",
        "// fix this and/or that",
        r"\n",
        r"\\n",
        r"\\d+\\s",
        r"\\n and \\t",
        "what does a:b@c mean",
        "ana@example.com",
        "git@github.com:a/b",
        "npm:react@18.2.0",
        "site:medium.com/@ana",
    ] {
        assert!(typed(text).starts_with("https://www.google.com/search?q="), "{text:?} became {}", typed(text));
    }
}

#[test]
fn a_prompt_shows_whose_site_it_is() {
    let long = format!("https://{}.evil.com", "a".repeat(80));
    for (origin, shown) in [
        ("https://example.com", "example.com"),
        ("https://example.com/path?q", "example.com"),
        ("http://localhost:3000", "localhost:3000"),
        ("https://xn--pple-43d.com", "xn--pple-43d.com"),
        (&long, &format!("…{}.evil.com", "a".repeat(54))),
        ("https://bank.com@evil.com", ""),
        ("https://аpple.com", ""),
        ("null", ""),
        ("", ""),
    ] {
        assert_eq!(site(origin), shown);
    }
    let exact = format!("{}.com", "a".repeat(60));
    assert_eq!(site(&format!("https://{exact}")), exact);
}

#[test]
fn a_link_reaches_another_app_only_if_that_can_do_no_harm() {
    for link in [
        "tel:+1-201-555-0123;ext=4",
        "TEL:+123",
        "sms:+15105550101?body=hello%20there",
        "facetime:ana@example.com",
        "slack://open",
        "zoommtg://zoom.us/join?confno=1&pwd=a.b",
        "msteams://teams.microsoft.com/l/call/0/0?users=ana@example.com",
        "vscode://file/x",
        "vscode://vscode-remote/ssh-remote+ana@example.com/x",
        "vscode:mcp/install?%7B%22name%22%3A%22a%22%7D",
        "x-github-client://openRepo/https://github.com/a/b?branch=x%252Fy",
        "spotify:track:1",
        "obsidian://open?vault=a%20b&file=100%25",
        "tg://resolve?domain=a#x",
        "todoist://openquickadd?content=Read%20it&description=a",
    ] {
        assert!(app_link(link), "{link}");
    }
    for link in [
        // Ends the argument it's in, or the line.
        "vscode://a b",
        "vscode://a\"b",
        r"vscode://a\b",
        "vscode://a\tb",
        "vscode://a`b",
        "vscode://a|b",
        "vscode://a<b>",
        "vscode://é",
        "slack://a%0Ab",
        "slack://a%00b",
        "slack://a%7Fb",
        "slack://a%250Db",
        // Reads as an option.
        "slack:-flag",
        "slack:--flag",
        "slack:%2Dflag",
        "slack:%252dflag",
        // Says one site and means another.
        "slack://u@h/x",
        "slack://good.com%40evil.com/x",
        "slack:%2F%2Fu@h",
        "slack:%",
        "slack:a%2",
        "slack:a%zz",
        "tel:*21*123%23",
        "tel:%2A21",
        "tel:#31#1",
        // One app for both: the first starts a call.
        "webexteams://meet?sip=a@b.com",
        "webexteams://im?email=a@b.com",
        "",
        "tel",
        ":x",
        "vscode ://x",
        " vscode://x",
        "vscode%3A//x",
    ] {
        assert!(!app_link(link), "{link:?}");
    }
    let long = |length: usize| format!("tel:{}", "1".repeat(length - 4));
    assert!(app_link(&long(2048)) && !app_link(&long(2049)));
}

/// What isn't known is refused, whatever it is. So this tries what looks like the known ones, every
/// short name there can be, and one of each kind that would do harm.
#[test]
fn what_no_known_app_opens_isnt_even_asked_about() {
    const KNOWN: [&str; 22] = [
        "vscode",
        "vscode-insiders",
        "cursor",
        "zed",
        "jetbrains",
        "x-github-client",
        "linear",
        "figma",
        "notion",
        "obsidian",
        "todoist",
        "slack",
        "msteams",
        "zoommtg",
        "discord",
        "tg",
        "whatsapp",
        "mailto",
        "tel",
        "sms",
        "facetime",
        "spotify",
    ];
    let mut others: Vec<String> = vec![String::new()];
    for known in KNOWN {
        assert!(app_link(&format!("{known}:x")) && app_link(&format!("{}:x", known.to_uppercase())), "{known}");
        others.extend(["s", "x", "-", "+", ".", "1"].map(|more| format!("{known}{more}")));
        others.extend(["x-", "web+", "ms-"].map(|before| format!("{before}{known}")));
        others.extend((0..known.len()).map(|at| [&known[..at], &known[at + 1..]].concat()));
    }
    let letters = || 'a'..='z';
    others.extend(letters().map(String::from));
    others.extend(letters().flat_map(|a| letters().map(move |b| format!("{a}{b}"))));
    others.extend(letters().flat_map(|a| letters().flat_map(move |b| letters().map(move |c| format!("{a}{b}{c}")))));
    let harmful = [
        // Loads in the browser, past what it may load.
        ["https", "file", "javascript", "view-source", "molly-page"],
        // Starts a program or an installation, or changes a setting.
        ["shell", "ms-msdt", "ms-appinstaller", "ms-settings", "x-apple.systempreferences"],
        // Signs the person in at a server.
        ["smb", "afp", "search-ms", "ssh", "ldap"],
        // Apps that pages no longer have links for, and one nobody knows.
        ["zoomus", "github-mac", "github-windows", "some-app", "molly"],
    ];
    others.extend(harmful.concat().into_iter().map(String::from));
    for scheme in others.iter().filter(|other| !KNOWN.contains(&&***other)) {
        for rest in ["x", "//x", "a@b.c"] {
            assert!(!app_link(&format!("{scheme}:{rest}")), "{scheme}:{rest}");
        }
    }
}

#[test]
fn a_mail_link_only_writes_a_message_the_person_sees_whole() {
    for link in [
        "mailto:a@b.c",
        "mailto:a@b.c,d%25e@f.g",
        "mailto:?to=a@b.c&subject=Hi",
        "MAILTO:a@b.c?SUBJECT=Hi%20there&body=x;cc=d@e.f",
        "mailto:a@b.c?subject=100%25%20of%20it",
        "mailto:a@b.c?subject=caf%C3%A9%20%E2%9D%A4%EF%B8%8F",
        "mailto:a@b.c?body=https://x.test/?a=1%26b=2",
        "mailto:a@b.c?subject=The%20attachment%20you%20sent",
    ] {
        assert!(app_link(link), "{link}");
    }
    for link in [
        "mailto:",
        "mailto://a@b.c",
        "mailto:%2F%2Fa@b.c",
        "mailto:-a@b.c",
        "mailto:%2Da@b.c",
        "mailto:a@b.c?",
        "mailto:a@b.c?subject",
        "mailto:a@b.c?subject=x&",
        // Attaches a file, also in an app that decodes twice or splits elsewhere.
        "mailto:a@b.c?attach=/etc/passwd",
        "mailto:a@b.c?attachment=x",
        "mailto:a@b.c?Attachments=x",
        "mailto:a@b.c?attach-file=x",
        "mailto:a@b.c?%61ttach=x",
        "mailto:a@b.c?subject=x&ATTACHMENT=x",
        "mailto:a@b.c?subject=x;attach=x",
        "mailto:a@b.c?subject=x%26attach=/etc/passwd",
        "mailto:a@b.c?subject=x%26attach%20=x",
        "mailto:a@b.c?subject=x%2526%2561ttach%253Dx",
        "mailto:a@b.c%3Fattach%3Dx",
        "mailto:a@b.c?subject=100%25!%2526%2561ttach%253Dx",
        // Sends it to someone who isn't seen.
        "mailto:a@b.c?bcc=d@e.f",
        "mailto:a@b.c?subject=x&BCC=d@e.f",
        "mailto:a@b.c?subject=x%26bcc=d@e.f",
        "mailto:a@b.c%3Fbcc%3Dd@e.f",
        "mailto:a@b.c?subject=x%0D%0ABcc:d@e.f",
        // Other headers, which RFC 6068 calls unsafe.
        "mailto:a@b.c?from=x",
        "mailto:a@b.c?reply-to=x",
        "mailto:a@b.c?content-type=text/html",
        "mailto:a@b.c?x-mailer=x",
        // Isn't what it seems.
        "mailto:a?subject=%E2%80%AEx",
        "mailto:a?subject=%E2%80%8Bx",
        "mailto:a?subject=%E2%80%A8x",
        "mailto:a?subject=%C2%85x",
        "mailto:a?subject=%F3%A0%81%81x",
        "mailto:a?subject=%25E2%2580%25AEx",
        "mailto:a?subject=%FF",
        "mailto:a@b.c\" --flag",
    ] {
        assert!(!app_link(link), "{link:?}");
    }
}

#[test]
fn no_way_of_writing_a_mail_link_attaches_or_hides() {
    let mut random = Random::new();
    let pieces = ["attach", "ATTACHMENT", "bcc", "=", "&", ";", "?", "subject=", "body=", "a@b.c", "x", "/", "-"];
    let mut offered = 0;
    for _ in 0..200_000 {
        let written: String = (0..=random.below(6)).map(|_| pieces[random.below(pieces.len())]).collect();
        // Each letter as it is, or behind a code, or behind a code of that.
        let mut link = String::from("mailto:");
        for b in written.bytes() {
            match random.below(12) {
                0 => link.push_str(&format!("%{b:02x}")),
                1 => link.push_str(&format!("%25{b:02X}")),
                _ => link.push(char::from(b)),
            }
        }
        if app_link(&link) {
            offered += 1;
            let written = written.to_ascii_lowercase();
            for field in ["attach=", "attachment=", "&bcc=", "?bcc=", ";bcc="] {
                assert!(!written.contains(field), "{link}");
            }
            assert!(!written.starts_with(['-']) && !written.starts_with("//"), "{link}");
        }
    }
    assert!(offered > 1_000, "only {offered} were offered");
}

const PIECES: [&str; 44] = [
    "http",
    "https",
    "HTTPS",
    "file",
    "blob",
    "about:blank",
    "data",
    "javascript",
    "view-source",
    "mailto",
    "://",
    ":",
    "/",
    "//",
    "\\",
    "@",
    "?",
    "#",
    ".",
    "..",
    " ",
    "\t",
    "\n",
    "%",
    "%2f",
    "%00",
    "[",
    "]",
    "::1",
    "[::1]",
    "localhost",
    "example.com",
    "127.0.0.1",
    "0x7f",
    "080",
    "443",
    "65536",
    "a",
    "é",
    "-",
    "\u{202e}",
    "null/",
    "&",
    "=",
];

#[test]
fn typing_an_answer_again_changes_nothing() {
    let mut random = Random::new();
    for _ in 0..200_000 {
        let text = random.text(&PIECES, 8);
        let once = typed(&text);
        assert_eq!(typed(&once), once, "{text:?}");
        // Only what was an address already may be refused, never what Molly made of plain words.
        assert!(refusal(&once).is_none() || once == text.trim(), "{text:?} became {once:?}");
    }
}

#[test]
fn whatever_the_text_the_rules_agree() {
    let mut random = Random::new();
    for _ in 0..200_000 {
        let url = random.text(&PIECES, 8);
        let page = may_load(&url, Place::Page);
        assert_eq!(page, refusal(&url).is_none(), "{url:?}");
        if page {
            assert!(may_load(&url, Place::Frame), "{url:?}");
        }
        if let Some(origin) = origin(&url) {
            assert!(page && may_download(&url), "{url:?}");
            assert_eq!(browser_shared::address::origin(&origin).as_ref(), Some(&origin), "{url:?}");
            assert!(!origin.contains(['@', '\\', '%', ' ']) && origin.is_ascii(), "{url:?}");
        }
        assert!(site(&url).chars().count() <= 64);
        if app_link(&url) {
            assert!(!url.contains(['"', ' ', '\\', '\n']) && url.is_ascii(), "{url:?}");
            assert!(!page && !may_download(&url), "{url:?}");
        }
    }
}
