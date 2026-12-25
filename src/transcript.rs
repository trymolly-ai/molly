//! A search session holds message addresses, never copies of entire conversations.
use crate::state::{Molly, Route};
use crate::thread::{Item, Thread};
use std::ops::Range;

use crate::fuzzy::Typed;

const PREVIEW_LIMIT: usize = 40;

#[derive(Default)]
pub struct Search {
    pub hits: Vec<Hit>,
    pub previews: Vec<Preview>,
    /// What boards say that matches, as the search lists it, and how many cards do.
    pub cards: Vec<crate::board::find::Found>,
    pub cards_found: usize,
    pub selected: Option<usize>,
    pub query: String,
    ranges: Vec<ChatRange>,
}

struct ChatRange {
    chat: usize,
    revision: u64,
    hits: Range<usize>,
}

pub struct Hit {
    pub chat: usize,
    pub item: usize,
}

pub struct Preview {
    pub title: String,
    pub excerpt: String,
}

fn message(item: &Item) -> Option<(&'static str, &str)> {
    match item {
        Item::User { text, .. } => Some(("You", text)),
        Item::Assistant { text } => Some(("Agent", text)),
        _ => None,
    }
}

fn match_offset(body: &str, at: usize, typed: &Typed) -> usize {
    // Folding can make a character longer or shorter. Map the match back to the original text.
    if body.is_ascii() {
        at
    } else {
        let mut bytes = 0;
        body.chars()
            .take_while(|c| {
                bytes += if c.is_ascii() { 1 } else { typed.fold(c.encode_utf8(&mut [0; 4])).len() };
                bytes <= at
            })
            .count()
    }
}

/// The words around a match, from the start of one.
fn excerpt(body: &str, at: usize, typed: &Typed) -> String {
    let at = match_offset(body, at, typed);
    let back = at.saturating_sub(28);
    let offset = back
        + if back == 0 { 0 } else { body.chars().take(at).skip(back - 1).position(char::is_whitespace).unwrap_or(0) };
    let mut out = String::new();
    if body.is_ascii() {
        let window = &body.as_bytes()[offset..body.len().min(offset + 110)];
        if memchr::memchr3(b'\n', b'\r', b'\t', window).is_none() && memchr::memchr2(11, 12, window).is_none() {
            out.push_str(&body[offset..offset + window.len()]);
            return out;
        }
    }
    out.extend(body.chars().skip(offset).take(110).map(|c| if c.is_whitespace() { ' ' } else { c }));
    out
}

fn letter(b: u8) -> bool {
    b.is_ascii_alphanumeric() || !b.is_ascii()
}

/// Whether a tag, an address or an entity may stand inside a word of `body`, which reads on without
/// it once the Markdown is drawn.
fn cuts_a_word(body: &str) -> bool {
    let b = body.as_bytes();
    let mark = |c: &u8| b"*_~`".contains(c);
    let goes_on = |at: usize| b[at..].iter().find(|c| !mark(c)).is_some_and(|&c| letter(c) || b"<[&".contains(&c));
    let entity = |at: usize| {
        let end = b[at + 1..].iter().position(|c| !c.is_ascii_alphanumeric() && *c != b'#');
        end.is_some_and(|len| b[at + 1 + len] == b';')
    };
    let tag = |at: usize| {
        let inside = b[..at].iter().rev().find(|c| !mark(c) && !b"[]!".contains(c)).is_some_and(|&c| letter(c));
        let end = memchr::memchr(b'>', &b[at..]).filter(|_| inside);
        end.is_some_and(|len| {
            b[at + 1] == b'!' || b[at..at + len].iter().any(|c| b"\"'".contains(c)) || goes_on(at + len + 1)
        })
    };
    let address = |at: usize| {
        let (from, end) = (at + 2, if b[at + 1] == b'(' { b')' } else { b']' });
        memchr::memchr(end, &b[from..])
            .is_some_and(|len| b[from..from + len].iter().any(|c| b"(<\"'\\".contains(c)) || goes_on(from + len + 1))
    };
    memchr::memchr3_iter(b'&', b'<', b']', b).any(|at| match b[at] {
        b'&' => entity(at),
        b'<' => tag(at),
        _ => matches!(b.get(at + 1), Some(b'(' | b'[')) && address(at),
    })
}

