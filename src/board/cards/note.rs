//! A note's words: the light Markdown people write notes in, drawn without its marks. Reading,
//! measuring and writing all go by one look at the same source, a line at a time and every line
//! 20 points: a note is exactly as tall as it says, and words stay put when writing starts.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::LazyLock;

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use rune::text::{Link, LinkPaint, RichLayoutOptions};
use rune::{
    Direction, El, LineHeightMode, LineLayout, PointerEvent, ScrollSpec, Span, TextEdit, TextStyle, col, el, icon, row,
};
use rune_kit::Kit;

use super::{EDITOR, PAD, finish_card, leave_card, pressed, taken_up, turn_down};
use crate::board::BoardKey;
use crate::board::model::{Author, CardId, Kind, MAX_H, MAX_TEXT};
use crate::state::Molly;
use crate::theme::{self, MollyColors};
use crate::{icons, streamer};

pub(super) mod keys;
pub(super) mod paste;
pub(super) mod tools;

const LINE: f32 = 20.0;
/// Without it a chip or an emoji makes its line a hair taller, on some screens and not others.
const LINES: LineHeightMode = LineHeightMode::TopAligned;
/// A block of code's own room above and below, inside the line its fence was on.
const CODE_PAD: f32 = 12.0;
/// How far a block of code reaches past the words on either side.
const CODE_HANG: f32 = theme::GUTTER;
/// A tick's box, and the column every mark of a list has, so the words of them all line up. One
/// under another is as far in.
const TICK: f32 = 14.0;
const MARK_W: f32 = 22.0;
/// A quote's bar, and what it takes with the room after it.
const BAR: f32 = 2.0;
const BAR_W: f32 = 12.0;
/// How many notes, and heights of them, are kept read.
const KEPT: usize = 1_024;

struct Type {
    words: TextStyle,
    code: TextStyle,
    mc: MollyColors,
}

/// What notes are measured in. Only colours follow the theme, and they take no room.
static TYPE: LazyLock<Type> = LazyLock::new(|| {
    let ty = theme::kit(false, true).ty;
    Type { words: ty.ui, code: ty.mono, mc: theme::colors(false) }
});

/// What a stretch of a note's source is drawn as.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ink {
    Strong,
    Title(u8),
    Slant,
    Chip,
    Code,
    Link,
    Quiet,
}

#[derive(Clone, Debug, PartialEq)]
enum Mark {
    Dot,
    Number(String),
    Tick { done: bool, at: usize },
    Quote,
}

#[derive(Clone, Debug, PartialEq)]
enum Shape {
    /// Lines as they were typed, headings among them.
    Words,
    /// A line beside its mark, which has a column of its own.
    Beside(Mark),
    Code {
        lang: Option<String>,
    },
    Rule,
}

#[derive(Clone, Debug, PartialEq)]
struct Block {
    shape: Shape,
    lead: Range<usize>,
    at: Range<usize>,
}

/// A mark, and the stretch around it that shows it again while the caret is there, if any does.
#[derive(Clone, Debug, PartialEq)]
struct Hidden {
    at: Range<usize>,
    near: Option<Range<usize>>,
}

/// Where everything is in a note's source.
#[derive(Debug, Default)]
struct Source {
    src: String,
    blocks: Vec<Block>,
    inks: Vec<(Range<usize>, Ink)>,
    hidden: Vec<Hidden>,
    strikes: Vec<Range<usize>>,
    links: Vec<(Range<usize>, String)>,
}

/// Words as they're drawn: the source without its marks, and what goes where in it.
#[derive(Debug, Default, PartialEq)]
struct Said {
    text: String,
    inks: Vec<(Range<usize>, Ink)>,
    strikes: Vec<Range<usize>>,
    links: Vec<(Range<usize>, String)>,
}

#[derive(Debug)]
struct Part {
    shape: Shape,
    indent: f32,
    lead: f32,
    said: Said,
}

/// A note, ready to be measured and drawn.
#[derive(Debug, Default)]
pub(super) struct Note {
    parts: Vec<Part>,
}

// ── Reading ──

/// The mark of a fence, how many there are, and what follows them.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = line.trim_start_matches(mark);
    let count = line.len() - rest.len();
    (count >= 3 && !(mark == '`' && rest.contains('`'))).then_some((mark, count, rest.trim()))
}

fn is_rule(line: &str) -> bool {
    let mut marks = line.chars().filter(|c| !c.is_whitespace());
    let Some(first) = marks.next().filter(|c| matches!(c, '-' | '*' | '_')) else { return false };
    marks.clone().count() >= 2 && marks.all(|c| c == first)
}

/// How large a heading is, from 1, the largest.
fn size(line: &str) -> u8 {
    line.bytes().take_while(|b| *b == b'#').count() as u8
}

/// Where a heading's words start, or would.
fn heading_to(line: &str) -> Option<usize> {
    let rest = line.trim_start_matches('#');
    ((1..=6).contains(&size(line)) && rest.starts_with([' ', '\t']))
        .then(|| line.len() - rest.trim_start_matches([' ', '\t']).len())
}

/// Where a heading's words are in its line.
fn heading(line: &str) -> Option<Range<usize>> {
    let start = heading_to(line)?;
    let said = line[start..].trim_end();
    // Marks can close it too: `# Plan #`.
    let open = said.trim_end_matches('#');
    let said = if open.len() < said.len() && open.ends_with(' ') { open.trim_end() } else { said };
    (!said.is_empty()).then(|| start..start + said.len())
}

