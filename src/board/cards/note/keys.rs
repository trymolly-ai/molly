//! What keys do while a note is written, so its marks needn't be typed: a list goes on by itself,
//! Tab puts an item under the one above it, and ⌘B makes what's picked bold. A note stays plain
//! Markdown, and whatever a key did is one step of Undo.

use std::ops::Range;

use rune::{Key, KeyEvent, TextEdit};

use super::{Block, Ink, MAX_TEXT, Mark, Shape, Source, addresses, fence, heading, heading_to, marked, size, ticked};

/// How far under another item one goes, as spaces.
pub(super) const STEP: usize = 4;

/// What goes around words. Bold is two of italic's stars.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wrap {
    Bold,
    Italic,
    Strike,
    Code,
}

impl Wrap {
    fn mark(self) -> &'static str {
        match self {
            Wrap::Bold => "**",
            Wrap::Italic => "*",
            Wrap::Strike => "~~",
            Wrap::Code => "`",
        }
    }

    /// Each stretch of `source` it's around: with its marks, and without them.
    fn around(self, source: &Source) -> Vec<(Range<usize>, Range<usize>)> {
        let src = source.src.as_str();
        let within = |r: &Range<usize>, n: usize| (r.clone(), r.start + n..r.end - n);
        match self {
            Wrap::Bold | Wrap::Italic => {
                let ink = if self == Wrap::Bold { Ink::Strong } else { Ink::Slant };
                source.inks.iter().filter(|(_, i)| *i == ink).map(|(r, _)| within(r, self.mark().len())).collect()
            }
            Wrap::Strike => {
                source.strikes.iter().map(|r| within(r, if src[r.clone()].starts_with("~~") { 2 } else { 1 })).collect()
            }
            Wrap::Code => source
                .inks
                .iter()
                .filter(|(_, i)| *i == Ink::Chip)
                .map(|(r, _)| {
                    let ticks = |s: &str| s.len() - s.trim_end_matches('`').len();
                    let room =
                        usize::from(src[..r.start].ends_with(' ') && ticks(src[..r.start].trim_end_matches(' ')) > 0);
                    // One with a `\` before it is a letter beside the code, and closes nothing.
                    let after = src.get(r.end + room..).map_or(0, |s| s.len() - s.trim_start_matches('`').len());
                    let n = room + ticks(&src[..r.start - room]).min(after);
                    (r.start - n..r.end + n, r.clone())
                })
                .collect(),
        }
    }
}

/// What a line begins with, and so what it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Line {
    Plain,
    Title(u8),
    Dot,
    Number,
    Tick,
    Quote,
}

/// A note's text with something done to it, and what's picked in it after.
pub(super) type Done = (String, Range<usize>);

/// Does what `ev` means to the note being written, if it means anything more than in any field.
pub(crate) fn key(edit: &mut TextEdit, ev: &KeyEvent) -> bool {
    if edit.is_composing() || edit.has_extra_carets() {
        return false;
    }
    out_of_mark(edit);
    let m = ev.mods;
    let bare = !m.cmd && !m.ctrl && !m.alt && !m.logo;
    let chord =
        |c: char, shift: bool| ev.is_command(c) && m.shift == shift && !m.alt && !(cfg!(target_os = "macos") && m.ctrl);
    let (text, (from, to)) = (edit.text.as_str(), edit.range());
    let at = from..to;
    let done = match &ev.key {
        Key::Enter if bare && !m.shift => next_line(text, at),
        Key::Down if bare && !m.shift && at.is_empty() => below(text, from),
        Key::Tab if bare => Some(tabbed(text, at, m.shift)),
        // The word before, or all of the line, is the mark too.
        Key::Backspace if at.is_empty() => unmarked(text, from),
        Key::Delete if at.is_empty() => joined(text, from),
        Key::Text(t) if t == " " && bare && at.is_empty() => boxed(text, from),
        Key::Text(t) if bare && at.is_empty() => closed(text, from, t),
        _ if chord('b', false) => Some(wrapped(text, at, Wrap::Bold)),
        _ if chord('i', false) => Some(wrapped(text, at, Wrap::Italic)),
        _ if chord('e', false) => Some(wrapped(text, at, Wrap::Code)),
        _ if chord('x', true) => Some(wrapped(text, at, Wrap::Strike)),
        _ if chord('k', false) => link(text, at),
        _ => None,
    };
    let Some(done) = done else { return false };
    apply(edit, done);
    true
}

