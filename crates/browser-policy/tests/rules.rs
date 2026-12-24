//! What a page, a download and an agent may reach through the in-app browser. These rules are
//! Molly's own list, checked from outside, so the code behind them can change and they stay.

use browser_policy::*;
use serde_json::json;

const NONE: &[String] = &[];

#[test]
fn a_tab_opens_only_the_web_and_a_blank_page() {
    for open in ["https://example.com", "http://localhost:3000/a?b#c", "HTTPS://EXAMPLE.COM/", "http://[::1]:8080/", "about:blank"] {
        assert_eq!(frame_guard(open, true, NONE), None, "{open}");
    }
    for closed in [
        "file:///etc/passwd", "FILE:///etc/passwd", " file:///etc/passwd", "view-source:file:///etc/passwd", "view-source:https://example.com",
        "blob:file:///x", "filesystem:file:///x", "javascript:alert(1)", "data:text/html,hi", "chrome://settings", "devtools://devtools/x",
        "chrome-extension://abc/page.html", "oc-preview://someone/index.html", "ftp://example.com", "https://", "https:///path", "http://exa mple.com",
    ] {
        assert!(frame_guard(closed, true, NONE).is_some(), "{closed}");
    }
}

#[test]
fn no_address_carries_a_password() {
    for url in ["https://me:secret@example.com", "http://me@example.com/a", "HTTP://a:b@localhost:3000", "https://good.com@evil.com/"] {
        for top in [true, false] { assert_eq!(frame_guard(url, top, NONE), Some(Refusal::Credentials), "{url}"); }
        assert_eq!(destination_origin(url), None);
        assert!(!download_url_allowed(url), "{url}");
    }
    // An `@` after the host is part of the address.
    assert_eq!(destination_origin("https://example.com/@me").as_deref(), Some("https://example.com"));
}

#[test]
fn a_page_cannot_reach_your_files_or_the_browser_itself() {
    for url in ["file:///etc/passwd", "FILE:///C:/Users", "file://server/share", "blob:file:///x", "view-source:file:///x", "filesystem:file:///x", "oc-preview://a/b"] {
        assert!(!subresource_allowed(url, NONE), "{url}");
        assert!(frame_guard(url, false, NONE).is_some(), "{url}");
        assert!(!download_url_allowed(url), "{url}");
    }
    for url in ["chrome://settings", "devtools://x/y", "chrome-untrusted://x", "view-source:https://example.com"] {
        assert!(frame_guard(url, false, NONE).is_some(), "{url}");
    }
    for url in ["https://example.com/a.png", "data:image/png;base64,AA==", "blob:https://example.com/1", "wss://example.com/live"] {
        assert!(subresource_allowed(url, NONE), "{url}");
    }
    for frame in ["about:srcdoc", "blob:https://example.com/1", "data:text/html,hi", "https://example.com"] {
        assert_eq!(frame_guard(frame, false, NONE), None, "{frame}");
    }
    for url in ["chrome-extension://a/b", "chrome://x", "devtools://x", "blob:chrome-extension://a/b", "blob:oc-preview://a/b", "javascript:1", ""] {
        assert!(!download_url_allowed(url), "{url}");
    }
    for url in ["https://example.com/a.zip", "data:text/csv,a", "blob:https://example.com/1", "blob:null/1"] {
        assert!(download_url_allowed(url), "{url}");
    }
}

#[test]
fn what_you_type_opens_or_is_searched_for() {
    for (typed, opened) in [
        ("example.com", "https://example.com"), (" example.com/a ", "https://example.com/a"), ("localhost:3000", "http://localhost:3000"),
        ("127.0.0.1", "http://127.0.0.1"), (":5173/app", "http://localhost:5173/app"), ("http://example.com", "http://example.com"), ("", "about:blank"),
    ] {
        assert_eq!(resolve_address(typed), opened, "{typed}");
    }
    for typed in ["how do tides work", "rust", "a@b", "what is example.com"] {
        let opened = resolve_address(typed);
        assert_eq!(destination_origin(&opened).as_deref(), Some("https://www.google.com"), "{typed}");
        assert!(!opened.contains(' '));
    }
    // What isn't a web page is never searched for either: it's refused where it's opened.
    for typed in ["javascript:alert(1)", "file:///etc/passwd", "data:text/html,x"] {
        assert!(refusal(&resolve_address(typed), NONE).is_some(), "{typed}");
    }
}

