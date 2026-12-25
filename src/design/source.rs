//! A design's HTML as text: reading what can be changed by hand, and changing exactly that and
//! nothing else, so what the model wrote stays as it wrote it.
//!
//! An element is its place among the start tags of the source, from 0. `marked` writes that
//! number on each one, so a press on the live page finds its text here. What a script made has
//! no number.
//!
//! `Pieces` cuts the source where a browser would, `Walk` knows which elements are open at each
//! piece, and every change is a splice at the places those two found.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::ops::Range;

use base64::Engine as _;

/// What a person reads when the source has no such element.
const MADE: &str = "A script made this, so it can't be changed here.";
const CHARSET: &str = "<meta charset=\"utf-8\">";
const VIEWPORT: &str = "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">";
/// How deep an element's place among the open ones is looked for. Browsers stop nesting here too.
const DEEP: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Open,
    Close,
    Text,
    /// What's inside a script, a style, a title and the like, where tags are only letters.
    Raw,
    /// Comments, the doctype and a tag the source ends in: nothing a page shows.
    Aside,
}

/// A stretch of the source. Pieces follow each other without a gap.
#[derive(Clone, Copy, Debug)]
struct Piece {
    kind: Kind,
    start: usize,
    end: usize,
    /// Where a tag's name ends.
    name: usize,
    /// The tag ends in `/>`.
    bare: bool,
    /// It belongs to a drawing (`svg`) or a formula, which have rules of their own.
    foreign: bool,
}

impl Piece {
    /// A tag's name as it's written.
    fn name<'a>(&self, html: &'a str) -> &'a str {
        html.get(self.start + 1 + (self.kind == Kind::Close) as usize..self.name).unwrap_or("")
    }
    fn is(&self, html: &str, name: &str) -> bool {
        self.name(html).eq_ignore_ascii_case(name)
    }
    fn text<'a>(&self, html: &'a str) -> &'a str {
        &html[self.start..self.end]
    }
}

/// Cuts HTML into pieces the way a browser does.
#[derive(Clone)]
struct Pieces<'a> {
    html: &'a str,
    at: usize,
    /// The element whose raw text comes next.
    raw: Option<&'a str>,
    /// The drawings that are open, and the places in them that hold HTML again.
    inside: Vec<&'a str>,
}

impl<'a> Pieces<'a> {
    fn new(html: &'a str) -> Self {
        Pieces { html, at: 0, raw: None, inside: vec![] }
    }

    fn in_foreign(&self) -> bool {
        self.inside.last().is_some_and(|name| one_of(name, &["svg", "math"]))
    }

    fn leave_foreign(&mut self) {
        while self.in_foreign() {
            self.inside.pop();
        }
    }

    /// What a start tag changes about the pieces after it, and whether it's part of a drawing.
    fn opened(&mut self, name: &'a str, bare: bool) -> bool {
        if self.in_foreign() && one_of(name, BREAKS_OUT) {
            self.leave_foreign();
        }
        let root = one_of(name, &["svg", "math"]);
        let foreign = root || self.in_foreign();
        if foreign && !bare && (root || one_of(name, HOLDS_HTML)) {
            self.inside.push(name);
        }
        if !foreign && one_of(name, RAW) {
            self.raw = Some(name);
        }
        foreign
    }

    fn closed(&mut self, name: &str) {
        // `</div>` ends a drawing in it. `</style>` is as likely the drawing's own.
        if self.in_foreign() && traits(name) & (WALL | SHOWN) == WALL | SHOWN {
            self.leave_foreign();
        } else if let Some(back) = self.inside.iter().rev().take(2).position(|open| open.eq_ignore_ascii_case(name)) {
            self.inside.truncate(self.inside.len() - 1 - back);
        }
    }
}

impl Iterator for Pieces<'_> {
    type Item = Piece;

    fn next(&mut self) -> Option<Piece> {
        let (html, start) = (self.html, self.at);
        let b = html.as_bytes();
        if start >= b.len() {
            return None;
        }
        let mut p =
            Piece { kind: Kind::Text, start, end: b.len(), name: start, bare: false, foreign: self.in_foreign() };
        if let Some(end) = self.raw.take().map(|name| raw_end(b, start, name)).filter(|end| *end > start) {
            (p.kind, p.end) = (Kind::Raw, end);
        } else if !markup(b, start) {
            p.end = (start..b.len()).find(|&at| markup(b, at)).unwrap_or(b.len());
        } else {
            let close = b[start + 1] == b'/';
            p.kind = Kind::Aside;
            if !b.get(start + 1 + close as usize).is_some_and(u8::is_ascii_alphabetic) {
                p.end = aside_end(b, start, p.foreign);
            } else if let Some((name, end, bare)) = tag(b, start) {
                (p.kind, p.name, p.end, p.bare) = (if close { Kind::Close } else { Kind::Open }, name, end, bare);
                let name = p.name(html);
                if close { self.closed(name) } else { p.foreign = self.opened(name, bare) }
            }
        }
        self.at = p.end;
        Some(p)
    }
}

/// Elements whose text is never read as tags. Scripts run in a design, so `noscript` is one.
const RAW: &[&str] =
    &["script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes", "noscript", "plaintext"];
/// Places in a drawing that hold HTML.
const HOLDS_HTML: &[&str] = &["foreignobject", "desc", "title"];
/// Start tags that end a drawing someone forgot to close.
const BREAKS_OUT: &[&str] = &[
    "b",
    "big",
    "blockquote",
    "body",
    "br",
    "center",
    "code",
    "dd",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "hr",
    "i",
    "img",
    "li",
    "listing",
    "menu",
    "meta",
    "nobr",
    "ol",
    "p",
    "pre",
    "ruby",
    "s",
    "small",
    "span",
    "strong",
    "strike",
    "sub",
    "sup",
    "table",
    "tt",
    "u",
    "ul",
    "var",
];

fn one_of(name: &str, names: &[&str]) -> bool {
    names.iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// Whether `text` starts with `word`, in any case.
fn begins(text: &[u8], word: &str) -> bool {
    text.get(..word.len()).is_some_and(|t| t.eq_ignore_ascii_case(word.as_bytes()))
}

/// Whether a `<` at `at` starts a tag or a comment rather than being a character of the text.
fn markup(b: &[u8], at: usize) -> bool {
    b[at] == b'<'
        && match b.get(at + 1) {
            Some(b'!' | b'?') => true,
            Some(b'/') => at + 2 < b.len(),
            Some(c) => c.is_ascii_alphabetic(),
            None => false,
        }
}

/// Where a comment, doctype or the like ends.
fn aside_end(b: &[u8], at: usize, foreign: bool) -> usize {
    let rest = &b[at..];
    let past = |from: usize, end: &[u8]| {
        rest.get(from..)?.windows(end.len()).position(|w| w == end).map(|i| from + i + end.len())
    };
    let len = if rest.starts_with(b"<!-->") {
        Some(5)
    } else if rest.starts_with(b"<!--->") {
        Some(6)
    } else if rest.starts_with(b"<!--") {
        (4..rest.len()).find_map(|i| {
            if rest[i..].starts_with(b"-->") { Some(i + 3) } else { rest[i..].starts_with(b"--!>").then_some(i + 4) }
        })
    } else if foreign && rest.starts_with(b"<![CDATA[") {
        past(9, b"]]>")
    } else {
        past(1, b">")
    };
    len.map_or(b.len(), |len| at + len)
}

/// Where the raw text from `from` on ends: at its own end tag, or with the source.
fn raw_end(b: &[u8], from: usize, name: &str) -> usize {
    if name.eq_ignore_ascii_case("plaintext") {
        return b.len();
    }
    let tag = |at: usize, name: &str| {
        begins(&b[at..], name)
            && b.get(at + name.len()).is_some_and(|c| c.is_ascii_whitespace() || matches!(c, b'/' | b'>'))
    };
    let script = name.eq_ignore_ascii_case("script");
    // After `<!--` a script can hold a whole `<script>…</script>` that doesn't end it.
    let (mut hidden, mut nested) = (false, false);
    let mut at = from;
    while at < b.len() {
        match b[at] {
            b'<' if b.get(at + 1) == Some(&b'/') && tag(at + 2, name) => {
                if !nested {
                    return at;
                }
                nested = false;
            }
            b'<' if script && !hidden && b[at..].starts_with(b"<!--") => {
                hidden = true;
                // Its own dashes can be the ones that end it.
                at += 1;
            }
            b'<' if hidden && tag(at + 1, "script") => nested = true,
            b'-' if hidden && b[at..].starts_with(b"-->") => (hidden, nested) = (false, false),
            _ => {}
        }
        at += 1;
    }
    b.len()
}

/// Where the name of the tag at `at` ends, where the tag does, and whether that's with `/>`.
/// `None` when the source ends first.
fn tag(b: &[u8], at: usize) -> Option<(usize, usize, bool)> {
    let mut name = at + 1 + (b.get(at + 1) == Some(&b'/')) as usize;
    while !matches!(b.get(name)?, b'/' | b'>') && !b[name].is_ascii_whitespace() {
        name += 1;
    }
    let mut at = name;
    loop {
        match next_attr(b, at)? {
            Next::Attr(attr) => at = attr.end,
            Next::End(end, bare) => return Some((name, end, bare)),
        }
    }
}

/// An attribute. `value` is what's between the quotes, and empty when it has none.
#[derive(Clone, Debug)]
struct Attr {
    name: Range<usize>,
    value: Range<usize>,
    quote: Option<char>,
    end: usize,
}

enum Next {
    Attr(Attr),
    /// Where the tag ends, and whether with `/>`.
    End(usize, bool),
}

/// What comes next inside a tag; `None` when the source ends first.
fn next_attr(b: &[u8], mut at: usize) -> Option<Next> {
    let mut slash = false;
    loop {
        match b.get(at)? {
            b'>' => return Some(Next::End(at + 1, slash)),
            b'/' => slash = true,
            c if c.is_ascii_whitespace() => slash = false,
            _ => break,
        }
        at += 1;
    }
    let start = at;
    at += 1;
    while !matches!(b.get(at)?, b'=' | b'/' | b'>') && !b[at].is_ascii_whitespace() {
        at += 1;
    }
    let name = start..at;
    let spaces = |mut at: usize| {
        while b.get(at)?.is_ascii_whitespace() {
            at += 1;
        }
        Some(at)
    };
    let equals = spaces(at)?;
    if b[equals] != b'=' {
        return Some(Next::Attr(Attr { name, value: at..at, quote: None, end: at }));
    }
    let from = spaces(equals + 1)?;
    let quote = b[from];
    Some(Next::Attr(if matches!(quote, b'"' | b'\'') {
        let to = from + 1 + b[from + 1..].iter().position(|c| *c == quote)?;
        Attr { name, value: from + 1..to, quote: Some(quote as char), end: to + 1 }
    } else {
        let to = from + b[from..].iter().position(|c| *c == b'>' || c.is_ascii_whitespace())?;
        Attr { name, value: from..to, quote: None, end: to }
    }))
}

/// A tag's attributes, in order.
fn attrs(html: &str, tag: &Piece) -> impl Iterator<Item = Attr> {
    let (b, mut at) = (html.as_bytes(), tag.name);
    std::iter::from_fn(move || match next_attr(b, at)? {
        Next::Attr(attr) => {
            at = attr.end;
            Some(attr)
        }
        Next::End(..) => None,
    })
}

/// The attribute a browser goes by: the first of that name.
fn attr(html: &str, tag: &Piece, name: &str) -> Option<Attr> {
    attrs(html, tag).find(|a| html[a.name.clone()].eq_ignore_ascii_case(name))
}

fn attr_value(html: &str, tag: &Piece, name: &str) -> Option<String> {
    attr(html, tag, name).map(|a| decode(&html[a.value]))
}

/// The start tags of the source. An element's number is its place here.
fn starts(html: &str) -> impl Iterator<Item = Piece> {
    Pieces::new(html).filter(|p| p.kind == Kind::Open)
}

/// `html` cut where a browser would, each piece with its name when it's a tag.
pub(crate) fn cut(html: &str) -> impl Iterator<Item = (Option<&str>, &str)> {
    Pieces::new(html).map(move |p| {
        let tag = matches!(p.kind, Kind::Open | Kind::Close);
        (tag.then(|| p.name(html)), p.text(html))
    })
}

/// What a start tag says for the attribute `name`; empty when it only has it.
pub(crate) fn said(tag: &str, name: &str) -> Option<String> {
    attr_value(tag, &starts(tag).next()?, name)
}

// What matters about an element when finding where it ends.
/// Every element.
const ANY: u32 = 1;
/// It can't stand in the head.
const SHOWN: u32 = 1 << 1;
/// It never holds anything.
const VOID: u32 = 1 << 2;
/// It ends a paragraph it starts in.
const BLOCK: u32 = 1 << 3;
/// The end tag of something inline does nothing through it.
const WALL: u32 = 1 << 4;
/// An item of a list doesn't end through it.
const FIRM: u32 = 1 << 5;
/// Nothing that started outside of it ends inside it.
const SCOPE: u32 = 1 << 6;
const LIST: u32 = 1 << 7;
const P: u32 = 1 << 8;
const LI: u32 = 1 << 9;
const TERM: u32 = 1 << 10;
const HEADING: u32 = 1 << 11;
const TABLE: u32 = 1 << 12;
/// What stands above a table's rows.
const TOP: u32 = 1 << 13;
const GROUP: u32 = 1 << 14;
const ROW: u32 = 1 << 15;
const CELL: u32 = 1 << 16;
const OPTION: u32 = 1 << 17;
const OPTIONS: u32 = 1 << 18;
const LINK: u32 = 1 << 19;
const BUTTON: u32 = 1 << 20;
const RUBY: u32 = 1 << 21;
const HEAD: u32 = 1 << 22;
/// A part of a drawing or formula.
const FOREIGN: u32 = 1 << 23;
/// A drawing or formula itself.
const DRAWING: u32 = 1 << 24;
/// A part of the page worth a line in its outline.
const MARK: u32 = 1 << 25;

fn traits(name: &str) -> u32 {
    const SOLID: u32 = ANY | SHOWN | WALL | FIRM;
    match name.to_ascii_lowercase().as_str() {
        "base" | "basefont" | "bgsound" | "link" | "meta" => ANY | VOID,
        "title" | "style" | "script" | "noscript" | "noframes" => ANY | WALL | FIRM,
        "template" => ANY | WALL | FIRM | SCOPE | TABLE,
        "html" => ANY | WALL | FIRM | SCOPE,
        "head" => ANY | WALL | FIRM | HEAD,
        "area" | "br" | "col" | "embed" | "frame" | "image" | "img" | "input" | "keygen" | "param" | "source"
        | "track" | "wbr" => ANY | SHOWN | VOID,
        "hr" => ANY | SHOWN | VOID | BLOCK,
        "header" | "nav" | "main" | "section" | "article" | "aside" | "footer" | "form" | "dialog" | "search" => {
            SOLID | BLOCK | MARK
        }
        "blockquote" | "center" | "details" | "dir" | "dl" | "fieldset" | "figcaption" | "figure" | "hgroup"
        | "listing" | "plaintext" | "pre" | "summary" | "xmp" => SOLID | BLOCK,
        "ol" | "ul" | "menu" => SOLID | BLOCK | LIST,
        "div" | "address" => ANY | SHOWN | WALL | BLOCK,
        "p" => ANY | SHOWN | WALL | BLOCK | P,
        "li" => SOLID | BLOCK | LI,
        "dd" | "dt" => SOLID | BLOCK | TERM,
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => SOLID | BLOCK | HEADING,
        "table" => SOLID | BLOCK | SCOPE | TABLE,
        "caption" => SOLID | SCOPE | TOP,
        "colgroup" => SOLID | TOP,
        "tbody" | "thead" | "tfoot" => SOLID | GROUP,
        "tr" => SOLID | ROW,
        "td" | "th" => SOLID | SCOPE | CELL,
        "body" | "iframe" | "noembed" | "textarea" => SOLID,
        "object" | "marquee" | "applet" | "select" => SOLID | SCOPE,
        "button" => SOLID | BUTTON,
        "option" => ANY | SHOWN | OPTION,
        "optgroup" => ANY | SHOWN | OPTIONS,
        "a" => ANY | SHOWN | LINK,
        "rb" | "rp" | "rt" | "rtc" => ANY | SHOWN | RUBY,
        "svg" | "math" => ANY | SHOWN | DRAWING,
        _ => ANY | SHOWN,
    }
}

/// What a start tag ends though nothing closed it: what starts, what that ends, and what it
/// doesn't look past.
const ENDS: [(u32, u32, u32); 14] = [
    (SHOWN, HEAD, ANY),
    (BLOCK, P, SCOPE | BUTTON),
    (LI, LI, FIRM),
    (TERM, TERM, FIRM),
    (HEADING, HEADING, ANY),
    (CELL, CELL, TABLE),
    (ROW, CELL | ROW | TOP, TABLE),
    (GROUP, CELL | ROW | GROUP | TOP, TABLE),
    (TOP, TOP, TABLE),
    (OPTION, OPTION, ANY),
    (OPTIONS, OPTION | OPTIONS, ANY),
    (LINK, LINK, WALL),
    (BUTTON, BUTTON, SCOPE),
    (RUBY, RUBY, ANY),
];

struct Open<'a> {
    name: &'a str,
    is: u32,
}