/// Ticks the box whose mark is at `at`, or clears it, and what's picked stays so.
pub(super) fn tick(edit: &mut TextEdit, at: usize, done: bool) {
    let (from, to) = edit.range();
    if edit.is_composing() {
        return;
    }
    if let Some(text) = ticked(&edit.text, at, done) {
        apply(edit, (text, from..to));
    }
}

/// Pastes what a note says differently: an address over picked words makes them a link, and what
/// had a format where it was copied keeps it. Anything else is left to the field.
pub(crate) fn paste(edit: &mut TextEdit, pasted: &str, html: Option<&str>) -> bool {
    if edit.is_composing() || edit.has_extra_carets() {
        return false;
    }
    let (from, to) = edit.range();
    let done = linked(&edit.text, from..to, pasted.trim()).or_else(|| put_in(&edit.text, from..to, pasted, html));
    let Some(done) = done.filter(|(text, _)| text.chars().count() <= MAX_TEXT) else { return false };
    apply(edit, done);
    true
}

/// `text` with what's pasted in place of `at`; `None` when that's just its plain words.
fn put_in(text: &str, at: Range<usize>, pasted: &str, html: Option<&str>) -> Option<Done> {
    if code_at(&Source::read(text), at.start).is_some() {
        return None;
    }
    let noted = html.and_then(|html| super::paste::noted(html, pasted));
    let mut new = noted.clone().unwrap_or_else(|| super::paste::tidied(pasted));
    let line = line_at(text, at.start);
    let said = &text[line.clone()];
    let words = line.start + marked_to(said).unwrap_or_default();
    let own = new.split('\n').next().and_then(marked_to);
    let mut from = at.start;
    let blank = text[line.start..at.start].trim().is_empty();
    if own.is_some() && (blank || at.start == words) {
        // An item pasted into an empty one takes its place, and what's with it goes as deep.
        let deep = lead(said);
        from = line.start;
        new = new
            .split('\n')
            .map(|line| if line.is_empty() { String::new() } else { format!("{deep}{line}") })
            .collect::<Vec<_>>()
            .join("\n");
    } else if noted.is_some() && !blank {
        // Along a line only words go on, and a block of code starts under it.
        if new.starts_with("```") {
            new.insert(0, '\n');
        }
        if let Some(own) = own {
            new.drain(..own);
        }
    }
    if noted.is_some() && new.ends_with("```") && !text[at.end..].is_empty() && !text[at.end..].starts_with('\n') {
        new.push('\n');
    }
    (from != at.start || new != super::lines(pasted)).then(|| spliced(text, from..at.end, &new))
}

/// Puts `done` in the field as one step of Undo. What a note can't hold is left undone.
pub(super) fn apply(edit: &mut TextEdit, (text, picked): Done) {
    if text.len() > edit.text.len() && text.chars().count() > MAX_TEXT {
        return;
    }
    let was = edit.text.clone();
    let same = |a: &mut dyn Iterator<Item = char>, b: &mut dyn Iterator<Item = char>| {
        a.zip(b).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum::<usize>()
    };
    let start = same(&mut was.chars(), &mut text.chars());
    let end = same(&mut was[start..].chars().rev(), &mut text[start..].chars().rev());
    edit.undo_group(|edit| {
        if was != text {
            edit.set_selection(start, was.len() - end);
            edit.insert(&text[start..text.len() - end]);
        }
        edit.set_selection(picked.start, picked.end);
    });
}

// ── Lists ──

/// The line `at` is in.
pub(super) fn line_at(text: &str, at: usize) -> Range<usize> {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    start..text[at..].find('\n').map_or(text.len(), |i| at + i)
}

fn row_at(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count()
}