/// The mark a line starts with, and how much of the line it takes with the space after it.
fn marked(line: &str) -> Option<(Mark, usize)> {
    let blank = |s: &str| s.len() - s.trim_start_matches([' ', '\t']).len();
    if line.starts_with('>') {
        return Some((Mark::Quote, line.len() - line.trim_start_matches(['>', ' ', '\t']).len()));
    }
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (mark, taken) = if line.starts_with(['-', '*', '+']) {
        (Some(Mark::Dot), 1)
    } else if (1..=9).contains(&digits) && line[digits..].starts_with(['.', ')']) {
        (Some(Mark::Number(line[..=digits].to_owned())), digits + 1)
    } else {
        (None, 0)
    };
    let gap = blank(&line[taken..]);
    if mark.is_some() && gap == 0 {
        return None;
    }
    let taken = taken + gap;
    let tick = [("[ ]", false), ("[x]", true), ("[X]", true)]
        .into_iter()
        .find(|(written, _)| line[taken..].starts_with(written));
    if let Some((written, done)) = tick {
        let after = taken + written.len();
        if line.len() == after || blank(&line[after..]) > 0 {
            return Some((Mark::Tick { done, at: taken + 1 }, after + blank(&line[after..])));
        }
    }
    mark.map(|mark| (mark, taken))
}

/// The web addresses in `said` that were written out.
fn addresses(said: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = said[from..].find("http").map(|i| from + i) {
        let word = &said[at..];
        let len =
            word.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '|')).unwrap_or(word.len());
        let mut word = &word[..len];
        // What closes the sentence isn't the address's, nor a bracket it didn't open.
        while let Some(last) = word.chars().next_back() {
            let unopened = last == ')' && word.matches(')').count() > word.matches('(').count();
            if !unopened && !matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_' | '~' | ']') {
                break;
            }
            word = &word[..word.len() - last.len_utf8()];
        }
        let host = word.strip_prefix("https://").or(word.strip_prefix("http://"));
        let starts = !said[..at].ends_with(|c: char| c.is_alphanumeric());
        if starts && host.is_some_and(|h| h.starts_with(|c: char| c.is_alphanumeric() || c == '[')) {
            found.push(at..at + word.len());
        }
        from = at + word.len().max(4);
    }
    found
}

impl Source {
    fn read(src: &str) -> Source {
        let mut out = Source { src: src.to_owned(), ..Source::default() };
        // An open fence: its mark, how many, and where its code starts.
        let mut open: Option<(char, usize, usize)> = None;
        let mut at = 0;
        for line in src.split('\n') {
            let whole = at..at + line.len();
            at = whole.end + 1;
            let body = line.trim_start();
            let from = whole.end - body.len();
            if let Some((mark, count, start)) = open {
                if fence(body).is_some_and(|(m, n, rest)| m == mark && n >= count && rest.is_empty()) {
                    out.close(start..(whole.start - 1).max(start));
                    out.inks.push((whole, Ink::Quiet));
                    open = None;
                }
                continue;
            }
            if let Some((mark, count, lang)) = fence(body) {
                open = Some((mark, count, at));
                let lang = lang.split([' ', ',', '{']).next().filter(|l| !l.is_empty()).map(str::to_owned);
                out.inks.push((whole.clone(), Ink::Quiet));
                out.blocks.push(Block { shape: Shape::Code { lang }, lead: whole, at: at..at });
            } else if is_rule(body) {
                out.inks.push((whole.clone(), Ink::Quiet));
                out.blocks.push(Block { shape: Shape::Rule, lead: whole.clone(), at: whole });
            } else if let Some((mark, taken)) = marked(body) {
                let said = from + taken..whole.end;
                out.inks.push((whole.start..said.start, Ink::Quiet));
                if matches!(mark, Mark::Quote | Mark::Tick { done: true, .. }) {
                    out.inks.push((said.clone(), Ink::Quiet));
                }
                out.inline(said.clone());
                let mark = if let Mark::Tick { done, at } = mark { Mark::Tick { done, at: from + at } } else { mark };
                out.blocks.push(Block { shape: Shape::Beside(mark), lead: whole.start..said.start, at: said });
            } else {
                let said = heading(body).map(|r| from + r.start..from + r.end);
                if let Some(said) = &said {
                    out.inks.push((said.clone(), Ink::Title(size(body))));
                    let ends = [(whole.start..said.start, None), (said.end..whole.end, Some(whole.clone()))];
                    out.hidden.extend(
                        ends.into_iter().filter(|(at, _)| !at.is_empty()).map(|(at, near)| Hidden { at, near }),
                    );
                } else if heading_to(body) == Some(body.len()) {
                    out.hidden.push(Hidden { at: whole.clone(), near: None });
                }
                out.inline(said.unwrap_or(whole.clone()));
                match out.blocks.last_mut() {
                    Some(Block { shape: Shape::Words, at, .. }) => at.end = whole.end,
                    _ => out.blocks.push(Block { shape: Shape::Words, lead: whole.start..whole.start, at: whole }),
                }
            }
        }
        if let Some((_, _, start)) = open {
            out.close(start.min(src.len())..src.len());
        }
        out.hidden.sort_by_key(|h| h.at.start);
        out
    }

    /// The code of the fence opened last is `at`.
    fn close(&mut self, at: Range<usize>) {
        self.inks.push((at.clone(), Ink::Code));
        if let Some(block) = self.blocks.last_mut() {
            block.at = at;
        }
    }