#[test]
fn a_download_gets_a_safe_name() {
    for (raw, name) in [
        ("report.pdf", "report.pdf"), ("", "file"), (".", "file"), ("..", "file"), ("name. . ", "name"), ("  a.txt", "a.txt"),
        ("NUL", "_NUL"), ("con.txt", "_con.txt"), ("COM1.log", "_COM1.log"),
    ] {
        assert_eq!(sanitize_download_name(raw), name, "{raw:?}");
    }
    for raw in ["../../.ssh/authorized_keys", "C:\\Windows\\a.dll", "a\0b\nc", "a<b>c:d\"e|f?g*h", "invoice\u{202E}fdp.exe", "\u{feff}x"] {
        let name = sanitize_download_name(raw);
        assert!(!name.chars().any(|c| c.is_control() || is_bidi_control(c) || "<>:\"/\\|?*".contains(c)), "{raw:?} became {name:?}");
    }
    let long = sanitize_download_name(&format!("{}.exe", "é".repeat(5000)));
    assert!(long.chars().count() <= MAX_DOWNLOAD_NAME_CHARS && long.ends_with(".exe"), "a long name keeps what kind of file it is");
    for name in ["a.exe", "A.EXE", "a.pdf.exe", "a.msi", "a.bat", "a.ps1", "a.sh", "a.dmg", "a.pkg", "a.lnk", "a.jar", "a.vbs", "a.desktop"] {
        assert!(is_dangerous_download(name, "application/octet-stream"), "{name}");
    }
    assert!(is_dangerous_download("a", "application/x-msdownload"));
    for name in ["a.pdf", "exe", "a.png", "a.exe.txt"] { assert!(!is_dangerous_download(name, "text/plain"), "{name}"); }
}

#[test]
fn an_agent_drives_the_page_and_nothing_behind_it() {
    let closed = [
        "Browser.close", "Browser.setDownloadBehavior", "Browser.grantPermissions", "Page.navigate", "Page.setDownloadBehavior", "Page.addScriptToEvaluateOnNewDocument",
        "Page.setBypassCSP", "Network.getAllCookies", "Network.getCookies", "Network.setCookie", "Network.setExtraHTTPHeaders", "Storage.getCookies", "Storage.setCookies",
        "Storage.clearDataForOrigin", "Fetch.enable", "Fetch.fulfillRequest", "IO.read", "DOM.setFileInputFiles", "DOM.getFileInfo", "Target.createTarget",
        "Target.attachToTarget", "Target.exposeDevToolsProtocol", "Extensions.loadUnpacked", "SystemInfo.getInfo", "Security.setIgnoreCertificateErrors",
        "Debugger.enable", "WebAuthn.enable", "Autofill.trigger", "page.captureScreenshot", "", "Page.captureScreenshot ",
    ];
    for method in closed {
        assert!(check_cdp(method, &json!({}), true).is_err(), "{method}");
        assert!(check_typed_cdp(method, &json!({}), true).is_err(), "{method}");
    }
    for method in ["Page.captureScreenshot", "Accessibility.getFullAXTree", "DOM.getDocument", "Input.insertText"] {
        assert_eq!(check_cdp(method, &json!({}), true), Ok(()), "{method}");
    }
    // Molly's own tools read more, which an agent can't ask for itself.
    for method in ["Network.enable", "Log.enable", "Network.getResponseBody", "Profiler.start"] {
        assert!(check_cdp(method, &json!({}), true).is_err() && check_typed_cdp(method, &json!({}), true).is_ok(), "{method}");
    }
    // An engine that doesn't check addresses itself gets the few calls that can't open one.
    for method in ["DOM.getDocument", "Input.dispatchMouseEvent", "Runtime.callFunctionOn", "Network.enable"] {
        assert!(check_cdp(method, &json!({}), false).is_err() && check_typed_cdp(method, &json!({}), false).is_err(), "{method}");
    }
}