/// The space a line starts with.
pub(super) fn lead(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// How deep the space `line` starts with puts it.
pub(super) fn deep(line: &str) -> usize {
    lead(line).chars().map(|c| if c == '\t' { STEP } else { 1 }).sum()
}

/// The code `at` is in, if it's in any. The line that closes it isn't part of it.
pub(super) fn code_at(source: &Source, at: usize) -> Option<&Block> {
    source
        .blocks
        .iter()
        .filter(|b| matches!(b.shape, Shape::Code { .. }))
        .find(|b| b.lead.start <= at && at <= b.at.end)
}

/// A line of a list: how deep it is, its mark, and where its words start in it.
fn item(line: &str) -> Option<(usize, Mark, usize)> {
    let lead = lead(line);
    let (mark, taken) = marked(&line[lead.len()..])?;
    Some((deep(line), mark, lead.len() + taken))
}

/// Where a line's words start, when they have a mark before them.
pub(super) fn marked_to(line: &str) -> Option<usize> {
    let lead = lead(line).len();
    item(line).map(|(.., words)| words).or_else(|| heading_to(&line[lead..]).map(|to| lead + to))
}

/// `text` with `new` in place of `at`, and the caret after it.
pub(super) fn spliced(text: &str, at: Range<usize>, new: &str) -> Done {
    let caret = at.start + new.len();
    (format!("{}{new}{}", &text[..at.start], &text[at.end..]), caret..caret)
}

/// `text` with a part of some lines changed, and what's picked still picked. `change` is told a
/// line's row, what it says and the lines before it as they are by then.
fn relined(
    text: &str,
    picked: Range<usize>,
    mut change: impl FnMut(usize, &str, &[String]) -> Option<(Range<usize>, String)>,
) -> Done {
    let given = [picked.start, picked.end];
    let mut ends = given;
    let mut start = 0;
    let mut lines: Vec<String> = Vec::new();
    for (row, line) in text.split('\n').enumerate() {
        let mut now = line.to_owned();
        if let Some((at, new)) = change(row, line, &lines) {
            for (end, given) in ends.iter_mut().zip(given) {
                if given >= start + at.end {
                    *end = *end + new.len() - at.len();
                } else {
                    *end -= given.saturating_sub(start + at.start);
                }
            }
            now.replace_range(at, &new);
        }
        lines.push(now);
        start += line.len() + 1;
    }
    (lines.join("\n"), ends[0]..ends[1])
}

/// Leaves code by typing what closes it on its last line, where a line that does is there already.
fn closed(text: &str, at: usize, typed: &str) -> Option<Done> {
    if !matches!(typed, "`" | "~") {
        return None;
    }
    let source = Source::read(text);
    let close = source.closing(source.nth(at))?;
    let line = line_at(text, at);
    (at == line.end && line.end + 1 == close.start && format!("{}{typed}", &text[line.clone()]) == text[close.clone()])
        .then(|| spliced(text, line.start..close.end, &text[close.clone()]))
}

/// Goes on under the code a note ends with, from the line that closes it.
fn below(text: &str, at: usize) -> Option<Done> {
    let source = Source::read(text);
    let closed = source.closing(source.nth(at))?;
    (closed.start <= at && closed.end == text.len()).then(|| spliced(text, closed.end..closed.end, "\n"))
}

/// Goes on in the next line: with the same mark in a list, or out of the list from an item
/// without words. Bold and the like end with their line, and begin again where words go along.
fn next_line(text: &str, at: Range<usize>) -> Option<Done> {
    let given = at.clone();
    let source = Source::read(text);
    if let Some(address) = address_at(&source, at.start) {
        return Some((text.to_owned(), address.end + 1..address.end + 1));
    }
    if let Some(code) = code_at(&source, at.start) {
        let closed = source.closing(source.nth(at.start));
        // A fence is closed as soon as it's opened, so what's after the code isn't code too.
        if closed.is_none() && at == (code.lead.end..code.lead.end) {
            let (text, _) = spliced(text, at.clone(), "\n\n```");
            return Some((text, at.start + 1..at.start + 1));
        }
        // Two empty lines at its end are left behind, and so is the code.
        if let Some(closed) =
            closed.filter(|_| at == (code.at.end..code.at.end) && text[code.at.clone()].ends_with("\n\n"))
        {
            let close = &text[closed.clone()];
            return Some(spliced(text, at.start - 2..closed.end, &format!("\n{close}\n")));
        }
        let lead = lead(&text[line_at(text, at.start).start..at.start]);
        return (!lead.is_empty() && at.start >= code.at.start)
            .then(|| spliced(text, at.clone(), &format!("\n{lead}")));
    }
    let plain = at.is_empty().then_some(at.start).and_then(|at| without_empty_wraps(text, at));
    let (text, at) = match &plain {
        Some(plain) => {
            let at = at.start - (text.len() - plain.len()) / 2;
            (plain.as_str(), at..at)
        }
        None => (text, at),
    };
    // Where the other marks are now that the empty ones are gone.
    let source = if plain.is_some() { Source::read(text) } else { source };
    let (at, close, open) = if at.is_empty() { apart(&source, at.start) } else { (at, String::new(), String::new()) };
    let line = line_at(text, at.start);
    let said = &text[line.clone()];
    if at.is_empty() && marked_to(said) == Some(said.len()) {
        return unmarked(text, line.end);
    }
    // From before its words, a heading goes down whole.
    if item(said).is_none() && at.is_empty() && marked_to(said) == Some(at.start - line.start) {
        let (text, _) = spliced(text, line.start..line.start, "\n");
        return Some((text, at.start + 1..at.start + 1));
    }
    let Some((_, mark, words)) = item(said).filter(|(.., words)| at.start >= line.start + words) else {
        return (plain.is_some() || !close.is_empty() || at != given)
            .then(|| spliced(text, at, &format!("{close}\n{open}")));
    };
    let mut next = said[..words].to_owned();
    if let Mark::Tick { done: true, at } = mark {
        let at = lead(said).len() + at;
        next.replace_range(at..=at, " ");
    }
    // Spaces between the words before and after don't begin the next line.
    let after = &text[at.end..];
    let end = at.end + after.len() - after.trim_start_matches(' ').len();
    let (text, caret) = spliced(text, at.start..end, &format!("{close}\n{next}{open}"));
    let row = row_at(&text, caret.start);
    let counted = counted(&text, Some(row));
    Some(numbered(&text, caret, row..row + 1, &counted))
}

/// Where a line can end at `at` with every mark closed: the place, what closes the marks around
/// it, and what opens them again.
fn apart(source: &Source, mut at: usize) -> (Range<usize>, String, String) {
    let text = source.src.as_str();
    // A link that ends with its line begins again too, with the same address.
    let links = source.links.iter().filter_map(|(words, _)| {
        let from = words.end + text[words.end..].starts_with("](").then_some(2)?;
        let open = text[..words.start].ends_with('[').then(|| words.start - 1)?;
        Some((open..from + address_end(&text[from..])? + 1, words.clone()))
    });
    let mut around: Vec<_> = [Wrap::Bold, Wrap::Italic, Wrap::Strike, Wrap::Code]
        .into_iter()
        .flat_map(|how| how.around(source))
        .chain(links)
        .filter(|(whole, _)| whole.start < at && at < whole.end)
        .collect();
    around.sort_by_key(|(whole, _)| whole.len());
    let (mut close, mut open) = (String::new(), String::new());
    for (whole, inner) in around {
        if close.is_empty() && text[at.min(inner.end)..inner.end].trim().is_empty() {
            at = whole.end;
            continue;
        }
        if close.is_empty() && text[inner.start..at.max(inner.start)].trim().is_empty() {
            at = whole.start;
            continue;
        }
        close.push_str(&text[inner.end..whole.end]);
        open.insert_str(0, &text[whole.start..inner.start]);
    }
    if close.is_empty() {
        return (at..at, close, open);
    }
    // Marks hold words, not the space at their ends.
    let (before, after) = text.split_at(at);
    (before.trim_end_matches(' ').len()..text.len() - after.trim_start_matches(' ').len(), close, open)
}

/// Takes the mark off a list's item from right before its words. One under another comes out from
/// under it first.
fn unmarked(text: &str, at: usize) -> Option<Done> {
    let line = line_at(text, at);
    let said = &text[line.clone()];
    let words = marked_to(said)?;
    if at != line.start + words || code_at(&Source::read(text), at).is_some() {
        return None;
    }
    if item(said).is_some_and(|(deep, ..)| deep > 0) {
        return indented(text, at..at, true);
    }
    Some(spliced(text, line.start..at, ""))
}

/// Brings an item's words up to the end of the line above, and leaves its mark behind.
fn joined(text: &str, at: usize) -> Option<Done> {
    let line = line_at(text, at);
    if at != line.end || text[line].trim().is_empty() || at == text.len() {
        return None;
    }
    let next = line_at(text, at + 1);
    let words = marked_to(&text[next.clone()])?;
    if code_at(&Source::read(text), next.start).is_some() {
        return None;
    }
    let (text, _) = spliced(text, at..next.start + words, "");
    Some((text, at..at))
}

/// A mark isn't written in: a caret that ends up there is right before the words.
fn out_of_mark(edit: &mut TextEdit) {
    let (text, (at, to)) = (edit.text.as_str(), edit.range());
    let line = line_at(text, at);
    let Some(words) = marked_to(&text[line.clone()]).map(|words| line.start + words) else { return };
    if at == to && at < words && code_at(&Source::read(text), at).is_none() {
        edit.set_selection(words, words);
    }
}

/// Tab stays in the note: out of it, the words typed next would be the board's keys. Escape leaves.
fn tabbed(text: &str, at: Range<usize>, back: bool) -> Done {
    if code_at(&Source::read(text), at.start).is_none() {
        return indented(text, at.clone(), back).unwrap_or((text.to_owned(), at));
    }
    let line = line_at(text, at.start);
    if at.end > line.end {
        return (text.to_owned(), at);
    }
    if !back {
        return spliced(text, at, &" ".repeat(STEP));
    }
    let cut = lead(&text[line.clone()])
        .chars()
        .scan(0, |deep, c| {
            *deep += if c == '\t' { STEP } else { 1 };
            (*deep <= STEP).then_some(1)
        })
        .sum::<usize>();
    let row = row_at(text, at.start);
    relined(text, at, |r, _, _| (r == row).then(|| (0..cut, String::new())))
}

/// Puts the list's items in `at` under what's above them, or with `back` out from under it.
fn indented(text: &str, at: Range<usize>, back: bool) -> Option<Done> {
    let rows = row_at(text, at.start)..row_at(text, at.end) + 1;
    let first = text
        .split('\n')
        .enumerate()
        .skip(rows.start)
        .take(rows.len())
        .find_map(|(_, line)| item(line))
        .map(|(deep, ..)| deep)?;
    if code_at(&Source::read(text), at.start).is_some() {
        return None;
    }
    let before: Vec<&str> = text.split('\n').take(rows.start).collect();
    let mut above =
        before.iter().rev().filter(|line| !line.trim().is_empty()).map_while(|line| item(line)).map(|(deep, ..)| deep);
    let (out, by) = if back {
        (first - above.find(|&deep| deep < first).unwrap_or(first.saturating_sub(STEP)), 0)
    } else {
        match above.next() {
            Some(deep) if deep == first => (0, STEP),
            Some(deep) if deep > first => (0, STEP.min(deep - first)),
            // Already under it, or with nothing to go under.
            _ => (0, 0),
        }
    };
    let counted = counted(text, None);
    let (text, picked) = relined(text, at, |row, line, _| {
        let (deep, ..) = item(line).filter(|_| rows.contains(&row))?;
        let now = (deep + by).saturating_sub(out);
        let lead = lead(line);
        let tabs = lead.starts_with('\t') && now % STEP == 0;
        Some((0..lead.len(), if tabs { "\t".repeat(now / STEP) } else { " ".repeat(now) }))
    });
    Some(if (out, by) == (0, 0) { (text, picked) } else { numbered(&text, picked, rows, &counted) })
}

/// A numbered item's depth, its number, and where in its line that is.
fn number(line: &str) -> Option<(usize, u32, Range<usize>)> {
    let (deep, _, words) = item(line)?;
    let start = lead(line).len();
    let digits = line[start..words].bytes().take_while(u8::is_ascii_digit).count();
    Some((deep, line[start..start + digits].parse().ok()?, start..start + digits))
}

/// The number the item after `lines` counts on from, `deep` in the list.
fn number_before<S: AsRef<str>>(lines: &[S], deep: usize) -> Option<u32> {
    for line in lines.iter().rev().map(AsRef::as_ref).filter(|line| !line.trim().is_empty()) {
        match number(line) {
            Some((d, no, _)) if d == deep => return Some(no),
            _ if self::deep(line) <= deep => return None,
            _ => {}
        }
    }
    None
}

/// Which lines are numbered on from the item before them, as if the line `new` weren't there.
fn counted(text: &str, new: Option<usize>) -> Vec<bool> {
    let lines: Vec<&str> =
        text.split('\n').enumerate().map(|(row, line)| if Some(row) == new { "" } else { line }).collect();
    let counts = |row: usize| {
        number(lines[row]).is_some_and(|(deep, no, _)| {
            number_before(&lines[..row], deep).is_some_and(|before| before.checked_add(1) == Some(no))
        })
    };
    (0..lines.len()).map(counts).collect()
}

/// Numbers the items in `rows` on from the ones before them, and every one that was `counted`. A
/// number someone chose stays.
fn numbered(text: &str, picked: Range<usize>, rows: Range<usize>, counted: &[bool]) -> Done {
    relined(text, picked, |row, line, before| {
        let (deep, no, at) = number(line).filter(|_| rows.contains(&row) || counted.get(row) == Some(&true))?;
        let now = number_before(before, deep).map_or(1, |before| before.saturating_add(1));
        (now != no).then(|| (at, now.to_string()))
    })
}

/// What the lines in `at` with words are, or the one line there is, when that's the same.
pub(super) fn line(text: &str, at: Range<usize>) -> Option<Line> {
    let source = Source::read(text);
    let whole = line_at(text, at.start).start..line_at(text, at.end).end;
    let mut start = whole.start;
    let kinds: Vec<Option<Line>> = text[whole.clone()]
        .split('\n')
        .map(|line| {
            let from = start;
            start += line.len() + 1;
            (from, line)
        })
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(from, line)| {
            if in_code(&source, from, line) {
                return None;
            }
            Some(match item(line) {
                Some((_, Mark::Dot, _)) => Line::Dot,
                Some((_, Mark::Number(_), _)) => Line::Number,
                Some((_, Mark::Tick { .. }, _)) => Line::Tick,
                Some((_, Mark::Quote, _)) => Line::Quote,
                None => heading_to(lead_off(line)).map_or(Line::Plain, |_| Line::Title(size(lead_off(line)))),
            })
        })
        .collect();
    let first = kinds.first().copied().unwrap_or(Some(Line::Plain))?;
    kinds.iter().all(|kind| *kind == Some(first)).then_some(first)
}

