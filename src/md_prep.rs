//! Markdown the renderer has no syntax for, rewritten into Markdown it does draw: GitHub alerts,
//! footnotes, definition lists, `==highlight==`, `^super^` and `<sub>` text, a few HTML
//! tags and `:emoji:` shortcodes. Fenced and inline code pass through untouched, and the reply's
//! own text (copy, search) stays as the agent wrote it: only what is drawn changes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag};

/// The reply as it should be drawn.
pub fn prepare(src: &str) -> String {
    if !needs_work(src) {
        return src.to_owned();
    }
    // A reply is drawn many times, and one still arriving only gets longer: what can't change any
    // more is rewritten once, and each new word only looks at the end.
    RECENT.with_borrow_mut(|recent| {
        if let Some(hit) = recent.iter().find(|r| r.src == src) {
            return hit.drawn.clone();
        }
        // A footnote is numbered by the ones before it and written at the end. Without the line
        // that says what one is, `[^a-z]` is only a pattern in some code.
        let grows = !src.starts_with("[^") && !src.contains("\n[^");
        let from = recent
            .iter()
            .enumerate()
            .filter(|(_, r)| grows && r.at > 0 && src.starts_with(&r.src[..r.at]))
            .max_by_key(|(_, r)| r.at)
            .map(|(n, _)| n);
        let mut next = from.map_or_else(Drawn::default, |n| recent.remove(n));
        next.src.truncate(next.at);
        next.drawn.truncate(next.drawn_at);
        let tail = &src[next.at..];
        let whole = if grows { settled(tail, Options::empty()) } else { 0 };
        next.drawn.push_str(&rewrite(&tail[..whole]));
        (next.at, next.drawn_at) = (next.at + whole, next.drawn.len());
        next.drawn.push_str(&rewrite(&tail[whole..]));
        next.src.push_str(tail);
        let drawn = next.drawn.clone();
        recent.insert(0, next);
        recent.truncate(RECENTLY);
        drawn
    })
}

/// How many replies are kept as they were last drawn.
const RECENTLY: usize = 16;

/// A reply as it was last drawn, and how much of both can't change however it goes on.
#[derive(Default)]
struct Drawn {
    src: String,
    drawn: String,
    at: usize,
    drawn_at: usize,
}

thread_local! {
    static RECENT: RefCell<Vec<Drawn>> = const { RefCell::new(Vec::new()) };
}

/// How much of `src` reads the same whatever is written after it: all before the last block that
/// has a whole line and stands after an empty one. A formula can hold what looks like the start of
/// another block, but never an empty line.
pub(crate) fn settled(src: &str, options: Options) -> usize {
    let (mut depth, mut at) = (0usize, 0);
    for (event, range) in Parser::new_ext(src, options).into_offset_iter() {
        let starts = depth == 0;
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                depth -= 1;
                continue;
            }
            _ => {}
        }
        if starts {
            let line = src[..range.start].rfind('\n').map_or(0, |i| i + 1);
            let apart = src[..line].lines().next_back().is_some_and(|before| before.trim().is_empty());
            if apart && src[line..].contains('\n') {
                at = line;
            }
        }
    }
    at
}

/// A cheap look for anything worth rewriting, so plain replies cost nothing.
fn needs_work(src: &str) -> bool {
    ["[!", "[^", "\n: ", "==", "^", "<", ":"].iter().any(|t| src.contains(t))
}

