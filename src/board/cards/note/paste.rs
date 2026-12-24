//! What's copied from a web page or another app, in the marks a note is written in.

use std::ops::Range;

use rune::{Block, Mark, TextEdit};

use super::Note;
use super::keys::STEP;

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
    let page = TextEdit::from_html(html);
    let mut gaps = Gaps::of(text);
    let (mut out, mut more): (Vec<String>, bool) = (Vec::new(), false);
    // The kind of the last line, whether an empty one came after it, and how far lists have counted.
    let (mut last, mut empty, mut counts): (Option<Block>, bool, Vec<usize>) = (None, false, Vec::new());
    let mut start = 0;
    for (n, line) in page.text.split('\n').enumerate() {
        let at = start..start + line.len();
        start = at.end + 1;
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
        if empty {
            counts.clear();
        }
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
        let deep = block.list_level().map_or(0, usize::from);
        counts.resize(if block.is_list() { deep + 1 } else { 0 }, 0);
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
            Block::Bullet(_) => {
                counts[deep] = 0;
                format!("{}- {}", " ".repeat(STEP * deep), words())
            }
            Block::Numbered(_) => {
                counts[deep] += 1;
                format!("{}{}. {}", " ".repeat(STEP * deep), counts[deep], words())
            }
            Block::Quote => format!("> {}", words()),
            Block::Code => line.to_owned(),
            Block::Rule => "---".into(),
        });
        (last, empty) = (Some(block), false);
    }
    if last == Some(Block::Code) {
        out.push("```".into());
    }
    more.then(|| out.join("\n"))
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