/// Goes through the source knowing which elements are open.
struct Walk<'a> {
    pieces: Pieces<'a>,
    open: Vec<Open<'a>>,
}

impl<'a> Walk<'a> {
    fn new(html: &'a str) -> Self {
        Walk { pieces: Pieces::new(html), open: vec![] }
    }

    /// The next piece, and how many of the elements that were open still are. What the piece
    /// itself opens comes after those.
    fn step(&mut self) -> Option<(Piece, usize)> {
        let p = self.pieces.next()?;
        let name = p.name(self.pieces.html);
        match p.kind {
            Kind::Open => {
                let is = match traits(name) {
                    is if !p.foreign => is,
                    is if is & DRAWING != 0 => is | FOREIGN,
                    _ if one_of(name, HOLDS_HTML) => ANY | WALL | FIRM | SCOPE,
                    _ => ANY | FOREIGN,
                };
                while !p.foreign && self.open.last().is_some_and(|open| open.is & FOREIGN != 0) {
                    self.open.pop();
                }
                if let Some(at) = self.ended_by_start(is) {
                    self.open.truncate(at);
                }
                let kept = self.open.len();
                if is & VOID == 0 && !(p.foreign && p.bare) {
                    self.open.push(Open { name, is });
                }
                return Some((p, kept));
            }
            Kind::Close => {
                if let Some(at) = self.ended_by_end(name) {
                    self.open.truncate(at);
                }
            }
            _ => {}
        }
        Some((p, self.open.len()))
    }

    fn ended_by_start(&self, starts: u32) -> Option<usize> {
        ENDS.iter()
            .filter(|(what, ..)| starts & what != 0)
            .filter_map(|(_, ends, stops)| {
                let mut found = None;
                for (at, open) in self.open.iter().enumerate().rev().take(DEEP) {
                    if open.is & ends != 0 {
                        found = Some(at)
                    } else if open.is & stops != 0 {
                        break;
                    }
                }
                found
            })
            .min()
    }

    /// The open element `</name>` ends; `None` when a browser would pass over the tag.
    fn ended_by_end(&self, name: &str) -> Option<usize> {
        let is = traits(name);
        let stops = match is {
            _ if is & DRAWING != 0 => 0,
            _ if is & (TABLE | GROUP | ROW | CELL) != 0 => TABLE,
            _ if is & LI != 0 => SCOPE | LIST,
            _ if is & WALL != 0 => SCOPE,
            _ => WALL,
        };
        for (at, open) in self.open.iter().enumerate().rev().take(DEEP) {
            if open.name.eq_ignore_ascii_case(name) || open.is & is & HEADING != 0 {
                return Some(at);
            }
            if open.is & stops != 0 {
                return None;
            }
        }
        None
    }
}

struct Element<'a> {
    open: Piece,
    /// The pieces from right after its start tag on.
    inside: Pieces<'a>,
    /// Where what it holds ends, and where it does itself.
    to: usize,
    end: usize,
    /// It's in a `pre`, where line breaks in the source are shown.
    pre: bool,
}

fn element(html: &str, n: usize) -> Option<Element<'_>> {
    let mut walk = Walk::new(html);
    let mut seen = 0;
    let (open, depth) = loop {
        let (p, kept) = walk.step()?;
        if p.kind != Kind::Open {
            continue;
        }
        if seen == n {
            break (p, kept);
        }
        seen += 1;
    };
    let pre = walk.open.iter().any(|open| open.name.eq_ignore_ascii_case("pre"));
    let inside = walk.pieces.clone();
    let (to, end) = if walk.open.len() == depth {
        (open.end, open.end)
    } else {
        loop {
            let Some((p, kept)) = walk.step() else { break (html.len(), html.len()) };
            if kept <= depth {
                break (p.start, if p.kind == Kind::Close && kept == depth { p.end } else { p.start });
            }
        }
    };
    Some(Element { open, inside, to, end, pre })
}

/// The character `&name;` stands for.
fn character(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let (digits, radix) = number.strip_prefix(['x', 'X']).map_or((number, 10), |hex| (hex, 16));
        if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
            return None;
        }
        return Some(
            u32::from_str_radix(digits, radix).ok().filter(|n| *n != 0).and_then(char::from_u32).unwrap_or('\u{fffd}'),
        );
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "shy" => '\u{ad}',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "zwnj" => '\u{200c}',
        "zwj" => '\u{200d}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "hellip" => '…',
        "mdash" => '\u{2014}',
        "ndash" => '–',
        "minus" => '−',
        "bull" => '•',
        "middot" => '·',
        "lsquo" => '‘',
        "rsquo" => '’',
        "sbquo" => '‚',
        "ldquo" => '“',
        "rdquo" => '”',
        "bdquo" => '„',
        "laquo" => '«',
        "raquo" => '»',
        "lsaquo" => '‹',
        "rsaquo" => '›',
        "larr" => '←',
        "uarr" => '↑',
        "rarr" => '→',
        "darr" => '↓',
        "harr" => '↔',
        "check" => '✓',
        "cross" => '✗',
        "star" => '☆',
        "starf" => '★',
        "hearts" => '♥',
        "times" => '×',
        "divide" => '÷',
        "plusmn" => '±',
        "deg" => '°',
        "frac12" => '½',
        "frac14" => '¼',
        "frac34" => '¾',
        "sup1" => '¹',
        "sup2" => '²',
        "sup3" => '³',
        "le" => '≤',
        "ge" => '≥',
        "ne" => '≠',
        "asymp" => '≈',
        "infin" => '∞',
        "micro" => 'µ',
        "sect" => '§',
        "para" => '¶',
        "dagger" => '†',
        "permil" => '‰',
        "prime" => '′',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "iexcl" => '¡',
        "iquest" => '¿',
        "ordf" => 'ª',
        "ordm" => 'º',
        "szlig" => 'ß',
        "agrave" => 'à',
        "aacute" => 'á',
        "acirc" => 'â',
        "atilde" => 'ã',
        "auml" => 'ä',
        "aring" => 'å',
        "aelig" => 'æ',
        "ccedil" => 'ç',
        "egrave" => 'è',
        "eacute" => 'é',
        "ecirc" => 'ê',
        "euml" => 'ë',
        "igrave" => 'ì',
        "iacute" => 'í',
        "icirc" => 'î',
        "iuml" => 'ï',
        "ntilde" => 'ñ',
        "ograve" => 'ò',
        "oacute" => 'ó',
        "ocirc" => 'ô',
        "otilde" => 'õ',
        "ouml" => 'ö',
        "oslash" => 'ø',
        "oelig" => 'œ',
        "ugrave" => 'ù',
        "uacute" => 'ú',
        "ucirc" => 'û',
        "uuml" => 'ü',
        "Agrave" => 'À',
        "Aacute" => 'Á',
        "Auml" => 'Ä',
        "Aring" => 'Å',
        "AElig" => 'Æ',
        "Ccedil" => 'Ç',
        "Egrave" => 'È',
        "Eacute" => 'É',
        "Ntilde" => 'Ñ',
        "Oacute" => 'Ó',
        "Ouml" => 'Ö',
        "Oslash" => 'Ø',
        "Uacute" => 'Ú',
        "Uuml" => 'Ü',
        _ => return None,
    })
}

/// `text` with its `&…;` read. One it doesn't know stays as it's written.
pub(crate) fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let name = &rest[at + 1..];
        let len = name.bytes().take(32).take_while(|c| c.is_ascii_alphanumeric() || *c == b'#').count();
        match character(&name[..len]).filter(|_| name[len..].starts_with(';')) {
            Some(c) => {
                out.push(c);
                rest = &name[len + 1..];
            }
            None => {
                out.push('&');
                rest = name;
            }
        }
    }
    out.push_str(rest);
    out
}