/// Whether the `line` that starts at `from` is a block of code's, the ones around it too.
fn in_code(source: &Source, from: usize, line: &str) -> bool {
    code_at(source, from).is_some() || fence(lead_off(line)).is_some()
}

fn lead_off(line: &str) -> &str {
    &line[lead(line).len()..]
}

/// Makes the lines in `at` what `to` says, whatever they were. Code stays as it is, and so do
/// blank lines among others.
pub(super) fn turned(text: &str, at: Range<usize>, to: Line) -> Done {
    let source = Source::read(text);
    let rows = row_at(text, at.start)..row_at(text, at.end) + 1;
    let counted = counted(text, None);
    let mut start = 0;
    let (text, picked) = relined(text, at, |row, line, before| {
        let from = start;
        start += line.len() + 1;
        if !rows.contains(&row) || rows.len() > 1 && line.trim().is_empty() || in_code(&source, from, line) {
            return None;
        }
        let lead = lead(line);
        // Out of a list, a line isn't under anything.
        let kept = if matches!(to, Line::Title(_)) || to == Line::Plain && item(line).is_some() { "" } else { lead };
        let mark = match to {
            Line::Plain => String::new(),
            Line::Title(size) => "#".repeat(size.into()) + " ",
            Line::Dot => "- ".into(),
            Line::Number => format!("{}. ", number_before(before, deep(line)).map_or(1, |no| no.saturating_add(1))),
            Line::Tick => "- [ ] ".into(),
            Line::Quote => "> ".into(),
        };
        Some((0..marked_to(line).unwrap_or(lead.len()), format!("{kept}{mark}")))
    });
    numbered(&text, picked, 0..0, &counted)
}