/// Whether `body`, which doesn't say `needle` as it's written, may say it once its Markdown is
/// drawn: each word is there but for the marks in it. Reading the Markdown takes far longer.
fn may_say(body: &str, folded: &str, needle: &str) -> bool {
    if needle.bytes().any(|b| letter(b) && memchr::memchr(b, folded.as_bytes()).is_none()) {
        return cuts_a_word(body);
    }
    let (mut letters, mut n) = (vec![0; folded.len()], 0);
    for b in folded.bytes() {
        letters[n] = b;
        n += usize::from(letter(b));
    }
    let there = |word: &[u8]| memchr::memmem::find(&letters[..n], word).is_some();
    needle.as_bytes().split(|&b| !letter(b)).all(there) || cuts_a_word(body)
}

fn find_message(body: &str, typed: &Typed, preview: bool) -> Option<String> {
    use crate::activity::{PLAIN_MARKDOWN_OPTIONS, push_plain_event};
    let needle = typed.text.as_str();
    let folded = typed.fold(body);
    let raw = folded.find(needle);
    if raw.is_some() && !preview {
        return Some(String::new());
    }
    if raw.is_none() && body.bytes().all(|b| b.is_ascii_alphanumeric() || b == b' ') && !body.contains("  ") {
        return None;
    }
    if raw.is_none() && !may_say(body, &folded, needle) {
        return None;
    }
    // As it was folded, so that places in one are places in the other.
    let body = crate::fuzzy::composed(body);
    let body = body.as_ref();
    let source = raw.map(|at| body.chars().take(match_offset(body, at, typed)).map(char::len_utf8).sum::<usize>());
    let mut text = String::new();
    let mut position = None;
    for (event, range) in pulldown_cmark::Parser::new_ext(body, PLAIN_MARKDOWN_OPTIONS).into_offset_iter() {
        let start = text.len();
        push_plain_event(&mut text, event);
        if let Some(source) = source.filter(|&source| position.is_none() && range.end > source && text.len() > start) {
            position =
                Some(start + if body[range.clone()] == text[start..] { source.saturating_sub(range.start) } else { 0 });
        }
    }
    let plain = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let folded = typed.fold(&plain);
    let at = if raw.is_some() {
        let normalized = text[..position.unwrap_or(text.len())].split_whitespace().collect::<Vec<_>>().join(" ");
        let offset = typed.fold(&normalized).len();
        folded.match_indices(needle).min_by_key(|(at, _)| at.abs_diff(offset)).map_or(offset, |(at, _)| at)
    } else {
        folded.find(needle)?
    };
    Some(if preview { excerpt(&plain, at, typed) } else { String::new() })
}

/// Where `body` says `needle`, in plain words with some of what's around it.
pub(crate) fn find(body: &str, needle: &str) -> Option<String> {
    find_message(body, &Typed::new(needle), true)
}

impl Search {
    fn update(&mut self, threads: &[Thread], query: &str) {
        let previous = std::mem::take(self);
        self.query = query.trim().into();
        if self.query.is_empty() {
            return;
        }
        let needle = Typed::new(&self.query);
        // Compare after folding. A raw prefix need not stay a prefix in lowercase
        // (Greek final sigma). What said it without its accent may not say it with one, not the
        // other way round.
        let before = Typed::new(&previous.query);
        let narrow = !previous.query.is_empty() && before.fold(&self.query).contains(&before.text);
        self.ranges.reserve(threads.len());
        for (index, t) in threads.iter().filter(|t| !t.archived).enumerate() {
            let start = self.hits.len();
            let mut check = |item: usize| {
                let Some((who, body)) = t.items.get(item).and_then(message) else { return };
                let preview = self.previews.len() < PREVIEW_LIMIT;
                let Some(excerpt) = find_message(body, &needle, preview) else { return };
                self.hits.push(Hit { chat: t.id, item });
                if preview {
                    self.previews.push(Preview { title: format!("{who} · {}", t.title), excerpt });
                }
            };
            match previous.ranges.get(index) {
                Some(batch) if narrow && batch.chat == t.id && batch.revision == t.rev => {
                    for hit in &previous.hits[batch.hits.clone()] {
                        check(hit.item);
                    }
                }
                _ => (0..t.items.len()).rev().for_each(check),
            }
            self.ranges.push(ChatRange { chat: t.id, revision: t.rev, hits: start..self.hits.len() });
        }
    }
}