fn encode(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// `text` with one space for each run of white space and none at its ends, as a browser shows it.
fn collapsed(text: &str) -> String {
    text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

/// At most `max` characters of `text`, with … for what's left out.
fn clip(text: &str, max: usize) -> String {
    if text.char_indices().nth(max).is_none() {
        return text.into();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    if max > 0 {
        out.push('…');
    }
    out
}

fn splice(text: &str, at: Range<usize>, new: &str) -> String {
    [&text[..at.start], new, &text[at.end..]].concat()
}

/// The page with each element's number on it, for the live page. It comes first in the tag, so
/// it wins over a `data-m` the model wrote.
pub(crate) fn marked(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + html.len() / 4);
    let mut from = 0;
    for (n, tag) in starts(html).enumerate() {
        out.push_str(&html[from..tag.name]);
        let _ = write!(out, " data-m=\"{n}\"");
        from = tag.name;
    }
    out.push_str(&html[from..]);
    out
}

/// Where a page says what it's written in: each place, what to put there for UTF-8, and the
/// encoding it names.
pub(crate) fn encodings(page: &str) -> Vec<(Range<usize>, &'static str, String)> {
    let named = |tag: Piece| {
        if let Some(charset) = attr(page, &tag, "charset") {
            return Some((charset.value.clone(), "utf-8", decode(&page[charset.value])));
        }
        attr_value(page, &tag, "http-equiv").filter(|v| v.trim().eq_ignore_ascii_case("content-type"))?;
        let at = attr(page, &tag, "content")?.value;
        let kind = decode(&page[at.clone()]).to_ascii_lowercase();
        let name = kind.split_once("charset=")?.1.trim_matches(['"', '\'', ' ']).to_owned();
        Some((at, "text/html; charset=utf-8", name))
    };
    starts(page).filter(|tag| tag.is(page, "meta")).filter_map(named).collect()
}

/// A model's answer, or a file, as a whole page. A page stays as it is but for the charset and
/// viewport it lacks; a part of one gets a page around it. Empty when there's nothing in it.
pub(crate) fn whole(html: &str) -> String {
    let page = answer(html.trim_start_matches('\u{feff}'));
    if page.trim().is_empty() {
        return String::new();
    }
    let first =
        Pieces::new(page).find(|p| is_doctype(page, p) || p.kind != Kind::Aside && !p.text(page).trim().is_empty());
    match first {
        Some(p) if is_doctype(page, &p) || p.kind == Kind::Open && p.is(page, "html") => with_metas(page.into()),
        Some(p) if p.kind == Kind::Open && one_of(p.name(page), &["head", "body"]) => {
            with_metas(format!("<!doctype html>\n{page}"))
        }
        _ => {
            let name = if title(page).is_some() {
                String::new()
            } else {
                format!("<title>{}</title>\n", encode(&heading(page).unwrap_or_else(|| "Design".into())))
            };
            format!(
                "<!doctype html>\n<html>\n<head>\n{CHARSET}\n{VIEWPORT}\n{name}</head>\n<body>\n{}\n</body>\n</html>\n",
                page.trim_ascii()
            )
        }
    }
}

/// A whole one: a page can end in the middle of it.
fn is_doctype(html: &str, p: &Piece) -> bool {
    p.kind == Kind::Aside && begins(p.text(html).as_bytes(), "<!doctype") && p.text(html).ends_with('>')
}

/// `page` with the charset and viewport it lacks at the top of its head.
fn with_metas(page: String) -> String {
    let (mut charset, mut viewport) = (false, false);
    for tag in starts(&page).filter(|tag| tag.is(&page, "meta")) {
        charset |= attr(&page, &tag, "charset").is_some()
            || attr_value(&page, &tag, "http-equiv").is_some_and(|v| v.trim().eq_ignore_ascii_case("content-type"));
        viewport |= attr_value(&page, &tag, "name").is_some_and(|v| v.trim().eq_ignore_ascii_case("viewport"));
    }
    let new: String = [(charset, CHARSET), (viewport, VIEWPORT)]
        .iter()
        .filter(|(there, _)| !there)
        .map(|(_, meta)| format!("\n{meta}"))
        .collect();
    if new.is_empty() {
        return page;
    }
    let mut at = 0;
    for p in Pieces::new(&page) {
        match p.kind {
            Kind::Aside if is_doctype(&page, &p) => at = p.end,
            Kind::Aside => {}
            Kind::Text if p.text(&page).trim().is_empty() => {}
            Kind::Open if p.is(&page, "html") => at = p.end,
            Kind::Open if p.is(&page, "head") => {
                at = p.end;
                break;
            }
            _ => break,
        }
    }
    splice(&page, at..at, &new)
}

/// The HTML in a model's answer, without the fence or the words around it.
fn answer(text: &str) -> &str {
    let text = if text.trim_start().starts_with('<') {
        text
    } else {
        fenced(text).or_else(|| text.get(page_start(text)?..)).unwrap_or(text)
    };
    // Words after the page's end aren't part of it. A tag or a comment there is.
    let (mut end, mut next) = (None, None);
    for p in Pieces::new(text) {
        if p.kind == Kind::Close && p.is(text, "html") {
            (end, next) = (Some(p.end), None);
        } else if end.is_some() && next.is_none() && !p.text(text).trim().is_empty() {
            next = Some(p.kind);
        }
    }
    match (end, next) {
        (Some(end), Some(Kind::Text)) => &text[..end],
        _ => text,
    }
}

/// Where a page starts among words. In backticks it's only being talked about.
fn page_start(text: &str) -> Option<usize> {
    let find = |word: &str| {
        text.match_indices('<')
            .map(|(at, _)| at)
            .find(|&at| begins(&text.as_bytes()[at..], word) && !text[..at].ends_with('`'))
    };
    find("<!doctype html").or_else(|| find("<html"))
}

/// What's in the first ``` fence that holds HTML.
fn fenced(text: &str) -> Option<&str> {
    let mut at = 0;
    // Where it starts, how long its fence is, and from where on it can end: a page's script can
    // have a fence of its own in it.
    let mut open: Option<(usize, usize, usize)> = None;
    for line in text.split_inclusive('\n') {
        let next = at + line.len();
        let line = line.trim();
        let ticks = line.bytes().take_while(|c| *c == b'`').count();
        match open {
            None if ticks >= 3 && text[next..].trim_start().starts_with('<') => {
                let page = page_start(&text[next..]).is_some_and(|start| text[next..next + start].trim().is_empty());
                let last = page
                    .then(|| {
                        text[next..]
                            .match_indices("</")
                            .map(|(i, _)| next + i)
                            .find(|&i| begins(&text.as_bytes()[i..], "</html"))
                    })
                    .flatten();
                open = Some((next, ticks, last.unwrap_or(next)));
            }
            Some((start, fence, from)) if ticks >= fence && ticks == line.len() && at >= from => {
                return Some(&text[start..at]);
            }
            _ => {}
        }
        at = next;
    }
    open.map(|(start, ..)| &text[start..])
}

/// The words of the page's first heading.
fn heading(html: &str) -> Option<String> {
    let n = starts(html).position(|p| !p.foreign && traits(p.name(html)) & HEADING != 0)?;
    let Element { inside, to, .. } = element(html, n)?;
    let words: String = inside
        .take_while(|p| p.start < to)
        .map(|p| match p.kind {
            Kind::Text => decode(p.text(html)),
            Kind::Open if p.is(html, "br") => " ".into(),
            _ => String::new(),
        })
        .collect();
    Some(clip(&collapsed(&words), 60)).filter(|words| !words.is_empty())
}

/// The page's `<title>`, on one line.
pub(crate) fn title(html: &str) -> Option<String> {
    let mut pieces = Pieces::new(html);
    pieces.find(|p| p.kind == Kind::Open && !p.foreign && p.is(html, "title"))?;
    let text = pieces.next().filter(|p| p.kind == Kind::Raw)?;
    // Without its end tag the title is the whole rest of the page.
    pieces.next()?;
    let words = decode(text.text(html));
    let line = words
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!line.is_empty()).then_some(line)
}

/// What the page loads from elsewhere, which a design can't: short, each once, at most 8.
pub(crate) fn outside(html: &str) -> Vec<String> {
    missing(html, |url| {
        ["https:", "http:", "//"]
            .iter()
            .find(|start| begins(url.as_bytes(), start))
            .map(|start| url[start.len()..].trim_start_matches('/'))
    })
}

/// The files next to the page that it loads, which a design can't either: like `outside`.
pub(crate) fn beside(html: &str) -> Vec<String> {
    let mut names = missing(html, |url| {
        let scheme = url.split(['/', '?', '#']).next().is_some_and(|start| start.contains(':'));
        (!scheme && !url.starts_with("//") && !url.starts_with('#')).then_some(url)
    });
    // A browser takes `\\` for the `//` before a site's name.
    names.retain(|name| !name.replace('\\', "/").starts_with("//"));
    names
}

fn missing(html: &str, which: impl Fn(&str) -> Option<&str>) -> Vec<String> {
    let mut found: Vec<String> = vec![];
    loads(html, &mut |url| {
        let Some(url) = which(url.trim()) else { return };
        let short = clip(&url.split(|c: char| c.is_whitespace() || c.is_control()).collect::<String>(), 60);
        if found.len() < 8 && !short.is_empty() && !found.contains(&short) {
            found.push(short);
        }
    });
    found
}

/// The page with the styles, scripts and pictures it keeps in files of its own written into it.
/// `read` gives what's at an address, if it's the page's own.
pub(crate) fn gathered(html: &str, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> String {
    let text = |url: &str| {
        read(url).and_then(|bytes| String::from_utf8(bytes).ok()).map(|t| t.trim_start_matches('\u{feff}').to_owned())
    };
    // An end tag inside a string would end the element.
    let inner = |text: String, end: &str| (!text.to_ascii_lowercase().contains(end)).then_some(text);
    let (mut out, mut from, mut late, mut css, mut taken) =
        (String::with_capacity(html.len()), 0, String::new(), false, false);
    for p in Pieces::new(html) {
        if p.kind == Kind::Close {
            css = false;
            // Scripts that wait for the page run at its end.
            if p.is(html, "body") && !late.is_empty() {
                out.push_str(&html[from..p.start]);
                out.push_str(&std::mem::take(&mut late));
                from = p.start;
            }
            continue;
        }
        // What a script with an address holds besides doesn't run.
        if std::mem::take(&mut taken) && p.kind == Kind::Raw {
            (out, from) = (out + &html[from..p.start], p.end);
        }
        if css && matches!(p.kind, Kind::Raw | Kind::Text) {
            out.push_str(&html[from..p.start]);
            out.push_str(&with_own_files(p.text(html), "", read));
            from = p.end;
        }
        if p.kind != Kind::Open || p.foreign {
            continue;
        }
        css = p.is(html, "style");
        let given = |name| attr_value(html, &p, name);
        let instead = if p.is(html, "link")
            && given("rel")
                .is_some_and(|rel| rel.split_ascii_whitespace().any(|r| r.eq_ignore_ascii_case("stylesheet")))
        {
            given("href").and_then(|url| Some((inner(text(&url)?, "</style")?, url))).map(|(css, url)| {
                let media = attr(html, &p, "media")
                    .filter(|a| a.quote.is_some())
                    .map(|a| format!(" {}", &html[a.name.start..a.end]))
                    .unwrap_or_default();
                format!("<style{media}>\n{}\n</style>", with_own_files(&css, &url, read))
            })
        } else if p.is(html, "script") {
            given("src").and_then(|url| inner(text(&url)?, "</script")).map(|js| {
                let is = |name| attr(html, &p, name).is_some();
                let module = given("type").is_some_and(|t| t.eq_ignore_ascii_case("module"));
                let script = format!("<script{}>\n{js}\n", if module { " type=\"module\"" } else { "" });
                if module || !(is("defer") || is("async")) {
                    return script;
                }
                late.push_str(&format!("{script}</script>\n"));
                "<script>".into()
            })
        } else if p.is(html, "img") {
            attr(html, &p, "src")
                .and_then(|a| Some((data(&decode(&html[a.value.clone()]), read)?, a)))
                .map(|(data, a)| format!("{}src=\"{data}\"{}", &html[p.start..a.name.start], &html[a.end..p.end]))
        } else {
            None
        };
        let Some(instead) = instead else { continue };
        taken = p.is(html, "script");
        out.push_str(&html[from..p.start]);
        out.push_str(&instead);
        from = p.end;
    }
    out.push_str(&html[from..]);
    out + &late
}

/// CSS with the page's own pictures and fonts in it. `at` is the address of the file it's from.
fn with_own_files(css: &str, at: &str, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> String {
    let mut urls: Vec<String> = Vec::new();
    css_loads(css, &mut |url| {
        if !urls.iter().any(|had| had == url) {
            urls.push(url.to_owned());
        }
    });
    let folder = at.rfind('/').map_or("", |end| &at[..=end]);
    let mut out = css.to_owned();
    for url in urls {
        let from = if url.starts_with('/') { url.clone() } else { format!("{folder}{url}") };
        let Some(data) = data(from.trim(), read) else { continue };
        for quote in ["", "\"", "'"] {
            out = out.replace(&format!("url({quote}{url}{quote})"), &format!("url(\"{data}\")"));
        }
    }
    out
}

/// A picture or a font as an address that holds it.
fn data(url: &str, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<String> {
    let name = url.split(['?', '#']).next()?.to_ascii_lowercase();
    let kind = match name.rsplit_once('.')?.1 {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => return None,
    };
    Some(format!("data:{kind};base64,{}", base64::engine::general_purpose::STANDARD.encode(read(url)?)))
}

/// Every address the page loads something from.
fn loads(html: &str, mut add: &mut impl FnMut(&str)) {
    let mut css = false;
    for p in Pieces::new(html) {
        match p.kind {
            Kind::Open => {
                let name = p.name(html).to_ascii_lowercase();
                css = name == "style";
                let from: &[&str] = match name.as_str() {
                    "script" | "img" | "source" | "video" | "audio" | "iframe" | "embed" | "track" | "input" => {
                        &["src", "srcset", "poster"]
                    }
                    "image" | "use" => &["href", "xlink:href"],
                    "object" => &["data"],
                    "link"
                        if attr_value(html, &p, "rel")
                            .is_some_and(|rel| rel.split_ascii_whitespace().any(|r| one_of(r, LOADS))) =>
                    {
                        &["href"]
                    }
                    _ => &[],
                };
                for name in from {
                    let Some(value) = attr_value(html, &p, name) else { continue };
                    if *name != "srcset" {
                        add(&value);
                        continue;
                    }
                    value
                        .split_ascii_whitespace()
                        .filter(|part| !part.contains("data:"))
                        .flat_map(|part| part.split(','))
                        .for_each(&mut add);
                }
                if let Some(style) = attr_value(html, &p, "style") {
                    css_loads(&style, &mut add);
                }
            }
            Kind::Close => css = false,
            Kind::Raw | Kind::Text if css => css_loads(p.text(html), &mut add),
            _ => {}
        }
    }
}

/// What a `<link>` has to be for a page to load it.
const LOADS: &[&str] =
    &["stylesheet", "icon", "apple-touch-icon", "mask-icon", "manifest", "preload", "modulepreload", "prefetch"];

/// Every address in CSS that's loaded: `url(…)` and `@import "…"`.
fn css_loads(css: &str, add: &mut impl FnMut(&str)) {
    let b = css.as_bytes();
    let mut at = 0;
    while at < b.len() {
        let next = lexeme(b, at);
        let quoted = |from: usize| {
            let at = blank(b, from);
            matches!(b.get(at), Some(b'"' | b'\'')).then(|| &css[at..lexeme(b, at)])
        };
        let url = match b[at] {
            b'(' if next > at + 1 => Some(&css[at + 1..next]),
            b'(' if after_url(b, at) => quoted(at + 1),
            b'@' if begins(&b[at..], "@import") => quoted(at + 7),
            _ => None,
        };
        if let Some(url) = url {
            add(url.trim_matches(|c: char| c.is_ascii_whitespace() || matches!(c, '"' | '\'' | ')')));
        }
        at = next;
    }
}

/// Replaces the one place `find` is. The errors are for the model that asked.
pub(crate) fn edit(html: &str, find: &str, replace: &str) -> Result<String, String> {
    let wanted = collapsed(find);
    if wanted.is_empty() {
        return Err("There's nothing to find; copy the piece of the page to change exactly.".into());
    }
    let not_once = |n: usize| match n {
        0 => format!("“{}” isn't in the page; read it with board_read and copy exactly.", clip(&wanted, 80)),
        n => format!("“{}” is there {n} times; give more around it.", clip(&wanted, 80)),
    };
    match once(html, find) {
        Ok(at) => return Ok(splice(html, at..at + find.len(), replace)),
        Err(0) => {}
        Err(n) => return Err(not_once(n)),
    }
    // Models lose count of spaces and line breaks. The page keeps its own around what's found.
    let (text, places) = squeezed(html);
    let at = once(&text, &wanted).map_err(not_once)?;
    let new = if find.starts_with(|c: char| c.is_ascii_whitespace()) { replace.trim_ascii_start() } else { replace };
    let new = if find.ends_with(|c: char| c.is_ascii_whitespace()) { new.trim_ascii_end() } else { new };
    Ok(splice(html, places[at]..places[at + wanted.len()], new))
}

/// Where `find` is when it's in `text` once; how often it's there when not.
fn once(text: &str, find: &str) -> Result<usize, usize> {
    let at = text.find(find).ok_or(0usize)?;
    if text[after(text.as_bytes(), at)..].contains(find) { Err(text.matches(find).count().max(2)) } else { Ok(at) }
}

/// `text` with one space for each run of white space, and where each byte of that comes from.
fn squeezed(text: &str) -> (String, Vec<usize>) {
    let (mut out, mut places) = (String::with_capacity(text.len()), Vec::with_capacity(text.len() + 1));
    for (at, c) in text.char_indices() {
        if !c.is_ascii_whitespace() {
            out.push(c);
        } else if out.ends_with(' ') {
            continue;
        } else {
            out.push(' ');
        }
        places.resize(out.len(), at);
    }
    places.push(text.len());
    (out, places)
}

/// The words of an element that holds only words.
struct Words {
    shown: String,
    /// Where they are, without the white space around them.
    at: Range<usize>,
    /// Where they are with all of it that a `pre` shows.
    all: Range<usize>,
    /// What a new line in them is written as.
    line: &'static str,
}

fn read_words(html: &str, n: usize) -> Result<Words, &'static str> {
    const MORE: &str = "This holds more than words. Pick the words themselves.";
    let Element { open, inside, to, pre, .. } = element(html, n).ok_or(MADE)?;
    if one_of(open.name(html), &["style", "script"]) {
        return Err(MORE);
    }
    let (mut lines, mut at) = (vec![String::new()], None::<Range<usize>>);
    for p in inside.take_while(|p| p.start < to) {
        let text = p.text(html);
        let part = match p.kind {
            Kind::Text => {
                if let Some(line) = lines.last_mut() {
                    line.push_str(&decode(text));
                }
                text.trim_ascii()
            }
            Kind::Open if p.is(html, "br") => {
                lines.push(String::new());
                text
            }
            // A comment shows nothing. Text can be in CDATA, which isn't worth writing.
            Kind::Aside if !text.starts_with("<![") => "",
            _ => return Err(MORE),
        };
        if part.is_empty() {
            continue;
        }
        let from = p.start + text.len() - text.trim_ascii_start().len();
        at = Some(at.map_or(from, |at| at.start)..from + part.len());
    }
    let shown = if pre {
        lines.join("\n").replace("\r\n", "\n")
    } else {
        lines.iter().map(|line| collapsed(line)).collect::<Vec<_>>().join("\n")
    };
    let Some(at) = at.filter(|_| !shown.trim_ascii().is_empty()) else { return Err("There are no words here.") };
    // A browser drops the line break right after `<pre>`, and shows none for the last one.
    let held = &html[open.end..to];
    let first = if open.is(html, "pre") {
        held.len() - held.strip_prefix("\r\n").or(held.strip_prefix('\n')).unwrap_or(held).len()
    } else {
        0
    };
    let last = held.strip_suffix('\n').map_or(held, |held| held.strip_suffix('\r').unwrap_or(held)).len();
    let line = if open.foreign || open.is(html, "option") { " " } else { "<br>" };
    Ok(Words { shown: shown.trim_ascii().into(), at, all: open.end + first..open.end + last, line })
}

/// The words of element `n` as the page shows them, a line break for each `<br>`; `None` when it
/// holds anything else.
#[cfg(test)]
pub(crate) fn words(html: &str, n: usize) -> Option<String> {
    read_words(html, n).ok().map(|words| words.shown)
}

/// Changes the words of element `n`. `was` is what the live page shows there: when the source
/// says something else a script wrote it, and changing the source would do nothing. After it the
/// element holds exactly one `<br>` for each line break in `text`, as the live page counts on.
pub(crate) fn set_words(html: &str, n: usize, was: &str, text: &str) -> Result<String, String> {
    let words = read_words(html, n)?;
    // The page can show the same words in capitals or with other spaces.
    let bare = |text: &str| -> String {
        text.chars().filter(|c| !c.is_whitespace() && !c.is_control()).flat_map(char::to_lowercase).collect()
    };
    if bare(was) != bare(&words.shown) {
        return Err("A script wrote these words, so they can't be changed here.".into());
    }
    if text == was {
        return Ok(html.into());
    }
    // Space at the ends of what was there is space the page shows, so `text` has its own.
    let space = |c: char| c.is_ascii_whitespace();
    let from = if was.starts_with(space) { words.all.start } else { words.at.start };
    let to = if was.ends_with(space) { words.all.end } else { words.at.end };
    Ok(splice(html, from..to, &encode(&text.replace("\r\n", "\n")).replace('\n', words.line)))
}

/// After the character at `at`.
fn after(b: &[u8], at: usize) -> usize {
    let mut to = at + 1;
    while b.get(to).is_some_and(|c| c & 0xC0 == 0x80) {
        to += 1;
    }
    to.min(b.len())
}

/// Whether the `(` at `at` is the one of `url(`.
fn after_url(b: &[u8], at: usize) -> bool {
    at >= 3 && begins(&b[at - 3..], "url(")
}

/// Where the smallest thing in CSS at `at` ends: a comment, a string, an address without quotes
/// (with its brackets), `&quot;` in an attribute, or one character.
fn lexeme(b: &[u8], at: usize) -> usize {
    match b.get(at) {
        None => b.len(),
        Some(b'/') if b.get(at + 1) == Some(&b'*') => {
            b[at + 2..].windows(2).position(|w| w == b"*/").map_or(b.len(), |i| at + i + 4)
        }
        Some(quote @ (b'"' | b'\'')) => {
            let mut to = at + 1;
            loop {
                match b.get(to) {
                    None => return b.len(),
                    // A string can't go over the line. The browser gives up on it there.
                    Some(b'\n') => return to,
                    Some(b'\\') => to = after(b, to + 1),
                    Some(c) if c == quote => return to + 1,
                    _ => to += 1,
                }
            }
        }
        Some(b'\\') => after(b, at + 1),
        Some(b'(') if after_url(b, at) => {
            let mut to = at + 1;
            while b.get(to).is_some_and(u8::is_ascii_whitespace) {
                to += 1;
            }
            if matches!(b.get(to), Some(b'"' | b'\'')) {
                return at + 1;
            }
            loop {
                match b.get(to) {
                    None => return b.len(),
                    Some(b')') => return to + 1,
                    Some(b'\\') => to = after(b, to + 1),
                    _ => to += 1,
                }
            }
        }
        Some(b'&') => {
            let len = b[at + 1..].iter().take(32).take_while(|c| c.is_ascii_alphanumeric() || **c == b'#').count();
            at + 1 + if len > 0 && b.get(at + 1 + len) == Some(&b';') { len + 1 } else { 0 }
        }
        _ => after(b, at),
    }
}

/// Like `lexeme`, with everything up to its other end for a bracket.
fn unit(b: &[u8], mut at: usize) -> usize {
    let mut ends: Vec<u8> = vec![];
    while at < b.len() {
        let next = lexeme(b, at);
        if next == at + 1 {
            match b[at] {
                b'(' => ends.push(b')'),
                b'[' => ends.push(b']'),
                b'{' => ends.push(b'}'),
                c if ends.last() == Some(&c) => {
                    ends.pop();
                }
                _ => {}
            }
        }
        at = next;
        if ends.is_empty() {
            break;
        }
    }
    at
}

/// Past the white space and comments at `at`.
fn blank(b: &[u8], mut at: usize) -> usize {
    loop {
        match b.get(at) {
            Some(c) if c.is_ascii_whitespace() => at += 1,
            Some(b'/') if b.get(at + 1) == Some(&b'*') => at = lexeme(b, at),
            _ => return at,
        }
    }
}

/// `name: value` in CSS, without its `;`. `value` leaves out the spaces and comments around it
/// and `!important`.
#[derive(Clone, Debug)]
struct Declaration {
    all: Range<usize>,
    name: Range<usize>,
    value: Range<usize>,
    important: bool,
}

/// What a style attribute or the inside of a rule declares, `base` being where `css` starts.
fn declarations(css: &str, base: usize) -> Vec<Declaration> {
    let b = css.as_bytes();
    let (mut found, mut at) = (vec![], 0);
    loop {
        at = blank(b, at);
        if at >= b.len() {
            return found;
        }
        let start = at;
        while b.get(at).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | 0x80..)) {
            at += 1;
        }
        let name = start..at;
        at = blank(b, at);
        let mut declares = !name.is_empty() && b.get(at) == Some(&b':');
        at += declares as usize;
        let from = at;
        let (mut value, mut important) = (None::<Range<usize>>, false);
        loop {
            at = blank(b, at);
            if at >= b.len() || b[at] == b';' {
                break;
            }
            let next = unit(b, at);
            if b[at] == b'{' && !css[name.clone()].starts_with("--") {
                // A rule inside the rule.
                (declares, at) = (false, next);
                break;
            }
            important |= b[at] == b'!' && begins(&b[blank(b, at + 1)..], "important");
            if !important {
                value = Some(value.map_or(at, |v| v.start)..next);
            }
            at = next;
        }
        if declares {
            let [all, name, value] =
                [start..at, name, value.unwrap_or(from..from)].map(|r| r.start + base..r.end + base);
            found.push(Declaration { all, name, value, important });
        }
        if b.get(at) == Some(&b';') {
            at += 1;
        }
    }
}

/// The page's own stylesheets that always count.
fn sheets(html: &str) -> Vec<Range<usize>> {
    let (mut found, mut counts) = (vec![], false);
    for p in Pieces::new(html) {
        match p.kind {
            Kind::Open => {
                counts = !p.foreign
                    && p.is(html, "style")
                    && attr_value(html, &p, "media").is_none_or(|m| one_of(m.trim(), &["", "all", "screen"]))
            }
            Kind::Raw if counts => found.push(p.start..p.end),
            _ => {}
        }
    }
    found
}

/// The custom properties declared for the whole page, outside any `@media` and the like, so a
/// dark theme's don't come twice. `@layer` only groups rules, so it's looked into.
fn variables(html: &str) -> Vec<Declaration> {
    let mut found = vec![];
    for sheet in sheets(html) {
        let css = &html[sheet.clone()];
        let (b, mut at, mut layers) = (css.as_bytes(), 0, 0usize);
        loop {
            at = blank(b, at);
            if at >= b.len() {
                break;
            }
            let start = at;
            while at < b.len()
                && b[at] != b'{'
                && !(b[at] == b';' && b[start] == b'@')
                && !(b[at] == b'}' && layers > 0)
            {
                at = unit(b, at);
            }
            let head = &css[start..at];
            match b.get(at) {
                Some(b'{') if begins(head.as_bytes(), "@layer") => (layers, at) = (layers + 1, at + 1),
                Some(b'{') => {
                    let end = unit(b, at);
                    if is_root(head) {
                        let inner = at + 1..end - css[..end].ends_with('}') as usize;
                        found.extend(declarations(&css[inner.clone()], sheet.start + inner.start));
                    }
                    at = end;
                }
                Some(b'}') => (layers, at) = (layers.saturating_sub(1), at + 1),
                _ => at += 1,
            }
        }
    }
    found.retain(|d| html[d.name.clone()].starts_with("--"));
    found
}

/// Whether a rule with these selectors is for the page itself, whatever its theme or state.
fn is_root(selectors: &str) -> bool {
    let (b, mut at, mut plain) = (selectors.as_bytes(), 0, String::new());
    while at < b.len() {
        let next = lexeme(b, at);
        if !b[at..].starts_with(b"/*") {
            plain.push_str(&selectors[at..next]);
        }
        at = next;
    }
    plain.split(',').any(|s| one_of(s.trim(), &[":root", "html"]))
}

/// `value` when it's one plain value: nothing that ends the declaration, the tag or the style,
/// leaves a bracket open or loads something.
fn sound(value: &str) -> Result<&str, String> {
    let value = value.trim();
    let low = value.to_ascii_lowercase();
    let odd = |c: char| c.is_control() || matches!(c, '"' | ';' | '{' | '}' | '<' | '\\' | '!');
    if value.is_empty()
        || value.contains(odd)
        || ["url(", "expression", "/*", "*/"].iter().any(|s| low.contains(s))
        || !closed(value)
    {
        return Err("That value can't be used here.".into());
    }
    Ok(value)
}

/// Whether every bracket and quote in a value has its other half.
fn closed(value: &str) -> bool {
    let (mut ends, mut quoted) = (vec![], false);
    for c in value.chars() {
        match c {
            '\'' => quoted = !quoted,
            _ if quoted => {}
            '(' => ends.push(')'),
            '[' => ends.push(']'),
            ')' | ']' if ends.pop() != Some(c) => {
                return false;
            }
            _ => {}
        }
    }
    !quoted && ends.is_empty()
}

/// What the style attribute `raw` says about `prop`, in order.
fn about(raw: &str, prop: &str) -> Vec<Declaration> {
    let same = |name: &str| if prop.starts_with("--") { name == prop } else { name.eq_ignore_ascii_case(prop) };
    declarations(raw, 0).into_iter().filter(|d| same(&raw[d.name.clone()])).collect()
}

/// The one that counts: the last, or the last `!important` one.
fn counts(all: &[Declaration]) -> Option<&Declaration> {
    all.iter().max_by_key(|d| d.important)
}

/// One property of element `n`'s own style attribute.
pub(crate) fn style(html: &str, n: usize, prop: &str) -> Option<String> {
    let tag = starts(html).nth(n)?;
    let raw = &html[attr(html, &tag, "style")?.value];
    let all = about(raw, prop);
    counts(&all).map(|d| decode(&raw[d.value.clone()])).filter(|value| !value.is_empty())
}

/// Sets one property in element `n`'s style attribute, or takes it out.
pub(crate) fn set_style(html: &str, n: usize, prop: &str, value: Option<&str>) -> Result<String, String> {
    let tag = starts(html).nth(n).ok_or(MADE)?;
    if prop.is_empty() || !prop.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')) {
        return Err(format!("“{}” isn't a style.", clip(prop, 40)));
    }
    let value = value.map(sound).transpose()?;
    let attr = attr(html, &tag, "style");
    let mut raw = attr.as_ref().map_or("", |a| &html[a.value.clone()]);
    let mut all = about(raw, prop);
    let behind;
    if value.is_some() && counts(&all).is_some_and(|d| undone_after(raw, d, prop)) {
        behind = without(raw, &all);
        (raw, all) = (&behind, vec![]);
    }
    let style_now = match value {
        None if all.is_empty() => return Ok(html.into()),
        None => without(raw, &all),
        Some(value) => {
            let quoted = value
                .replace('&', "&amp;")
                .replace('\'', if attr.as_ref().is_some_and(|a| a.quote == Some('\'')) { "&#39;" } else { "'" });
            match counts(&all) {
                Some(d) => splice(raw, d.value.clone(), &quoted),
                None => {
                    let end = raw.trim_ascii_end().len();
                    let join = if end == 0 {
                        ""
                    } else if unfinished(raw) {
                        "; "
                    } else {
                        " "
                    };
                    splice(raw, end..end, &format!("{join}{prop}: {quoted}"))
                }
            }
        }
    };
    let done = match attr {
        None => {
            let at = attrs(html, &tag).last().map_or(tag.name, |a| a.end);
            splice(html, at..at, &format!(" style=\"{style_now}\""))
        }
        // A second style attribute, which means nothing now, would count without the first.
        Some(a)
            if style_now.trim_ascii().is_empty()
                && attrs(html, &tag).filter(|a| html[a.name.clone()].eq_ignore_ascii_case("style")).count() == 1 =>
        {
            // The space before it goes too, unless what's around it would run together.
            let before = html[..a.name.start].trim_ascii_end();
            let apart = html.as_bytes().get(a.end).is_some_and(|c| c.is_ascii_whitespace() || *c == b'>')
                && !before.ends_with('/');
            splice(html, if apart { before.len() } else { a.name.start }..a.end, "")
        }
        Some(a) if a.quote.is_some() => splice(html, a.value, &style_now),
        Some(a) => splice(
            html,
            a.name.start..a.end,
            &format!("{}=\"{}\"", &html[a.name.clone()], style_now.replace('"', "&quot;")),
        ),
    };
    // A bracket or comment the model left open would swallow what's written after it.
    if value.is_some() && style(&done, n, prop).as_deref() != value {
        return Err("Its style is written in a way that can't be changed here.".into());
    }
    Ok(done)
}

