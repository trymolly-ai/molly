//! Parts of a page as chat context: its address line, text selected on it, or the page itself, and
//! the way any of them (and a comment, `browser_notes.rs`) reaches the chat box.

use rune::Tx;

use crate::browser::{Browser, COMPOSER_KEY};
use crate::state::Molly;
use crate::thread::{ContextKind, ContextRef};

pub fn is_page(url: &str) -> bool {
    !url.is_empty() && url != "about:blank"
}

/// One line of page text: whitespace folded, cut at `max` characters.
pub(crate) fn snippet(text: &str, max: usize) -> String {
    let folded = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match folded.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &folded[..cut]),
        None => folded,
    }
}

pub(crate) fn page_line(title: &str, url: &str) -> String {
    let title = snippet(title, 120);
    if title.is_empty() { format!("Browser page: {url}") } else { format!("Browser page: {title} ({url})") }
}

/// The page's host for a chip (`localhost:5173`, `vercel.com`).
pub(crate) fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.strip_prefix("www.").unwrap_or(host).to_owned()
}

/// Text selected on a page, with the page it came from.
fn selection_ref(title: &str, url: &str, selection: &str) -> ContextRef {
    ContextRef::new(
        ContextKind::Selection,
        format!("\"{}\"", snippet(selection, 48)),
        host(url),
        format!("{}\nSelected text: \"{}\"", page_line(title, url), snippet(selection, 2000)),
    )
}

/// A whole page.
fn page_ref(title: &str, url: &str) -> ContextRef {
    let name = snippet(title, 60);
    ContextRef::new(ContextKind::Page, if name.is_empty() { host(url) } else { name }, host(url), page_line(title, url))
}

impl Browser {
    /// The active page itself, written for the agent.
    pub fn page_context(&self) -> Option<ContextRef> {
        let t = self.active_tab()?;
        is_page(&t.url).then(|| page_ref(&t.title, &t.url))
    }
}

impl Molly {
    /// Puts a piece of the page in the composer with the person's note on it. The note stays
    /// with its piece (on the chip, and beside it in what the agent reads), not loose in the text.
    pub fn add_to_composer(&mut self, context: ContextRef, note: &str, tx: &mut Tx) {
        self.keep_context(context, note);
        self.show_composer(tx);
    }

    /// Puts a piece of context in the chat box, with the person's note on it.
    pub(crate) fn keep_context(&mut self, mut context: ContextRef, note: &str) {
        context.note = note.trim().to_owned();
        match self.composer_context.iter_mut().find(|c| c.same_target(&context)) {
            Some(existing) if !context.note.is_empty() => existing.note = context.note,
            Some(_) => {}
            None => self.composer_context.push(context),
        }
    }

    /// Gives the chat box the keyboard, stepping back to it when the tools cover the chat.
    pub(crate) fn show_composer(&mut self, tx: &mut Tx) {
        let end = self.composer.text.len();
        self.composer.set_caret(end);
        if self.rail_over_chat.get() && self.rail.is_open() {
            // The composer is under the tools: step back to it, or the comment lands unseen.
            self.rail.toggle();
            tx.focus_when_shown(COMPOSER_KEY, false);
        } else {
            tx.focus(COMPOSER_KEY, false);
        }
    }

    /// Takes a context chip back out of the composer.
    pub fn remove_context(&mut self, index: usize) {
        if index < self.composer_context.len() {
            let context = self.composer_context.remove(index);
            // The next one takes its number.
            self.pressed.asks_anew();
            if let Some(path) = crate::browser_annotate::annotation_path(&context).or(context.picture) {
                self.discard_unused_image(&path);
            }
        }
    }

    /// Sends text selected on a page to the composer, with the page it came from.
    pub fn add_selection_to_chat(&mut self, tab: u64, selection: &str, tx: &mut Tx) {
        let Some(t) = self.browser.pages.tab(tab) else { return };
        let context = selection_ref(&t.title, &t.url, selection);
        self.add_to_composer(context, "", tx);
    }

    /// Sends the active page to the composer.
    pub fn add_page_to_chat(&mut self, tx: &mut Tx) {
        if let Some(context) = self.browser.page_context() {
            self.add_to_composer(context, "", tx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_context_reaches_the_chat_as_chips() {
        assert_eq!(page_line("", "https://example.com/"), "Browser page: https://example.com/");
        assert_eq!(snippet(&"a".repeat(10), 4), "aaaa…");
        assert_eq!(host("https://www.vercel.com/docs?x=1"), "vercel.com");
        let page = page_ref("", "https://example.com/");
        assert_eq!((page.title.as_str(), page.kind), ("example.com", ContextKind::Page));
        let sel = selection_ref("Docs", "https://example.com/a", "some   text");
        assert_eq!(sel.title, "\"some text\"");
        assert_eq!(sel.body, "Browser page: Docs (https://example.com/a)\nSelected text: \"some text\"");
        let mut sel = sel;
        sel.note = "Make this bold".into();
        let sent = crate::thread::with_context("fix it", &[page, sel]);
        assert_eq!(
            sent,
            "<context type=\"page\" source=\"example.com\">\nBrowser page: https://example.com/\n</context>\n\n\
             <context type=\"selected text\" source=\"example.com\">\nBrowser page: Docs (https://example.com/a)\nSelected text: \"some text\"\n\
             The person's request about this selected text: Make this bold\n</context>\n\nfix it"
        );
        assert!(!is_page("about:blank") && !is_page("") && is_page("https://example.com/"));
    }
}
