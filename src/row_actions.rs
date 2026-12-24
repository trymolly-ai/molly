//! What right-click menus in the sidebar and Settings do to a chat or a project (`overlays/row_menus.rs`
//! draws them): rename in place, copy, show in Finder, open a terminal there, mark unread,
//! remove a project from Molly.

use rune::TextEdit;

use crate::state::RailTab;
use crate::state::{Molly, Overlay, Route};
use crate::thread::{Item, Thread};

/// What a right-click menu is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowTarget {
    Chat(usize),
    Project(usize),
    /// A chat put away, in Settings › Archived chats.
    Archived(usize),
    /// A chat's own copy, in Settings › Own copies.
    Copy(usize),
}

/// The sidebar's project rename field.
pub const PROJECT_RENAME_FIELD: &str = "project-rename-input";

/// A chat as Markdown: each message under who said it.
pub fn chat_markdown(t: &Thread) -> String {
    let mut out = format!("# {}\n", t.title);
    for item in &t.items {
        match item {
            Item::User { text, attachments, context, .. } => {
                out.push_str("\n## You\n\n");
                for c in context {
                    out.push_str(&format!("> {}\n", c.body.replace('\n', "\n> ")));
                    out.push('\n');
                }
                if !text.is_empty() {
                    out.push_str(text.trim_end());
                    out.push('\n');
                }
                for a in attachments {
                    out.push_str(&format!("\n- Attached: {}\n", a.name));
                }
            }
            Item::Assistant { text } if !text.trim().is_empty() => {
                out.push_str("\n## Assistant\n\n");
                out.push_str(text.trim_end());
                out.push('\n');
            }
            _ => {}
        }
    }
    out
}

/// Copies `text`. Screen readers hear it, and everyone hears about a copy that didn't work.
pub(crate) fn put_on_clipboard(text: String, tx: &mut rune::Tx) {
    tx.copy_then(text, copied);
}

/// Puts files on the clipboard, to paste into a folder or another app. Where both can go, `text`
/// comes along; Windows and Linux take the files alone.
pub(crate) fn put_files_on_clipboard(text: String, files: Vec<std::path::PathBuf>, tx: &mut rune::Tx) {
    tx.copy_rich_then(rune::ClipboardContent::new(text).with_files(files), copied);
}

/// Puts a picture on the clipboard. It was drawn first, so words say when it can be pasted.
pub(crate) fn put_picture_on_clipboard(picture: rune::ClipboardImage, tx: &mut rune::Tx) {
    tx.copy_rich_then(rune::ClipboardContent::default().with_image(picture), |s: &mut Molly, done, tx| {
        if done.is_ok() { s.notify("Picture copied") } else { copied(s, done, tx) }
    });
}

fn copied(s: &mut Molly, copied: Result<(), rune::CopyError>, tx: &mut rune::Tx) {
    match copied {
        Ok(()) => tx.announce("Copied", rune::LiveRegion::Polite),
        // Something else was copied since, which is what the clipboard should hold.
        Err(rune::CopyError::Superseded) => {}
        Err(why) => {
            s.morphs.take_back();
            s.notify(format!("Couldn’t copy. {why}"));
        }
    }
}

impl Molly {
    /// Opens a row's menu where it was right-clicked.
    pub fn open_row_menu(&mut self, target: RowTarget, x: f32, y: f32) {
        self.menu_at = (x, y);
        self.overlay = Some(Overlay::RowMenu(target));
    }

    /// Puts `text` on the clipboard (on the next `poll`). The key that asked for it, `key`, turns
    /// into a check, and a menu stays just long enough to show that.
    pub fn copy_text(&mut self, text: String, key: impl Into<String>) {
        self.pending_copy = Some(text);
        self.morphs.answer(key);
        if let Some(menu) = self.overlay {
            self.morphs.then_close(menu);
        }
    }

    /// Shows a file or folder in the file manager (Finder on macOS).
    pub fn reveal_in_finder(&mut self, path: &str) {
        self.overlay = None;
        if !std::path::Path::new(path).exists() {
            self.notify("That folder no longer exists.");
            return;
        }
        crate::desktop::reveal(std::path::Path::new(path));
    }

