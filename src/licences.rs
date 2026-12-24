//! The open-source licences a packaged Molly ships in the app's Resources folder or next to
//! the executable. Settings › General opens them.

use std::path::{Path, PathBuf};

use crate::state::Molly;

/// The bundled notices file's name.
pub const FILE: &str = "THIRD-PARTY-NOTICES.txt";

/// The notices for the running app, when it runs from a packaged copy.
pub fn bundled() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|exe| beside(&exe))
}

/// Finds the notices in a macOS bundle or alongside a standalone executable.
pub fn beside(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let adjacent = dir.join(FILE);
    if adjacent.is_file() {
        return Some(adjacent);
    }
    let resource = dir.parent()?.join("Resources").join(FILE);
    resource.is_file().then_some(resource)
}

impl Molly {
    /// Opens the bundled notices in the person's text editor.
    pub fn open_licences(&mut self) {
        match self.notices.clone().filter(|p| p.is_file()) {
            Some(path) => open(&path),
            None => self.notify("This copy of Molly has no licences file. Download Molly again to get it back."),
        }
    }
}

#[cfg(not(test))]
fn open(path: &Path) {
    crate::desktop::open_text(path);
}

#[cfg(test)]
thread_local! {
    /// What `open` was asked to show, so tests never start a real editor.
    pub static OPENED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn open(path: &Path) {
    OPENED.with(|o| o.borrow_mut().push(path.to_path_buf()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_notices_inside_a_packaged_app_only() {
        let app = std::env::temp_dir().join(format!("molly-licences-{}", std::process::id())).join("Molly.app");
        let exe = app.join("Contents/MacOS/molly");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        assert_eq!(beside(&exe), None);
        std::fs::create_dir_all(app.join("Contents/Resources")).unwrap();
        std::fs::write(app.join("Contents/Resources").join(FILE), "notices").unwrap();
        assert_eq!(beside(&exe), Some(app.join("Contents/Resources").join(FILE)));
        let _ = std::fs::remove_dir_all(app.parent().unwrap());
        // A test or debug binary isn't in an app bundle.
        assert_eq!(bundled(), None);
    }

    #[test]
    fn finds_notices_packaged_next_to_the_executable() {
        let dir = std::env::temp_dir().join(format!("molly-licences-adjacent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("molly");
        let notices = dir.join(FILE);
        std::fs::write(&notices, "notices").unwrap();
        let found = beside(&exe);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, Some(notices));
    }

    /// Every crate the app ships has an allowed licence with its text, and the notices name the
    /// vendored crates, Rune, the terminal and the bundled fonts. Reads the local cargo cache.
    #[test]
    fn the_shipped_crates_have_allowed_licences() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        // The crates this platform's build fetched, so the offline read finds every one.
        let os = if cfg!(target_os = "macos") {
            "apple-darwin"
        } else if cfg!(windows) {
            if cfg!(target_env = "gnu") { "pc-windows-gnu" } else { "pc-windows-msvc" }
        } else {
            "unknown-linux-gnu"
        };
        let target = format!("{}-{os}", std::env::consts::ARCH);
        let meta = third_party_notices::cargo_metadata(&root.join("Cargo.toml"), &target, true)
            .expect("cargo metadata runs offline");
        let graph = third_party_notices::collect(&meta, Some("molly")).expect("every shipped licence is allowed");
        let vendored = std::fs::read_to_string(root.join("crates/LICENSE-opencode-rune")).unwrap();
        let kit = std::fs::read_to_string(root.join("crates/LICENSE-rune-kit")).unwrap();
        let taffy = std::fs::read_to_string(root.join("crates/LICENSE-rune-taffy")).unwrap();
        let notify = std::fs::read_to_string(root.join("crates/LICENSE-rune-notify")).unwrap();
        let mono = std::fs::read_to_string(root.join("packaging/fonts/GeistMono-LICENSE.txt")).unwrap();
        let text = third_party_notices::render(
            "Molly",
            &graph,
            &[
                ("LICENSE-opencode-rune".to_owned(), vendored),
                ("LICENSE-rune-kit".to_owned(), kit),
                ("LICENSE-rune-taffy".to_owned(), taffy),
                ("LICENSE-rune-notify".to_owned(), notify),
                ("GeistMono-LICENSE.txt".to_owned(), mono),
            ],
        )
        .expect("every shipped crate has a licence text");
        for needle in [
            "opencode-rune",
            "\nrune ",
            "LICENSE-rune-kit",
            "LICENSE-rune-taffy",
            "LICENSE-rune-notify",
            "\nalacritty_terminal ",
            "Inter-LICENSE.txt",
            "IBMPlexMono-LICENSE.txt",
            "GeistMono-LICENSE.txt",
            "SIL Open Font License",
        ] {
            assert!(text.contains(needle), "the notices should name {needle:?}");
        }
        assert!(!text.contains("\nmolly "), "Molly itself isn't a third party");
    }
}
