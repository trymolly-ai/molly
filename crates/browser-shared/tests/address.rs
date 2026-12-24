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
fn an_address_that_wont_open_is_refused_and_never_searched() {
    for text in [
        "javascript:alert(1)",
        "data:text/html,x",
        "file:///etc/passwd",
        "file:///home/ana/my notes.txt",
        "file:/home/ana/my notes.txt",
        "file:x",
        "file://",
        "file://my server/x",
        "chrome://version",
        "mailto:a@b.c",
        "tel:123",
        "ftp://example.com",
        "https://me:pw@example.com",
        "https://me:my pw@example.com",
        "about:srcdoc",
        "BLOB:https://a.com/1",
        "view-source:https://a.com",
        "wss://a.com",
        "devtools://x",
        "filesystem:x",
        "vbscript:x",
        "molly-page://x",
        "chrome-extension://x/y",
    ] {
        assert_eq!(typed(text), text);
        assert!(refusal(text).is_some(), "{text}");
    }
    assert_eq!(refusal("https://me:pw@example.com"), Some(Refusal::Credentials));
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
fn only_harmless_links_reach_another_app() {
    for link in [
        "mailto:ana@example.com?subject=Hi",
        "mailto:a@b.c?SUBJECT=Hi%20there&body=x;cc=d@e.f",
        "mailto:a@b.c",
        "vscode://file/x",
        "slack://open",
        "TEL:+123",
        "zoommtg://zoom.us/join?confno=1",
    ] {
        assert!(app_link(link), "{link}");
    }
    let long = format!("tel:{}", "1".repeat(200));
    for link in [
        "mailto:a@b.c?attach=/etc/passwd",
        "mailto:a@b.c?%61ttach=x",
        "mailto:a@b.c?subject=x&ATTACHMENT=x",
        "mailto:a@b.c?subject=x%26attach=/etc/passwd",
        "mailto:a@b.c?",
        "mailto:",
        "mailto://a@b.c",
        "mailto:a?subject=%E2%80%AEx",
        "mailto:a?subject=%E2%80%8Bx",
        "mailto:a?subject=%FF",
        "mailto:a?body=x%0D%0ABcc:y",
        "mailto:a@b.c\" --flag",
        "vscode://a b",
        "vscode://a\"b",
        r"vscode://a\b",
        "vscode://é",
        "mailto:a%00b",
        "mailto:a%7Fb",
        "mailto:a%zz",
        "mailto:a%2",
        "mailto:a%",
        "slack:-flag",
        "slack://u@h/x",
        "",
        "mailto",
        ":x",
        "vscode ://x",
        &long,
    ] {
        assert!(!app_link(link), "{link:?}");
    }
    for scheme in [
        "http",
        "https",
        "file",
        "javascript",
        "data",
        "vbscript",
        "chrome",
        "chrome-extension",
        "about",
        "blob",
        "filesystem",
        "shell",
        "ms-msdt",
        "search-ms",
        "ms-officecmd",
        "smb",
        "molly",
        "molly-page",
        "someapp",
    ] {
        for rest in ["x", "//x", "/x", "query=x"] {
            assert!(!app_link(&format!("{scheme}:{rest}")), "{scheme}:{rest}");
        }
    }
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
        }
    }
}