/// Whether something after `d` says what it does in another way, as `padding-left` or `font` can.
fn undone_after(raw: &str, d: &Declaration, prop: &str) -> bool {
    let part = |a: &str, b: &str| {
        a.get(..b.len()).is_some_and(|start| start.eq_ignore_ascii_case(b)) && a[b.len()..].starts_with('-')
    };
    declarations(raw, 0).iter().filter(|other| other.all.start > d.all.start).any(|other| {
        let name = &raw[other.name.clone()];
        part(name, prop) || part(prop, name)
    })
}

/// Whether CSS written after `css` needs a `;` first.
fn unfinished(css: &str) -> bool {
    let (b, mut at, mut open) = (css.as_bytes(), 0, false);
    loop {
        at = blank(b, at);
        let Some(c) = b.get(at) else { return open };
        open = *c != b';';
        at = unit(b, at);
    }
}

/// The style attribute `raw` without these declarations.
fn without(raw: &str, gone: &[Declaration]) -> String {
    let (mut out, mut from) = (String::new(), 0);
    for d in gone {
        out.push_str(&raw[from..d.all.start]);
        from = d.all.end + raw[d.all.end..].starts_with(';') as usize;
        from = raw.len() - raw[from..].trim_ascii_start().len();
    }
    if from == raw.len() {
        out.truncate(out.trim_ascii_end().len());
    }
    out + &raw[from..]
}

// ── Whole elements ──

/// What a page stands on, or what works in it without being seen: none of it is moved by hand.
const FIXED: [&str; 11] =
    ["html", "head", "body", "title", "base", "meta", "link", "style", "script", "noscript", "template"];

/// Element `n` from its first letter to past its last, and how many start tags are in there.
fn extent(html: &str, n: usize) -> Result<(Range<usize>, usize), String> {
    let of = element(html, n).ok_or(MADE)?;
    if one_of(of.open.name(html), &FIXED) {
        return Err("This part holds the page together.".into());
    }
    let held = 1 + of.inside.take_while(|p| p.start < of.end).filter(|p| p.kind == Kind::Open).count();
    Ok((of.open.start..of.end, held))
}

/// Whether `html` has element `n` as exactly `text`.
fn stands(html: &str, n: usize, text: &str) -> bool {
    extent(html, n).is_ok_and(|(at, _)| &html[at] == text)
}

/// The page without element `n`. A line it had to itself goes too.
pub(crate) fn remove(html: &str, n: usize) -> Result<String, String> {
    let (mut at, _) = extent(html, n)?;
    let before = html[..at.start].trim_end_matches([' ', '\t']);
    let after = html[at.end..].trim_start_matches([' ', '\t']);
    let alone = before.ends_with('\n') && (after.is_empty() || after.starts_with(['\n', '\r']));
    if alone && !element(html, n).is_some_and(|of| of.pre) {
        let before = &before[..before.len() - 1];
        at = before.strip_suffix('\r').unwrap_or(before).len()..html.len() - after.len();
    }
    Ok(splice(html, at, ""))
}

/// The page with element `n` there twice, one after the other, and which one the second is.
pub(crate) fn copy(html: &str, n: usize) -> Result<(String, usize), String> {
    let (at, held) = extent(html, n)?;
    let (text, name) = (&html[at.clone()], element(html, n).ok_or(MADE)?.open.name(html));
    // What keeps it from the thing before it keeps the two apart.
    let (before, after) = (&html[..at.start], &html[at.end..]);
    let mut apart = &before[before.trim_ascii_end().len()..];
    if apart.is_empty() {
        apart = &after[..after.len() - after.trim_ascii_start().len()];
    }
    // One that nothing closes would take the second into itself.
    for end in [String::new(), format!("</{name}>")] {
        let made = splice(html, at.end..at.end, &format!("{end}{apart}{text}{end}"));
        if stands(&made, n, &format!("{text}{end}")) && stands(&made, n + held, &format!("{text}{end}")) {
            return Ok((made, n + held));
        }
    }
    Err("This is written in a way that can't be copied here.".into())
}

/// The page with element `n` and `other`, which stands beside it, in each other's place, and where
/// that leaves the first.
pub(crate) fn swap(html: &str, n: usize, other: usize) -> Result<(String, usize), String> {
    let (first, last) = (n.min(other), n.max(other));
    let ((a, a_held), (b, b_held)) = (extent(html, first)?, extent(html, last)?);
    if a.end > b.start {
        return Err("One of these is in the other.".into());
    }
    let (one, two) = (&html[a.clone()], &html[b.clone()]);
    let made = [&html[..a.start], two, &html[a.end..b.start], one, &html[b.end..]].concat();
    let went = last + b_held - a_held;
    if !stands(&made, first, two) || !stands(&made, went, one) {
        return Err("These are written in a way that can't be moved here.".into());
    }
    Ok((made, if n == first { went } else { first }))
}

/// Something the page can be tuned by: a custom property of its `:root`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Token {
    /// As the page writes it: `--card-radius`.
    pub name: String,
    /// For a person: "Card radius".
    pub label: String,
    pub value: String,
    pub kind: TokenKind,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TokenKind {
    /// One that `color` reads.
    Color,
    Length {
        number: f32,
        unit: String,
        min: f32,
        max: f32,
        step: f32,
    },
    Number {
        min: f32,
        max: f32,
        step: f32,
    },
    Font,
    Other,
}

