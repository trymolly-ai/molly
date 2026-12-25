//! The desktop's own apps: opening a file or address with its default app, showing a file in
//! the file manager, opening text in an editor, and what each is called here (Finder on macOS,
//! Explorer on Windows, the file manager elsewhere). Every launch is fire-and-forget except
//! `open_and_wait`, which reports whether the launcher started.

use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};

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
fn opener(target: &str) -> Command {
    if cfg!(target_os = "macos") {
        let mut cmd = command("open");
        cmd.arg(target);
        cmd
    } else if cfg!(windows) {
        let mut cmd = command("explorer");
        cmd.arg(target);
        cmd
    } else {
        let mut cmd = command("xdg-open");
        cmd.arg(target);
        cmd
    }
}

/// Opens `target` with its default app.
pub fn open(target: &str) {
    if !target.is_empty() {
        let _ = opener(target).spawn();
    }
}

/// Opens `target` and waits for the launcher: false when it couldn't start or failed. Run off
/// the UI thread. Explorer exits with 1 even when it opens the target, so on Windows starting is
/// enough.
pub fn open_and_wait(target: &str) -> bool {
    opener(target).status().is_ok_and(|s| s.success() || cfg!(windows))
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
        open(&path.to_string_lossy());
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

#[cfg(windows)]
fn with_shell_item<T>(
    path: &Path,
    use_item: impl FnOnce(*const windows_sys::Win32::UI::Shell::Common::ITEMIDLIST) -> T,
) -> Option<T> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows_sys::Win32::UI::Shell::SHParseDisplayName;

    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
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
        open(&folder.to_string_lossy());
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
