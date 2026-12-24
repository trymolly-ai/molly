//! What a reply says to a screen reader while streamer mode hides an address in it.
//!
//! Rune names a Markdown text by the very words it draws, and takes no other name for part of one.
//! So while a reader is on, and only then, a hidden address is written as "hidden email" before
//! Rune sees it: about as wide, under the same cover, opened by the same press. Copying it still
//! gives the address.

use std::borrow::Cow;
use std::ops::Range;
use std::rc::Rc;

use pulldown_cmark::{Event, LinkType, Tag, TagEnd};
use rune::{El, SelectedText, TextSelection};
use rune_kit::markdown::Rendered;

use crate::streamer::{Mark, id_of, is_shown, parsed};

/// As wide as a figure, so about a letter, and no line ends at it.
const ROOM: char = '\u{2007}';
/// Takes no room. What's left of an address between marks (`ada@**example**.com`) is this, since
/// marks around nothing would be drawn as they're typed.
const NOTHING: &str = "\u{2060}";

#[derive(Default)]
pub(crate) struct Said {
    source: String,
    /// The words written for each hidden address and that address, the longest words first: the
    /// first address's words can begin the second's.
    words: Vec<(String, String)>,
    /// Where they are in `source`, and which.
    spots: Vec<(usize, usize)>,
    /// The texts drawn from `source` that hold any.
    texts: Vec<String>,
}

/// One change to a source: what goes, what comes, and which address that hides.
type Edit = (Range<usize>, String, Option<usize>);