#[test]
fn an_agent_cannot_act_as_you_or_use_your_clipboard() {
    for (method, params) in [
        ("Runtime.evaluate", json!({ "expression": "1", "userGesture": true })),
        ("Runtime.evaluate", json!({ "expression": "1", "includeCommandLineAPI": true })),
        ("Runtime.evaluate", json!({ "expression": "1", "allowUnsafeEvalBlockedByCSP": true })),
        ("Runtime.evaluate", json!({ "expression": "1", "userGesture": "yes" })),
        ("Runtime.evaluate", json!({ "expression": "1", "uniqueContextId": "a" })),
        ("Runtime.callFunctionOn", json!({ "executionContextId": 3 })),
        ("DOM.getDocument", json!({ "pierce": true })),
        ("DOM.describeNode", json!({ "pierce": 1 })),
        ("DOM.resolveNode", json!({ "executionContextId": 1 })),
        ("Input.dispatchMouseEvent", json!({ "button": "middle" })),
        ("Input.dispatchMouseEvent", json!({ "buttons": 5 })),
        ("Input.dispatchKeyEvent", json!({ "commands": ["paste"] })),
        ("Input.dispatchKeyEvent", json!({ "key": "v", "modifiers": 2 })),
        ("Input.dispatchKeyEvent", json!({ "code": "KeyC", "modifiers": 4 })),
        ("Input.dispatchKeyEvent", json!({ "windowsVirtualKeyCode": 88, "modifiers": 2 })),
        ("Input.dispatchKeyEvent", json!({ "key": "Insert", "modifiers": 8 })),
        ("Input.dispatchKeyEvent", json!({ "key": "ContextMenu" })),
        ("Input.dispatchKeyEvent", json!({ "key": "a", "modifiers": 256 })),
        ("Input.dispatchKeyEvent", json!({ "key": "a", "modifiers": "2" })),
        ("Input.dispatchDragEvent", json!({ "data": { "files": ["/etc/passwd"] } })),
        ("Tracing.start", json!({ "transferMode": "ReturnAsStream" })),
    ] {
        assert!(check_cdp(method, &params, true).is_err(), "{method} {params}");
        assert!(check_typed_cdp(method, &params, true).is_err(), "{method} {params}");
    }
    for (method, params) in [
        ("Runtime.evaluate", json!({ "expression": "document.title", "userGesture": false })),
        ("Input.dispatchMouseEvent", json!({ "button": "left", "buttons": 1 })),
        ("Input.dispatchKeyEvent", json!({ "key": "v" })),
        ("Input.dispatchKeyEvent", json!({ "key": "a", "modifiers": 2 })),
    ] {
        assert_eq!(check_cdp(method, &params, true), Ok(()), "{method} {params}");
    }
}

#[test]
fn a_proxy_is_on_this_computer_and_has_a_password() {
    assert!(validate_proxy_endpoint("127.0.0.1", 8080, Some("me"), Some("secret")).is_ok());
    for (host, port, user, pass) in [
        ("example.com", 8080, "me", "secret"), ("10.0.0.1", 8080, "me", "secret"), ("0.0.0.0", 8080, "me", "secret"), ("localhost", 8080, "me", "secret"),
        ("127.0.0.1", 0, "me", "secret"), ("127.0.0.1", 8080, "", "secret"), ("127.0.0.1", 8080, "me", ""),
    ] {
        assert!(validate_proxy_endpoint(host, port, Some(user), Some(pass)).is_err(), "{host}:{port}");
    }
    assert!(validate_proxy_endpoint("127.0.0.1", 8080, None, None).is_err());
}

#[test]
fn a_link_that_opens_another_app_is_one_molly_knows() {
    for link in ["file:///etc/passwd", "javascript:alert(1)", "ms-msdt:/id", "search-ms:query=x", "mailto:a@b.c\" --flag", "vscode://a b", "smb://server/x", "mailto:a%00b", "someapp://x"] {
        assert!(!matches!(classify_app_link(link, AppSchemeSource::Page), Some(AppSchemeAction::Open | AppSchemeAction::Mail)), "{link}");
    }
    assert!(matches!(classify_app_link("mailto:ana@example.com?subject=Hi", AppSchemeSource::Page), Some(AppSchemeAction::Mail)));
    // An editor opens from a page you chose a link in, never from what an agent wrote.
    assert_eq!(classify_app_link("vscode://file/x", AppSchemeSource::Page), Some(AppSchemeAction::Open));
    assert_ne!(classify_app_link("vscode://file/x", AppSchemeSource::Conversation), Some(AppSchemeAction::Open));
    // A mail with a file from your computer in it only gets copied.
    assert!(!matches!(classify_app_link("mailto:a@b.c?attach=/etc/passwd", AppSchemeSource::Page), Some(AppSchemeAction::Mail)));
}

