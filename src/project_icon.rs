//! A project's own logo, when its folder keeps one where a project usually does (`logo.svg`,
//! `public/favicon.png`, `assets/icon.png`, `src-tauri/icons/icon.png`, …). The sidebar and
//! the chat header show it in place of the letter badge. Found once per project per launch,
//! off the UI thread; only a picture inside the project's folder counts.

use std::path::{Path, PathBuf};

use crate::state::Molly;

/// Where logos live, nearest the root first.
const DIRS: &[&str] = &[
    "",
    "public",
    "static",
    "assets",
    "src/assets",
    "app",
    "src/app",
    "images",
    "img",
    "media",
    "resources",
    "docs",
    ".github",
    "src-tauri/icons",
    "branding",
    "brand",
];
/// What a logo is called, in the order a project's own mark is preferred.
const STEMS: &[&str] = &["logo", "icon", "app-icon", "appicon", "favicon", "mark"];
/// What a logo is saved as, crisp formats first.
const EXTS: &[&str] = &["svg", "png", "webp", "jpg", "jpeg", "ico"];
/// A bigger picture than this isn't a logo, and isn't worth decoding for a 14pt badge.
const MAX_BYTES: u64 = 2 * 1024 * 1024;

fn usable(path: &Path, root: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_BYTES {
        return false;
    }
    // A link out of the folder is not the project's own file.
    path.canonicalize().is_ok_and(|real| real.starts_with(root))
}

/// The project's logo, if its folder has one.
pub fn find(project: &Path) -> Option<PathBuf> {
    let root = project.canonicalize().ok()?;
    // Exact names first (the best name anywhere before the next best), then any name that says
    // "logo" or "icon", in each folder.
    for stem in STEMS {
        for dir in DIRS {
            for ext in EXTS {
                let path = root.join(dir).join(format!("{stem}.{ext}"));
                if usable(&path, &root) {
                    return Some(path);
                }
            }
        }
    }
    for dir in DIRS {
        let Ok(entries) = std::fs::read_dir(root.join(dir)) else { continue };
        let mut named: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                let name = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                EXTS.contains(&ext.as_str())
                    && (name.contains("logo") || name.contains("icon"))
                    && !name.contains("iconfont")
                    && !name.contains("sprite")
            })
            .collect();
        named.sort_by_key(|p| {
            (EXTS.iter().position(|e| p.extension().is_some_and(|x| x.eq_ignore_ascii_case(e))), p.clone())
        });
        if let Some(path) = named.into_iter().find(|p| usable(p, &root)) {
            return Some(path);
        }
    }
    None
}

impl Molly {
    /// Looks for the logo of every project not yet looked at, starts loading the ones found, and
    /// notes the ones that finished so the badge shows them (run from `poll`). True when one did.
    pub fn sync_project_icons(&mut self) -> bool {
        let ask: Vec<(usize, String)> = self
            .projects
            .iter()
            .filter(|p| !self.project_icon_asked.contains(&p.id))
            .map(|p| (p.id, p.path.clone()))
            .collect();
        for (id, path) in ask {
            self.project_icon_asked.insert(id);
            self.spawn_job(move || {
                let found = find(Path::new(&path)).map(|p| p.to_string_lossy().into_owned());
                Box::new(move |s: &mut Molly| {
                    s.project_icons.insert(id, found);
                })
            });
        }
        let found: Vec<(usize, String)> = self
            .project_icons
            .iter()
            .filter(|(id, _)| !self.project_icon_images.contains_key(id))
            .filter_map(|(id, p)| Some((*id, p.clone()?)))
            .collect();
        for (id, path) in found {
            let image = self.images.file_scaled(&path, crate::theme::BADGE, self.ui_scale);
            self.project_icon_images.insert(id, image);
        }
        let mut changed = false;
        for (id, image) in &self.project_icon_images {
            if image.is_ready() && image.error().is_none() && self.project_icon_ready.insert(*id) {
                changed = true;
            }
        }
        changed
    }

    /// The project's logo, loaded and ready to draw.
    pub fn project_icon(&self, id: usize) -> Option<&rune::Image> {
        self.project_icon_ready.contains(&id).then(|| self.project_icon_images.get(&id)).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("molly-test-icon-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(dir: &Path, rel: &str, bytes: &[u8]) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn a_projects_own_logo_is_found_where_projects_keep_one() {
        let dir = tree("find");
        assert_eq!(find(&dir), None, "no logo, no icon");
        put(&dir, "public/favicon.ico", b"ico");
        assert!(find(&dir).unwrap().ends_with("public/favicon.ico"));
        put(&dir, "public/favicon.png", b"png");
        assert!(find(&dir).unwrap().ends_with("public/favicon.png"), "a crisper format wins");
        put(&dir, "assets/logo.svg", b"<svg/>");
        assert!(find(&dir).unwrap().ends_with("assets/logo.svg"), "a logo beats a favicon");
        put(&dir, "logo.png", b"png");
        assert!(find(&dir).unwrap().ends_with("logo.png"), "the root beats a folder");
        let named = tree("named");
        put(&named, "docs/molly-logo-dark.svg", b"<svg/>");
        put(&named, "docs/iconfont.svg", b"<svg/>");
        assert!(
            find(&named).unwrap().ends_with("docs/molly-logo-dark.svg"),
            "any file that says logo, never an icon font"
        );
    }

    #[test]
    fn a_projects_logo_reaches_its_badge() {
        let dir = tree("badge");
        put(
            &dir,
            "logo.svg",
            b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 8 8'><rect width='8' height='8'/></svg>",
        );
        let mut s = crate::tests::hermetic();
        s.projects.push(crate::state::Project {
            id: 7,
            name: "Badge".into(),
            path: dir.to_string_lossy().into_owned(),
        });
        s.sync_project_icons();
        assert!(
            s.project_icons.get(&7).is_some_and(|p| p.as_deref().is_some_and(|p| p.ends_with("logo.svg"))),
            "{:?}",
            s.project_icons
        );
    }

    #[test]
    fn empty_huge_and_outside_files_are_not_logos() {
        let dir = tree("skip");
        put(&dir, "logo.png", b"");
        assert_eq!(find(&dir), None, "an empty file");
        put(&dir, "icon.png", &vec![0u8; (MAX_BYTES + 1) as usize]);
        assert_eq!(find(&dir), None, "a huge file");
        let outside = tree("outside");
        put(&outside, "secret.png", b"png");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("secret.png"), dir.join("favicon.png")).unwrap();
            assert_eq!(find(&dir), None, "a link out of the folder");
        }
    }
}