impl Said {
    pub fn new(src: &str, place: &str, marks: &[Mark]) -> Self {
        let hidden = |address: &str| !is_shown(&id_of(place, address));
        // Each address keeps its number as others are uncovered.
        let mut known: Vec<&str> = Vec::new();
        let mut edits: Vec<Edit> = Vec::new();
        for m in marks {
            let number = known.iter().position(|a| *a == m.address).unwrap_or_else(|| {
                known.push(&m.address);
                known.len() - 1
            });
            let Some(first) = m.written.first().filter(|_| hidden(&m.address)) else { continue };
            edits.push((first.clone(), words(&m.address, number), Some(number)));
            for pair in m.written.windows(2) {
                let escaped = &src[pair[0].end..pair[1].start] == "\\";
                edits.push(if escaped {
                    (pair[0].end..pair[1].end, String::new(), None)
                } else {
                    (pair[1].clone(), NOTHING.to_owned(), None)
                });
            }
        }
        if edits.is_empty() {
            return Self::default();
        }
        links(
            src,
            |url| {
                let address = url.strip_prefix("mailto:").unwrap_or(url).split('?').next().unwrap_or_default();
                marks
                    .iter()
                    .any(|m| m.address.eq_ignore_ascii_case(address) && hidden(address))
                    .then(|| id_of(place, address))
            },
            &mut edits,
        );
        edits.sort_by_key(|(r, ..)| (r.start, r.end));

        let (mut source, mut from, mut spots) = (String::with_capacity(src.len()), 0, Vec::new());
        for (r, new, address) in edits {
            if r.start < from {
                continue;
            }
            source.push_str(&src[from..r.start]);
            if let Some(address) = address {
                spots.push((source.len(), address));
            }
            source.push_str(&new);
            from = r.end;
        }
        source.push_str(&src[from..]);

        let mut order: Vec<usize> = (0..known.len()).filter(|n| hidden(known[*n])).collect();
        order.sort_by_key(|n| std::cmp::Reverse(words(known[*n], *n).len()));
        for spot in &mut spots {
            spot.1 = order.iter().position(|n| *n == spot.1).unwrap_or_default();
        }
        let words: Vec<(String, String)> =
            order.into_iter().map(|n| (words(known[n], n), known[n].to_owned())).collect();
        let texts = Rendered::new(&source)
            .texts()
            .filter(|t| words.iter().any(|(w, _)| t.contains(w)))
            .map(str::to_owned)
            .collect();
        Self { source, words, spots, texts }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn source(&self) -> Option<&str> {
        (!self.is_empty()).then_some(self.source.as_str())
    }

    /// Where the source hides an address, and the words it does so with.
    pub fn spots(&self) -> impl Iterator<Item = (usize, &str)> {
        self.spots.iter().map(|(at, n)| (*at, self.words[*n].0.as_str()))
    }

    /// The hidden addresses in `drawn`, in order, by the words that stand for them.
    pub fn found(&self, drawn: &str) -> Vec<(Range<usize>, &str)> {
        let mut out: Vec<(Range<usize>, &str)> = Vec::new();
        for (words, address) in &self.words {
            for (at, _) in drawn.match_indices(words) {
                let r = at..at + words.len();
                if out.iter().all(|(o, _)| o.end <= r.start || r.end <= o.start) {
                    out.push((r, address));
                }
            }
        }
        out.sort_unstable_by_key(|(r, _)| r.start);
        out
    }

    /// `drawn` with the real addresses back in it.
    pub fn real<'a>(&self, drawn: &'a str) -> Cow<'a, str> {
        let found = self.found(drawn);
        if found.is_empty() {
            return drawn.into();
        }
        let (mut out, mut from) = (String::with_capacity(drawn.len()), 0);
        for (r, address) in found {
            out.push_str(&drawn[from..r.start]);
            out.push_str(address);
            from = r.end;
        }
        out.push_str(&drawn[from..]);
        out.replace(NOTHING, "").into()
    }

    pub fn copies(said: &Rc<Self>, e: El) -> El {
        if said.is_empty() {
            return e;
        }
        let said = said.clone();
        // Rich text would be the words as drawn, so a copy with an address in it goes without.
        e.selection_copy(move |picked| said.copied(picked)).selection_copy_html(|_| None)
    }

    /// The selected words with the real addresses in them, or `None` with none among them.
    fn copied(&self, picked: &TextSelection) -> Option<String> {
        let texts: Vec<&SelectedText> = picked.texts().iter().filter(|t| t.is_selected()).collect();
        let ends = [texts.first(), texts.last()].map(|t| t.map(|t| (t.range(), t.len(), t.text())));
        self.whole(picked.text(), ends)
    }

    /// `text`, taken from between two ends, each a range of a text that long. An address cut by
    /// either comes whole: the words for it can't be cut where the address would be.
    fn whole(&self, text: &str, [first, last]: [Option<(Range<usize>, usize, &str)>; 2]) -> Option<String> {
        // Which words an end cuts, by the text it is in.
        let cut = |end: &Option<(Range<usize>, usize, &str)>, at: fn(&Range<usize>) -> usize| {
            let (r, len, part) = end.as_ref()?;
            let whole = self.texts.iter().find(|t| t.len() == *len && t.get(r.clone()) == Some(part))?;
            self.found(whole)
                .into_iter()
                .find(|(words, _)| words.start < at(r) && at(r) < words.end)
                .map(|(words, address)| (words.start.max(r.start)..words.end.min(r.end), address.to_owned()))
        };
        let (head, tail) = (cut(&first, |r| r.start), cut(&last, |r| r.end));
        let (mut from, mut to) = (0, text.len());
        if let Some((part, _)) = &head {
            from = part.len();
        }
        if let Some((part, _)) = &tail {
            to = to.saturating_sub(part.len());
        }
        // Both ends in one address: that address, once.
        if to < from {
            return head.map(|(_, address)| address);
        }
        let middle = self.real(text.get(from..to)?);
        if head.is_none() && tail.is_none() && middle == text {
            return None;
        }
        let [head, tail] = [head, tail].map(|end| end.map(|(_, address)| address).unwrap_or_default());
        Some(format!("{head}{middle}{tail}"))
    }
}

/// The words for an address, about as wide as it is. A second and a third in one reply are told
/// apart by number.
fn words(address: &str, number: usize) -> String {
    let nth = if number == 0 { String::new() } else { format!("\u{a0}{}", number + 1) };
    let taken = "hiddenemail".len() + nth.chars().count();
    let room = address.chars().count().saturating_sub(taken).max(1);
    format!("hidden{}email{nth}", ROOM.to_string().repeat(room))
}