/// What the page can be tuned by, in its own order, at most 24. A picture or a whole paragraph of
/// CSS in a custom property isn't something to tune.
pub(crate) fn tokens(html: &str) -> Vec<Token> {
    let all = variables(html);
    let mut seen = HashSet::new();
    let tuned = |value: &str| !value.is_empty() && value.len() <= 300 && !value.to_ascii_lowercase().contains("url(");
    all.iter()
        .map(|d| &html[d.name.clone()])
        .filter_map(|name| Some((name, &html[last(html, &all, name)?.value.clone()])))
        .filter(|(name, value)| seen.insert(*name) && name.len() > 2 && tuned(value))
        .take(24)
        .map(|(name, value)| Token {
            name: name.into(),
            label: label(name),
            value: value.into(),
            kind: kind(name, value),
        })
        .collect()
}

/// Where a custom property gets the value it has: the last place that gives it one.
fn last<'a>(html: &str, all: &'a [Declaration], name: &str) -> Option<&'a Declaration> {
    all.iter().rfind(|d| &html[d.name.clone()] == name)
}

/// Gives one of the page's custom properties another value, where it's declared.
pub(crate) fn set_token(html: &str, name: &str, value: &str) -> Result<String, String> {
    let value = sound(value)?;
    let all = variables(html);
    let d = last(html, &all, name).ok_or_else(|| format!("{} isn't in this page.", clip(name, 40)))?;
    Ok(splice(html, d.value.clone(), value))
}

/// `--card-radius` and `--cardRadius` as "Card radius".
fn label(name: &str) -> String {
    let mut out = String::new();
    let mut low = false;
    for c in name.chars() {
        match c {
            '-' | '_' => {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            _ if out.is_empty() => out.extend(c.to_uppercase()),
            _ if low && c.is_uppercase() => {
                out.push(' ');
                out.extend(c.to_lowercase());
            }
            _ => out.push(c),
        }
        low = c.is_lowercase();
    }
    let out = out.trim_end();
    if out.is_empty() { name.into() } else { out.into() }
}

/// The number a value starts with, and what follows it.
fn measure(value: &str) -> Option<(f64, &str)> {
    let at = value.find(|c: char| !matches!(c, '0'..='9' | '.' | '+' | '-')).unwrap_or(value.len());
    Some((value[..at].parse().ok()?, &value[at..]))
}

fn kind(name: &str, value: &str) -> TokenKind {
    const UNITS: &[&str] = &[
        "px", "rem", "em", "%", "vw", "vh", "vmin", "vmax", "dvw", "dvh", "svw", "svh", "lvw", "lvh", "cqw", "cqh",
        "ch", "ex", "lh", "rlh", "pt", "pc", "cm", "mm", "in", "ms", "s", "deg", "turn", "fr",
    ];
    if color(value).is_some() {
        return TokenKind::Color;
    }
    let low = name.to_ascii_lowercase();
    let named = |words: &[&str]| words.iter().any(|w| low.contains(w));
    match measure(value).filter(|(n, _)| *n == 0.0 || (1e-4..=1e6).contains(&n.abs())) {
        Some((n, unit)) if one_of(unit, UNITS) => {
            let unit = unit.to_ascii_lowercase();
            let max = match (n, unit.as_str()) {
                (n, "%") if n.abs() <= 100.0 => 100.0,
                (0.0, "px") => 48.0,
                (0.0, "ms") => 1000.0,
                (0.0, "deg") => 360.0,
                (0.0, _) => 3.0,
                _ => n.abs() * 3.0,
            };
            let step = if unit != "px" {
                even(n, max)
            } else if n.fract() == 0.0 && (n == 0.0 || n.abs() >= 4.0) {
                1.0
            } else {
                0.5
            };
            TokenKind::Length {
                number: n as f32,
                unit,
                min: if n < 0.0 { -max as f32 } else { 0.0 },
                max: max as f32,
                step: step as f32,
            }
        }
        Some((n, "")) => {
            let (min, max, step) = match n {
                _ if named(&["weight"]) && (1.0..=1000.0).contains(&n) => (n.min(100.0), n.max(900.0), 100.0),
                _ if (0.0..1.0).contains(&n) || n == 1.0 && named(&["opacity", "alpha"]) => {
                    (0.0, 1.0, if (n * 20.0 - (n * 20.0).round()).abs() < 1e-6 { 0.05 } else { 0.01 })
                }
                _ if n < 0.0 => (n * 3.0, -n * 3.0, even(n, -n * 3.0)),
                _ => (0.0, n * 3.0, even(n, n * 3.0)),
            };
            TokenKind::Number { min: min as f32, max: max as f32, step: step as f32 }
        }
        _ => {
            let family = value.split(',').any(|f| {
                let f = f.trim();
                one_of(f, &["serif", "sans-serif", "monospace", "cursive", "fantasy", "system-ui"])
                    || begins(f.as_bytes(), "ui-")
            });
            let says_so = named(&["font", "family", "typeface"])
                && !named(&[
                    "weight",
                    "size",
                    "style",
                    "variant",
                    "feature",
                    "variation",
                    "stretch",
                    "display",
                    "smooth",
                ]);
            // A number in front makes it a size and a font together; a bracket, something worked out.
            if (family || says_so)
                && !value.starts_with(|c: char| c.is_ascii_digit() || c == '.')
                && !value.contains('(')
            {
                TokenKind::Font
            } else {
                TokenKind::Other
            }
        }
    }
}

/// A round step that makes about a hundred of `max`, in whole numbers for a whole number.
fn even(n: f64, max: f64) -> f64 {
    let raw = max / 100.0;
    let ten = 10f64.powi(raw.log10().floor() as i32);
    let step = [1.0, 5.0, 10.0].into_iter().map(|by| by * ten).find(|step| *step >= raw * 0.999).unwrap_or(raw);
    if n.fract() == 0.0 && n.abs() >= 4.0 { step.max(1.0) } else { step }
}

/// A colour as red, green and blue, for drawing it: hex, `rgb()`, `hsl()`, `oklch()` and names.
/// How see-through it is doesn't matter here. `None` for one that's worked out from others.
pub(crate) fn color(value: &str) -> Option<[u8; 3]> {
    let value = value.trim();
    if value.len() > 100 {
        return None;
    }
    let value = value.to_ascii_lowercase();
    if let Some(hex) = value.strip_prefix('#') {
        if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let six: String = match hex.len() {
            3 | 4 => hex.chars().take(3).flat_map(|c| [c, c]).collect(),
            6 | 8 => hex[..6].into(),
            _ => return None,
        };
        return u32::from_str_radix(&six, 16).ok().map(bytes);
    }
    let Some((name, args)) = value.split_once('(') else { return named_color(&value).map(bytes) };
    let args = args
        .strip_suffix(')')?
        .split(|c: char| matches!(c, ',' | '/') || c.is_whitespace())
        .filter(|arg| !arg.is_empty());
    let args =
        args.map(|arg| if arg == "none" { Some((0.0, "")) } else { measure(arg) }).collect::<Option<Vec<_>>>()?;
    let (&[a, b, c] | &[a, b, c, _]) = args.as_slice() else { return None };
    // A share of `all`, or a plain number.
    let part = |(n, unit): (f64, &str), all: f64| match unit {
        "" => Some(n),
        "%" => Some(n * all / 100.0),
        _ => None,
    };
    let turn = |(n, unit): (f64, &str)| match unit {
        "" | "deg" => Some(n),
        "turn" => Some(n * 360.0),
        "rad" => Some(n.to_degrees()),
        "grad" => Some(n * 0.9),
        _ => None,
    };
    let byte = |n: f64| (n * 255.0).round().clamp(0.0, 255.0) as u8;
    match name {
        "rgb" | "rgba" => Some([part(a, 255.0)?, part(b, 255.0)?, part(c, 255.0)?].map(|n| byte(n / 255.0))),
        "hsl" | "hsla" => {
            let (h, s, l) =
                (turn(a)? / 30.0, part(b, 100.0)?.clamp(0.0, 100.0) / 100.0, part(c, 100.0)?.clamp(0.0, 100.0) / 100.0);
            Some([0.0, 8.0, 4.0].map(|n| {
                let k = (n + h).rem_euclid(12.0);
                byte(l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0))
            }))
        }
        "oklch" => {
            let (l, c, h) = (part(a, 1.0)?, part(b, 0.4)?, turn(c)?.to_radians());
            let (a, b) = (c * h.cos(), c * h.sin());
            let [x, y, z] =
                [(0.3963377774, 0.2158037573), (-0.1055613458, -0.0638541728), (-0.0894841775, -1.291485548)]
                    .map(|(ka, kb)| (l + ka * a + kb * b).powi(3));
            let linear = [
                4.0767416621 * x - 3.3077115913 * y + 0.2309699292 * z,
                -1.2684380046 * x + 2.6097574011 * y - 0.3413193965 * z,
                -0.0041960863 * x - 0.7034186147 * y + 1.707614701 * z,
            ];
            Some(linear.map(|n| byte(if n <= 0.0031308 { n * 12.92 } else { 1.055 * n.powf(1.0 / 2.4) - 0.055 })))
        }
        _ => None,
    }
}

fn bytes(hex: u32) -> [u8; 3] {
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]
}

fn named_color(name: &str) -> Option<u32> {
    Some(match name.replace("grey", "gray").as_str() {
        "aliceblue" => 0xf0f8ff,
        "antiquewhite" => 0xfaebd7,
        "aqua" | "cyan" => 0x00ffff,
        "aquamarine" => 0x7fffd4,
        "azure" => 0xf0ffff,
        "beige" => 0xf5f5dc,
        "bisque" => 0xffe4c4,
        "black" => 0x000000,
        "blanchedalmond" => 0xffebcd,
        "blue" => 0x0000ff,
        "blueviolet" => 0x8a2be2,
        "brown" => 0xa52a2a,
        "burlywood" => 0xdeb887,
        "cadetblue" => 0x5f9ea0,
        "chartreuse" => 0x7fff00,
        "chocolate" => 0xd2691e,
        "coral" => 0xff7f50,
        "cornflowerblue" => 0x6495ed,
        "cornsilk" => 0xfff8dc,
        "crimson" => 0xdc143c,
        "darkblue" => 0x00008b,
        "darkcyan" => 0x008b8b,
        "darkgoldenrod" => 0xb8860b,
        "darkgray" => 0xa9a9a9,
        "darkgreen" => 0x006400,
        "darkkhaki" => 0xbdb76b,
        "darkmagenta" => 0x8b008b,
        "darkolivegreen" => 0x556b2f,
        "darkorange" => 0xff8c00,
        "darkorchid" => 0x9932cc,
        "darkred" => 0x8b0000,
        "darksalmon" => 0xe9967a,
        "darkseagreen" => 0x8fbc8f,
        "darkslateblue" => 0x483d8b,
        "darkslategray" => 0x2f4f4f,
        "darkturquoise" => 0x00ced1,
        "darkviolet" => 0x9400d3,
        "deeppink" => 0xff1493,
        "deepskyblue" => 0x00bfff,
        "dimgray" => 0x696969,
        "dodgerblue" => 0x1e90ff,
        "firebrick" => 0xb22222,
        "floralwhite" => 0xfffaf0,
        "forestgreen" => 0x228b22,
        "fuchsia" | "magenta" => 0xff00ff,
        "gainsboro" => 0xdcdcdc,
        "ghostwhite" => 0xf8f8ff,
        "gold" => 0xffd700,
        "goldenrod" => 0xdaa520,
        "gray" => 0x808080,
        "green" => 0x008000,
        "greenyellow" => 0xadff2f,
        "honeydew" => 0xf0fff0,
        "hotpink" => 0xff69b4,
        "indianred" => 0xcd5c5c,
        "indigo" => 0x4b0082,
        "ivory" => 0xfffff0,
        "khaki" => 0xf0e68c,
        "lavender" => 0xe6e6fa,
        "lavenderblush" => 0xfff0f5,
        "lawngreen" => 0x7cfc00,
        "lemonchiffon" => 0xfffacd,
        "lightblue" => 0xadd8e6,
        "lightcoral" => 0xf08080,
        "lightcyan" => 0xe0ffff,
        "lightgoldenrodyellow" => 0xfafad2,
        "lightgray" => 0xd3d3d3,
        "lightgreen" => 0x90ee90,
        "lightpink" => 0xffb6c1,
        "lightsalmon" => 0xffa07a,
        "lightseagreen" => 0x20b2aa,
        "lightskyblue" => 0x87cefa,
        "lightslategray" => 0x778899,
        "lightsteelblue" => 0xb0c4de,
        "lightyellow" => 0xffffe0,
        "lime" => 0x00ff00,
        "limegreen" => 0x32cd32,
        "linen" => 0xfaf0e6,
        "maroon" => 0x800000,
        "mediumaquamarine" => 0x66cdaa,
        "mediumblue" => 0x0000cd,
        "mediumorchid" => 0xba55d3,
        "mediumpurple" => 0x9370db,
        "mediumseagreen" => 0x3cb371,
        "mediumslateblue" => 0x7b68ee,
        "mediumspringgreen" => 0x00fa9a,
        "mediumturquoise" => 0x48d1cc,
        "mediumvioletred" => 0xc71585,
        "midnightblue" => 0x191970,
        "mintcream" => 0xf5fffa,
        "mistyrose" => 0xffe4e1,
        "moccasin" => 0xffe4b5,
        "navajowhite" => 0xffdead,
        "navy" => 0x000080,
        "oldlace" => 0xfdf5e6,
        "olive" => 0x808000,
        "olivedrab" => 0x6b8e23,
        "orange" => 0xffa500,
        "orangered" => 0xff4500,
        "orchid" => 0xda70d6,
        "palegoldenrod" => 0xeee8aa,
        "palegreen" => 0x98fb98,
        "paleturquoise" => 0xafeeee,
        "palevioletred" => 0xdb7093,
        "papayawhip" => 0xffefd5,
        "peachpuff" => 0xffdab9,
        "peru" => 0xcd853f,
        "pink" => 0xffc0cb,
        "plum" => 0xdda0dd,
        "powderblue" => 0xb0e0e6,
        "purple" => 0x800080,
        "rebeccapurple" => 0x663399,
        "red" => 0xff0000,
        "rosybrown" => 0xbc8f8f,
        "royalblue" => 0x4169e1,
        "saddlebrown" => 0x8b4513,
        "salmon" => 0xfa8072,
        "sandybrown" => 0xf4a460,
        "seagreen" => 0x2e8b57,
        "seashell" => 0xfff5ee,
        "sienna" => 0xa0522d,
        "silver" => 0xc0c0c0,
        "skyblue" => 0x87ceeb,
        "slateblue" => 0x6a5acd,
        "slategray" => 0x708090,
        "snow" => 0xfffafa,
        "springgreen" => 0x00ff7f,
        "steelblue" => 0x4682b4,
        "tan" => 0xd2b48c,
        "teal" => 0x008080,
        "thistle" => 0xd8bfd8,
        "tomato" => 0xff6347,
        "turquoise" => 0x40e0d0,
        "violet" => 0xee82ee,
        "wheat" => 0xf5deb3,
        "white" => 0xffffff,
        "whitesmoke" => 0xf5f5f5,
        "yellow" => 0xffff00,
        "yellowgreen" => 0x9acd32,
        _ => return None,
    })
}

/// Element `n` as it's written, for telling a model which one a person means: at most `max`
/// characters, with … for long styles, scripts, drawings and data in it and for what doesn't fit.
pub(crate) fn snippet(html: &str, n: usize, max: usize) -> Option<String> {
    const LONG: usize = 200;
    let Element { open, inside, end, .. } = element(html, n)?;
    let mut out = String::new();
    // The outermost open drawing: how many more are open in it, and where its inside starts here
    // and in the source.
    let mut drawing: Option<(usize, usize, usize)> = None;
    for p in std::iter::once(open).chain(inside.take_while(|p| p.start < end)) {
        let (text, svg) = (p.text(html), p.is(html, "svg"));
        match p.kind {
            Kind::Raw if text.len() > LONG => {
                out.push('…');
                continue;
            }
            Kind::Close if svg => {
                drawing = match drawing {
                    Some((0, here, from)) => {
                        if p.start - from > LONG {
                            out.truncate(here);
                            out.push('…');
                        }
                        None
                    }
                    more => more.map(|(depth, here, from)| (depth - 1, here, from)),
                }
            }
            _ => {}
        }
        out.push_str(text);
        if p.kind == Kind::Open && svg && !p.bare {
            drawing = Some(drawing.map_or((0, out.len(), p.end), |(depth, here, from)| (depth + 1, here, from)));
        }
    }
    Some(clip(&without_data(&out), max))
}

