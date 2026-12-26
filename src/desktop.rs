//! The desktop's own apps: opening a file or address with its default app, showing a file in
//! the file manager, opening text in an editor, and what each is called here (Finder on macOS,
//! Explorer on Windows, the file manager elsewhere). Every launch is fire-and-forget except
//! `open_and_wait`, which reports whether the launcher started.

use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
#[cfg(windows)]
use windows_sys::Win32::UI::Shell::SHELLEXECUTEINFOW as Shell;

/// What this desktop calls its file manager: Finder, Explorer, or the file manager.
pub const FILE_MANAGER: &str = if cfg!(target_os = "macos") {
    "Finder"
} else if cfg!(windows) {
    "Explorer"
} else {
    "the file manager"
};

/// "Show in Finder", "Show in Explorer" or "Show in file manager".
pub const REVEAL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else if cfg!(windows) {
    "Show in Explorer"
} else {
    "Show in file manager"
};

/// A `file://` address for a local path: `file:///Users/me/a.mp4`, or on Windows
/// `file:///C:/Users/me/a.mp4` (a drive path written with forward slashes after three).
pub fn file_url(path: &str) -> String {
    if cfg!(windows) {
        let path = path.replace('\\', "/");
        let path = path.trim_start_matches('/');
        if let [b'A'..=b'Z' | b'a'..=b'z', b':', ..] = path.as_bytes() {
            format!("file:///{}{}", &path[..2], crate::percent::encode(&path[2..], "/"))
        } else {
            format!("file:///{}", crate::percent::encode(path, "/"))
        }
    } else {
        format!("file://{}", crate::percent::encode(path, "/"))
    }
}

/// A child process. On Windows, where Molly is a windowed app, it gets no console window of its
/// own: without this every git, agent or tool Molly starts would flash one up.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(FLAGS);
    }
    cmd
}

/// What [`command`] starts a program with, and [`spawn_suspended`] keeps.
#[cfg(windows)]
const FLAGS: u32 = CREATE_NO_WINDOW;

/// Starts a [`command`] whose primary thread waits for the caller to put the process in a job.
/// A `Command` can't say which flags it has, so any set since `command` made it must be added here.
#[cfg(windows)]
pub(crate) fn spawn_suspended(cmd: &mut Command) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;

    let child = cmd.creation_flags(FLAGS | CREATE_SUSPENDED).spawn();
    cmd.creation_flags(FLAGS);
    child
}

/// Windows: a release build is a windowed app with no console, so a command-line use
/// (`molly terminal list`) writes to the console it was typed in.
pub fn attach_console() {
    #[cfg(windows)]
    // SAFETY: AttachConsole takes a process id and fails harmlessly without a parent console.
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
}

/// The command that opens `target` (a file, a folder or an address) with its default app.
#[cfg(not(windows))]
fn opener(target: &str) -> Command {
    let mut cmd = command(if cfg!(target_os = "macos") { "open" } else { "xdg-open" });
    cmd.arg(target);
    cmd
}

/// Opens the link `url` with the app it's for: the default browser for a web page.
pub fn open(url: &str) {
    #[cfg(windows)]
    if let Some(link) = link(url) {
        std::thread::spawn(move || match link {
            Link::Address(url) => open_address(&url),
            Link::File(path) => open_item(&path),
        });
    }
    #[cfg(not(windows))]
    if !url.is_empty() {
        let _ = opener(url).spawn();
    }
}

/// Opens a file or folder with its default app.
pub fn open_file(path: &Path) {
    #[cfg(windows)]
    {
        let path = path.to_owned();
        std::thread::spawn(move || open_item(&path));
    }
    #[cfg(not(windows))]
    open(&path.to_string_lossy());
}

/// Opens a file or folder and waits for the launcher: false when it couldn't start or failed. Run
/// off the UI thread.
pub fn open_and_wait(path: &str) -> bool {
    #[cfg(windows)]
    return open_item(path.as_ref());
    #[cfg(not(windows))]
    opener(path).status().is_ok_and(|s| s.success())
}

