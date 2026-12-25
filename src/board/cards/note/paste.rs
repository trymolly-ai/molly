//! What's copied from a web page or another app, in the marks a note is written in.

use std::ops::Range;

use rune::{Block, Mark, TextEdit};

use super::keys::STEP;
use super::{MAX_TEXT, Note};
use crate::design::source;

/// What stands for a box before an item's words, open or ticked. No text has these characters.
const BOXES: [char; 2] = ['\u{fdd1}', '\u{fdd2}'];

/// Around the number of a list's item, before its first words. No text has this character.
const ITEM: char = '\u{fdd0}';

/// How many spaces are as wide as the column a list's mark has, so more of an item starts under its
/// words.
const UNDER: usize = 6;

/// `html` as a note says it, when that's more than the plain `text` copied with it does.
pub(crate) fn noted(html: &str, text: &str) -> Option<String> {
    let low = html.to_ascii_lowercase();
    // The cells of a table run together without their lines, and what a code editor copies has
    // colours but no lines of a page: both read best as plain words.
    let editor =
        || low.contains("white-space: pre;") && !["<p", "<li", "<h1", "<h2", "<h3"].iter().any(|tag| low.contains(tag));
    if low.contains("<table") || editor() {
        return None;
    }
    let page = TextEdit::from_html(&counted(&boxed(&shown(html))));
    if !says(&page.text.split(ITEM).step_by(2).collect::<String>().replace(BOXES, ""), text) {
        return None;
    }
    let mut gaps = Gaps::of(text);
    let (mut out, mut more): (Vec<String>, bool) = (Vec::new(), false);
    // The kind of the last line, and whether an empty one came after it.
    let (mut last, mut empty): (Option<Block>, bool) = (None, false);
    let mut start = 0;
    for (n, line) in page.text.split('\n').enumerate() {
        let end = start + line.len();
        start = end + 1;
        // What's in a list without a number is more of the item before it.
        let item = line.strip_prefix(ITEM).and_then(|line| line.split_once(ITEM));
        let line = item.map_or(line, |(_, line)| line);
        // The number comes before a space the page has before its box.
        let boxed = line.trim_start();
        let ticked = BOXES.iter().position(|&b| boxed.starts_with(b)).map(|n| n == 1);
        let line = if ticked.is_some() { boxed.trim_start_matches(BOXES) } else { line };
        let at = end - line.len()..end;
        let block = page.blocks().get(n).copied().unwrap_or_default();
        if last == Some(Block::Code) && block != Block::Code {
            out.push("```".into());
        }
        if line.trim().is_empty() && !matches!(block, Block::Code | Block::Rule) {
            empty = true;
            if last == Some(Block::Code) {
                last = Some(Block::Paragraph);
            }
            continue;
        }
        let soft = page.soft_breaks().contains(&(n as u32)) && !empty;
        let gap = gaps.before(line);
        if !soft && last.is_some_and(|last| empty || apart(last, block, gap)) {
            out.push(String::new());
        }
        let words = || said(&page, at.clone());
        if soft
            && (block.is_list() || block.is_heading())
            && let Some(line) = out.last_mut()
        {
            line.push(' ');
            line.push_str(&words());
            continue;
        }
        let level = block.list_level().map_or(0, usize::from);
        let deep = " ".repeat(STEP * level);
        more |= block != Block::Paragraph;
        if block == Block::Code && last != Some(Block::Code) {
            out.push("```".into());
        }
        out.push(match block {
            Block::Paragraph => {
                let words = words();
                more |= words != plain(line);
                words
            }
            // The words of a title are strong as they are.
            Block::Heading(level) => format!("{} {}", "#".repeat(usize::from(level.min(3))), plain(line)),
            Block::Bullet(_) | Block::Numbered(_) => match (item, ticked) {
                (Some((no, _)), _) if matches!(block, Block::Numbered(_)) => format!("{deep}{no}. {}", words()),
                (_, Some(done)) => format!("{deep}- [{}] {}", if done { "x" } else { " " }, words()),
                (Some(_), None) => format!("{deep}- {}", words()),
                (None, None) => format!("{}{}", " ".repeat(UNDER * (level + 1)), words()),
            },
            Block::Quote => format!("> {}", words()),
            Block::Code => line.to_owned(),
            Block::Rule => "---".into(),
        });
        (last, empty) = (Some(block), false);
    }
    if last == Some(Block::Code) {
        out.push("```".into());
    }
    more.then(|| out.join("\n").replace(BOXES, "")).filter(|note| !note.contains(ITEM))
}