    /// Reads what's inside one line's words.
    fn inline(&mut self, at: Range<usize>) {
        let said = self.src[at.clone()].trim_end().to_owned();
        let mut plain: Vec<Range<usize>> = Vec::new();
        if said.contains(['*', '_', '`', '[', '<', '~', '\\']) {
            // A dot in front, so a line's words aren't taken for a block of their own.
            let dotted = format!(".{said}");
            let here = |r: &Range<usize>| at.start + r.start.max(1) - 1..at.start + r.end.max(1) - 1;
            // How deep in marks, where the outermost start, and the link being read.
            let (mut depth, mut outer) = (0, 0..0);
            let mut link: Option<(String, usize, TagEnd)> = None;
            let mut leaves: Vec<(Range<usize>, Range<usize>)> = Vec::new();
            for (event, range) in Parser::new_ext(&dotted, Options::ENABLE_STRIKETHROUGH).into_offset_iter() {
                let whole = here(&range);
                let around = if depth == 0 { whole.clone() } else { outer.clone() };
                match event {
                    Event::Start(tag) => {
                        match tag {
                            Tag::Paragraph => continue,
                            Tag::Strong => self.inks.push((whole.clone(), Ink::Strong)),
                            Tag::Emphasis => self.inks.push((whole.clone(), Ink::Slant)),
                            Tag::Strikethrough => self.strikes.push(whole.clone()),
                            Tag::Link { link_type, dest_url, .. } => {
                                let mail = if link_type == LinkType::Email { "mailto:" } else { "" };
                                link = Some((format!("{mail}{dest_url}"), leaves.len(), TagEnd::Link));
                            }
                            Tag::Image { dest_url, .. } if link.is_none() => {
                                link = Some((dest_url.to_string(), leaves.len(), TagEnd::Image))
                            }
                            _ => {}
                        }
                        if depth == 0 {
                            outer = whole;
                        }
                        depth += 1;
                    }
                    Event::End(TagEnd::Paragraph) => {}
                    Event::End(tag) => {
                        depth -= 1;
                        let Some((url, first, _)) = link.take_if(|(.., end)| *end == tag) else { continue };
                        // Nothing to press reads as it was typed.
                        if leaves.len() == first {
                            leaves.push((whole.clone(), whole.clone()));
                        }
                        let words = leaves[first].0.start..leaves[leaves.len() - 1].0.end;
                        plain.push(whole);
                        if !url.is_empty() {
                            self.inks.push((words.clone(), Ink::Link));
                            self.links.push((words, url));
                        }
                    }
                    Event::Code(_) => {
                        let written = &self.src[whole.clone()];
                        let ticks = written.len() - written.trim_start_matches('`').len();
                        let body = &written[ticks..written.len() - ticks];
                        let trim = usize::from(body.starts_with(' ') && body.ends_with(' ') && !body.trim().is_empty());
                        let words = whole.start + ticks + trim..whole.end - ticks - trim;
                        self.inks.push((words.clone(), Ink::Chip));
                        plain.push(whole);
                        leaves.push((words, around));
                    }
                    _ => leaves.push((whole, around)),
                }
            }
            // What no words came from is a mark.
            let mut end = at.start;
            for (words, near) in leaves.iter().cloned().chain([(at.start + said.len()..at.start + said.len(), 0..0)]) {
                let gap = end..words.start.max(end);
                if !self.src[gap.clone()].trim().is_empty() {
                    // A mark belongs to the words before it or after it, whichever it's around.
                    let holds = |r: &Range<usize>| r.start <= gap.start && gap.end <= r.end;
                    let near =
                        [near, leaves.iter().rev().find(|(w, _)| w.end <= gap.start).map_or(0..0, |(_, n)| n.clone())]
                            .into_iter()
                            .find(|n| holds(n))
                            .unwrap_or(gap.start..(gap.end + 1).min(self.src.len()));
                    self.hidden.push(Hidden { at: gap, near: Some(near) });
                }
                end = words.end.max(end);
            }
        }
        for r in addresses(&said) {
            let r = at.start + r.start..at.start + r.end;
            let apart = |o: &Range<usize>| o.end <= r.start || r.end <= o.start;
            if plain.iter().all(apart)
                && self.hidden.iter().rev().take_while(|h| h.at.end > at.start).all(|h| apart(&h.at))
            {
                self.inks.push((r.clone(), Ink::Link));
                self.links.push((r.clone(), self.src[r].to_owned()));
            }
        }
    }

    /// All the lines of the `n`th block, its fences among them.
    fn whole(&self, n: usize) -> Range<usize> {
        self.blocks[n].lead.start..self.blocks.get(n + 1).map_or(self.src.len(), |next| next.lead.start - 1)
    }

    /// Which block `at` is in.
    fn nth(&self, at: usize) -> usize {
        self.blocks.partition_point(|b| b.lead.start <= at).max(1) - 1
    }

    /// The line that closes the `n`th block, when it's code and has one.
    fn closing(&self, n: usize) -> Option<Range<usize>> {
        let whole = self.whole(n);
        (matches!(self.blocks[n].shape, Shape::Code { .. }) && whole.end > self.blocks[n].at.end)
            .then(|| keys::line_at(&self.src, whole.end))
    }

    /// The stretches of `at` that are kept without the marks `gone` says to leave out, and where
    /// each lands.
    fn kept(&self, at: Range<usize>, gone: impl Fn(&Hidden) -> bool) -> Vec<(Range<usize>, usize)> {
        let (mut kept, mut from, mut len) = (Vec::new(), at.start, 0);
        let first = self.hidden.partition_point(|h| h.at.end <= at.start);
        for h in self.hidden[first..].iter().take_while(|h| h.at.start < at.end).filter(|h| gone(h)) {
            if h.at.start > from {
                kept.push((from..h.at.start, len));
                len += h.at.start - from;
            }
            from = from.max(h.at.end);
        }
        if from < at.end {
            kept.push((from..at.end, len));
        }
        kept
    }