/// `[]` and a space at a line's start is something to do.
fn boxed(text: &str, at: usize) -> Option<Done> {
    let start = line_at(text, at).start;
    let typed = &text[start..at];
    let body = &typed[lead(typed).len()..];
    if !matches!(body, "[]" | "-[]" | "- []" | "* []" | "+ []") || code_at(&Source::read(text), at).is_some() {
        return None;
    }
    Some(spliced(text, at - body.len()..at, "- [ ] "))
}

// ── Words ──

/// The words of each line in `at`, without the marks a line starts with or the space around them.
/// Lines of code aren't words.
fn stretches(source: &Source, at: Range<usize>) -> Vec<Range<usize>> {
    let text = source.src.as_str();
    let mut start = 0;
    text.split('\n')
        .filter_map(|line| {
            let whole = start..start + line.len();
            start = whole.end + 1;
            let lead = lead(line).len();
            let words = match (item(line), heading(&line[lead..])) {
                (Some((.., words)), _) => whole.start + words..whole.end,
                (None, Some(said)) => whole.start + lead + said.start..whole.start + lead + said.end,
                (None, None) => whole.clone(),
            };
            let (from, to) = (words.start.max(at.start), words.end.min(at.end));
            if from >= to || code_at(source, from).is_some() {
                return None;
            }
            let said = &text[from..to];
            let from = from + said.len() - said.trim_start().len();
            Some(from..from + said.trim().len()).filter(|r| !r.is_empty())
        })
        .collect()
}