/// `html` with the number of each item of its lists before the item's first words: the page's own
/// numbers, which the plain words copied with it can leave out.
fn counted(html: &str) -> String {
    let html = html.replace(ITEM, "");
    let mut out = String::with_capacity(html.len());
    // The next number in each list that's open, and that of an item still without words.
    let (mut lists, mut due): (Vec<u32>, Option<u32>) = (Vec::new(), None);
    let mut rest = html.as_str();
    while !rest.is_empty() {
        let (words, tag) = rest.split_at(rest.find('<').unwrap_or(rest.len()));
        let (space, words) = words.split_at(words.len() - words.trim_ascii_start().len());
        out.push_str(space);
        if let Some(no) = due.take_if(|_| !words.is_empty()) {
            out.push_str(&format!("{ITEM}{no}{ITEM}"));
        }
        out.push_str(words);
        let (tag, after) = tag.split_at(tag.find('>').map_or(tag.len(), |at| at + 1));
        out.push_str(tag);
        rest = after;
        let low = tag.to_ascii_lowercase();
        let mut parts = low.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>')).filter(|p| !p.is_empty());
        let name = parts.next().unwrap_or_default();
        let mut set = |what| parts.find_map(|p| p.strip_prefix(what)?.trim_matches(['"', '\'']).parse::<u32>().ok());
        match name {
            "ol" | "ul" => lists.push(set("start=").unwrap_or(1)),
            "li" => {
                if let Some(next) = lists.last_mut() {
                    let no = set("value=").unwrap_or(*next);
                    (due, *next) = (Some(no), no.saturating_add(1));
                }
            }
            // Code has no mark of a list's before it.
            "/li" | "pre" => due = None,
            "/ol" | "/ul" => {
                lists.pop();
                due = None;
            }
            _ => {}
        }
    }
    out
}

/// `html` with a sign for the box an item of a list starts with, right before its words. A page has
/// it as a control, which isn't read, or as what the item itself is.
fn boxed(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    // Whether an item has no words yet, and the box it has.
    let (mut fresh, mut due) = (false, None);
    for (name, piece) in source::cut(html) {
        let piece = piece.replace(BOXES, "");
        let Some(name) = name else {
            let blank = piece.replace("&nbsp;", " ").trim().is_empty();
            // The space between a box and its words isn't the words'.
            if blank && due.is_some() {
                continue;
            }
            if !piece.starts_with("<!") && !blank {
                fresh = false;
                out.extend(due.take().map(|done| BOXES[usize::from(done)]));
            }
            // Rune leaves out the space a line starts with, but not after the sign.
            out.push_str(if out.ends_with(BOXES) {
                piece.trim_start_matches("&nbsp;").trim_start()
            } else {
                piece.as_str()
            });
            continue;
        };
        // Rune would end one at a `>` in what it's called, and show the rest.
        out.push_str(if name.eq_ignore_ascii_case("input") { "<input>" } else { &piece });
        let says =
            |name: &str, value: &str| source::said(&piece, name).is_some_and(|v| v.trim().eq_ignore_ascii_case(value));
        if name.eq_ignore_ascii_case("li") {
            fresh = !piece.starts_with("</");
            due = (fresh && says("role", "checkbox")).then(|| says("aria-checked", "true"));
        } else if fresh && name.eq_ignore_ascii_case("input") && says("type", "checkbox") {
            due = Some(source::said(&piece, "checked").is_some());
        }
    }
    out
}

/// `html` without its head, styles, scripts and comments, which a page never shows. Rune's reader
/// can't get past a letter that isn't English in those.
fn shown(html: &str) -> String {
    let low = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut from = 0;
    while let Some(at) = low[from..].find('<').map(|i| from + i) {
        let tag = &low[at + 1..];
        let hidden =
            [("head", "</head"), ("style", "</style"), ("script", "</script")].into_iter().find(|(name, _)| {
                tag.strip_prefix(name).is_some_and(|rest| rest.starts_with(|c: char| c.is_whitespace() || c == '>'))
            });
        let Some((name, close)) = hidden.or(tag.starts_with("!--").then_some(("!--", "-->"))) else {
            out.push_str(&html[from..=at]);
            from = at + 1;
            continue;
        };
        out.push_str(&html[from..at]);
        let inside = at + 1 + name.len();
        let end = low[inside..].find(close).map(|i| inside + i);
        from = end.and_then(|end| low[end..].find('>').map(|i| end + i + 1)).unwrap_or(low.len());
    }
    out.push_str(&html[from..]);
    out
}

/// Whether `page`, read out of a page's HTML, has the words of the plain `text` copied with it, a
/// line for a line. What stood on a line of its own only by the page's looks runs into its
/// neighbour there: `Port` over `8080` would read `Port8080`.
fn says(page: &str, text: &str) -> bool {
    // Some apps copy no plain words, and more than a note holds never goes in one.
    if text.trim().is_empty() || text.len() > 4 * MAX_TEXT {
        return true;
    }
    // A page can show its words in capitals that its HTML doesn't have.
    let flat = |text: &str| super::lines(text).split('\n').map(words).collect::<Vec<_>>().join("\n").to_lowercase();
    let (page, text) = (flat(page), flat(text));
    let run = words(&text);
    // Some apps put a link's address against its words, before what ends the sentence.
    let bare = |word: &str| text.contains(word.trim_matches(|c: char| !c.is_alphanumeric()));
    // An emoji can be a picture on the page. The marks of its lists are never in what's read.
    let sign = |c: &char| !c.is_ascii() && !c.is_alphanumeric() && !c.is_whitespace() && !"•◦▪‣⁃·○●□■☐☑☒".contains(*c);
    text.chars().filter(sign).all(|c| page.contains(c))
        && page.split('\n').all(|line| text.contains(line) || !run.contains(line) && line.split(' ').all(bare))
}