impl Molly {
    pub fn search_messages(&mut self) {
        self.palette_sel = 0;
        self.palette_on = None;
        self.search.update(&self.threads, &self.palette_query.text);
        (self.search.cards, self.search.cards_found) = crate::board::find::search(self, &self.palette_query.text);
    }

    pub fn message_match(&self) -> Option<&Hit> {
        let hit = self.search.hits.get(self.search.selected?)?;
        (self.route == Route::Chat && self.active_thread == Some(hit.chat)).then_some(hit)
    }

    pub fn jump_match(&mut self, index: usize, tx: &mut rune::Tx) {
        let Some(hit) = self.search.hits.get(index) else { return };
        let (id, item) = (hit.chat, hit.item);
        let valid = self
            .threads
            .iter()
            .find(|t| t.id == id && !t.archived)
            .and_then(|t| t.items.get(item))
            .and_then(message)
            .is_some_and(|(_, text)| find_message(text, &Typed::new(&self.search.query), false).is_some());
        if !valid {
            self.search_messages();
            self.overlay = Some(crate::state::Overlay::CommandPalette);
            return;
        }
        self.open_chat(id);
        // One search at a time: finding in a chat puts this one away too.
        self.find = None;
        self.search.selected = Some(index);
        let streams = self.settings.assistant_streaming;
        if let Some(t) = self.threads.iter().find(|t| t.id == id) {
            // The message may be far longer than the window: go to the words in it.
            let message = crate::pages::trail::item_key(t, item, streams);
            tx.scroll_center_highlight_in(crate::pages::chat::timeline_key(id), message, crate::pages::find::NOW);
        }
    }