fn protected_ranges(src: &str) -> Vec<Range<usize>> {
    let mut ranges: Vec<_> = rune_kit::markdown::math_delimiters(src)
        .into_iter()
        .map(|[open, close]| open.start..close.end)
        .chain(Parser::new_ext(src, Options::empty()).into_offset_iter().filter_map(|(event, range)| {
            matches!(event, Event::Code(_) | Event::Start(Tag::CodeBlock(_))).then_some(range)
        }))
        .collect();
    ranges.sort_unstable_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(prev) = merged.last_mut().filter(|prev| prev.end > range.start) {
            prev.end = prev.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
}

fn rewrite(src: &str) -> String {
    let lines: Vec<&str> = src.lines().collect();
    let notes = footnote_defs(&lines);
    let mut order: Vec<String> = Vec::new();
    let mut out: Vec<String> = Vec::new();
    let protected = protected_ranges(src);
    let mut offset = 0;
    // The last line written was a term or a definition in a definition list.
    let mut def_run = false;
    let mut skip_note = false;

    for raw in src.split_inclusive('\n') {
        let raw_line = raw.strip_suffix('\n').unwrap_or(raw);
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let start = offset;
        offset += raw.len();
        let trimmed = line.trim_start();
        let end = start + line.len();
        let first = protected.partition_point(|r| r.start < start);
        let before = protected[..first].last();
        let hits = &protected[first..protected.partition_point(|r| r.start < end)];
        // Do not interpret lines of a larger verbatim region as a Molly extension.
        if before.is_some_and(|r| r.end > start)
            || hits.iter().any(|r| r.end >= end && r.start <= start + line.len() - trimmed.len())
            || hits.iter().any(|r| r.end > end)
        {
            out.push(raw_line.to_owned());
            def_run = false;
            continue;
        }
        let draw = |part: &str, order: &mut Vec<String>| {
            let at = start + (part.as_ptr() as usize - line.as_ptr() as usize);
            inline(part, at, hits, &notes, order)
        };
        // Footnote definitions are moved to the end.
        if skip_note {
            if line.starts_with("    ") || line.starts_with('\t') {
                continue;
            }
            skip_note = false;
        }
        if note_def(line).is_some() {
            skip_note = true;
            continue;
        }
        // `Term` then `: definition`.
        if let Some(def) = trimmed.strip_prefix(": ").filter(|_| line.len() == trimmed.len())
            && let Some(prev) = out.last_mut().filter(|p| def_run || is_plain_text(p))
        {
            if !def_run {
                *prev = format!("**{}**", prev.trim_end());
            }
            if !prev.ends_with("  ") {
                prev.push_str("  ");
            }
            out.push(draw(def, &mut order));
            def_run = true;
            continue;
        }
        if let Some(rest) = alert(trimmed) {
            out.push(format!("> **{}**", rest.0));
            out.push(">".into());
            if !rest.1.is_empty() {
                out.push(format!("> {}", draw(rest.1, &mut order)));
            }
            def_run = false;
            continue;
        }
        let text = draw(line, &mut order);
        def_run = false;
        out.push(text);
    }
    if !order.is_empty() {
        out.push(String::new());
        out.push("---".into());
        out.push(String::new());
        for (i, id) in order.iter().enumerate() {
            if let Some(text) = notes.get(id) {
                out.push(format!(
                    "{}. {}",
                    i + 1,
                    inline(text, 0, &protected_ranges(text), &HashMap::new(), &mut Vec::new())
                ));
            }
        }
    }
    let mut joined = out.join("\n");
    if src.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// A line that can be a definition's term: plain words, not a list, quote, heading or rule.
fn is_plain_text(p: &str) -> bool {
    let t = p.trim_start();
    !t.is_empty()
        && !t.starts_with(['-', '*', '+', '>', '#', '|', '`', '!', '<', '['])
        && !t.chars().next().is_some_and(|c| c.is_ascii_digit())
        && p.len() == t.len()
}

fn fence_marker(trimmed: &str) -> Option<String> {
    let c = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = trimmed.chars().take_while(|&x| x == c).count();
    (n >= 3).then(|| c.to_string().repeat(n))
}

/// `> [!NOTE] words` as its title and the words after it.
fn alert(trimmed: &str) -> Option<(&'static str, &str)> {
    let rest = trimmed.strip_prefix('>')?.trim_start().strip_prefix("[!")?;
    let end = rest.find(']')?;
    let title = match rest[..end].to_ascii_uppercase().as_str() {
        "NOTE" => "Note",
        "TIP" => "Tip",
        "IMPORTANT" => "Important",
        "WARNING" => "Warning",
        "CAUTION" => "Caution",
        _ => return None,
    };
    Some((title, rest[end + 1..].trim()))
}

/// `[^id]: words` as its id and words.
fn note_def(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("[^")?;
    let end = rest.find("]:")?;
    let id = &rest[..end];
    (!id.is_empty() && !id.contains(char::is_whitespace)).then(|| (id, rest[end + 2..].trim()))
}

fn footnote_defs(lines: &[&str]) -> HashMap<String, String> {
    let mut notes = HashMap::new();
    let mut fenced = false;
    let mut last: Option<String> = None;
    for line in lines {
        if fence_marker(line.trim_start()).is_some() {
            fenced = !fenced;
        }
        if fenced {
            continue;
        }
        if let Some((id, text)) = note_def(line) {
            notes.insert(id.to_owned(), text.to_owned());
            last = Some(id.to_owned());
        } else if (line.starts_with("    ") || line.starts_with('\t')) && last.is_some() {
            if let Some(t) = last.as_ref().and_then(|id| notes.get_mut(id)) {
                t.push(' ');
                t.push_str(line.trim());
            }
        } else {
            last = None;
        }
    }
    notes
}

/// Every inline rewrite, applied outside protected code and TeX.
fn inline(
    line: &str,
    offset: usize,
    protected: &[Range<usize>],
    notes: &HashMap<String, String>,
    order: &mut Vec<String>,
) -> String {
    let mut out = String::with_capacity(line.len());
    let mut at = 0;
    for range in protected {
        let start = range.start.saturating_sub(offset).min(line.len());
        let end = range.end.saturating_sub(offset).min(line.len());
        if end <= at {
            continue;
        }
        if start > at {
            out.push_str(&prose(&line[at..start], notes, order));
        }
        out.push_str(&line[at.max(start)..end]);
        at = end;
    }
    out.push_str(&prose(&line[at..], notes, order));
    out
}

fn prose(s: &str, notes: &HashMap<String, String>, order: &mut Vec<String>) -> String {
    // Most lines have none of it, and a long answer has many lines.
    if !s.contains(['<', '^', ':']) && !s.contains("==") {
        return s.to_owned();
    }
    let mut s = html(s);
    s = footnote_refs(&s, notes, order);
    s = pair(&s, "==", |t| format!("**{t}**"));
    s = pair(&s, "^", |t| script(t, SUPER).unwrap_or_else(|| format!("^{t}^")));
    emoji(&s)
}

/// Tags the renderer shows as text.
fn html(s: &str) -> String {
    if !s.contains('<') {
        return s.to_owned();
    }
    let mut s = s.replace("<details open>", "").replace("<details>", "").replace("</details>", "");
    s = s.replace("<br>", "  \n").replace("<br/>", "  \n").replace("<br />", "  \n");
    s = tag(&s, "summary", |t| format!("**{t}**"));
    s = tag(&s, "kbd", |t| format!("`{t}`"));
    s = tag(&s, "mark", |t| format!("**{t}**"));
    s = tag(&s, "small", |t| t.to_owned());
    s = tag(&s, "sup", |t| script(t, SUPER).unwrap_or_else(|| t.to_owned()));
    tag(&s, "sub", |t| script(t, SUB).unwrap_or_else(|| t.to_owned()))
}

fn tag(s: &str, name: &str, f: impl Fn(&str) -> String) -> String {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find(&open) {
        let after = &rest[a + open.len()..];
        let Some(b) = after.find(&close) else { break };
        out.push_str(&rest[..a]);
        out.push_str(&f(&after[..b]));
        rest = &after[b + close.len()..];
    }
    out.push_str(rest);
    out
}

/// `open text open` with text that has no space around its edges.
fn pair(s: &str, mark: &str, f: impl Fn(&str) -> String) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find(mark) {
        let body = &rest[a + mark.len()..];
        let ok_open = body.chars().next().is_some_and(|c| !c.is_whitespace()) && !rest[..a].ends_with('\\');
        let close = body.find(mark).filter(|&b| b > 0 && !body[..b].ends_with(char::is_whitespace));
        match close.filter(|_| ok_open && (mark != "^" || !body[..close.unwrap_or(0)].contains(' '))) {
            Some(b) => {
                out.push_str(&rest[..a]);
                out.push_str(&f(&body[..b]));
                rest = &body[b + mark.len()..];
            }
            None => {
                out.push_str(&rest[..a + mark.len()]);
                rest = body;
            }
        }
    }
    out.push_str(rest);
    out
}

const SUPER: &str = "0⁰1¹2²3³4⁴5⁵6⁶7⁷8⁸9⁹+⁺-⁻=⁼(⁽)⁾nⁿiⁱ";
const SUB: &str = "0₀1₁2₂3₃4₄5₅6₆7₇8₈9₉+₊-₋=₌(₍)₎aₐeₑoₒxₓhₕkₖlₗmₘnₙpₚsₛtₜ";

/// `text` in raised or lowered characters, when each has one.
fn script(text: &str, table: &str) -> Option<String> {
    let map: Vec<(char, char)> = table.chars().collect::<Vec<_>>().chunks(2).map(|p| (p[0], p[1])).collect();
    text.chars().map(|c| map.iter().find(|(k, _)| *k == c).map(|(_, v)| *v)).collect()
}

fn footnote_refs(s: &str, notes: &HashMap<String, String>, order: &mut Vec<String>) -> String {
    if notes.is_empty() || !s.contains("[^") {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find("[^") {
        let after = &rest[a + 2..];
        let Some(b) = after.find(']') else { break };
        let id = &after[..b];
        if !notes.contains_key(id) || after[b + 1..].starts_with(':') {
            out.push_str(&rest[..a + 2]);
            rest = after;
            continue;
        }
        let n = match order.iter().position(|x| x == id) {
            Some(p) => p + 1,
            None => {
                order.push(id.to_owned());
                order.len()
            }
        };
        out.push_str(&rest[..a]);
        out.push_str(&script(&n.to_string(), SUPER).unwrap_or_default());
        rest = &after[b + 1..];
    }
    out.push_str(rest);
    out
}

const EMOJI: &[(&str, &str)] = &[
    ("smile", "😄"),
    ("smiley", "😃"),
    ("grin", "😁"),
    ("joy", "😂"),
    ("wink", "😉"),
    ("sunglasses", "😎"),
    ("thinking", "🤔"),
    ("sob", "😭"),
    ("cry", "😢"),
    ("rocket", "🚀"),
    ("tada", "🎉"),
    ("fire", "🔥"),
    ("sparkles", "✨"),
    ("zap", "⚡"),
    ("star", "⭐"),
    ("heart", "❤️"),
    ("eyes", "👀"),
    ("clap", "👏"),
    ("pray", "🙏"),
    ("muscle", "💪"),
    ("+1", "👍"),
    ("thumbsup", "👍"),
    ("-1", "👎"),
    ("thumbsdown", "👎"),
    ("100", "💯"),
    ("bulb", "💡"),
    ("bug", "🐛"),
    ("memo", "📝"),
    ("wrench", "🔧"),
    ("hammer", "🔨"),
    ("lock", "🔒"),
    ("link", "🔗"),
    ("package", "📦"),
    ("books", "📚"),
    ("construction", "🚧"),
    ("rotating_light", "🚨"),
    ("white_check_mark", "✅"),
    ("heavy_check_mark", "✔️"),
    ("x", "❌"),
    ("warning", "⚠️"),
    ("question", "❓"),
    ("exclamation", "❗"),
    ("information_source", "ℹ️"),
    ("arrow_right", "➡️"),
    ("arrow_left", "⬅️"),
    ("arrow_up", "⬆️"),
    ("arrow_down", "⬇️"),
];

/// `:rocket:` as 🚀, for the names listed.
fn emoji(s: &str) -> String {
    if !s.contains(':') {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find(':') {
        let after = &rest[a + 1..];
        let named = after.find(':').and_then(|b| {
            let name = &after[..b];
            let before_ok = !rest[..a].chars().next_back().is_some_and(char::is_alphanumeric);
            EMOJI.iter().find(|(k, _)| *k == name).filter(|_| before_ok).map(|(_, e)| (b, *e))
        });
        match named {
            Some((b, e)) => {
                out.push_str(&rest[..a]);
                out.push_str(e);
                rest = &after[b + 1..];
            }
            None => {
                out.push_str(&rest[..a + 1]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Where the heading a `#link` names is drawn: its block's index among the reply's top-level
/// blocks, which is how the renderer keys it (`b{index}`). The link matches a heading's words
/// ignoring case and punctuation, with `&` as `and`; `drawn` is the text as it is drawn.
pub fn heading_block(drawn: &str, link: &str) -> Option<usize> {
    use rune_kit::markdown::{Block, parse};
    let norm =
        |s: &str| -> String { s.to_lowercase().replace('&', "and").chars().filter(|c| c.is_alphanumeric()).collect() };
    let want = norm(link.trim_start_matches('#'));
    if want.is_empty() {
        return None;
    }
    let found: Vec<_> = parse(drawn)
        .into_iter()
        .enumerate()
        .filter_map(|(i, block)| {
            let Block::Heading(_, words) = block else { return None };
            Some((i, norm(&words.text)))
        })
        .collect();
    found
        .iter()
        .find(|(_, h)| *h == want)
        .or_else(|| found.iter().find(|(_, h)| h.starts_with(&want) || want.starts_with(h.as_str()) && !h.is_empty()))
        .map(|(b, _)| *b)
}

#[cfg(test)]
mod tests {
    use super::rewrite as prep;

    /// Every way an answer can start with `src`, drawn as it grows and drawn at once.
    fn grows(src: &str) {
        super::RECENT.take();
        for end in (0..=src.len()).filter(|&i| src.is_char_boundary(i)) {
            let at_once = if super::needs_work(&src[..end]) { prep(&src[..end]) } else { src[..end].to_owned() };
            assert_eq!(super::prepare(&src[..end]), at_once, "{:?}", &src[..end]);
        }
    }

    #[test]
    fn an_answer_reads_the_same_as_it_arrives_and_at_once() {
        for src in [
            "One: ==two==.\n\nTerm\n: Meaning\n\n: Another\n\n> [!NOTE]\n> Look.\n\n:rocket: x^2^\n",
            "1. a :bug:\n\n2. b\n\n   ==c==\n\n    d :bug:\n\ne\n\n    code :bug:\n\nf :bug:",
            "```md\n:bug:\n\n==x==\n```\n\nand `:bug:`\n\n~~~\n\n:bug:\n",
            "a: b\n\n$$\nx^2^\n- y :bug:\n$$\n\n:bug: $x^2^$\n\n$$\nz :bug:\n\n:bug:\n",
            "<pre>\n\n:bug:\n\n</pre>\n\n- :bug:\n\n<br>:bug:\n\n---\n\n| a: | b |\n| - | - |\n| ==c== | d |\n",
            "One.[^b]\n\n[^b]: Beta: `code`.\n\nTwo.[^b]\r\n\r\nThree: `:bug:`\r\n\r\n:bug:\r\n",
            "a: \u{e9}\r\n\r\n==\u{e9}==\r\n \t\r\nb: ^\u{e9}^ \u{1f680}\n\n\n\n[x]: y :bug:\n\nz",
        ] {
            grows(src);
        }
    }

    #[test]
    fn a_word_more_is_as_quick_after_a_long_answer() {
        super::RECENT.take();
        let long = "Part: `one` and ==two==.\n\n- a :bug:\n- b\n\n".repeat(400);
        super::prepare(&long);
        super::RECENT.with_borrow(|r| assert!(long.len() - r[0].at < 100, "only the end can still change"));
        super::prepare(&format!("{long}More: "));
        super::RECENT.with_borrow(|r| assert_eq!(r.len(), 1, "one answer is kept once however it grows"));
    }

    #[test]
    fn alerts_get_a_title_line() {
        assert_eq!(prep("> [!NOTE]\n> Look here."), "> **Note**\n>\n> Look here.");
        assert_eq!(prep("> [!warning] Careful"), "> **Warning**\n>\n> Careful");
        assert_eq!(prep("> [!OTHER]\n> x"), "> [!OTHER]\n> x");
    }

    #[test]
    fn footnotes_number_in_order_of_use_and_close_the_reply() {
        let out = prep("One.[^b] Two.[^a]\n\n[^a]: Alpha.\n[^b]: Beta, with `code`.");
        assert!(out.starts_with("One.¹ Two.²"), "{out}");
        assert!(out.ends_with("1. Beta, with `code`.\n2. Alpha."), "{out}");
        assert_eq!(prep("No note.[^x]"), "No note.[^x]");
    }

    #[test]
    fn a_term_and_its_definitions_read_as_two_lines() {
        assert_eq!(prep("Term\n: Meaning\n: Another"), "**Term**  \nMeaning  \nAnother");
        assert_eq!(prep("a: b"), "a: b");
    }

    #[test]
    fn marks_and_scripts() {
        assert_eq!(prep("==hi== and x^2^ and <sub>12</sub> and ^two words^"), "**hi** and x² and ₁₂ and ^two words^");
        assert_eq!(prep("<kbd>⌘</kbd> + <kbd>K</kbd>"), "`⌘` + `K`");
        assert_eq!(prep("<details>\n<summary>More</summary>"), "\n**More**");
        assert_eq!(prep("<sup>th</sup> <sub>12</sub>"), "th ₁₂");
        assert_eq!(prep("a == b and c == d"), "a == b and c == d");
    }

    #[test]
    fn math_delimiters_reach_the_renderer_and_prices_stay_prices() {
        use rune_kit::markdown::{Block, Style, parse};
        for src in ["so $E = mc^2$ holds", r"so \(E = mc^2\) holds", r"so \(x^{:rocket:} == y\) holds"] {
            let prepared = prep(src);
            assert_eq!(prepared, src);
            assert!(
                matches!(&parse(&prepared)[..], [Block::Para(p)] if p.spans.iter().any(|(_, _, style)| *style == Style::Math))
            );
        }
        assert_eq!(prep("It costs $5 and $10."), "It costs $5 and $10.");
        assert!(rune_kit::markdown::math_delimiters("It costs $5 and $10.").is_empty());
        for src in ["$$\nx^2\n$$", "$$x^2$$", "\\[\nx^2\n\\]", r"\[x^2\]"] {
            let prepared = prep(src);
            assert_eq!(prepared, src);
            assert!(matches!(&parse(&prepared)[..], [Block::Code(code)] if code.trim() == "x^2"));
        }
        let code = "Keep `$x^2$ :rocket:` and :rocket:\n\n```sh\necho $SHELL ':rocket:'\n```\n\n    $x^2$ :rocket:";
        assert_eq!(prep(code), code.replacen(" and :rocket:", " and 🚀", 1));
        assert!(rune_kit::markdown::math_delimiters(code).is_empty());
        assert_eq!(prep("$$\nx^2"), "$$\nx^2");
        assert_eq!(super::heading_block(&prep("$$\nx^2\n---\n+y\n$$\n\n# Result"), "#result"), Some(1));
    }

    #[test]
    fn emoji_shortcodes_only_for_known_names() {
        assert_eq!(prep(":rocket: and :nothing: at 12:30:45"), "🚀 and :nothing: at 12:30:45");
    }

    #[test]
    fn a_link_to_a_section_finds_its_heading_block() {
        let src = "[Go](#usage)\n\n---\n\n## Links & Images\n\ntext\n\n## Usage\n\nbody";
        assert_eq!(super::heading_block(src, "#usage"), Some(4));
        assert_eq!(super::heading_block(src, "#links-and-images"), Some(2));
        assert_eq!(super::heading_block(src, "#nowhere"), None);
    }

    #[test]
    fn code_is_left_alone() {
        let src = "```md\n> [!NOTE]\n==x== :rocket: $a$\n```\nand `==y== :rocket:`";
        assert_eq!(prep(src), src);
    }
}