/// Plain `text` with the bullets and boxes other apps copy as the ones a note has.
pub(crate) fn tidied(text: &str) -> String {
    let marks = [("•", "-"), ("◦", "-"), ("▪", "-"), ("‣", "-"), ("☐", "- [ ]"), ("☑", "- [x]"), ("☒", "- [x]")];
    super::lines(text)
        .split('\n')
        .map(|line| {
            let words = line.trim_start();
            let own = marks.iter().find_map(|(theirs, ours)| {
                Some((ours, words.strip_prefix(theirs)?.strip_prefix([' ', '\t', '\u{a0}'])?))
            });
            own.map_or_else(
                || line.to_owned(),
                |(ours, rest)| format!("{}{ours} {}", &line[..line.len() - words.len()], rest.trim_start()),
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether an empty line goes between two kinds of lines, where `gap` says if the plain words had
/// one. Browsers disagree about those, so it only counts where a page could go either way.
fn apart(last: Block, next: Block, gap: Option<bool>) -> bool {
    match (last, next) {
        (_, Block::Heading(_)) => true,
        // Code has room of its own, and a title belongs to what's under it.
        (Block::Heading(_) | Block::Code | Block::Rule, _)
        | (_, Block::Code | Block::Rule)
        | (Block::Quote, Block::Quote) => false,
        (Block::Paragraph, Block::Paragraph) => gap.unwrap_or(true),
        (Block::Paragraph, _) => gap.unwrap_or(false),
        _ => !(last.is_list() && next.is_list()),
    }
}

fn plain(line: &str) -> String {
    line.replace('\u{a0}', " ").trim().to_owned()
}

/// The words `at` with their marks, or as they are where a note would read the marks as words.
fn said(page: &TextEdit, at: Range<usize>) -> String {
    let whole = plain(&page.text[at.clone()]);
    let marked = plain(&marked(page, at, 0));
    if marked == whole {
        return whole;
    }
    let read = Note::new(&marked);
    let reads = read.parts.iter().map(|p| p.said.text.as_str()).collect::<Vec<_>>().join("\n");
    if reads == whole { marked } else { whole }
}

/// The marks a stretch of words can have, from the outside in.
fn mark(mark: &Mark, order: usize, words: &str) -> Option<[String; 2]> {
    let both = |mark: &str| Some([mark.to_owned(), mark.to_owned()]);
    match (order, mark) {
        (0, Mark::Link(to))
            if ["https://", "http://", "mailto:"].iter().any(|kind| to.to_ascii_lowercase().starts_with(kind)) =>
        {
            let to = to.replace(' ', "%20").replace('(', "%28").replace(')', "%29");
            // An address that says itself is a link already.
            if words.trim() == to { both("") } else { Some(["[".into(), format!("]({to})")]) }
        }
        (1, Mark::Bold) => both("**"),
        (2, Mark::Italic) => both("*"),
        (3, Mark::Strike) => both("~~"),
        (4, Mark::Code) if !words.contains('`') => both("`"),
        _ => None,
    }
}

fn marked(page: &TextEdit, at: Range<usize>, order: usize) -> String {
    if order > 4 {
        return page.text[at].to_owned();
    }
    let (mut out, mut from) = (String::new(), at.start);
    for m in page.marks() {
        let (start, end) = (m.start.max(from), m.end.min(at.end));
        if start >= end {
            continue;
        }
        // A mark stands against a word, never a space.
        let words = &page.text[start..end];
        let (start, end) =
            (start + words.len() - words.trim_start().len(), end - (words.len() - words.trim_end().len()));
        if start >= end {
            continue;
        }
        let Some([open, close]) = mark(&m.mark, order, &page.text[start..end]) else { continue };
        out.push_str(&marked(page, from..start, order + 1));
        out.push_str(&open);
        out.push_str(&marked(page, start..end, order + 1));
        out.push_str(&close);
        from = end;
    }
    out.push_str(&marked(page, from..at.end, order + 1));
    out
}

/// Where the plain words copied along have an empty line, which says how far apart things stood.
struct Gaps {
    lines: Vec<(String, bool)>,
    at: usize,
}

impl Gaps {
    /// How many lines of it are looked through for the next one.
    const AHEAD: usize = 8;

    fn of(text: &str) -> Gaps {
        let (mut lines, mut empty) = (Vec::new(), false);
        for line in super::lines(text).split('\n') {
            let line = words(line);
            if line.is_empty() {
                empty = true;
            } else {
                lines.push((line, std::mem::take(&mut empty)));
            }
        }
        Gaps { lines, at: 0 }
    }

    /// Whether an empty line came before `line`, when it's there.
    fn before(&mut self, line: &str) -> Option<bool> {
        let line = words(line);
        // A list's marks come before its words.
        let ahead = self.lines.get(self.at..)?.iter().take(Self::AHEAD).position(|(said, _)| said.ends_with(&line))?;
        self.at += ahead + 1;
        Some(self.lines[self.at - 1].1)
    }
}

fn words(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests;