/// Links whose words or destination hold a hidden address. One that's nothing but its own address
/// has to be written with its words apart, since those change; and where a press only uncovers the
/// address, the link leads there, so its destination doesn't say it either.
fn links(src: &str, hides: impl Fn(&str) -> Option<String>, edits: &mut Vec<Edit>) {
    let changed: Vec<Range<usize>> = edits.iter().map(|(r, ..)| r.clone()).collect();
    let within = |r: &Range<usize>| changed.iter().any(|c| r.start <= c.start && c.end <= r.end);
    let mut apart: Vec<Range<usize>> = Vec::new();
    let mut open: Option<(Range<usize>, bool, String, usize)> = None;
    for (event, r) in parsed(src) {
        match event {
            Event::Start(Tag::Link { link_type, dest_url, .. }) => {
                open = Some((
                    r.clone(),
                    matches!(link_type, LinkType::Autolink | LinkType::Email),
                    dest_url.into_string(),
                    r.start + 1,
                ));
                apart.push(r);
            }
            Event::End(TagEnd::Link) => {
                let Some((link, own, url, words_end)) = open.take() else { continue };
                let id = hides(&url);
                if own && within(&link) {
                    edits.push((link.start..link.start + 1, "[".to_owned(), None));
                    edits.push((link.end - 1..link.end, format!("](<{}>)", id.unwrap_or(url)), None));
                } else if let Some(id) = id.filter(|_| src[words_end..link.end].starts_with(']')) {
                    edits.push((words_end..link.end, format!("](<{id}>)"), None));
                }
            }
            Event::Start(Tag::Image { .. } | Tag::CodeBlock(_)) => apart.push(r),
            _ => {
                if matches!(event, Event::Code(_) | Event::Html(_) | Event::InlineHtml(_)) {
                    apart.push(r.clone());
                }
                if let Some((link, .., end)) = &mut open
                    && r.end < link.end
                {
                    *end = (*end).max(r.end);
                }
            }
        }
    }
    // A bare `https://…?email=ada@example.com` is a link as well.
    let mut done = 0;
    for c in &changed {
        if c.start < done || apart.iter().any(|a| a.start <= c.start && c.end <= a.end) {
            continue;
        }
        let ends = |ch: char| ch.is_whitespace() || matches!(ch, '<' | '>' | '"');
        let from = src[..c.start].rfind(ends).map_or(0, |i| i + src[i..].chars().next().map_or(1, char::len_utf8));
        let Some(start) =
            ["https://", "http://", "www."].iter().filter_map(|p| src[from..c.start].find(p)).min().map(|i| from + i)
        else {
            continue;
        };
        let mut url = &src[start..c.end + src[c.end..].find(ends).unwrap_or(src.len() - c.end)];
        loop {
            let short = url.trim_end_matches(['?', '!', '.', ',', ':', ';', '*', '_', '~', '\'']);
            let short = if short.ends_with(')') && short.matches(')').count() > short.matches('(').count() {
                &short[..short.len() - 1]
            } else {
                short
            };
            if short == url {
                break;
            }
            url = short;
        }
        done = start + url.len();
        if done < c.end {
            continue;
        }
        edits.push((start..start, "[".to_owned(), None));
        edits.push((done..done, format!("](<{}{url}>)", if url.starts_with("www.") { "http://" } else { "" }), None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::model_scenes::SHAPES;
    use crate::streamer::{find, marks};

    fn said(src: &str) -> Said {
        Said::new(src, "chat", &marks(src, false))
    }

    fn texts(src: &str) -> Vec<String> {
        Rendered::new(src).texts().map(str::to_owned).collect()
    }

    #[test]
    fn a_reply_says_none_of_its_addresses_and_still_gives_them() {
        let said = said(SHAPES);
        let (told, real) = (texts(said.source().unwrap()), texts(SHAPES));
        assert_eq!(told.len(), real.len(), "the same blocks");
        for (told, real) in told.iter().zip(&real) {
            assert!(find(told).is_empty(), "{told}");
            assert_eq!(said.real(told), *real);
        }
    }

    #[test]
    fn words_without_an_address_are_left_alone() {
        for src in ["No address here.", "Install react@18.2.0 from `git@github.com:org/repo`."] {
            assert!(said(src).is_empty() && said(src).source().is_none(), "{src}");
        }
    }

    #[test]
    fn two_addresses_are_told_apart_and_take_about_their_own_room() {
        let said = said("ada@example.com wrote to robin@example.org, and ada@example.com wrote again.");
        let told = texts(said.source().unwrap()).remove(0);
        let of: Vec<(&str, &str)> = said.found(&told).into_iter().map(|(r, address)| (&told[r], address)).collect();
        assert_eq!(
            of.iter().map(|(_, address)| *address).collect::<Vec<_>>(),
            ["ada@example.com", "robin@example.org", "ada@example.com"]
        );
        assert_eq!(of[0].0, of[2].0, "one address, one name");
        assert_ne!(of[0].0, of[1].0);
        for (words, address) in of {
            assert_eq!(words.chars().count(), address.chars().count(), "{words}");
            assert!(words.starts_with("hidden") && words.contains("email"));
        }
    }

    #[test]
    fn links_keep_leading_where_they_did_but_dont_say_a_hidden_address() {
        let leads = |src: &str| -> Vec<String> {
            parsed(src)
                .filter_map(|(event, _)| match event {
                    Event::Start(Tag::Link { dest_url, .. }) => Some(dest_url.into_string()),
                    _ => None,
                })
                .collect()
        };
        let own = |src: &str| leads(said(src).source().unwrap());
        assert_eq!(own("Write to <ada@example.com>."), [id_of("chat", "ada@example.com")]);
        assert_eq!(own("Write to [ada@example.com](mailto:ada@example.com)."), [id_of("chat", "ada@example.com")]);
        let long = "https://example.org/in?email=ada@example.com&tab=1";
        assert_eq!(own(&format!("Open {long}.")), [long]);
        assert_eq!(
            own("Open (www.example.org/in?email=ada@example.com)."),
            ["http://www.example.org/in?email=ada@example.com"]
        );
    }

    #[test]
    fn a_copy_gives_the_address_even_where_the_selection_cuts_it() {
        let said = said("Write to ada@example.com now.\n\nOr to robin@example.org.");
        let told = texts(said.source().unwrap());
        let (first, second) = (told[0].as_str(), told[1].as_str());
        let [one, two] = [first, second].map(|t| said.found(t).remove(0).0);
        let whole = |a: Range<usize>, b: Range<usize>, text: &str| {
            said.whole(text, [Some((a.clone(), first.len(), &first[a])), Some((b.clone(), second.len(), &second[b]))])
        };
        let alone = |r: Range<usize>| {
            said.whole(
                &first[r.clone()],
                [Some((r.clone(), first.len(), &first[r.clone()])), Some((r.clone(), first.len(), &first[r]))],
            )
        };
        assert_eq!(alone(0..first.len()).as_deref(), Some("Write to ada@example.com now."));
        assert_eq!(alone(one.start + 3..first.len()).as_deref(), Some("ada@example.com now."));
        assert_eq!(alone(0..one.start + 3).as_deref(), Some("Write to ada@example.com"));
        assert_eq!(alone(one.start + 2..one.end - 2).as_deref(), Some("ada@example.com"), "once, not twice");
        assert_eq!(alone(0..5), None, "nothing of an address in it: as Rune copies it");
        let (a, b) = (one.start + 1..first.len(), 0..two.start + 4);
        let text = format!("{}\n\n{}", &first[a.clone()], &second[b.clone()]);
        assert_eq!(whole(a, b, &text).as_deref(), Some("ada@example.com now.\n\nOr to robin@example.org"));
    }
}