#[test]
fn a_preview_reads_one_project_and_none_of_its_secrets() {
    use browser_policy::preview::*;
    for path in ["index.html", "a/b/c.css", "a file.js"] { assert!(preview_path_valid(path, true), "{path}"); }
    for path in ["", "/etc/passwd", "../x", "a/../../x", "a//b", "./a", "a\\b", "C:/x", "a\0b"] { assert!(!preview_path_valid(path, true), "{path:?}"); }
    for path in ["nul", "a:stream", "a./b", "COM1.html"] { assert!(!preview_path_valid(path, true), "{path}"); }
    let allowed = |path| preview_allowed("/home/ana/site", "docs/index.html", path, false, Some("/home/ana"));
    assert!(allowed("docs/style.css") && allowed("docs/img/a.png"));
    for path in ["../other/a.js", "src/main.rs", "docs/.env", "docs/.git/config", "docs/id_rsa", "docs/server.pem", "docs/../.env"] { assert!(!allowed(path), "{path}"); }
    // A folder that holds far more than a project.
    for root in ["/", "/home/ana", "/home/ana/Documents", "/etc", "C:\\", "\\\\server\\share"] {
        assert!(!is_safe_workspace_root(root, Some("/home/ana")), "{root}");
    }
    assert!(is_safe_workspace_root("/home/ana/site", Some("/home/ana")));
    assert!(is_safe_workspace_root("C:\\code\\site", Some("C:\\Users\\Ana")));
    // A page from elsewhere can't ask for a file, and the page can't call out.
    assert!(preview_subresource_allowed("oc-preview://mine/a.css", "mine") && preview_subresource_allowed("data:image/png,x", "mine"));
    for url in ["oc-preview://other/a.css", "https://example.com/?stolen", "wss://example.com", "file:///x", "oc-preview://mine.evil/a"] {
        assert!(!preview_subresource_allowed(url, "mine"), "{url}");
    }
    assert!(preview_initiator_allowed(Some("oc-preview://mine"), "mine"));
    for from in [None, Some("null"), Some("https://example.com"), Some("oc-preview://other")] { assert!(!preview_initiator_allowed(from, "mine"), "{from:?}"); }
}

/// A folder of this test's own, gone when it ends.
struct Folder(std::path::PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        // The real path: a system's own temporary folder can be behind a link (macOS).
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("molly-policy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }

    fn file(&self, path: &str) -> String {
        let file = self.0.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "x").unwrap();
        shown(&file)
    }
}

/// A path as people write it, without the prefix Windows adds to a real one.
fn shown(path: &std::path::Path) -> String { path.to_str().unwrap().trim_start_matches(r"\\?\").to_owned() }

impl Drop for Folder {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

#[test]
fn a_project_ends_at_its_folder() {
    let dir = Folder::new("ends");
    let inside = dir.file("site/a/index.html");
    let outside = dir.file("site-secrets/key.txt");
    let root = shown(&dir.0.join("site"));
    assert!(verify_within_root(&inside, &root, true).is_some());
    assert!(verify_within_root(&outside, &root, true).is_none(), "a folder whose name starts the same is another one");
    let around = format!("{root}/../site-secrets/key.txt");
    assert!(verify_within_root(&around, &root, true).is_none());
    assert!(verify_within_root(&format!("{root}/nothing"), &root, true).is_none());
    assert!(verify_local_path(&inside).is_ok_and(|path| path.is_file && !path.is_dir));
    for path in ["relative/file", "", r"\\server\share\x", "//server/share", r"\\.\pipe\x", "/net/host/x", "/a\0b"] {
        assert!(verify_local_path(path).is_err(), "{path:?}");
    }
}

#[test]
#[cfg(unix)]
fn a_link_does_not_lead_out_of_a_project() {
    use std::os::unix::fs::symlink;
    let dir = Folder::new("links");
    dir.file("site/index.html");
    dir.file("secrets/key.txt");
    let root = dir.0.join("site");
    symlink(dir.0.join("secrets"), root.join("folder")).unwrap();
    symlink(dir.0.join("secrets/key.txt"), root.join("file.txt")).unwrap();
    symlink(root.join("index.html"), root.join("own.html")).unwrap();
    let root = shown(&root);
    for path in ["folder/key.txt", "file.txt"] {
        assert!(verify_within_root(&format!("{root}/{path}"), &root, true).is_none(), "{path}");
        assert!(verify_local_path(&format!("{root}/{path}")).is_err(), "{path}");
    }
}