    /// The words of `at`, without the marks `gone` says to leave out.
    fn said(&self, at: Range<usize>, gone: impl Fn(&Hidden) -> bool) -> Said {
        let kept = self.kept(at.clone(), gone);
        let text = kept.iter().map(|(r, _)| &self.src[r.clone()]).collect::<String>();
        let to = |pos: usize| match kept.partition_point(|(r, _)| r.start <= pos) {
            0 => 0,
            n => kept[n - 1].1 + pos.min(kept[n - 1].0.end) - kept[n - 1].0.start,
        };
        let moved =
            |r: &Range<usize>| Some(to(r.start.max(at.start))..to(r.end.min(at.end))).filter(|r| r.start < r.end);
        let inside = |r: &Range<usize>| r.start < at.end && at.start < r.end;
        Said {
            inks: self.inks.iter().filter(|(r, _)| inside(r)).filter_map(|(r, ink)| Some((moved(r)?, *ink))).collect(),
            strikes: self.strikes.iter().filter(|r| inside(r)).filter_map(&moved).collect(),
            links: self
                .links
                .iter()
                .filter(|(r, _)| inside(r))
                .filter_map(|(r, url)| Some((moved(r)?, url.clone())))
                .collect(),
            text,
        }
    }
}

impl Said {
    fn spans(&self, mc: &MollyColors) -> Vec<Span> {
        self.inks
            .iter()
            .map(|(r, ink)| {
                let span = Span::new(r.start, r.end);
                match ink {
                    Ink::Strong => span.bold(),
                    Ink::Title(size) => {
                        let font = title(*size);
                        span.weight(font.weight).size(font.size)
                    }
                    Ink::Slant => span.italic(),
                    Ink::Chip => span.mono().size(12.0).bg(mc.code_chip, 2.0),
                    Ink::Code => span.mono(),
                    Ink::Link => span.color(mc.link).underline(mc.link),
                    Ink::Quiet => span.color(mc.text_muted),
                }
            })
            .collect()
    }

    /// How tall the words are, `w` points across.
    fn tall(&self, w: f32) -> f32 {
        let wrap = RichLayoutOptions::new().wrap_anywhere().line_height_mode(LINES);
        rune::text::measure_with(&self.text, &self.spans(&TYPE.mc), TYPE.words, Some(w), wrap).1.max(LINE)
    }
}

/// What a heading is set in, `size` from 1, the largest.
fn title(size: u8) -> TextStyle {
    TextStyle {
        size: match size {
            1 => 17.0,
            2 => 15.0,
            _ => TYPE.words.size,
        },
        weight: 600.0,
        ..TYPE.words
    }
}

fn code_height(code: &str, w: f32) -> f32 {
    rune::text::measure_with(
        code,
        &[],
        TYPE.code,
        Some(w),
        RichLayoutOptions::new().wrap_anywhere().line_height_mode(LINES),
    )
    .1
    .max(LINE)
}

/// A mark's column `lead` wide, and its words', `w` points in all.
fn columns(lead: f32, w: f32) -> [f32; 2] {
    let lead = lead.min((w / 2.0).floor());
    [lead, w - lead]
}

impl Block {
    /// How far in its mark is, and how wide the mark's column is with that.
    fn lead(&self, src: &str) -> [f32; 2] {
        let Shape::Beside(mark) = &self.shape else { return [0.0; 2] };
        let indent = keys::deep(&src[self.lead.clone()]) as f32 / keys::STEP as f32 * MARK_W;
        [
            indent,
            indent
                + match mark {
                    Mark::Dot | Mark::Tick { .. } => MARK_W,
                    // A long one has the room it takes, whichever its digits are.
                    Mark::Number(no) => (wide(&no.replace(|c: char| c.is_ascii_digit(), "0")) + 2.0).max(MARK_W),
                    Mark::Quote => BAR_W,
                },
        ]
    }
}

fn wide(said: &str) -> f32 {
    rune::text::advance(said, TYPE.words).ceil()
}

impl Part {
    fn tall(&self, w: f32) -> f32 {
        match self.shape {
            Shape::Words | Shape::Beside(_) => self.said.tall(columns(self.lead, w)[1]),
            // The lines its fences were on are the room around it.
            Shape::Code { .. } => code_height(&self.said.text, w) + 2.0 * LINE,
            Shape::Rule => LINE,
        }
    }
}

impl Note {
    fn new(src: &str) -> Note {
        if src.trim().is_empty() {
            return Note { parts: Vec::new() };
        }
        let source = Source::read(src);
        let parts = source
            .blocks
            .iter()
            .map(|b| {
                let [indent, lead] = b.lead(src);
                Part { shape: b.shape.clone(), indent, lead, said: source.said(b.at.clone(), |_| true) }
            })
            .collect();
        Note { parts }
    }

    /// The first line with something on it.
    pub(super) fn first_line(&self) -> Option<&str> {
        self.parts
            .iter()
            .flat_map(|p| p.said.text.lines())
            .map(str::trim)
            .find(|l| !l.is_empty() && l.chars().any(char::is_alphanumeric))
            .or_else(|| self.parts.iter().flat_map(|p| p.said.text.lines()).map(str::trim).find(|l| !l.is_empty()))
    }
}

thread_local! {
    static READ: RefCell<HashMap<u64, Rc<Note>>> = RefCell::default();
    static TALL: RefCell<HashMap<(u64, u32), f32>> = RefCell::default();
}

fn hash(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    (text, rune::text::font_epoch()).hash(&mut h);
    h.finish()
}

fn kept<K: Hash + Eq, V: Clone>(
    map: &'static std::thread::LocalKey<RefCell<HashMap<K, V>>>,
    key: K,
    make: impl FnOnce() -> V,
) -> V {
    if let Some(v) = map.with_borrow(|m| m.get(&key).cloned()) {
        return v;
    }
    let v = make();
    map.with_borrow_mut(|m| {
        if m.len() >= KEPT {
            m.clear();
        }
        m.insert(key, v.clone());
    });
    v
}