/// `said` between marks, the space at its ends outside them.
fn between(said: &str, mark: &str) -> String {
    let words = said.trim();
    if words.is_empty() {
        return said.to_owned();
    }
    let from = said.len() - said.trim_start().len();
    format!("{}{mark}{words}{mark}{}", &said[..from], &said[from + words.len()..])
}

/// Whether all the words picked have `how` around them.
pub(super) fn has(text: &str, at: Range<usize>, how: Wrap) -> bool {
    let source = Source::read(text);
    let around = how.around(&source);
    let words = stretches(&source, at);
    !words.is_empty()
        && words.iter().all(|r| around.iter().any(|(whole, _)| whole.start <= r.start && r.end <= whole.end))
}

/// Puts `how` around what's picked, or takes it off where all of that has it.
pub(crate) fn wrapped(text: &str, at: Range<usize>, how: Wrap) -> Done {
    let source = Source::read(text);
    let mark = how.mark();
    let around = how.around(&source);
    if at.is_empty() {
        return at_caret(text, at.start, how, &source, &around);
    }
    let stretches = stretches(&source, at.clone());
    let (Some(first), Some(last)) = (stretches.first(), stretches.last()) else { return (text.to_owned(), at) };
    let holding = |r: &Range<usize>| {
        around
            .iter()
            .filter(|(whole, _)| whole.start <= r.start && r.end <= whole.end)
            .min_by_key(|(whole, _)| whole.len())
    };
    let off = stretches.iter().all(|r| holding(r).is_some());
    // Each stretch that changes, what it says then, and where in that the picked words are.
    let mut changes: Vec<(Range<usize>, String, Range<usize>)> = Vec::new();
    for r in &stretches {
        if off {
            let Some((whole, inner)) = holding(r) else { continue };
            let into = |at: usize| at.clamp(inner.start, inner.end);
            let picked = into(r.start)..into(r.end);
            // Only what's picked is let out, unless other marks are in the way.
            let nested = source.hidden.iter().any(|h| {
                h.at.start < inner.end
                    && inner.start < h.at.end
                    && !(picked.start <= h.at.start && h.at.end <= picked.end)
            });
            let mark = if nested { "" } else { mark };
            let before = between(&text[inner.start..picked.start], mark);
            let after = between(&text[picked.end..inner.end], mark);
            let from = before.len();
            changes.push((
                whole.clone(),
                format!("{before}{}{after}", &text[picked.clone()]),
                from..from + picked.len(),
            ));
        } else {
            // Marks of the same kind it reaches into become part of it.
            let met: Vec<_> = around.iter().filter(|(whole, _)| whole.start < r.end && r.start < whole.end).collect();
            let whole = met.iter().fold(r.clone(), |all, (w, _)| all.start.min(w.start)..all.end.max(w.end));
            let mut said = String::new();
            let mut from = whole.start;
            for (w, inner) in met {
                if w.start < from {
                    continue;
                }
                said.push_str(&text[from..w.start]);
                said.push_str(&text[inner.clone()]);
                from = w.end;
            }
            said.push_str(&text[from..whole.end]);
            // A tick in code would end it.
            if how == Wrap::Code && said.contains('`') {
                return (text.to_owned(), at);
            }
            let len = said.len();
            changes.push((whole, format!("{mark}{said}{mark}"), mark.len()..mark.len() + len));
        }
    }
    let mut out = String::new();
    let (mut from, mut picked) = (0, first.start..last.end);
    let many = changes.len();
    for (n, (whole, said, words)) in changes.into_iter().enumerate() {
        out.push_str(&text[from..whole.start]);
        if n == 0 {
            picked.start = out.len() + words.start;
        }
        if n + 1 == many {
            picked.end = out.len() + words.end;
        }
        out.push_str(&said);
        from = whole.end;
    }
    out.push_str(&text[from..]);
    (out, picked)
}