    /// The folder a chat runs in, if it still exists.
    pub fn chat_folder_path(&self, id: usize) -> Option<String> {
        if self.chat_away(Some(id)).is_some() {
            return None;
        }
        let t = self.threads.iter().find(|t| t.id == id)?;
        t.cwd
            .clone()
            .or_else(|| t.project.and_then(|pid| self.projects.iter().find(|p| p.id == pid)).map(|p| p.path.clone()))
            .filter(|p| self.project_folders.there(p))
    }

    /// Opens a chat (if it isn't on screen) and a terminal in its folder.
    pub fn open_terminal_for_chat(&mut self, id: usize) {
        self.overlay = None;
        self.open_chat(id);
        self.show_new_terminal();
    }

    /// Selects a project and opens a terminal in its folder.
    pub fn open_terminal_for_project(&mut self, pid: usize) {
        self.overlay = None;
        self.select_project(Some(pid));
        self.start_new_chat();
        self.show_new_terminal();
    }

    fn show_new_terminal(&mut self) {
        // The new terminal takes the keyboard, not the composer.
        self.pending_focus = None;
        self.route = Route::Chat;
        if !self.rail.is_open() {
            self.rail.toggle();
        }
        self.rail_tab = RailTab::Terminal;
        self.new_terminal();
    }

    /// Marks a chat unread, so its dot shows until it's opened again.
    pub fn mark_unread(&mut self, id: usize) {
        self.overlay = None;
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == id) {
            t.unread = true;
        }
    }

    /// Whether a chat can be marked unread: it has a reply, isn't busy, isn't already unread,
    /// and isn't the one on screen (which is read as soon as it shows).
    pub fn can_mark_unread(&self, t: &Thread) -> bool {
        let on_screen = self.route == Route::Chat && self.active_thread == Some(t.id);
        !on_screen
            && !t.unread
            && t.status == crate::state::ThreadStatus::Idle
            && t.items.iter().any(|i| matches!(i, Item::Assistant { .. }))
    }

    /// Starts a new chat in a project.
    pub fn new_chat_in_project(&mut self, pid: usize) {
        self.select_project(Some(pid));
        self.start_new_chat();
    }

    /// Puts a project's name in a field on its sidebar row, selected, ready to type over.
    pub fn begin_project_rename(&mut self, pid: usize) {
        let Some(name) = self.projects.iter().find(|p| p.id == pid).map(|p| p.name.clone()) else {
            return;
        };
        self.overlay = None;
        self.renaming_project = Some(pid);
        self.project_rename = TextEdit::new(name);
        self.pending_focus = Some(PROJECT_RENAME_FIELD);
    }

    /// Keeps the typed name; an empty one leaves the name as it was.
    pub fn commit_project_rename(&mut self) {
        let Some(pid) = self.renaming_project.take() else {
            return;
        };
        let next = self.project_rename.text.trim().to_owned();
        if next.is_empty() {
            return;
        }
        if let Some(p) = self.projects.iter_mut().find(|p| p.id == pid) {
            p.name = next;
        }
    }

    pub fn cancel_project_rename(&mut self) {
        self.renaming_project = None;
    }

    pub fn request_remove_project(&mut self, pid: usize) {
        self.overlay = Some(Overlay::ConfirmRemoveProject(pid));
    }

    /// Takes a project out of Molly's list. Its folder and its chats stay as they are.
    pub fn remove_project(&mut self, pid: usize) {
        self.overlay = None;
        let Some(i) = self.projects.iter().position(|p| p.id == pid) else {
            return;
        };
        let p = self.projects.remove(i);
        if self.active_project == Some(pid) {
            self.select_project(None);
        }
        if self.renaming_project == Some(pid) {
            self.renaming_project = None;
        }
        let message = format!("Removed {} from Molly", p.name);
        self.removed_projects.push(p);
        self.project_folders.forget(pid);
        self.say(message);
    }
}