/// `text` with every kind of line end as one.
pub(super) fn lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// What the note `text` says. Blank lines at its end aren't part of it.
pub(super) fn read(text: &str) -> Rc<Note> {
    kept(&READ, hash(text), || Rc::new(Note::new(lines(text).trim_end())))
}

/// Which part of `text` is `y` points down, `w` points across.
pub(super) fn part_at(text: &str, w: f32, y: f32) -> usize {
    let mut end = 0.0;
    let note = read(text);
    note.parts
        .iter()
        .position(|p| {
            end += p.tall(w);
            y < end
        })
        .unwrap_or(note.parts.len().max(1) - 1)
}

/// The words of the `n`th part of a card, as they're drawn.
pub(super) fn words_key(id: CardId, n: usize) -> String {
    format!("board-words-{id}-{n}")
}

/// Where in `text` the `at`th letter drawn of its `n`th part was written.
pub(super) fn written_at(text: &str, n: usize, at: usize) -> Option<usize> {
    let source = Source::read(lines(text).trim_end());
    let block = source.blocks.get(n)?;
    let kept = source.kept(block.at.clone(), |_| true);
    let (r, from) = kept.iter().find(|(r, from)| at <= from + r.len()).or(kept.last())?;
    Some(r.start + at.saturating_sub(*from).min(r.len()))
}

/// How tall the words of `text` are, `w` points across; nothing when there are none.
pub(super) fn height(text: &str, w: f32) -> f32 {
    if text.trim().is_empty() {
        return 0.0;
    }
    kept(&TALL, (hash(text), w.to_bits()), || read(text).parts.iter().map(|p| p.tall(w)).sum())
}

// ── Drawing ──

/// The words of a note, `w` points across, without the room around them.
pub(super) fn build(key: BoardKey, id: CardId, text: &str, w: f32, k: &Kit, mc: &MollyColors) -> El {
    drawn(key, id, text, w, Ticks::Card, k, mc)
}

/// The words of a message, which are nobody's to tick.
pub(super) fn shown(key: BoardKey, id: CardId, text: &str, w: f32, k: &Kit, mc: &MollyColors) -> El {
    drawn(key, id, text, w, Ticks::Nobody, k, mc)
}

fn drawn(key: BoardKey, id: CardId, text: &str, w: f32, ticks: Ticks, k: &Kit, mc: &MollyColors) -> El {
    let note = read(text);
    let mut at = 0.0;
    // Nothing past the tallest a card can be is seen.
    let parts = note.parts.iter().enumerate().take_while(|(_, p)| {
        let start = at;
        at += p.tall(w);
        start < MAX_H
    });
    let pen = Pen::new(key, id, ticks, k, mc);
    col().w(w).children(parts.map(|(n, p)| p.build(n, w, &pen)))
}

/// What pressing a box to tick changes: nothing, the card, or the words being written.
#[derive(Clone, Copy, PartialEq)]
enum Ticks {
    Nobody,
    Card,
    Field,
}

/// The note being drawn, and what it's drawn with. `place` is where its hidden addresses are.
struct Pen<'a> {
    key: BoardKey,
    id: CardId,
    place: String,
    ticks: Ticks,
    k: &'a Kit,
    mc: &'a MollyColors,
}

impl<'a> Pen<'a> {
    fn new(key: BoardKey, id: CardId, ticks: Ticks, k: &'a Kit, mc: &'a MollyColors) -> Pen<'a> {
        Pen {
            key,
            id,
            place: format!("board-{}-{id}", key.map_or("new".to_owned(), |chat| chat.to_string())),
            ticks,
            k,
            mc,
        }
    }
}

impl Pen<'_> {
    /// The words of the `n`th part, known by it on a card, where a press can start writing in them.
    fn named(&self, words: El, n: usize) -> El {
        if self.ticks == Ticks::Card { words.key(words_key(self.id, n)) } else { words }
    }
}

/// A rule, on the line it was typed on.
fn rule(w: f32, mc: &MollyColors) -> El {
    row().w(w).h(LINE).center_y().child(el().w(w).h(1.0).fill(mc.card_edge))
}

/// Beside words `[lead, tall]` points in and high, the mark of the `n`th part, `indent` in.
fn beside(n: usize, mark: &Mark, indent: f32, [lead, tall]: [f32; 2], said: &str, pen: &Pen) -> El {
    let mc = pen.mc;
    let (high, mark) = match mark {
        // In the middle of where a box is.
        Mark::Dot => (
            LINE,
            row().size(TICK, LINE).center().child(el().size(4.0, 4.0).radius(theme::RADIUS_FULL).fill(mc.text_muted)),
        ),
        Mark::Number(no) => (LINE, rune::text(no.clone()).font(TYPE.words).color(mc.text_muted)),
        Mark::Tick { done, at } => (LINE, tick(n, *done, *at, said, pen)),
        // One line after another, it's one bar.
        Mark::Quote => (tall, el().size(BAR, tall).fill(mc.card_edge)),
    };
    row().size(lead, high).shrink_by(0.0).pl(indent.min(lead)).child(mark)
}

/// The side the words of `said` start on, and their mark is.
fn side(said: &str) -> Direction {
    if right_to_left(said) { Direction::Rtl } else { Direction::Ltr }
}