/// Bold and the like with nothing picked: the word the caret is in, or what's typed next. Again
/// at the end of it, and what's typed next is plain.
fn at_caret(text: &str, at: usize, how: Wrap, source: &Source, around: &[(Range<usize>, Range<usize>)]) -> Done {
    let mark = how.mark();
    let caret = |at: usize| at..at;
    if code_at(source, at).is_some() {
        return (text.to_owned(), caret(at));
    }
    if let Some((whole, inner)) =
        around.iter().filter(|(whole, _)| whole.start <= at && at <= whole.end).min_by_key(|(whole, _)| whole.len())
    {
        // At its end the marks are stepped out of, and back into.
        if at == inner.end {
            return (text.to_owned(), caret(whole.end));
        }
        if at > inner.end {
            return (text.to_owned(), caret(inner.end));
        }
        if at < inner.start {
            return (text.to_owned(), caret(inner.start));
        }
        let (before, after) = (inner.start - whole.start, &text[inner.clone()]);
        return (format!("{}{after}{}", &text[..whole.start], &text[whole.end..]), caret(at - before));
    }
    let (before, after) = (&text[..at], &text[at..]);
    // Marks with nothing in them yet, which read as nothing: pressed twice, they go.
    let tick = &mark[..1];
    let runs = [before.len() - before.trim_end_matches(tick).len(), after.len() - after.trim_start_matches(tick).len()];
    let has = |run: usize| match how {
        Wrap::Bold => run == 2 || run == 3,
        Wrap::Italic => run == 1 || run == 3,
        _ => run == mark.len(),
    };
    if runs[0] == runs[1] && has(runs[0]) {
        return (format!("{}{}", &before[..at - mark.len()], &after[mark.len()..]), caret(at - mark.len()));
    }
    let letter = |c: char| c.is_alphanumeric() || c == '_' || c == '\'';
    let word =
        before.len() - before.trim_end_matches(letter).len()..after.len() - after.trim_start_matches(letter).len();
    if word.start > 0 && word.end > 0 {
        let word = at - word.start..at + word.end;
        return (
            format!("{}{mark}{}{mark}{}", &text[..word.start], &text[word.clone()], &text[word.end..]),
            caret(at + mark.len()),
        );
    }
    (format!("{before}{mark}{mark}{after}"), caret(at + mark.len()))
}

