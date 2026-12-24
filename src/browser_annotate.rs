//! What a page comment (`browser_notes.rs`) becomes in the chat: its context, and for a region,
//! drawing or whole page the picture of it, kept as a file for as long as a chat or draft shows it.

use std::path::PathBuf;

use crate::browser_notes::{Kind, Note};
use crate::browser_pick::{host, page_line};
use crate::thread::{Attachment, ContextKind, ContextRef};

/// A comment's page, what it's on and what the person marked, for the agent. `file` is the name
/// its picture goes out under.
pub fn context_ref(note: &Note, file: Option<&str>) -> ContextRef {
    let mark = &note.mark;
    let mut body = page_line(&note.title, &note.url);
    if mark.placed() {
        body.push_str(&format!("\nElement: {}", mark.element()));
        if !mark.selector.is_empty() && mark.selector != mark.element() {
            body.push_str(&format!(" (`{}`)", mark.selector));
        }
    }
    if !mark.text.is_empty() && mark.text != mark.name {
        body.push_str(&format!("\nText: \"{}\"", mark.text));
    }
    let lines = match mark.strokes.len() {
        1 => "1 line".to_owned(),
        n => format!("{n} lines"),
    };
    let did = match (mark.kind, mark.strokes.is_empty()) {
        (Kind::Element, _) => None,
        (Kind::Region, true) => Some("The person marked a region of the page.".to_owned()),
        (Kind::Region, false) => Some(format!("The person marked a region of the page and drew {lines} on it.")),
        (Kind::Drawing, _) => Some(format!("The person drew {lines} on the visible page.")),
        (Kind::Page, _) => Some("The person means the visible page as a whole.".to_owned()),
    };
    if let Some(did) = did {
        body.push_str(&format!("\n{did}"));
        if let Some(file) = file {
            body.push_str(&format!(" The screenshot is attached as {file}."));
        }
    }
    let kind = if mark.kind == Kind::Element { ContextKind::Element } else { ContextKind::Annotation };
    ContextRef::new(kind, mark.label(), host(&note.url), body)
}

/// Keeps a comment's picture as a file the chat can send.
pub(crate) fn save_picture(png: &[u8]) -> Option<Attachment> {
    let dir = annotations_dir()?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros());
    // Several are saved in one go, so a taken name moves on to the next.
    let path = (stamp..stamp + 100).map(|n| dir.join(format!("annotation-{n}.png"))).find(|p| !p.exists())?;
    crate::store::write_atomic(&path, png).ok()?;
    Attachment::from_path(&path)
}

/// Where screenshots for the chat are kept.
fn annotations_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("molly-test-annotations-{}", std::process::id())));
    }
    rune::dirs::AppDirs::new(crate::store::APP_ID).map(|d| d.data().join("annotations"))
}

fn annotation_filename(file: &str) -> bool {
    file.strip_prefix("annotation-")
        .and_then(|file| file.strip_suffix(".png"))
        .is_some_and(|stamp| !stamp.is_empty() && stamp.bytes().all(|byte| byte.is_ascii_digit()))
}

pub(crate) fn annotation_path(context: &ContextRef) -> Option<String> {
    if context.kind != ContextKind::Annotation {
        return None;
    }
    let (_, file) = context.body.rsplit_once("The screenshot is attached as ")?;
    let file = file.strip_suffix('.')?;
    if !annotation_filename(file) {
        return None;
    }
    Some(annotations_dir()?.join(file).to_string_lossy().into_owned())
}

pub(crate) fn is_annotation(path: &str) -> bool {
    let path = std::path::Path::new(path);
    path.file_name().and_then(|name| name.to_str()).is_some_and(annotation_filename)
        && annotations_dir().is_some_and(|dir| path.parent() == Some(dir.as_path()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser_notes::tests::{element, region};

    #[test]
    fn annotation_images_live_until_the_last_chat_or_draft_releases_them() {
        use crate::thread::{Item, Thread};

        let dir = annotations_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("annotation-1.png");
        std::fs::write(&path, b"fixture").unwrap();
        let attachment =
            Attachment { path: path.to_string_lossy().into_owned(), name: "annotation-1.png".into(), image: None };
        let chip = context_ref(&region(1, "Look"), Some(&attachment.name));

        let mut s = crate::tests::hermetic();
        s.composer_files.push(attachment.clone());
        s.composer_context.push(chip.clone());
        s.remove_attachment(&attachment.path);
        assert!(path.exists(), "the annotation chip still references the image");
        s.remove_context(0);
        assert!(!path.exists(), "removing the last draft reference releases the image");

        std::fs::write(&path, b"fixture").unwrap();
        s.composer_files.push(attachment.clone());
        s.composer_context.push(chip.clone());
        s.clear_composer_attachments();
        assert!(!path.exists(), "clearing both draft references releases the image");

        std::fs::write(&path, b"fixture").unwrap();
        let mut t = Thread::new(1, "Original".into(), None);
        t.push(Item::User {
            text: "Look".into(),
            attachments: vec![attachment],
            context: vec![chip.clone()],
            checkpoint: None,
        });
        s.threads.push(t);
        s.next_thread_id = 2;
        let fork = s.fork_thread(1, 0).unwrap();
        s.delete_thread(1);
        assert!(path.exists(), "the fork still references the image");
        s.delete_thread(fork);
        assert!(!path.exists(), "deleting the last referencing chat releases the image");

        std::fs::write(&path, b"fixture").unwrap();
        s.threads.push(Thread::new(3, "Draft".into(), None));
        s.drafts.insert(Some(3), crate::drafts::Draft { thread: Some(3), context: vec![chip], ..Default::default() });
        s.delete_thread(3);
        assert!(!path.exists(), "deleting an inactive chat releases its draft's image");
    }

    #[test]
    fn a_comment_says_what_it_is_on() {
        let on = context_ref(&element(1, "Make this friendlier"), None);
        assert_eq!(
            (on.kind, on.title.as_str(), on.source.as_str()),
            (ContextKind::Element, "button \"Sign in\"", "localhost:5173")
        );
        assert_eq!(
            on.body,
            "Browser page: My app (http://localhost:5173/)\nElement: button \"Sign in\" (`main > button.primary`)"
        );
        let marked = context_ref(&region(2, ""), Some("annotation-1.png"));
        assert_eq!((marked.kind, marked.title.as_str()), (ContextKind::Annotation, "Region with 2 drawings"));
        assert!(
            marked.body.ends_with("drew 2 lines on it. The screenshot is attached as annotation-1.png."),
            "{}",
            marked.body
        );
        assert!(annotation_path(&marked).is_some_and(|path| is_annotation(&path)), "its picture is cleaned up with it");
        let words = context_ref(&region(2, ""), None);
        assert!(
            !words.body.contains("screenshot") && annotation_path(&words).is_none(),
            "no picture, no mention of one"
        );
    }

    #[test]
    fn pictures_saved_together_keep_their_own_files() {
        let files: Vec<_> = (0..3).map(|_| save_picture(b"\x89PNG\r\n\x1a\n").unwrap()).collect();
        assert!(files.iter().all(|f| is_annotation(&f.path) && f.image.as_deref() == Some("image/png")));
        assert!(files[0].path != files[1].path && files[1].path != files[2].path);
        for f in files {
            std::fs::remove_file(f.path).unwrap();
        }
    }
}