impl Part {
    /// The `n`th part of a note, `w` points across.
    fn build(&self, n: usize, w: f32, pen: &Pen) -> El {
        let Pen { k, mc, .. } = *pen;
        let [lead, rest] = columns(self.lead, w);
        match &self.shape {
            Shape::Words => self.said.build(n, w, pen).dir(Direction::Auto),
            Shape::Rule => rule(w, mc),
            Shape::Code { lang } => {
                let code = &self.said.text;
                let marks = rune_kit::syntax::highlight(lang.as_deref(), code);
                let words = rune::rich(code.clone(), theme::code_colors(k).spans(&marks, 0))
                    .font(TYPE.code)
                    .color(mc.text)
                    .line_height_mode(LINES)
                    .wrap_anywhere()
                    .w(w);
                let words = pen.named(words, n);
                col()
                    .w(w + 2.0 * CODE_HANG)
                    .ml(-CODE_HANG)
                    .my(LINE - CODE_PAD)
                    .px(CODE_HANG)
                    .py(CODE_PAD)
                    .radius(theme::RADIUS_ROW)
                    .fill(mc.code_well)
                    .dir(Direction::Ltr)
                    .child(streamer::prose(words, &pen.place, code))
            }
            Shape::Beside(mark) => row()
                .w(w)
                .items_start()
                .dir(side(&self.said.text))
                .child(beside(n, mark, self.indent, [lead, self.tall(w)], &self.said.text, pen))
                .child(self.said.build(n, rest, pen)),
        }
    }
}

/// Whether the first letter of `said` is Hebrew's, Arabic's or another's read from the right.
fn right_to_left(said: &str) -> bool {
    said.chars().find(|c| c.is_alphabetic())
        .is_some_and(|c| matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}' | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1eeff}'))
}

impl Said {
    fn build(&self, n: usize, w: f32, pen: &Pen) -> El {
        let (key, mc) = (pen.key, pen.mc);
        let words = rune::rich(self.text.clone(), self.spans(mc))
            .font(TYPE.words)
            .color(mc.text)
            .line_height_mode(LINES)
            .wrap_anywhere()
            .w(w)
            .strikes(self.strikes.iter().map(|r| (r.start, r.end, None)));
        let words = pen.named(words, n);
        let words = streamer::prose(words, &pen.place, &self.text);
        // A hidden address is pressed to show it, whatever it links to.
        let covered = if streamer::hides(&self.text) { streamer::find(&self.text) } else { Vec::new() };
        let ours: Vec<&(Range<usize>, String)> =
            self.links.iter().filter(|(r, _)| covered.iter().all(|c| c.end <= r.start || r.end <= c.start)).collect();
        if ours.is_empty() {
            return words;
        }
        let urls: Vec<String> = ours.iter().map(|(_, url)| url.clone()).collect();
        ours.into_iter()
            .fold(words, |words, (r, url)| {
                words.link(
                    Link::new(r.clone(), url.clone())
                        .hover(LinkPaint::new().color(mc.text).underline(mc.text))
                        .help(streamer::plain(url)),
                )
            })
            .on_link(move |s: &mut Molly, id, tx| match key {
                _ if !urls.iter().any(|url| url == id) => s.streamer.flip(id),
                Some(chat) => s.open_reply_link(chat, id, tx),
                None => s.open_link(id, tx),
            })
    }
}

fn tick(n: usize, done: bool, at: usize, said: &str, pen: &Pen) -> El {
    let Pen { key, id, ticks, mc, .. } = *pen;
    let reach = (24.0 - TICK) / 2.0;
    let tick = row()
        .key(format!("board-tick-{id}-{n}"))
        .role("checkbox")
        .checked(done)
        .label(streamer::plain(said))
        .size(24.0, 24.0)
        .ml(-reach)
        .my((LINE - 24.0) / 2.0)
        .shrink_by(0.0)
        .center()
        .radius(theme::RADIUS_ROW);
    let live = |tick: El| tick.focusable(true).hover(mc.hover).press(mc.press);
    let tick = match ticks {
        Ticks::Nobody => tick,
        Ticks::Card => live(tick).on_press(move |s: &mut Molly| set_tick(s, key, id, at, !done)),
        // Writing goes on where it was.
        Ticks::Field => live(tick).preserve_focus_on_press(true).on_press(move |s: &mut Molly| {
            if let Some(edit) = super::written_in(s, key, id) {
                keys::tick(edit, at, !done)
            }
        }),
    };
    tick.child(
        row()
            .size(TICK, TICK)
            .center()
            .radius(theme::RADIUS_MARK)
            .fill(if done { mc.primary_key } else { mc.transparent })
            .border(1.0, if done { mc.primary_key } else { mc.text_quiet })
            .children(done.then(|| icon(&icons::CHECK, 10.0).color(mc.primary_key_fg))),
    )
}

/// Ticks the box whose mark is at `at`, or clears it.
fn set_tick(s: &mut Molly, key: BoardKey, id: CardId, at: usize, done: bool) {
    s.edit_board(key, Author::You, "Edit note", |b| {
        let Some(Kind::Note { text, .. }) = b.get_mut(id).map(|c| &mut c.kind) else { return };
        if let Some(said) = ticked(&lines(text), at, done) {
            *text = said;
        }
    });
}

/// `said` with the box whose mark is at `at` ticked, or cleared.
fn ticked(said: &str, at: usize, done: bool) -> Option<String> {
    let mark = said.get(at..=at).filter(|c| matches!(*c, " " | "x" | "X"))?;
    Some(format!("{}{}{}", &said[..at], if done { "x" } else { " " }, &said[at + mark.len()..]))
}

// ── Writing ──

/// A note as it's laid out while it's written. What a line starts with is drawn, as it is when
/// it's read, and the caret goes from the words before it straight to the words after. Marks among
/// the words are in sight only while the caret is at them.
struct Page {
    /// What's typed, with what an input method is putting together.
    source: Source,
    /// What's picked in that.
    picked: Range<usize>,
    lines: Vec<LineLayout>,
    /// Where each block starts and how tall it is.
    places: Vec<[f32; 2]>,
}