/// `text` without the marks the caret at `at` was left in, nothing written in them: around no
/// words, or before none.
pub(crate) fn without_empty_marks(text: &str, at: usize) -> Option<String> {
    let line = text.is_char_boundary(at).then(|| line_at(text, at))?;
    if marked_to(&text[line.clone()]) != Some(line.len()) || code_at(&Source::read(text), at).is_some() {
        return without_empty_wraps(text, at);
    }
    Some(spliced(text, line, "").0)
}

fn without_empty_wraps(text: &str, at: usize) -> Option<String> {
    let (before, after) = text.split_at_checked(at)?;
    let mark = ["***", "**", "*", "~~", "`"].into_iter().find(|mark| {
        let tick = &mark[..1];
        let runs =
            [before.len() - before.trim_end_matches(tick).len(), after.len() - after.trim_start_matches(tick).len()];
        runs == [mark.len(); 2]
    })?;
    // One that ends or begins the words beside it isn't empty.
    let empty = at - mark.len()..at + mark.len();
    let theirs = Source::read(text).hidden.iter().any(|h| h.at.start < empty.end && empty.start < h.at.end);
    (!theirs).then(|| format!("{}{}", &text[..empty.start], &text[empty.end..]))
}

// ── Links ──

/// Makes the picked words a link, its address to be typed or pasted next. In a link, its address
/// is picked.
pub(super) fn link(text: &str, at: Range<usize>) -> Option<Done> {
    let source = Source::read(text);
    let near = source
        .links
        .iter()
        .find(|(words, _)| words.start <= at.start && at.end <= words.end && text[words.end..].starts_with("]("));
    if let Some((words, _)) = near {
        let from = words.end + 2;
        return Some((text.to_owned(), from..from + address_end(&text[from..])?));
    }
    let words = words_to_link(&source, at)?;
    let caret = words.end + 3;
    Some((format!("{}[{}](){}", &text[..words.start], &text[words.clone()], &text[words.end..]), caret..caret))
}

/// Where the address is of the link that the caret at `at` is in the brackets of, written or not.
pub(super) fn address_at(source: &Source, at: usize) -> Option<Range<usize>> {
    let text = source.src.as_str();
    let line = line_at(text, at);
    let from = line.start + text[line.start..at].rfind("](")? + 2;
    let address = from..from + address_end(&text[from..line.end])?;
    let opens = text[line.start..from - 2].contains('[');
    (opens
        && at <= address.end
        && !text[address.clone()].contains(char::is_whitespace)
        && code_at(source, at).is_none())
    .then_some(address)
}

/// How long the address is that a link's `(` is followed by.
fn address_end(text: &str) -> Option<usize> {
    let mut open = 0;
    text.char_indices().find_map(|(i, c)| {
        match c {
            '(' => open += 1,
            ')' if open == 0 => return Some(i),
            ')' => open -= 1,
            '\n' => return Some(i),
            _ => {}
        }
        None
    })
}

/// What's picked, when it's words on one line that no link is in.
fn words_to_link(source: &Source, at: Range<usize>) -> Option<Range<usize>> {
    let [words] = &stretches(source, at)[..] else { return None };
    source.links.iter().all(|(r, _)| r.end <= words.start || words.end <= r.start).then(|| words.clone())
}

fn linked(text: &str, at: Range<usize>, address: &str) -> Option<Done> {
    // Its own brackets close before the link's does.
    if addresses(address) != std::slice::from_ref(&(0..address.len()))
        || address_end(&format!("{address})")) != Some(address.len())
    {
        return None;
    }
    let words = words_to_link(&Source::read(text), at)?;
    Some(spliced(text, words.clone(), &format!("[{}]({address})", &text[words])))
}

#[cfg(test)]
mod tests;
