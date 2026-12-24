//! Video and audio in the timeline. Rune has no media widget, so a media file or link shows as
//! a card whose Play key opens it in the Browser tab, or in the system player when Chromium has no
//! decoder for it.

/// What a media file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Video,
    Audio,
}

const VIDEO: [&str; 6] = ["mp4", "mov", "m4v", "webm", "mkv", "avi"];
const AUDIO: [&str; 7] = ["mp3", "m4a", "wav", "aac", "flac", "ogg", "opus"];

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Video => "Video",
            Kind::Audio => "Audio",
        }
    }
}

/// The kind of media a path or URL names, by its extension.
pub fn kind(path: &str) -> Option<Kind> {
    let clean = without_url_suffix(path);
    let ext = clean.rsplit_once('.')?.1.to_ascii_lowercase();
    if VIDEO.contains(&ext.as_str()) {
        Some(Kind::Video)
    } else if AUDIO.contains(&ext.as_str()) {
        Some(Kind::Audio)
    } else {
        None
    }
}

fn is_url(path: &str) -> bool {
    path.starts_with("http://") || path.starts_with("https://") || path.starts_with("file://")
}

fn without_url_suffix(path: &str) -> &str {
    if is_url(path) { path.split(['?', '#']).next().unwrap_or(path) } else { path }
}

/// Media links in a message: markdown targets and bare addresses that name a media file,
/// each once, in the order they appear.
pub fn links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |url: &str| {
        let url = url.trim();
        if kind(url).is_some() && !out.iter().any(|u| u == url) {
            out.push(url.to_owned());
        }
    };
    // Markdown links: [words](url)
    let mut rest = text;
    while let Some(at) = rest.find("](") {
        let after = &rest[at + 2..];
        let end = after.find(')').unwrap_or(after.len());
        push(&after[..end]);
        rest = &after[end.min(after.len())..];
        if rest.is_empty() {
            break;
        }
        rest = &rest[1..];
    }
    // Bare addresses and paths.
    for word in text.split(|c: char| c.is_whitespace() || matches!(c, ')' | '(' | ']' | '[' | '"' | '\'')) {
        let word = word.trim_matches(|c: char| matches!(c, '<' | '>' | ',' | '.' | ';'));
        if word.contains('/') && kind(word).is_some() {
            push(word);
        }
    }
    out
}

/// Where a media link opens: a web address as it is, a file as a `file://` address under the
/// chat's folder. `None` when a relative path has no folder to sit in.
pub fn target(url: &str, cwd: Option<&str>) -> Option<String> {
    if is_url(url) {
        return Some(url.to_owned());
    }
    let path = std::path::Path::new(url);
    if path.is_absolute() {
        return Some(crate::desktop::file_url(url));
    }
    cwd.map(|dir| crate::desktop::file_url(&std::path::Path::new(dir).join(path).to_string_lossy()))
}

/// A media file's name for its card.
pub fn name(url: &str) -> String {
    let clean = without_url_suffix(url);
    if is_url(url) {
        clean.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or(clean).to_owned()
    } else {
        std::path::Path::new(clean).file_name().and_then(|n| n.to_str()).unwrap_or(clean).to_owned()
    }
}

use crate::state::Molly;

impl Molly {
    /// Plays a media file or link.
    pub fn play_media(&mut self, url: &str, tx: &mut rune::Tx) {
        use ::browser::files::{System, path_of};
        match path_of(url, System::HERE) {
            Some(path) => self.open_file(&path.to_string_lossy(), tx),
            None => self.open_in_browser(url),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_is_named_by_its_extension() {
        assert_eq!(kind("/tmp/clip.MP4"), Some(Kind::Video));
        assert_eq!(kind("https://x.test/a.webm?t=2"), Some(Kind::Video), "the query doesn't count");
        assert_eq!(kind("take?2.mp3"), Some(Kind::Audio));
        assert_eq!(kind("song.m4a"), Some(Kind::Audio));
        assert_eq!(kind("notes.txt"), None);
        assert_eq!(kind("no-extension"), None);
        assert_eq!(Kind::Video.label(), "Video");
    }

    #[test]
    fn media_links_are_found_once_each() {
        let text = "Watch [the demo](https://x.test/demo.mp4) and hear https://x.test/take.mp3, \
                    then read https://x.test/docs.html and [notes](file:///tmp/n.md).";
        assert_eq!(links(text), ["https://x.test/demo.mp4", "https://x.test/take.mp3"]);
        assert!(links("nothing to play").is_empty());
    }

    #[test]
    fn targets_resolve_paths_against_the_chat_folder() {
        assert_eq!(target("https://x.test/a.mp4", None).as_deref(), Some("https://x.test/a.mp4"));
        if cfg!(windows) {
            assert_eq!(target(r"C:\tmp\a.mp4", None).as_deref(), Some("file:///C:/tmp/a.mp4"));
            assert_eq!(target("shots/a.mov", Some(r"C:\repo")).as_deref(), Some("file:///C:/repo/shots/a.mov"));
        } else {
            assert_eq!(target("/tmp/a.mp4", None).as_deref(), Some("file:///tmp/a.mp4"));
            assert_eq!(target("shots/a.mov", Some("/repo")).as_deref(), Some("file:///repo/shots/a.mov"));
        }
        assert_eq!(target("shots/a.mov", None), None, "no folder, no file");
        assert_eq!(name("https://x.test/a.mp4?t=1"), "a.mp4");
        assert_eq!(name("shots/take #1%.mp3"), "take #1%.mp3");
    }
}