impl Page {
    fn new(edit: &TextEdit, w: f32) -> Page {
        let (from, to) = edit.range();
        let (src, picked) = match edit.preedit() {
            Some((typing, _)) => {
                (format!("{}{typing}{}", &edit.text[..from], &edit.text[to..]), from..from + typing.len())
            }
            None => (edit.text.clone(), from..to),
        };
        let mut page = Page { source: Source::read(&src), picked, lines: Vec::new(), places: Vec::new() };
        let blocks = &page.source.blocks;
        let mut y = 0.0;
        for (n, b) in blocks.iter().enumerate() {
            let whole = page.source.whole(n);
            let [lead, rest] = columns(b.lead(&src)[1], w);
            let words = if matches!(b.shape, Shape::Beside(_)) { b.at.clone() } else { whole.clone() };
            let tall = if page.ruled(b) { LINE } else { page.source.said(words, |h| page.hides(h)).tall(rest) };
            page.places.push([y, tall]);
            y += tall;
            page.lines.push(LineLayout { first_line_x: lead, wrap_x: lead, nowrap: false });
            page.lines.extend(src[whole].matches('\n').map(|_| LineLayout::default()));
        }
        page
    }

    fn away(&self, near: &Range<usize>) -> bool {
        self.picked.end < near.start || near.end < self.picked.start
    }

    /// Whether `mark` is out of sight.
    fn hides(&self, mark: &Hidden) -> bool {
        mark.near.as_ref().is_none_or(|near| self.away(near))
    }

    /// Whether `block` is a line drawn across the note, its marks out of sight.
    fn ruled(&self, block: &Block) -> bool {
        block.shape == Shape::Rule && self.away(&block.lead)
    }

    /// Whether the `n`th block of `source` is code with its fences out of sight.
    fn fenced(&self, source: &Source, n: usize) -> bool {
        matches!(source.blocks[n].shape, Shape::Code { .. }) && self.away(&source.whole(n))
    }

    fn tall(&self) -> f32 {
        self.places.last().map_or(LINE, |[y, tall]| y + tall)
    }

    /// What isn't shown of `source`, which is this one's or is as it was before what's being typed.
    fn hidden<'a>(&'a self, source: &'a Source) -> impl Iterator<Item = Range<usize>> + 'a {
        let leads = source
            .blocks
            .iter()
            .filter(|b| matches!(b.shape, Shape::Beside(_)) || self.ruled(b))
            .map(|b| b.lead.clone());
        let fences = (0..source.blocks.len())
            .filter(|&n| self.fenced(source, n))
            .flat_map(|n| [Some(source.blocks[n].lead.clone()), source.closing(n)])
            .flatten();
        leads.chain(fences).chain(source.hidden.iter().filter(|h| self.hides(h)).map(|h| h.at.clone()))
    }

    /// What its code lies on. While its fences are in sight they're on it too.
    fn wells<'a>(&'a self, w: f32, mc: &'a MollyColors) -> impl Iterator<Item = El> + 'a {
        let code = self
            .source
            .blocks
            .iter()
            .zip(&self.places)
            .enumerate()
            .filter(|(_, (b, _))| matches!(b.shape, Shape::Code { .. }));
        code.map(move |(n, (_, &[y, tall]))| {
            let room = if self.fenced(&self.source, n) { LINE - CODE_PAD } else { 0.0 };
            let under = if self.source.closing(n).is_some() { room } else { 0.0 };
            el().key(format!("board-well-{n}"))
                .absolute(-CODE_HANG, y + room)
                .size(w + 2.0 * CODE_HANG, tall - room - under)
                .radius(theme::RADIUS_ROW)
                .fill(mc.code_well)
                .inert()
        })
    }

    /// The marks at the start of its lines, each in its place.
    fn marks<'a>(&'a self, w: f32, pen: &'a Pen) -> impl Iterator<Item = El> + 'a {
        let key = |n: usize| format!("board-mark-{n}");
        // A field reads one way, whichever way each of its lines would.
        let dir = side(&self.source.src);
        self.source.blocks.iter().zip(&self.places).enumerate().filter_map(move |(n, (b, &[y, tall]))| {
            let Shape::Beside(mark) = &b.shape else {
                return self.ruled(b).then(|| rule(w, pen.mc).key(key(n)).absolute(0.0, y).inert());
            };
            let [indent, lead] = b.lead(&self.source.src);
            let ([lead, _], said) = (columns(lead, w), self.source.said(b.at.clone(), |_| true).text);
            let x = if dir == Direction::Rtl { w - lead } else { 0.0 };
            Some(row().key(key(n)).absolute(x, y).size(lead, tall).items_start().dir(dir).child(beside(
                n,
                mark,
                indent,
                [lead, tall],
                &said,
                pen,
            )))
        })
    }
}

impl Page {
    /// Where the caret would be at `at`, `w` points across.
    fn spot(&self, at: usize, w: f32) -> [f32; 2] {
        let src = &self.source.src;
        let n = self.source.nth(at);
        let (b, [y, _]) = (&self.source.blocks[n], self.places[n]);
        let [lead, rest] = columns(b.lead(src)[1], w);
        let of = |r: Range<usize>| self.source.said(r, |h| self.hides(h));
        let line = keys::line_at(src, at).start;
        let (from, above) = match b.shape {
            Shape::Beside(_) => (b.at.start, 0.0),
            _ if line > b.lead.start => (line, of(b.lead.start..line - 1).tall(rest)),
            _ => (line, 0.0),
        };
        let said = of(from..at.max(from));
        let wrap = RichLayoutOptions::new().wrap_anywhere().line_height_mode(LINES);
        let across = rune::text::measure_lines_with(&said.text, TYPE.words, Some(rest), wrap)
            .last()
            .map_or(0.0, |(line, _)| rune::text::advance(&said.text[line.clone()], TYPE.words));
        [lead + across, y + above + said.tall(rest) - LINE]
    }