/// What a link opens on Windows.
#[cfg(any(windows, test))]
#[derive(Debug, PartialEq)]
enum Link {
    Address(String),
    /// A page on this computer, or a picture or text that one leads to.
    File(PathBuf),
}

/// The endings of files a link can open: pages, pictures, films, sounds and text.
#[cfg(any(windows, test))]
const SHOWN: &[&str] = &[
    "html", "htm", "pdf", "svg", "png", "jpg", "jpeg", "gif", "webp", "avif", "ico", "bmp", "mp4", "m4v", "webm",
    "ogg", "ogv", "mp3", "wav", "txt", "log", "md", "markdown", "css", "csv", "json", "xml", "yaml", "yml",
];

/// What `url` opens: a web page, something in another app (mail, a call), or a file on this
/// computer that Molly's browser shows. `None` for anything else.
#[cfg(any(windows, test))]
fn link(url: &str) -> Option<Link> {
    use browser::address::{Refusal, app_link, refusal};
    let url = url.trim();
    if url.contains(char::is_control) {
        return None;
    }
    if let Some(path) = url.strip_prefix("file:///") {
        // A place in the page isn't part of its name.
        let path = path.split(['?', '#']).next().unwrap_or(path);
        let path = crate::percent::decode(path).replace('/', "\\");
        let drive = matches!(path.as_bytes(), [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\', rest @ ..]
            if !rest.iter().any(|b| *b == b':' || b.is_ascii_control()));
        let name = path.rsplit('\\').next().unwrap_or_default();
        let shown =
            name.rsplit_once('.').is_some_and(|(_, ending)| SHOWN.iter().any(|s| s.eq_ignore_ascii_case(ending)));
        return (drive && shown).then(|| Link::File(path.into()));
    }
    let begins = |start: &str| url.get(..start.len()).is_some_and(|own| own.eq_ignore_ascii_case(start));
    let web = begins("http://") || begins("https://");
    if web && refusal(url) != Some(Refusal::NotWeb) {
        // As a browser writes them itself.
        let plain = |c: char| !c.is_whitespace() && !r#""\<>^`{|}"#.contains(c);
        let whole =
            url.chars().map(|c| if plain(c) { c.to_string() } else { crate::percent::encode(&c.to_string(), "") });
        return Some(Link::Address(whole.collect()));
    }
    app_link(url).then(|| Link::Address(url.to_owned()))
}

/// Opens an address, which Windows takes whole. Run off the UI thread.
#[cfg(windows)]
fn open_address(url: &str) -> bool {
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, url) = (wide("open"), wide(url));
    // SAFETY: both strings end in a zero and outlive the call. COM is left as it was.
    unsafe {
        let com = CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32) >= 0;
        let opened = shell_open(Shell { lpVerb: verb.as_ptr(), lpFile: url.as_ptr(), ..Default::default() });
        if com {
            CoUninitialize();
        }
        opened
    }
}

/// Opens a file or folder as a double-click would: that very one, whatever its name. Run off the UI
/// thread.
#[cfg(windows)]
fn open_item(path: &Path) -> bool {
    use windows_sys::Win32::UI::Shell::SEE_MASK_IDLIST;
    // SAFETY: the item lives until the call is done.
    let open = |item: *const _| unsafe {
        shell_open(Shell { fMask: SEE_MASK_IDLIST, lpIDList: item as _, ..Default::default() })
    };
    with_shell_item(path, open) == Some(true)
}

/// Has Windows open what `ask` names. False when it couldn't.
///
/// # Safety
/// What `ask` points to outlives the call.
#[cfg(windows)]
unsafe fn shell_open(mut ask: Shell) -> bool {
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, ShellExecuteExW};
    ask.cbSize = size_of::<Shell>() as u32;
    // The thread has no message loop, and may end right after.
    ask.fMask |= SEE_MASK_NOASYNC;
    ask.nShow = windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    // SAFETY: the caller keeps what it points to.
    unsafe { ShellExecuteExW(&mut ask) != 0 }
}