    pub fn step_match(&mut self, back: bool, tx: &mut rune::Tx) {
        let Some(index) = crate::navigation::adjacent(self.search.selected, self.search.hits.len(), !back) else {
            return;
        };
        self.jump_match(index, tx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use proptest::prelude::*;

    #[test]
    fn search_preview_does_not_expose_truncated_image_markup() {
        let mut thread = Thread::new(1, "Images".into(), None);
        thread.push(Item::Assistant {
            text: "## Image audit\n\n![Scratch marker](/scratch/path/to/display-diagnostic.png)\n\n**Preview strips this markup**".into(),
        });
        let mut search = Search::default();
        search.update(&[thread], "Preview strips this markup");
        assert_eq!(search.previews[0].excerpt, "Image audit Scratch marker Preview strips this markup");
    }

    /// Find in a chat and the search over every chat agree on what the words are.
    #[test]
    fn a_search_finds_what_find_in_the_chat_does() {
        for (said, typed) in [
            ("Le déploiement a échoué hier", "deploiement"),
            ("Le déploiement a **échoué** hier", "a echoue hier"),
            ("Mein Straßenplan", "strassenplan"),
            ("Trasa do Łodzi", "lodzi"),
            ("テスト ＡＰＩ", "api"),
        ] {
            assert!(!rune_kit::markdown::find(said, typed, rune_kit::Case::Folded(Default::default())).is_empty());
            assert!(finds(said, typed), "{typed} in {said:?}");
        }
        assert!(finds("Le de\u{301}ploiement", "déploiement"), "the accent is a character of its own");
        assert!(!finds("Le deploiement", "déploiement"), "an accent that's typed counts");
        let words = "Où est passé le café très noir que nous avions acheté hier";
        assert_eq!(find(words, "achete").as_deref(), Some("très noir que nous avions acheté hier"));
    }

    fn finds(said: &str, typed: &str) -> bool {
        let mut thread = Thread::new(1, "Chat".into(), None);
        thread.push(Item::Assistant { text: said.into() });
        let mut search = Search::default();
        search.update(&[thread], typed);
        search.hits.len() == 1
    }

    /// Leaving out messages without reading their Markdown leaves out none that say it.
    #[test]
    fn words_split_by_marks_are_still_found() {
        for said in [
            "the **wal**rus",
            "the `wal`rus",
            "the ~~wal~~*rus*",
            "the [wal](https://a.b)rus",
            "the [wal][1]rus\n\n[1]: https://a.b",
            "the wal<b>rus</b>",
            "the\n**wal**rus",
            "- the\n- **wal**rus",
            "1. the\n2. **wal**rus",
            "the &#119;alrus",
            "| the | **wal**rus |\n|-|-|",
            // An end inside quotes, or one that's written with a backslash, isn't the end.
            "the wal<b title='>'>rus</b>",
            "the [wal](https://a.b/c\\).)rus",
            "the [wal][a\\].]rus\n\n[a\\].]: https://a.b",
            // A tag that starts a link's words, or follows a link.
            "the wal[<code>rus</code>](https://a.b)",
            "the [wal]<b>rus</b>\n\n[wal]: https://a.b",
        ] {
            assert!(finds(said, "the walrus"), "{said:?}");
        }
    }

    proptest! {
        #[test]
        fn no_message_left_unread_says_the_words(
            bits in prop::collection::vec(prop::sample::select(vec![
                "wal", "rus", "w", "al", "é", "&", "&amp;", "&eacute;", "<", "<b>", "</b>", ">", "[", "]", "](u)",
                "](u v)", "](a(b))", "][1]", "`", "**", "_", "~~", " ", "\n", "\n\n", "- ", "# ", "> ", "|", "!",
                "(", ")", "\\", ";", "\"", "<!-- a > b -->", "Vec<String>",
            ]), 1..12),
            typed in prop::sample::select(vec!["walrus", "wal rus", "walé", "wale", "w&al"]),
        ) {
            let body = bits.concat();
            let drawn = crate::activity::plain(&body);
            let typed = Typed::new(typed);
            if typed.fold(&drawn).contains(&typed.text) {
                prop_assert!(find_message(&body, &typed, false).is_some(), "{body:?} reads {drawn:?}");
            }
        }
    }

    #[test]
    fn a_match_deep_in_a_message_is_shown_from_the_start_of_a_word() {
        let body = "It tries again straight up, so a short network drop fails the whole sync.";
        assert_eq!(
            excerpt(body, body.find("network").unwrap(), &Typed::new("network")),
            "straight up, so a short network drop fails the whole sync."
        );
        // One long word is cut where it has to be.
        let long = "x".repeat(60) + "needle";
        assert_eq!(excerpt(&long, 60, &Typed::new("needle")), format!("{}needle", "x".repeat(28)));
        let accents = "Où est passé le café très noir que nous avions acheté hier";
        let at = accents.find("acheté").unwrap();
        assert_eq!(excerpt(accents, at, &Typed::new("acheté")), "très noir que nous avions acheté hier");
    }

    proptest! {
        #[test]
        fn ascii_previews_preserve_offsets_and_normalize_whitespace(
            bytes in prop::collection::vec(0..128u8, 1..500), at in any::<usize>()
        ) {
            let body = String::from_utf8(bytes).unwrap();
            let at = at % body.len();
            let back = at.saturating_sub(28);
            let start = (back..=at).find(|&i| i == 0 || body.as_bytes()[i - 1].is_ascii_whitespace() || body.as_bytes()[i - 1] == 11).unwrap_or(back);
            let expected: String = body.chars().skip(start).take(110).map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
            prop_assert_eq!(excerpt(&body, at, &Typed::new("a")), expected);
        }

        #[test]
        fn edits_and_concurrent_changes_match_a_full_scan(
            events in prop::collection::vec((0..8u8, 0..5usize, prop::sample::select(vec![
                "", " ", "a", "aa", "ba", "á", "a\u{301}", "Σ", "ΟΣ", "ΟΣΑ", "İ", "i",
                "i\u{307}", "ß", "日", "🦀",
            ])), 1..100)
        ) {
            let mut threads: Vec<_> = (0..5).map(|id| Thread::new(id, id.to_string(), None)).collect();
            let mut search = Search::default();
            let mut query = String::new();
            for (op, n, word) in events {
                let t = &mut threads[n];
                match op {
                    0 => query.push_str(word),
                    1 => { query.pop(); }
                    2 => query = word.into(),
                    3 => t.archived = !t.archived,
                    4 => threads.reverse(),
                    5 => { t.items.pop(); t.touch(); }
                    _ => t.push(Item::Assistant { text: format!("aa{word}ΟΣΑ") }),
                }
                search.update(&threads, &query);
                let mut expected = Vec::new();
                let q = Typed::new(query.trim());
                for t in &threads {
                    for (i, item) in t.items.iter().enumerate().rev() {
                        if !t.archived && !q.text.is_empty() && q.fold(message(item).unwrap().1).contains(&q.text) {
                            expected.push((t.id, i));
                        }
                    }
                }
                prop_assert_eq!(search.previews.len(), expected.len().min(PREVIEW_LIMIT));
                prop_assert_eq!(search.hits.iter().map(|h| (h.chat,h.item)).collect::<Vec<_>>(), expected);
            }
        }
    }

    /// A match far down a long answer is on screen once the search opens it, in a short chat and in
    /// a long one, which only builds the rows near the ones on screen.
    #[test]
    fn a_result_opens_where_the_words_are() {
        use rune::{Env, Runtime};
        let open = |lines: usize, after: usize, query: &str| {
            let mut s = crate::tests::hermetic();
            let mut thread = Thread::new(1, "Zoo".into(), None);
            let ask = |text: &str| Item::User {
                text: text.into(),
                attachments: Vec::new(),
                context: Vec::new(),
                checkpoint: None,
            };
            let filler = "This line is about something else and says so at some length.\n\n".repeat(lines);
            thread.push(ask("Tell me"));
            thread.push(Item::Assistant {
                text: format!("{filler}Then [came](https://tusk.test) the walrus.\n\n{filler}{filler}"),
            });
            for n in 0..after {
                thread.push(ask(&format!("And {n}?")));
                thread.push(Item::Assistant { text: "No more.".into() });
            }
            s.threads.extend([Thread::new(2, "Other".into(), None), thread]);
            s.active_thread = Some(2);
            s.palette_query = rune::TextEdit::new(query);
            s.search_messages();
            let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
            rt.set_system_reduced_motion(true);
            rt.frame(0.016);
            rt.update(|s, tx| s.jump_match(0, tx));
            for _ in 0..12 {
                rt.frame(0.05);
            }
            rt
        };
        for (lines, after) in [(4, 0), (60, 0), (4, 90), (60, 90)] {
            let rt = open(lines, after, "walrus");
            let said = rt.elements().into_iter().find(|e| e.text.as_deref().is_some_and(|t| t.contains("the walrus")));
            let y = said.expect("the answer is on the page").rect[1];
            assert!((48.0..700.0).contains(&y), "{lines} lines in, {after} after: the words are at {y} of 780");
        }
        // Find, open in that chat already, makes way.
        let mut rt = open(60, 0, "walrus");
        rt.update(|s, tx| {
            s.find_in_chat(tx);
        });
        rt.frame(0.05);
        assert!(rt.state.find.is_some() && rt.state.message_match().is_none());
        rt.update(|s, tx| {
            s.palette_query = rune::TextEdit::new("walrus");
            s.search_messages();
            s.jump_match(0, tx);
        });
        assert!(rt.state.find.is_none() && rt.state.message_match().is_some());
        // What's found only in an address isn't on the page as words, so the message is.
        let rt = open(4, 90, "tusk.test");
        let (_, y) = rt.find("matched-message").expect("the message is on the page");
        assert!((48.0..700.0).contains(&y), "{y}");
    }

    #[test]
    #[ignore = "manual transcript search benchmark"]
    fn measure_query_edits() {
        use std::time::Instant;
        let mut s = crate::tests::hermetic();
        for id in 1..=80 {
            let mut t = crate::thread::Thread::new(id, format!("Chat {id}"), None);
            for i in 0..300 {
                let body = if i == 17 && id % 4 == 0 {
                    "Review parser migration v2"
                } else {
                    "Review changes to workspace settings"
                };
                t.push(Item::Assistant { text: format!("{body} {i} {}", "context ".repeat(64)) });
            }
            s.threads.push(t);
        }
        let mut times = [Vec::new(), Vec::new(), Vec::new()];
        for _ in 0..21 {
            s.search = Search::default();
            for (n, query) in ["parser", "parser migration", "parser migration v2"].iter().enumerate() {
                s.palette_query.replace_text(*query);
                let at = Instant::now();
                s.search_messages();
                times[n].push(at.elapsed().as_micros());
                assert_eq!(s.search.hits.len(), 20);
            }
        }
        for sample in &mut times {
            sample.sort_unstable();
        }
        eprintln!("query microseconds (median, p95) {:?}", times.map(|s| (s[10], s[19])));
    }
}