    /// Around the words `at`, `w` points across.
    fn place(&self, at: Range<usize>, w: f32) -> [f32; 4] {
        let ([from, y], [to, end]) = (self.spot(at.start, w), self.spot(at.end, w));
        let (from, to) = if y == end { (from.min(w), to.clamp(from.min(w), w)) } else { (0.0, w) };
        let left = if side(&self.source.src) == Direction::Rtl { w - to } else { from };
        [left, y, to - from, end + LINE - y]
    }

    /// What's said where nothing is written yet: in the note, or in the heading the caret is in.
    fn asks(&self, w: f32, mc: &MollyColors) -> Option<El> {
        let src = &self.source.src;
        let line = keys::line_at(src, self.picked.end);
        let (said, font) = if src.is_empty() {
            ("Write, or type / for more", TYPE.words)
        } else {
            let said = src[line.clone()].trim_start();
            if heading_to(said) != Some(said.len()) || keys::code_at(&self.source, line.start).is_some() {
                return None;
            }
            ("Heading", title(size(said)))
        };
        let [_, y] = self.spot(line.start, w);
        Some(
            rune::text(said)
                .font(font)
                .color(mc.text_quiet)
                .truncate_fade()
                .w(w)
                .absolute(0.0, y)
                .inert()
                .a11y_hidden(),
        )
    }
}

/// How tall the words are while they're written.
pub(super) fn written(edit: &TextEdit, w: f32) -> f32 {
    Page::new(edit, w).tall()
}

/// The words of card `id` as they're written, over the very place they're read, with the room
/// around them, at most `most` points tall.
pub(super) fn field(
    s: &Molly,
    key: BoardKey,
    id: CardId,
    edit: &TextEdit,
    w: f32,
    most: f32,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    let across = w - 2.0 * PAD;
    let page = Page::new(edit, across);
    let before = edit.preedit().is_some().then(|| Source::read(&edit.text));
    let source = before.as_ref().unwrap_or(&page.source);
    let mut spans = Said { inks: source.inks.clone(), ..Said::default() }.spans(mc);
    for b in &source.blocks {
        let Shape::Code { lang } = &b.shape else { continue };
        spans.extend(
            theme::code_colors(k)
                .spans(&rune_kit::syntax::highlight(lang.as_deref(), &source.src[b.at.clone()]), b.at.start),
        );
    }
    // A mark in sight is quieter than the words it's for.
    spans.extend(
        source.hidden.iter().filter(|h| !page.hides(h)).map(|h| Span::new(h.at.start, h.at.end).color(mc.text_muted)),
    );
    let words = rune::text_input(edit, TYPE.words)
        .key(EDITOR)
        .label("Note")
        .w(across)
        .min_h(LINE)
        .color(mc.text)
        .caret(mc.text, k.selection())
        .line_height_mode(LINES)
        .wrap_anywhere()
        .dir(Direction::Auto)
        .max_len(MAX_TEXT)
        .spans(spans)
        .conceal(page.hidden(source))
        .line_layouts(page.lines.clone())
        .strikes(source.strikes.iter().map(|r| (r.start, r.end, None)))
        .on_edit_opt(move |s: &mut Molly| taken_up(s, key, id))
        .on_input_key(move |s: &mut Molly, ev, _| {
            tools::key(s, key, id, ev) || super::written_in(s, key, id).is_some_and(|edit| keys::key(edit, ev))
        })
        .on_input_change(move |s: &mut Molly, _| tools::typed(s, key))
        .on_input_paste(move |s: &mut Molly, pasted, _| {
            super::written_in(s, key, id).is_some_and(|edit| keys::paste(edit, pasted.text(), pasted.html()))
                || turn_down(s, key, id, pasted.text(), "a note", MAX_TEXT)
        })
        .return_inserts_newline(true)
        .on_submit(move |s: &mut Molly, tx| leave_card(s, key, id, tx))
        .on_escape(move |s: &mut Molly, tx| leave_card(s, key, id, tx))
        .chain_on_focus_change(move |s: &mut Molly, focused, _| {
            if !focused {
                finish_card(s, key, id)
            }
        })
        .animate_edit_layout();
    let words = match tools::row(s, key, edit) {
        Some(row) => words.controls(tools::LIST).active_descendant(&row),
        None => words,
    };
    // It only scrolls once a note is taller than a card can be.
    let pen = Pen::new(key, id, Ticks::Field, k, mc);
    let words = col()
        .w(across)
        .children(page.wells(across, mc))
        .child(words)
        .children(page.marks(across, &pen))
        .children(page.asks(across, mc))
        .children(tools::beside(s, key, edit).map(|at| tools::anchor(page.place(at, across))));
    // Code reaches past the words, and what scrolls would cut it off there.
    let words = col()
        .key("board-editor-page")
        .w(across + 2.0 * CODE_HANG)
        .mx(-CODE_HANG)
        .px(CODE_HANG)
        .max_h(most - 2.0 * PAD)
        .scroll(ScrollSpec::default())
        .child(words);
    // The board under it doesn't take the focus, so a press there is watched for too.
    col()
        .w(w)
        .padding(PAD)
        .child(words)
        .on_any_press(move |s: &mut Molly, _, p: PointerEvent, _| pressed(s, key, id, p))
}

#[cfg(test)]
mod tests;