/// Whether some app here opens files of this type. Only Linux can have none for a web page, and says
/// nothing when it's asked to open one. Run off the UI thread.
pub fn opens(mime: &str) -> bool {
    // A sandboxed app asks the desktop, which knows its own apps.
    if cfg!(test)
        || !cfg!(target_os = "linux")
        || Path::new("/.flatpak-info").exists()
        || std::env::var_os("BROWSER").is_some()
    {
        return true;
    }
    command("xdg-mime").args(["query", "default", mime]).output().is_ok_and(|out| !out.stdout.trim_ascii().is_empty())
}

/// Opens a text file in the desktop's text editor (TextEdit on macOS).
#[cfg(not(test))]
pub fn open_text(path: &Path) {
    if cfg!(target_os = "macos") {
        let _ = command("open").arg("-t").arg(path).spawn();
    } else {
        open_file(path);
    }
}

/// Shows `path` selected in the file manager: Finder, Explorer, or (elsewhere) the freedesktop
/// file manager over D-Bus, falling back to opening the folder that holds it.
pub fn reveal(path: &Path) {
    if cfg!(target_os = "macos") {
        let _ = command("open").arg("-R").arg(path).spawn();
        return;
    }
    #[cfg(windows)]
    {
        let path = path.to_owned();
        std::thread::spawn(move || {
            let shown = with_shell_item(&path, |item| unsafe {
                // With no relative children, Explorer selects the absolute item in its parent.
                windows_sys::Win32::UI::Shell::SHOpenFolderAndSelectItems(item, 0, std::ptr::null(), 0) >= 0
            });
            if shown != Some(true) {
                use std::os::windows::process::CommandExt;
                let _ = command("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
            }
        });
    }
    #[cfg(not(windows))]
    {
        // The file manager may take a moment to start, so its answer is awaited off the UI thread.
        let path = path.to_owned();
        std::thread::spawn(move || reveal_freedesktop(&path));
    }
}

/// `path` as the shell reads one: with `\` alone, and without the `\\?\` of the system's long form
/// where it names the same file without it.
#[cfg(windows)]
fn shell_name(path: &Path) -> PathBuf {
    const LONGEST: usize = 259;
    let long = path.to_str().and_then(|path| path.strip_prefix(r"\\?\"));
    let Some(long) = long else { return std::path::absolute(path).unwrap_or_else(|_| path.into()) };
    let plain = long.strip_prefix(r"UNC\").map_or_else(|| long.to_owned(), |shared| format!(r"\\{shared}"));
    let same = std::path::absolute(&plain).is_ok_and(|full| full.as_os_str() == plain.as_str());
    if same && plain.encode_utf16().count() <= LONGEST { plain.into() } else { path.into() }
}

#[cfg(windows)]
fn with_shell_item<T>(
    path: &Path,
    use_item: impl FnOnce(*const windows_sys::Win32::UI::Shell::Common::ITEMIDLIST) -> T,
) -> Option<T> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows_sys::Win32::UI::Shell::SHParseDisplayName;

    let name: Vec<_> = shell_name(path).as_os_str().encode_wide().chain([0]).collect();
    // The worker owns this COM apartment and the shell item lives only for the callback.
    unsafe {
        if CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return None;
        }
        let mut item = null_mut();
        let result = if SHParseDisplayName(name.as_ptr(), null_mut(), &mut item, 0, null_mut()) >= 0 && !item.is_null()
        {
            let result = use_item(item);
            CoTaskMemFree(item.cast());
            Some(result)
        } else {
            None
        };
        CoUninitialize();
        result
    }
}

#[cfg(not(windows))]
fn reveal_freedesktop(path: &Path) {
    let uri = file_url(&path.to_string_lossy());
    let shown = command("dbus-send")
        .args([
            "--session",
            "--print-reply",
            "--dest=org.freedesktop.FileManager1",
            "--type=method_call",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
        ])
        .arg(format!("array:string:{uri}"))
        .arg("string:")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !shown {
        let folder = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
        open_file(folder);
    }
}

/// A folder picker for a Linux desktop with no XDG portal: zenity (GNOME) or kdialog (KDE).
/// `None` when neither runs, `Some(None)` when the person cancels. Blocks, so run it off the UI
/// thread.
pub fn pick_folder_by_tool(title: &str) -> Option<Option<PathBuf>> {
    let start = rune::dirs::home().unwrap_or_else(|| PathBuf::from("/"));
    let mut zenity = command("zenity");
    zenity.args(["--file-selection", "--directory", "--title", title, "--filename"]).arg(start.join(""));
    let mut kdialog = command("kdialog");
    kdialog.arg("--getexistingdirectory").arg(start).args(["--title", title]);
    path_by_tool([zenity, kdialog])
}

/// `pick_folder_by_tool`, for where to save a file, which is called `name` until the person says
/// otherwise. Both ask before one that's there is written over.
pub fn save_by_tool(title: &str, name: &str) -> Option<Option<PathBuf>> {
    let start = rune::dirs::home().unwrap_or_else(|| PathBuf::from("/")).join(name);
    let mut zenity = command("zenity");
    zenity.args(["--file-selection", "--save", "--confirm-overwrite", "--title", title, "--filename"]).arg(&start);
    let mut kdialog = command("kdialog");
    kdialog.arg("--getsavefilename").arg(start).args(["--title", title]);
    path_by_tool([zenity, kdialog])
}

/// `path` with its `kind` at the end, by which a system knows what opens it. Where there is such a
/// file already the path stays as it was written: nobody said that one may go.
pub fn of_kind(path: PathBuf, kind: &std::ffi::OsStr) -> PathBuf {
    if path.extension().is_some_and(|has| has.eq_ignore_ascii_case(kind)) {
        return path;
    }
    let mut whole = path.clone().into_os_string();
    whole.push(".");
    whole.push(kind);
    Some(PathBuf::from(whole)).filter(|whole| !whole.exists()).unwrap_or(path)
}

/// The path the first of `tools` that shows answers with.
fn path_by_tool(tools: [Command; 2]) -> Option<Option<PathBuf>> {
    let path = String::from_utf8_lossy(&answer(tools)?).trim_end_matches(['\r', '\n']).to_owned();
    Some(Some(PathBuf::from(path)).filter(|path| !path.as_os_str().is_empty()))
}

/// `pick_folder_by_tool`, for files to attach. None are picked when the person cancels.
#[cfg(target_os = "linux")]
pub fn pick_files_by_tool(title: &str) -> Option<Vec<PathBuf>> {
    let start = rune::dirs::home().unwrap_or_else(|| PathBuf::from("/"));
    let mut zenity = command("zenity");
    zenity
        .args(["--file-selection", "--multiple", "--separator=\n", "--title", title, "--filename"])
        .arg(start.join(""));
    let mut kdialog = command("kdialog");
    kdialog.arg("--getopenfilename").arg(start).args(["--multiple", "--separate-output", "--title", title]);
    Some(lines(&answer([zenity, kdialog])?))
}

/// A path for each line. A name on Linux needn't be UTF-8.
#[cfg(target_os = "linux")]
fn lines(answer: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let names = answer.split(|&byte| byte == b'\n').filter(|name| !name.is_empty());
    names.map(|name| PathBuf::from(std::ffi::OsStr::from_bytes(name))).collect()
}

/// What the first of `tools` that shows wrote, which is nothing when the person cancels. Both exit
/// with 1 then, and so does zenity when it can't show; only then does it name the display. Its other
/// warnings come with every answer.
fn answer(tools: [Command; 2]) -> Option<Vec<u8>> {
    for mut tool in tools {
        let Ok(out) = tool.output() else { continue };
        match out.status.code() {
            Some(0) => return Some(out.stdout),
            Some(1) if !String::from_utf8_lossy(&out.stderr).contains("open display") => return Some(Vec::new()),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn a_file_opens_however_its_path_is_written() {
        use windows_sys::Win32::UI::Shell::SHGetPathFromIDListEx;

        let named = |path: &str| shell_name(Path::new(path)).to_string_lossy().into_owned();
        assert_eq!(named(r"C:\shop\src/photo.png"), r"C:\shop\src\photo.png");
        assert_eq!(named(r"C:\shop\.\src/../photo.png"), r"C:\shop\photo.png");
        assert_eq!(named(r"\\?\C:\shop\photo.png"), r"C:\shop\photo.png");
        assert_eq!(named(r"\\?\UNC\nas\work\photo.png"), r"\\nas\work\photo.png");
        assert_eq!(named("//nas/work/photo.png"), r"\\nas\work\photo.png");
        // Without its start each of these would be another file, or none.
        let long = format!(r"\\?\C:\{}\photo.png", "shop".repeat(70));
        for path in [r"\\?\C:\shop\photo.", r"\\?\C:\shop \photo.png ", r"\\?\Volume{1}\photo.png", &long] {
            assert_eq!(named(path), path);
        }

        let folder = std::env::temp_dir().join(format!("molly-shell-name-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("src")).unwrap();
        let photo = folder.join("src").join("photo.png");
        std::fs::write(&photo, "x").unwrap();
        let real = photo.canonicalize().unwrap();
        let found = |path: PathBuf| {
            with_shell_item(&path, |item| {
                let mut name = [0u16; 32768];
                let ok = unsafe { SHGetPathFromIDListEx(item, name.as_mut_ptr(), name.len() as u32, 0) };
                let end = name.iter().position(|&n| n == 0)?;
                (ok != 0).then(|| PathBuf::from(String::from_utf16(&name[..end]).unwrap()).canonicalize().ok())?
            })
            .flatten()
        };
        let found = [folder.join("src/photo.png"), folder.join("./src/photo.png"), real.clone()].map(found);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found, [(); 3].map(|()| Some(real.clone())));
    }

    #[test]
    #[cfg(windows)]
    fn explorer_reveal_resolves_the_exact_item_not_its_parent() {
        use windows_sys::Win32::UI::Shell::SHGetPathFromIDListEx;

        let parent = std::env::temp_dir().join(format!("Molly Explorer selection {}", std::process::id()));
        let target = parent.join("worktree, 桜");
        std::fs::create_dir_all(&target).unwrap();
        let resolved = with_shell_item(&target, |item| {
            let mut name = [0u16; 32768];
            let ok = unsafe { SHGetPathFromIDListEx(item, name.as_mut_ptr(), name.len() as u32, 0) };
            let end = name.iter().position(|&n| n == 0)?;
            (ok != 0).then(|| PathBuf::from(String::from_utf16(&name[..end]).unwrap()))
        })
        .flatten();
        let expected = target.canonicalize().unwrap();
        let resolved = resolved.and_then(|item| item.canonicalize().ok());
        std::fs::remove_dir(&target).unwrap();
        std::fs::remove_dir(&parent).unwrap();
        assert_eq!(resolved, Some(expected));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn only_a_chooser_that_cannot_show_gives_way_to_the_next() {
        use std::os::unix::ffi::OsStrExt;
        let tool = |script: &str| {
            let mut sh = command("sh");
            sh.args(["-c", script]);
            sh
        };
        let next = || tool("echo /from/the/next");
        let warned = "echo 'Gtk-Message: GtkDialog mapped without a transient parent.' >&2;";
        let cancelled = || tool(&format!("{warned} exit 1"));
        assert_eq!(answer([cancelled(), next()]), Some(Vec::new()), "a warning isn't a failure");
        assert_eq!(path_by_tool([cancelled(), next()]), Some(None));
        let from_next = Some(Some(PathBuf::from("/from/the/next")));
        assert_eq!(path_by_tool([tool("echo 'cannot open display: :7' >&2; exit 1"), next()]), from_next);
        assert_eq!(path_by_tool([command("no-such-chooser-anywhere"), next()]), from_next);
        assert_eq!(path_by_tool([tool("exit 255"), tool("exit 255")]), None);
        let odd = tool("printf '/one\\nfolder\\n'");
        assert_eq!(path_by_tool([odd, next()]), Some(Some(PathBuf::from("/one\nfolder"))));
        let two = tool(&format!("{warned} printf '/a b\\n/caf\\351\\n'"));
        let names = lines(&answer([two, next()]).unwrap());
        assert_eq!(names.iter().map(|p| p.as_os_str().as_bytes()).collect::<Vec<_>>(), [&b"/a b"[..], b"/caf\xe9"]);
    }

    #[test]
    fn a_saved_file_says_what_kind_it_is() {
        let dir = std::env::temp_dir().join(format!("molly-kinds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let named =
            |name: &str| of_kind(dir.join(name), "png".as_ref()).file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(
            [named("Shop.png"), named("Shop.PNG"), named("Shop"), named("Shop 1.2")],
            ["Shop.png", "Shop.PNG", "Shop.png", "Shop 1.2.png"]
        );
        std::fs::write(dir.join("Shop.png"), "").unwrap();
        assert_eq!(named("Shop"), "Shop", "one that's there isn't written over unasked");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn file_addresses_suit_this_system() {
        if cfg!(windows) {
            assert_eq!(file_url(r"C:\Users\me\a b.mp4"), "file:///C:/Users/me/a%20b.mp4");
        } else {
            assert_eq!(file_url("/Users/me/a b.mp4"), "file:///Users/me/a%20b.mp4");
        }
    }

    #[test]
    fn a_link_opens_as_its_written() {
        let whole = |url: &str| assert_eq!(link(url), Some(Link::Address(url.into())), "{url}");
        whole("https://example.com/");
        whole("http://localhost:5173/shop?item=1,2&size=M#reviews");
        whole("https://example.com/maps/@52.37,4.89,14z?q=100%25");
        whole("http://ann:secret@192.168.1.1/");
        whole("HTTPS://Example.com/");
        whole("mailto:ann@example.com?subject=Hello&body=One,%20two");
        whole("vscode://file/home/ann/cart.rs:4");
        let query = link(r#"https://example.com/?q="a|b" c"#);
        assert_eq!(query, Some(Link::Address("https://example.com/?q=%22a%7Cb%22%20c".into())));
    }

    #[test]
    fn a_file_molly_shows_opens_by_its_path() {
        let page = |url: &str| match link(url) {
            Some(Link::File(path)) => path.to_string_lossy().into_owned(),
            other => panic!("{url}: {other:?}"),
        };
        assert_eq!(page("file:///C:/Users/ann/shop,%20new%3D1.html"), r"C:\Users\ann\shop, new=1.html");
        assert_eq!(page("file:///C:/shop/index.html?item=1#reviews"), r"C:\shop\index.html");
        assert_eq!(page("file:///C:/shop/menu.pdf"), r"C:\shop\menu.pdf");
        #[cfg(windows)]
        for path in [r"C:\Users\ann\a, b=c.html", r"D:\100%25 é.webm"] {
            assert_eq!(page(&file_url(path)), path);
        }
    }

    #[test]
    fn a_link_opens_only_files_with_a_known_ending() {
        for name in ["index.html", "Menu.PDF", "photo.jpg", "film.webm", "notes.txt", "v1.2/read.me.md"] {
            let path = format!(r"C:\shop\{}", name.replace('/', "\\"));
            assert_eq!(link(&format!("file:///C:/shop/{name}")), Some(Link::File(path.into())), "{name}");
        }
        for name in [
            "app.js",
            "app.JS",
            "app.mjs",
            "app.cjs",
            "app.wasm",
            "app.js?a.html",
            "app.js#a.html",
            "app%2Ejs",
            "a.html.js",
            "a.html.",
            "a.html%20",
            "a.unknown",
            "html",
            ".html/app",
            "",
        ] {
            assert_eq!(link(&format!("file:///C:/shop/{name}")), None, "{name}");
        }
    }

    #[test]
    fn what_isnt_a_link_opens_nothing() {
        for other in [
            "",
            "about:blank",
            "example.com",
            "/home/ann",
            r"C:\Users\ann",
            "https://",
            "httpfoo:x@site.com",
            "httpd:a@b.com",
            "file:///home/ann/a.html",
            "file:///C:/a%0A.html",
        ] {
            assert_eq!(link(other), None, "{other}");
        }
    }

    #[test]
    fn the_file_manager_is_named_for_this_desktop() {
        let expected = if cfg!(target_os = "macos") {
            "Finder"
        } else if cfg!(windows) {
            "Explorer"
        } else {
            "file manager"
        };
        assert!(REVEAL.ends_with(expected), "{REVEAL}");
    }
}