/// `text` without what long `data:` addresses hold.
fn without_data(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("data:") {
        out.push_str(&rest[..at]);
        let data = &rest[at..];
        let end =
            data.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '<' | '>')).unwrap_or(data.len());
        if end > 120 {
            out.push_str(&data[..data.find(',').map(|comma| comma + 1).filter(|kept| *kept < 100).unwrap_or(5)]);
            out.push('…');
        } else {
            out.push_str(&data[..end]);
        }
        rest = &data[end..];
    }
    out + rest
}

/// What's on the page, for a model that asks: its parts, headings, links and buttons with their
/// words, one on each line and parts further in for what's inside them. At most `max` characters,
/// and empty for a page with none of these.
pub(crate) fn outline(html: &str, max: usize) -> String {
    let mut out = String::new();
    let line = |out: &mut String, what: &str, words: &str| {
        let words = clip(&collapsed(words), 80);
        let _ = if words.is_empty() { writeln!(out, "{what}") } else { writeln!(out, "{what}: {words}") };
    };
    let mut walk = Walk::new(html);
    // The heading, link or button being read: how deep it is, how its line starts, its words, and
    // what it's called if it has none.
    let mut reading: Option<(usize, String, String, String)> = None;
    while out.len() <= max.saturating_mul(4) {
        let step = walk.step();
        if let Some((_, what, words, called)) =
            reading.take_if(|(depth, ..)| step.is_none_or(|(_, kept)| kept <= *depth))
        {
            line(&mut out, &what, if words.trim().is_empty() { &called } else { &words });
        }
        let Some((p, kept)) = step else { break };
        let name = p.name(html).to_ascii_lowercase();
        if let Some((_, _, words, _)) = reading.as_mut().filter(|(_, _, words, _)| words.len() < 1000) {
            match p.kind {
                Kind::Text if !p.foreign => words.push_str(&decode(p.text(html))),
                Kind::Open if name == "img" => words.push_str(&attr_value(html, &p, "alt").unwrap_or_default()),
                Kind::Open | Kind::Close if name == "br" || traits(&name) & WALL != 0 => words.push(' '),
                _ => {}
            }
        }
        if p.kind != Kind::Open || p.foreign {
            continue;
        }
        let value = |name: &str| attr_value(html, &p, name).filter(|v| !v.trim().is_empty());
        let is = traits(&name);
        let what = match name.as_str() {
            _ if is & (MARK | HEADING | BUTTON) != 0 => name.as_str(),
            "a" if attr(html, &p, "href").is_some() => "link",
            _ if walk.open.len() > kept
                && value("role").is_some_and(|role| role.trim().eq_ignore_ascii_case("button")) =>
            {
                "button"
            }
            _ => continue,
        };
        let what = format!(
            "{}{what}",
            "  ".repeat(walk.open[..kept].iter().filter(|open| open.is & MARK != 0).count().min(8))
        );
        let called = value("aria-label").or_else(|| value("title")).unwrap_or_default();
        if is & MARK != 0 {
            line(&mut out, &value("id").map_or(what.clone(), |id| format!("{what} #{}", clip(id.trim(), 40))), &called);
        } else if reading.is_none() {
            reading = Some((kept, what, String::new(), called));
        }
    }
    clip(out.trim_end(), max)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const FULL: &str = "<!doctype html>\n<html>\n<head><meta charset=utf-8><meta content='width=device-width' name=viewport></head>\n<body><p>x</p></body>\n</html>";

    const TUNED: &str = "<!doctype html><style>
/* theme */
:root, :host {
  --accent: #c2410c; /* main */
  --card-radius: 12px;
  --gap: 1.5rem !important;
  --fade: .6;
  --line: 1.5;
  --weight-title: 600;
  --fontBody: 'Inter', sans-serif;
  --shadow: 0 1px 2px rgba(0,0,0,.2);
  --tracking: -0.02em;
  --accent: blue;
  color: red;
}
@media (prefers-color-scheme: dark) { :root { --accent: #fff; --night: #000 } }
.dark, :root.dark { --dim: 1 }
html { --speed: 200ms }
</style>";

    fn count(html: &str) -> usize {
        starts(html).count()
    }

    #[test]
    fn every_start_tag_gets_its_number_and_nothing_else_changes() {
        assert_eq!(
            marked("<!DOCTYPE html>\r\n<HTML lang=en><body class='a>b'><img src=x/><br/></body></HTML>"),
            "<!DOCTYPE html>\r\n<HTML data-m=\"0\" lang=en><body data-m=\"1\" class='a>b'><img data-m=\"2\" src=x/><br data-m=\"3\"/></body></HTML>",
        );
        assert_eq!(marked("Grüße <b\n>é</b> 👍"), "Grüße <b data-m=\"0\"\n>é</b> 👍");
    }

    #[test]
    fn tags_in_scripts_styles_and_comments_are_only_letters() {
        let html = "<!-- <p> --><script>const t = `<div>${a < b}</div>`</script><style>a{content:\"<b>\"}</style><title><i></title><textarea><p></textarea><p>1 < 2 <3";
        let numbered = "<!-- <p> --><script data-m=\"0\">const t = `<div>${a < b}</div>`</script><style data-m=\"1\">a{content:\"<b>\"}</style>\
            <title data-m=\"2\"><i></title><textarea data-m=\"3\"><p></textarea><p data-m=\"4\">1 < 2 <3";
        assert_eq!(marked(html), numbered);
        for (html, n) in [
            ("<script><!-- <script>a</script> --></script><p>", 2),
            ("<script><!--></script><p>", 2),
            ("<script><!-- </script><p>", 2),
            ("<SCRIPT>'</scripts>'<b></Script ><p>", 2),
            ("<script/><p></script><p>", 2),
            ("<!--><p>", 1),
            ("<!---><p>", 1),
            ("<!-- a --!><p>", 1),
            ("<![CDATA[ <b> > ]]><p>", 1),
            ("<?xml version='1.0'?><p>", 1),
            ("<plaintext><p></plaintext><p>", 1),
        ] {
            assert_eq!(count(html), n, "{html}");
        }
    }

    #[test]
    fn drawings_have_rules_of_their_own() {
        for (html, n) in [
            (
                "<svg><style>a{}</style><title>T</title><path/><foreignObject><div><style><b></style></div></foreignObject></svg><p>",
                8,
            ),
            ("<svg><![CDATA[ <b> > ]]></svg><p>", 2),
            ("<svg/><style><b></style>", 2),
            // Never closed: the `div` ends it, so the style's text is a style's again.
            ("<svg><path><div><style><b></style></div>", 4),
            ("<div><svg><path></div><style><b></style>", 4),
        ] {
            assert_eq!(count(html), n, "{html}");
        }
    }

    #[test]
    fn our_number_comes_before_one_the_model_wrote() {
        assert_eq!(marked("<p data-m=\"9\">"), "<p data-m=\"0\" data-m=\"9\">");
        assert_eq!(marked("<p/data-m=9>"), "<p data-m=\"0\"/data-m=9>");
    }

    #[test]
    fn a_source_that_stops_midway_is_left_alone() {
        for html in [
            "",
            "<",
            "</",
            "</>",
            "<!",
            "<!-",
            "<!--",
            "<!-- <p>",
            "<p",
            "</p",
            "<p ",
            "<p a",
            "<p a=",
            "<p a=\"b>",
            "<p a='",
            "<3",
            "a < b",
            "\0",
            "é",
        ] {
            assert_eq!(marked(html), html);
        }
    }

    #[test]
    fn a_part_of_a_page_gets_a_page_around_it() {
        let page = whole("\n<h1>Tea &amp;\n <i>cake</i></h1><p>x</p>\n");
        assert_eq!(
            page,
            format!(
                "<!doctype html>\n<html>\n<head>\n{CHARSET}\n{VIEWPORT}\n<title>Tea &amp; cake</title>\n</head>\n<body>\n<h1>Tea &amp;\n <i>cake</i></h1><p>x</p>\n</body>\n</html>\n"
            ),
        );
        assert_eq!(title(&page).as_deref(), Some("Tea & cake"));
        assert_eq!(title(&whole("<button>Go</button>")).as_deref(), Some("Design"));
        assert_eq!(title(&whole("<title>Mine</title><h1>Other</h1>")).as_deref(), Some("Mine"));
        assert_eq!(
            whole("<body><p>x</p></body>"),
            format!("<!doctype html>\n{CHARSET}\n{VIEWPORT}\n<body><p>x</p></body>")
        );
        assert_eq!(whole(" \r\n"), "");
    }

    #[test]
    fn a_whole_page_only_gets_what_it_lacks() {
        for page in
            [FULL.to_owned(), format!("<!-- made by hand -->\n{FULL}\n\n"), format!("{FULL}<script>x()</script>")]
        {
            assert_eq!(whole(&page), page);
        }
        assert_eq!(whole(&format!("\u{feff}{FULL}")), FULL);
        assert_eq!(
            whole("<!doctype html><html lang=\"en\"><HEAD><title>x</title></HEAD><body></body></html>"),
            format!(
                "<!doctype html><html lang=\"en\"><HEAD>\n{CHARSET}\n{VIEWPORT}<title>x</title></HEAD><body></body></html>"
            ),
        );
        assert_eq!(whole("<!doctype html><p>x"), format!("<!doctype html>\n{CHARSET}\n{VIEWPORT}<p>x"));
        assert_eq!(
            whole("<html><meta http-equiv='Content-Type' content='text/html; charset=utf-8'><p>x"),
            format!("<html>\n{VIEWPORT}<meta http-equiv='Content-Type' content='text/html; charset=utf-8'><p>x"),
        );
        // One in a script isn't one.
        assert!(
            whole("<!doctype html><script>'<meta charset=x><meta name=viewport>'</script>")
                .starts_with(&format!("<!doctype html>\n{CHARSET}\n{VIEWPORT}<script>"))
        );
    }

    #[test]
    fn a_page_is_taken_out_of_the_answer_around_it() {
        assert_eq!(whole(&format!("Here it is:\n\n```html\n{FULL}\n```\n\nEnjoy.")), format!("{FULL}\n"));
        assert_eq!(whole(&format!("Sure, a `<html>` page:\n{FULL}\nIt has tabs.")), FULL);
        assert_eq!(whole(&format!("{FULL}\n```\nDone")), FULL);
        assert_eq!(whole(&format!("```HTML\r\n{FULL}")), FULL);
        assert!(
            whole("One button:\n````\n<button>Go</button>\n````\nBye").contains("<body>\n<button>Go</button>\n</body>")
        );
        // The page's own script writes a fence.
        let page = whole("```html\n<!doctype html><script>x = `\n```\n`</script></html>\n```\nBye");
        assert!(page.contains("x = `\n```\n`</script></html>") && !page.contains("Bye"), "{page}");
    }

    #[test]
    fn a_title_is_one_line_of_words() {
        assert_eq!(title("<title>\r\n  A &amp; B\r\n &#x2013; c </title>").as_deref(), Some("A & B – c"));
        assert_eq!(title("<svg><title>Icon</title></svg><TITLE>Page</TITLE>").as_deref(), Some("Page"));
        for html in
            ["", "<p>", "<title></title>", "<title> \n</title>", "<title>x", "<script>'<title>x</title>'</script>"]
        {
            assert_eq!(title(html), None, "{html}");
        }
    }

    #[test]
    fn what_comes_from_the_web_is_named_once() {
        let html = r##"<link rel="preconnect" href="https://fonts.googleapis.com"><link rel=stylesheet href="https://fonts.googleapis.com/css2?family=Inter&amp;display=swap">
<script src="//cdn.example.com/a.js"></script><a href="https://example.com">x</a><img src="data:image/png;base64,AA//BB">
<img srcset="a.png 1x, https://img.example.com/b.png 2x"><style>@import 'https://x.test/i.css'; .a{background:url( "http://y.test/p.png" )}
.b{background:url(//z.test/q.png)} /* url(https://no.test) */ .c{content:"url(https://no.test)"} .d{background:url(#g)}</style>
<div style="background:url(&quot;https://w.test/r.png&quot;)">https://no.test url(https://no.test)</div><script src="//cdn.example.com/a.js">"https://no.test"</script>"##;
        assert_eq!(
            outside(html),
            [
                "fonts.googleapis.com/css2?family=Inter&display=swap",
                "cdn.example.com/a.js",
                "img.example.com/b.png",
                "x.test/i.css",
                "y.test/p.png",
                "z.test/q.png",
                "w.test/r.png",
            ]
        );
        assert!(outside(FULL).is_empty());
        let many: String = (0..20).map(|n| format!("<img src='https://{n}.test/{}'>", "é".repeat(100))).collect();
        assert_eq!(outside(&many).iter().map(|url| url.chars().count()).collect::<Vec<_>>(), [60; 8]);
    }

    #[test]
    fn an_edit_is_for_the_one_place_it_names() {
        assert_eq!(edit("<p>a</p><p>b</p>", "<p>a</p>", "<h1>c</h1>").unwrap(), "<h1>c</h1><p>b</p>");
        assert_eq!(edit("é é ü", "ü", "x").unwrap(), "é é x");
        assert_eq!(
            edit("<b>x</b><b>x</b><b>x</b>", "<b>x</b>", "").unwrap_err(),
            "“<b>x</b>” is there 3 times; give more around it."
        );
        assert_eq!(edit("aaa", "aa", "b").unwrap_err(), "“aa” is there 2 times; give more around it.");
        assert_eq!(
            edit("<p>a</p>", "nope", "b").unwrap_err(),
            "“nope” isn't in the page; read it with board_read and copy exactly."
        );
        assert!(edit("<p>a</p>", " \n", "b").is_err() && edit("", "", "").is_err());
    }

    #[test]
    fn an_edit_forgives_other_spaces() {
        let html = "<div>\r\n    <p>Où  va</p>\r\n</div>\r\n<i></i>";
        assert_eq!(
            edit(html, "<div>\n  <p>Où va</p>\n</div>\n", "<div>\n  <p>Ici</p>\n</div>\n").unwrap(),
            "<div>\n  <p>Ici</p>\n</div>\r\n<i></i>"
        );
        assert_eq!(
            edit("<p>a  b</p><p>a\nb</p>", "a b", "c").unwrap_err(),
            "“a b” is there 2 times; give more around it."
        );
        assert!(edit("<p>a b</p>", "<p> a b", "c").is_err(), "a space where there is none is something else");
    }

    #[test]
    fn words_read_as_the_page_shows_them() {
        assert_eq!(
            words("<h1>\n  Hello <br> big&nbsp;&amp;\n world\n</h1>", 0).as_deref(),
            Some("Hello\nbig\u{a0}& world")
        );
        assert_eq!(words("<p>Hel<!-- x -->lo &unknown; &lt;b&gt;</p>", 0).as_deref(), Some("Hello &unknown; <b>"));
        assert_eq!(words("<pre>\na\n  b</pre>", 0).as_deref(), Some("a\n  b"));
        for (html, n, shown) in [
            ("<div><b>x</b></div>", 1, "x"),
            ("<ul><li>One<li>Two</ul>", 1, "One"),
            ("<ul><li>One<li>Two</ul>", 2, "Two"),
            ("<p>One<div>Two</div>", 0, "One"),
            ("<table><tr><td>a<td>b<tr><td>c</table>", 2, "a"),
            ("<table><tr><td>a<td>b<tr><td>c</table>", 3, "b"),
            ("<table><tr><td>a<td>b<tr><td>c</table>", 5, "c"),
            ("<select><option>a<option>b</select>", 1, "a"),
            ("<h1>Hi", 0, "Hi"),
            ("<H2>Hi</h3>there", 0, "Hi"),
        ] {
            assert_eq!(words(html, n).as_deref(), Some(shown), "{html} {n}");
        }
        for (html, n) in [
            ("<div><b>x</b></div>", 0),
            ("<p></p>", 0),
            ("<p> \n</p>", 0),
            ("<p><br></p>", 0),
            ("<br>x", 0),
            ("<script>x</script>", 0),
            ("<svg><style>x</style></svg>", 1),
            ("<title>x</title>", 0),
            ("<p>x</p>", 1),
            ("x", 0),
            ("<div>a</b>c</div>", 0),
            ("<svg><text><![CDATA[x]]></text></svg>", 1),
        ] {
            assert_eq!(words(html, n), None, "{html} {n}");
        }
    }

    #[test]
    fn changed_words_are_written_as_words() {
        let html = "<h1 class=a>\n  Hello\n</h1><p>x</p>";
        let changed = "<h1 class=a>\n  Tea &amp; &lt;b&gt;<br>cake\n</h1><p>x</p>";
        assert_eq!(set_words(html, 0, "Hello", "Tea & <b>\ncake").unwrap(), changed);
        assert_eq!(set_words(html, 0, "HEL LO", "Tea & <b>\r\ncake").unwrap(), changed, "shown in capitals");
        assert_eq!(words(changed, 0).as_deref(), Some("Tea & <b>\ncake"));
        assert_eq!(set_words(html, 0, "Hello", "Hello").unwrap(), html);
        assert_eq!(set_words("<p>x</p>", 0, "x", "").unwrap(), "<p></p>");
        assert_eq!(set_words("<svg><text> a </text></svg>", 1, "a", "b\nc").unwrap(), "<svg><text> b c </text></svg>");
        // As many line breaks as the new words have, wherever there were some.
        assert_eq!(set_words("<p> <br>One<br> </p>", 0, "One", "One\nTwo").unwrap(), "<p> One<br>Two </p>");
        // In a `pre` the page shows the space at the start, so it's part of the words.
        assert_eq!(set_words("<pre>\n  a\n  b\n</pre>", 0, "  a\n  b", " a\n  c").unwrap(), "<pre>\n a<br>  c\n</pre>");
    }

    #[test]
    fn words_a_script_wrote_stay_the_scripts() {
        assert_eq!(
            set_words("<b>0</b>", 0, "42", "43").unwrap_err(),
            "A script wrote these words, so they can't be changed here."
        );
        assert_eq!(set_words("<b>0</b>", 7, "0", "1").unwrap_err(), MADE);
        assert_eq!(
            set_words("<p>a <b>c</b></p>", 0, "a c", "b").unwrap_err(),
            "This holds more than words. Pick the words themselves."
        );
        assert_eq!(set_words("<p></p>", 0, "", "b").unwrap_err(), "There are no words here.");
    }

    #[test]
    fn a_style_is_the_one_that_counts() {
        let html = r#"<p style="color: red; background: url(&quot;a;b&quot;); /* color: x; */ Color: Blue">"#;
        assert_eq!(style(html, 0, "color").as_deref(), Some("Blue"));
        assert_eq!(style(html, 0, "BACKGROUND").as_deref(), Some("url(\"a;b\")"));
        assert_eq!(style("<p style='color: red !important; color: blue'>", 0, "color").as_deref(), Some("red"));
        assert_eq!(style("<p style=color:red style=color:blue>", 0, "color").as_deref(), Some("red"));
        assert_eq!(style("<p style='--A: 1'>", 0, "--a"), None);
        for html in ["<p>", "<p style>", "<p style='color'>", "<p style='color:'>", "<b></b>", "x"] {
            assert_eq!(style(html, 0, "color"), None, "{html}");
        }
    }

    #[test]
    fn a_style_is_changed_in_its_place() {
        for (html, prop, value, changed) in [
            ("<p style='color:red;margin:0' id=a>", "color", "#fff", "<p style='color:#fff;margin:0' id=a>"),
            ("<p style='color:red!important'>", "color", "blue", "<p style='color:blue!important'>"),
            (
                "<p style='color:red;margin:0' id=a>",
                "padding",
                "4px",
                "<p style='color:red;margin:0; padding: 4px' id=a>",
            ),
            ("<p style=\"color:red; \">", "padding", "4px", "<p style=\"color:red; padding: 4px \">"),
            (
                "<p style=\"font-family:&quot;A&quot;\">",
                "color",
                "red",
                "<p style=\"font-family:&quot;A&quot;; color: red\">",
            ),
            (
                "<p style='color:red'>",
                "font-family",
                "'Inter', serif",
                "<p style='color:red; font-family: &#39;Inter&#39;, serif'>",
            ),
            ("<p>", "font-family", "'Inter', serif", "<p style=\"font-family: 'Inter', serif\">"),
            ("<br/>", "color", "var(--accent)", "<br style=\"color: var(--accent)\"/>"),
            ("<a href=x>y</a>", "color", "red", "<a href=x style=\"color: red\">y</a>"),
            ("<p class=\"a\" >", "color", "red", "<p class=\"a\" style=\"color: red\" >"),
            ("<p style=color:red id=a>", "margin", "0 auto", "<p style=\"color:red; margin: 0 auto\" id=a>"),
            ("<p style id=a>", "color", "red", "<p style=\"color: red\" id=a>"),
        ] {
            assert_eq!(set_style(html, 0, prop, Some(value)).unwrap(), changed, "{html}");
            assert_eq!(style(changed, 0, prop).as_deref(), Some(value), "{changed}");
        }
    }

    #[test]
    fn a_style_taken_out_leaves_nothing_behind() {
        for (html, prop, changed) in [
            ("<p style=\"color:red; margin:0\">", "color", "<p style=\"margin:0\">"),
            ("<p style=\"color:red; margin:0\">", "margin", "<p style=\"color:red;\">"),
            ("<p style=\"color:red;margin:0;color:blue\">", "color", "<p style=\"margin:0;\">"),
            ("<p class=a style=\"color:red\">", "color", "<p class=a>"),
            ("<p style=\"color:red\" id=b>", "color", "<p id=b>"),
            ("<br class=a style=\"color:red\"/>", "color", "<br class=a />"),
            ("<p style='color:red' style='color:blue'>", "color", "<p style='' style='color:blue'>"),
            ("<p style='margin:0'>", "color", "<p style='margin:0'>"),
            ("<p>", "color", "<p>"),
        ] {
            assert_eq!(set_style(html, 0, prop, None).unwrap(), changed, "{html}");
        }
    }

    #[test]
    fn a_style_said_again_in_another_way_still_changes() {
        let set = |style: &str, prop: &str, to: &str| {
            set_style(&format!("<p style=\"{style}\">Hi"), 0, prop, Some(to)).unwrap()
        };
        assert_eq!(
            set("padding: 4px; padding-left: 9px", "padding", "8px"),
            "<p style=\"padding-left: 9px; padding: 8px\">Hi"
        );
        assert_eq!(
            set("font-size: 12px; font: 14px serif", "font-size", "20px"),
            "<p style=\"font: 14px serif; font-size: 20px\">Hi"
        );
        assert_eq!(
            set("padding-left: 9px; padding: 4px; color: red", "padding", "8px"),
            "<p style=\"padding-left: 9px; padding: 8px; color: red\">Hi"
        );
    }

    const LIST: &str = "<ul>\n  <li id=a>One <b>1</b></li>\n  <li>Two</li>\n  <li>Three\n</ul>\n<p>End</p>\n";

    #[test]
    fn an_element_taken_out_takes_its_line_along() {
        assert_eq!(remove(LIST, 1).unwrap(), "<ul>\n  <li>Two</li>\n  <li>Three\n</ul>\n<p>End</p>\n");
        assert_eq!(remove(LIST, 2).unwrap(), LIST.replace("<b>1</b>", ""));
        assert_eq!(remove(LIST, 0).unwrap(), "\n<p>End</p>\n");
        assert_eq!(remove("<pre>a\n<b>b</b>\nc</pre>", 1).unwrap(), "<pre>a\n\nc</pre>");
        assert_eq!(remove("<p>a\r\n<b>b</b>\r\nc</p>", 1).unwrap(), "<p>a\r\nc</p>");
        for page in ["<html><body><p>Hi", "<style>p{}</style>"] {
            assert!(remove(page, 0).is_err());
        }
        assert!(remove(LIST, 9).is_err());
    }

    #[test]
    fn a_copy_stands_after_the_first_as_it_does_after_what_came_before() {
        let (made, second) = copy(LIST, 1).unwrap();
        assert_eq!((made, second), (LIST.replace("  <li>Two", "  <li id=a>One <b>1</b></li>\n  <li>Two"), 3));
        // Nothing closes the last one but the list.
        let (made, second) = copy(LIST, 4).unwrap();
        assert!(made.contains("<li>Three\n</li>\n  <li>Three\n</li></ul>") && second == 5, "{made}");
        assert_eq!(copy("<div><i>a</div>", 1).unwrap(), ("<div><i>a</i><i>a</i></div>".into(), 2));
        assert_eq!(copy("<p><a>x</a> <a>y</a></p>", 1).unwrap().0, "<p><a>x</a> <a>x</a> <a>y</a></p>");
        assert_eq!(copy("<p><img src=a></p>", 1).unwrap().0, "<p><img src=a><img src=a></p>");
    }

    #[test]
    fn two_beside_each_other_trade_places() {
        let (later, at) = swap(LIST, 1, 3).unwrap();
        assert_eq!(
            (later.as_str(), at),
            ("<ul>\n  <li>Two</li>\n  <li id=a>One <b>1</b></li>\n  <li>Three\n</ul>\n<p>End</p>\n", 2)
        );
        assert_eq!(swap(&later, at, 1).unwrap(), (LIST.into(), 1));
        assert!(swap(LIST, 0, 1).is_err(), "one is in the other");
    }

    #[test]
    fn a_value_that_would_do_more_is_refused() {
        for value in [
            "",
            " ",
            "red\"",
            "red;x",
            "a}",
            "{a",
            "<b",
            "url(x)",
            "URL( x )",
            "expression(1)",
            "calc(1px",
            "1px)",
            "(]",
            "'a",
            "red !important",
            "a\\",
            "1px /* x",
            "a\nb",
            "a\0",
        ] {
            assert!(set_style("<p>", 0, "color", Some(value)).is_err(), "{value}");
            assert!(set_token(TUNED, "--accent", value).is_err(), "{value}");
        }
        for prop in ["", "color:x", "a b", "é", "x\""] {
            assert!(set_style("<p>", 0, prop, Some("red")).is_err(), "{prop}");
        }
        assert_eq!(set_style("<p>", 1, "color", Some("red")).unwrap_err(), MADE);
        // What the page left open would swallow it.
        assert!(set_style("<p style='margin: calc(1px'>", 0, "color", Some("red")).is_err());
    }

    #[test]
    fn a_page_is_tuned_by_what_its_root_declares() {
        let length =
            |number, unit: &str, min, max, step| TokenKind::Length { number, unit: unit.into(), min, max, step };
        let expected = [
            ("--accent", "Accent", "blue", TokenKind::Color),
            ("--card-radius", "Card radius", "12px", length(12.0, "px", 0.0, 36.0, 1.0)),
            ("--gap", "Gap", "1.5rem", length(1.5, "rem", 0.0, 4.5, 0.05)),
            ("--fade", "Fade", ".6", TokenKind::Number { min: 0.0, max: 1.0, step: 0.05 }),
            ("--line", "Line", "1.5", TokenKind::Number { min: 0.0, max: 4.5, step: 0.05 }),
            ("--weight-title", "Weight title", "600", TokenKind::Number { min: 100.0, max: 900.0, step: 100.0 }),
            ("--fontBody", "Font body", "'Inter', sans-serif", TokenKind::Font),
            ("--shadow", "Shadow", "0 1px 2px rgba(0,0,0,.2)", TokenKind::Other),
            ("--tracking", "Tracking", "-0.02em", length(-0.02, "em", -0.06, 0.06, 0.001)),
            ("--speed", "Speed", "200ms", length(200.0, "ms", 0.0, 600.0, 10.0)),
        ];
        let expected = expected.map(|(name, label, value, kind)| Token {
            name: name.into(),
            label: label.into(),
            value: value.into(),
            kind,
        });
        assert_eq!(tokens(TUNED), expected);
    }

    #[test]
    fn only_rules_that_always_count_are_tuned() {
        let names =
            |css: &str| tokens(&format!("<style>{css}</style>")).into_iter().map(|t| t.name).collect::<Vec<_>>();
        assert_eq!(
            names("@layer base, x; @layer base { :root { --a: 1px } .b { --no: 1px } } :ROOT/**/{ --b: 2px }"),
            ["--a", "--b"]
        );
        assert_eq!(names(":root{ --a:1px; &:hover{ --no:2px } --c:{x;y}; --d:3px }"), ["--a", "--c", "--d"]);
        assert_eq!(names(":root{ --a: url(data:image/png;base64,AA); --b: ; --c:1px; --a: 2px"), ["--a", "--c"]);
        assert_eq!(
            names("@supports (x) { :root { --no: 1px } } :root[data-theme=dark], .x { --no: 1px }"),
            Vec::<String>::new()
        );
        assert_eq!(
            names(&format!(":root{{{}}}", (0..30).map(|n| format!("--v{n}:1px;")).collect::<String>())).len(),
            24
        );
        assert!(tokens("<style media=print>:root{--a:1px}</style><svg><style>:root{--a:1px}</style></svg><script>':root{--a:1px}'</script>").is_empty());
        assert_eq!(tokens("<style media=screen>:root{--a:1px}").len(), 1);
    }

    #[test]
    fn a_property_given_twice_is_tuned_where_it_counts() {
        let page = "<style>:root{ --a:1px; --b:2px } :root{ --a:3px }</style>";
        assert_eq!(
            tokens(page).into_iter().map(|t| (t.name, t.value)).collect::<Vec<_>>(),
            [("--a".into(), "3px".into()), ("--b".into(), "2px".to_string())]
        );
        assert_eq!(set_token(page, "--a", "4px").unwrap(), page.replace("3px", "4px"));
    }

    #[test]
    fn a_page_takes_its_own_files_along() {
        let read = |url: &str| match url {
            "css/a.css" => Some(b"\xEF\xBB\xBFp{background:url(../e.png)} i{background:url('f.woff2')}".to_vec()),
            "css/../e.png" | "g.png" => Some(vec![0, 1, 2]),
            "css/f.woff2" => Some(vec![3]),
            "b.js" => Some(b"go()".to_vec()),
            "late.js" => Some(b"later()".to_vec()),
            "bad.js" => Some(b"'</script>'".to_vec()),
            _ => None,
        };
        let page = r#"<head><link media="print" rel=stylesheet href="css/a.css"><script src=b.js>old()</script><script defer src=late.js></script></head><body><img alt="x" src="g.png" width=4><script src=bad.js></script><script src=gone.js></script></body>"#;
        let whole = gathered(page, &read);
        assert_eq!(
            whole,
            concat!(
                "<head><style media=\"print\">\np{background:url(\"data:image/png;base64,AAEC\")} i{background:url(\"data:font/woff2;base64,Aw==\")}\n</style>",
                "<script>\ngo()\n</script><script></script></head><body><img alt=\"x\" src=\"data:image/png;base64,AAEC\" width=4>",
                "<script src=bad.js></script><script src=gone.js></script><script>\nlater()\n</script>\n</body>"
            )
        );
        assert_eq!(beside(&whole), ["bad.js", "gone.js"]);
        assert_eq!(gathered(&whole, &|_| None), whole);
    }

    #[test]
    fn files_next_to_a_page_are_told_from_the_web_and_from_what_is_in_it() {
        let page = r##"<link rel=stylesheet href="css/a.css"><script src="./b.js"></script><img src="data:image/png;base64,AA"><img src="https://x.dev/c.png"><svg><use href="#d"/></svg><style>p{background:url(e.png)}</style>"##;
        assert_eq!(beside(page), ["css/a.css", "./b.js", "e.png"]);
        assert_eq!(outside(page), ["x.dev/c.png"]);
        assert_eq!(beside(r#"<img src="//x.dev/a.png"><img src="\\x.dev\b.png"><img src="c.png">"#), ["c.png"]);
    }

    #[test]
    fn values_are_told_apart() {
        let huge = format!("{}px", "9".repeat(400));
        for (name, value, is) in [
            ("--x", "oklch(0.7 0.1 200)", TokenKind::Color),
            ("--x", "rebeccapurple", TokenKind::Color),
            (
                "--font-size",
                "16px",
                TokenKind::Length { number: 16.0, unit: "px".into(), min: 0.0, max: 48.0, step: 1.0 },
            ),
            ("--x", "1px", TokenKind::Length { number: 1.0, unit: "px".into(), min: 0.0, max: 3.0, step: 0.5 }),
            ("--x", "0px", TokenKind::Length { number: 0.0, unit: "px".into(), min: 0.0, max: 48.0, step: 1.0 }),
            ("--x", "40%", TokenKind::Length { number: 40.0, unit: "%".into(), min: 0.0, max: 100.0, step: 1.0 }),
            ("--x", "0.33", TokenKind::Number { min: 0.0, max: 1.0, step: 0.01 }),
            ("--opacity", "1", TokenKind::Number { min: 0.0, max: 1.0, step: 0.05 }),
            ("--x", "12", TokenKind::Number { min: 0.0, max: 36.0, step: 1.0 }),
            ("--font", "Georgia", TokenKind::Font),
            ("--body", "ui-rounded, x", TokenKind::Font),
            ("--font", "600 14px/1.5 Inter, sans-serif", TokenKind::Other),
            ("--font", "var(--body)", TokenKind::Other),
            ("--font-style", "italic", TokenKind::Other),
            ("--x", "calc(1px + 2px)", TokenKind::Other),
            ("--x", "4px 8px", TokenKind::Other),
            ("--x", "inf", TokenKind::Other),
            ("--x", huge.as_str(), TokenKind::Other),
        ] {
            assert_eq!(kind(name, value), is, "{name}: {value}");
        }
        for (name, is) in [
            ("--card-radius", "Card radius"),
            ("--cardRadius", "Card radius"),
            ("--UI_bg--x-", "UI bg x"),
            ("--élan", "Élan"),
            ("----", "----"),
        ] {
            assert_eq!(label(name), is);
        }
    }

    #[test]
    fn a_token_changes_where_it_is_declared() {
        // Given twice, the last one is the one a browser goes by.
        assert_eq!(
            set_token(TUNED, "--accent", " hsl(10 50% 50%) ").unwrap(),
            TUNED.replacen("--accent: blue", "--accent: hsl(10 50% 50%)", 1)
        );
        assert_eq!(set_token(TUNED, "--gap", "2rem").unwrap(), TUNED.replacen("1.5rem", "2rem", 1));
        assert_eq!(
            set_token("<style>:root{--a:/* x */1px/* y */}</style>", "--a", "2px").unwrap(),
            "<style>:root{--a:/* x */2px/* y */}</style>"
        );
        assert_eq!(
            set_token("<style>:root{--a:;--b: !important}</style>", "--b", "2px").unwrap(),
            "<style>:root{--a:;--b:2px !important}</style>"
        );
        assert_eq!(set_token(TUNED, "--night", "red").unwrap_err(), "--night isn't in this page.");
        assert!(set_token(TUNED, "--Accent", "red").is_err() && set_token("", "--a", "red").is_err());
    }

    #[test]
    fn colours_are_read_for_drawing() {
        for (value, is) in [
            ("#f80", [255, 136, 0]),
            (" #F80C ", [255, 136, 0]),
            ("#ff8800", [255, 136, 0]),
            ("#ff8800cc", [255, 136, 0]),
            ("rgb(1, 2, 3)", [1, 2, 3]),
            ("rgba(300,-5,3,.5)", [255, 0, 3]),
            ("rgb(100% 0% 50% / .5)", [255, 0, 128]),
            ("rgb(none 0 0)", [0, 0, 0]),
            ("hsl(120, 100%, 25%)", [0, 128, 0]),
            ("hsla(0.5turn 100% 50% / 1)", [0, 255, 255]),
            ("hsl(-120deg 100 50)", [0, 0, 255]),
            ("RebeccaPurple", [0x66, 0x33, 0x99]),
            ("lightgrey", [0xd3; 3]),
            ("oklch(1 0 0)", [255; 3]),
            ("oklch(0% 0 none)", [0; 3]),
        ] {
            assert_eq!(color(value), Some(is), "{value}");
        }
        let red = color("oklch(62.8% 0.2577 29.23deg)").unwrap();
        assert!(red[0] >= 253 && red[1] <= 3 && red[2] <= 3, "{red:?}");
        for value in [
            "",
            "#",
            "#12",
            "#ggg",
            "#é1",
            "rgb(1,2)",
            "rgb(1 2 3 4 5)",
            "rgb(1px 2 3)",
            "rgb(var(--x) 1 2)",
            "hsl(1 2 3",
            "transparent",
            "inf",
            "12px",
            "color-mix(in srgb, red, blue)",
        ] {
            assert_eq!(color(value), None, "{value}");
        }
    }

    #[test]
    fn a_snippet_is_the_element_from_end_to_end() {
        for (html, n, is) in [
            ("<div><p>a</p></div><p>b", 0, "<div><p>a</p></div>"),
            ("<div><p>a</p></div><p>b", 2, "<p>b"),
            ("<ul><li>One<li>Two</ul>", 1, "<li>One"),
            ("<ul><li>One<ul><li>Two</ul><li>Three</ul>", 1, "<li>One<ul><li>Two</ul>"),
            ("<dl><dt>a<dd><div>b</div><dt>c</dl>", 2, "<dd><div>b</div>"),
            ("<div><span>a</div><p>b</p>", 1, "<span>a"),
            ("<a href=1>x<a href=2>y</a>", 0, "<a href=1>x"),
            ("<span><div></span>x</div>y</span>z", 0, "<span><div></span>x</div>y</span>"),
            ("<div><table><tr><td></div>x</table></div>y", 0, "<div><table><tr><td></div>x</table></div>"),
            ("<head><title>x</title><body>y", 0, "<head><title>x</title>"),
            ("<br><p>x", 0, "<br>"),
            ("<svg><g><path/></g><circle/></svg>x", 1, "<g><path/></g>"),
            ("<svg><path><p>x", 0, "<svg><path>"),
            ("<div/>x</div>y", 0, "<div/>x</div>"),
        ] {
            assert_eq!(snippet(html, n, 500).as_deref(), Some(is), "{html} {n}");
        }
        assert_eq!(snippet("<p>x", 1, 500), None);
    }

    #[test]
    fn a_snippet_leaves_out_what_says_nothing() {
        let drawn = format!("<a><svg viewBox=\"0 0 1 1\"><svg><path d=\"{}\"/></svg></svg>Go</a>", "M0 0".repeat(100));
        assert_eq!(snippet(&drawn, 0, 500).unwrap(), "<a><svg viewBox=\"0 0 1 1\">…</svg>Go</a>");
        assert_eq!(
            snippet(&format!("<div><style>{}</style></div>", "a{}".repeat(100)), 0, 500).unwrap(),
            "<div><style>…</style></div>"
        );
        assert_eq!(
            snippet(&format!("<img src=\"data:image/png;base64,{}\" alt=x>", "A".repeat(500)), 0, 500).unwrap(),
            "<img src=\"data:image/png;base64,…\" alt=x>"
        );
        assert_eq!(snippet("<div><p>é</p></div>", 0, 10).unwrap(), "<div><p>é…");
        assert_eq!(snippet("<div><p>é</p></div>", 0, 19).unwrap(), "<div><p>é</p></div>");
        assert_eq!(snippet("<p>", 0, 0).unwrap(), "");
    }

    #[test]
    fn an_outline_names_the_parts_of_a_page() {
        let html = "<header><a href='/'>Home</a><button aria-label='Open menu'><svg><path/></svg></button></header><main id=top><h1>Tea\n <em>house</em></h1>\
            <section aria-label=Prices><h2>Cost</h2><a>no</a><p>no</p><div role=button>Buy<br>now</div></section></main><footer>x</footer>";
        assert_eq!(
            outline(html, 500),
            "header\n  link: Home\n  button: Open menu\nmain #top\n  h1: Tea house\n  section: Prices\n    h2: Cost\n    button: Buy now\nfooter"
        );
        assert_eq!(outline(html, 12), "header\n  li…");
        assert_eq!(outline("<h1>Hi", 500), "h1: Hi");
        assert_eq!(outline("<p>x</p>", 500), "");
        assert_eq!(outline(html, 0), "");
    }

    /// Everything there is, for what must only end without a panic.
    fn everything(html: &str, n: usize, text: &str) {
        let _ = (
            marked(html),
            whole(html),
            title(html),
            outside(html),
            edit(html, text, "x"),
            snippet(html, n, 50),
            outline(html, 200),
            color(text),
        );
        let _ = set_words(html, n, &words(html, n).unwrap_or_default(), text);
        let _ = (
            style(html, n, "color"),
            set_style(html, n, "color", Some("red")),
            set_style(html, n, "color", None),
            set_style(html, n, text, Some(text)),
        );
        let _ =
            (tokens(html), set_token(html, "--a", "1px"), set_token(html, text, text), kind(text, text), label(text));
    }

    /// Anything that looks back or ahead further each time would take minutes here.
    #[test]
    fn long_pages_are_read_once_through() {
        for part in [
            "<div>",
            "</div>",
            "<li>",
            "<p>",
            "<a><b>",
            "<br>",
            "<svg><foreignObject>",
            "</x>",
            "<!--",
            "<x ",
            "<p style=\"",
            "<title>",
            "<script><!--<script>",
            "\"",
            "'",
            "&",
            "&amp",
            "/*",
            "(",
            "{",
            "}",
            "url(",
            "url( \"",
            "@import ",
            "\\",
            "!",
            " ",
            "\n",
            "```\n",
            "```\n<p>",
            "data:",
            "--a:1;",
            "é",
        ] {
            let long = part.repeat(5_000);
            everything(&long, 2_499, part);
            everything(&format!("<style>:root{{--a:{long}"), 0, "--a");
            everything(&format!("<p style='{long}'>{long}"), 0, "a");
        }
    }

    const PARTS: &[&str] = &[
        "<",
        ">",
        "</",
        "/>",
        "<!--",
        "-->",
        "<p>",
        "</p>",
        "<div class=\"a\">",
        "</div>",
        "<li>",
        "<br>",
        "<h1>",
        "<a href=x>",
        "<button>",
        "<svg>",
        "</svg>",
        "<foreignObject>",
        "<title>",
        "</title>",
        "<textarea>",
        "<script>",
        "</script>",
        "<style>",
        "</style>",
        "<html>",
        "</html>",
        "<head>",
        "<body>",
        "<!doctype html>",
        "<![CDATA[",
        "]]>",
        ":root{",
        "@media x{",
        "@layer x{",
        "--a: 1px;",
        "--b:",
        "}",
        "{",
        " style=\"",
        " style='",
        "color: red",
        "<P STYLE='color:red;--b:2'>",
        "<p style=color:red>",
        "\"",
        "'",
        "url(",
        "(",
        ")",
        "/*",
        "*/",
        "&amp;",
        "&#x0;",
        "&",
        ";",
        "!important",
        "```html\n",
        "```\n",
        "`",
        "\\",
        "\r\n",
        "\n",
        "\0",
        "é",
        "👍",
        " ",
        "=",
        ":",
        "data:image/png;base64,",
        "words",
    ];

    fn page() -> impl Strategy<Value = String> {
        let part = prop_oneof![12 => prop::sample::select(PARTS).prop_map(String::from), 1 => any::<char>().prop_map(String::from)];
        prop::collection::vec(part, 0..40).prop_map(|parts| parts.concat())
    }

    proptest! {
        #[test]
        fn nothing_panics(html in page(), n in 0..12usize, text in page()) {
            everything(&html, n, &text);
        }

        #[test]
        fn pieces_follow_each_other_through_the_source(html in page()) {
            let mut at = 0;
            for p in Pieces::new(&html) {
                prop_assert!(p.start == at && p.end > at && html.is_char_boundary(p.end));
                at = p.end;
            }
            prop_assert_eq!(at, html.len());
        }

        #[test]
        fn marking_adds_numbers_and_nothing_else(html in page()) {
            let marked = marked(&html);
            prop_assert_eq!(count(&marked), count(&html));
            let back = (0..count(&html)).fold(marked, |back, n| back.replacen(&format!(" data-m=\"{n}\""), "", 1));
            prop_assert_eq!(back, html);
        }

        #[test]
        fn a_whole_page_stays_whole(html in page()) {
            let page = whole(&html);
            prop_assert_eq!(whole(&page), page);
        }

        #[test]
        fn an_edit_changes_what_it_names(before in page(), new in page(), after in page()) {
            prop_assert_eq!(edit(&format!("{before}[[here]]{after}"), "[[here]]", &new), Ok(format!("{before}{new}{after}")));
        }

        #[test]
        fn new_words_are_what_the_page_then_shows(text in page()) {
            let html = set_words("<i>a</i><p>\n old </p><i>b</i>", 1, "old", &text).unwrap();
            prop_assert!(html.starts_with("<i>a</i><p>\n ") && html.ends_with(" </p><i>b</i>"));
            let shown = text.replace("\r\n", "\n").split('\n').map(collapsed).collect::<Vec<_>>().join("\n");
            prop_assert_eq!(words(&html, 1).unwrap_or_default(), shown.trim_ascii());
        }

        #[test]
        fn new_words_stay_in_their_element(html in page(), n in 0..12usize, text in page()) {
            if let Some(was) = words(&html, n) {
                let new = set_words(&html, n, &was, &text).unwrap();
                let element = element(&html, n).unwrap();
                prop_assert!(new.starts_with(&html[..element.open.end]) && new.ends_with(&html[element.to..]));
            }
        }

        #[test]
        fn a_style_changes_only_its_tag(html in page(), n in 0..12usize) {
            let others = |html: &str| Pieces::new(html).map(|p| (p.kind, p.text(html).to_owned())).collect::<Vec<_>>();
            if let Ok(new) = set_style(&html, n, "color", Some("blue")) {
                let gone = set_style(&new, n, "color", None).unwrap();
                prop_assert_eq!(style(&new, n, "color"), Some("blue".to_owned()));
                prop_assert_eq!(style(&gone, n, "color"), None);
                for changed in [others(&new), others(&gone)] {
                    let before = others(&html);
                    prop_assert_eq!(before.len(), changed.len());
                    prop_assert!(before.iter().zip(&changed).filter(|(a, b)| a != b).count() <= 1);
                }
            }
        }

        #[test]
        fn whole_elements_come_and_go_and_leave_the_rest(html in page(), n in 0..12usize, other in 0..12usize) {
            if let Ok(made) = remove(&html, n) { prop_assert!(made.len() < html.len()); }
            if let Ok((made, second)) = copy(&html, n) {
                prop_assert!(second > n && second < count(&made));
                prop_assert_eq!(snippet(&made, n, 9_999), snippet(&made, second, 9_999));
            }
            if n != other && let Ok((made, at)) = swap(&html, n, other) {
                prop_assert_eq!((made.len(), snippet(&made, at, 9_999)), (html.len(), snippet(&html, n, 9_999)));
                prop_assert_eq!(count(&made), count(&html));
            }
        }

        #[test]
        fn a_token_changes_only_its_value(html in page()) {
            let html = format!("<style>:root{{--a:{html}");
            if let Some(token) = tokens(&html).first() {
                let new = set_token(&html, &token.name, "7px").unwrap();
                prop_assert_eq!(new.len() + token.value.len(), html.len() + 3);
                let now = tokens(&new);
                prop_assert_eq!((&now[0].name, now[0].value.as_str()), (&token.name, "7px"));
            }
        }
    }
}
