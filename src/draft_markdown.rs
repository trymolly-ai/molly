//! Display-only Markdown for the shared draft editor, and for the messages it sent.
use std::borrow::Cow;
use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use rune::{El, Span, TextEdit};
use rune_kit::TextArea;

use crate::theme::MollyColors;

#[derive(Default)]
struct Decorations {
    spans: Vec<Span>,
    conceal: Vec<Range<usize>>,
    strikes: Vec<Range<usize>>,
}

pub(crate) fn apply(editor: TextArea, edit: &TextEdit, enabled: bool, mc: &MollyColors) -> TextArea {
    if !enabled || edit.is_composing() || edit.text.is_empty() {
        return editor;
    }
    let Decorations { spans, conceal, strikes } = decorations(edit, false, mc);
    editor.spans(spans).conceal(conceal).strikes(strikes)
}

/// `e`, a text that shows `body` as it was written, with its Markdown drawn. Code always is;
/// `rich` draws the rest as the editor would have. What's copied keeps its marks.
pub(crate) fn drawn(e: El, body: &str, rich: bool, mc: &MollyColors) -> El {
    if !rich && !body.contains('`') {
        return e;
    }
    let Decorations { spans, conceal, strikes } = decorations(&TextEdit::new(body), !rich, mc);
    e.spans(spans).conceal(conceal).strikes(strikes.into_iter().map(|r| (r.start, r.end, None)))
}

/// A message in parts: its words, and the code blocks among them with their language.
#[derive(Debug, PartialEq)]
pub(crate) enum Part<'a> {
    Words(&'a str),
    Code(&'a str, String),
}

pub(crate) fn parts(body: &str) -> Vec<Part<'_>> {
    use pulldown_cmark::CodeBlockKind::Fenced;
    if !body.contains("```") {
        return vec![Part::Words(body)];
    }
    let mut out = Vec::new();
    let (mut at, mut depth) = (0, 0usize);
    let mut open: Option<(Range<usize>, String, Range<usize>)> = None;
    for (event, range) in Parser::new_ext(body, Options::empty()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(Fenced(info))) if depth == 0 => {
                let lang = info.split_whitespace().next().unwrap_or_default().to_owned();
                open = Some((range.clone(), lang, range.end..range.start));
                depth += 1;
            }
            Event::Text(_) => {
                if let Some((_, _, code)) = &mut open {
                    *code = code.start.min(range.start)..code.end.max(range.end);
                }
            }
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                let Some((block, lang, code)) = open.take_if(|_| depth == 0) else { continue };
                let code = body.get(code).unwrap_or_default().trim_end_matches('\n');
                if code.trim().is_empty() {
                    continue;
                }
                out.push(Part::Words(&body[at..block.start]));
                out.push(Part::Code(code, lang));
                at = block.end;
            }
            _ => {}
        }
    }
    out.push(Part::Words(&body[at..]));
    for part in &mut out {
        if let Part::Words(words) = part {
            *words = words.trim_matches('\n');
        }
    }
    out.retain(|part| !matches!(part, Part::Words(words) if words.trim().is_empty()));
    out
}

/// `only_code` leaves everything but code as it's written.
fn decorations(edit: &TextEdit, only_code: bool, mc: &MollyColors) -> Decorations {
    let src = edit.text.as_str();
    let mut out = Decorations::default();
    let selection = edit.anchor.min(edit.focus)..edit.anchor.max(edit.focus);
    let mut decorate = |out: &mut Decorations, outer: Range<usize>, inner: Range<usize>, style: Style| {
        if only_code && !matches!(style, Style::Code) {
            return;
        }
        if inner.is_empty() || !src.is_char_boundary(inner.start) || !src.is_char_boundary(inner.end) {
            return;
        }
        let span = Span::new(inner.start, inner.end);
        match style {
            Style::Bold => out.spans.push(span.bold()),
            Style::Italic => out.spans.push(span.italic()),
            Style::Code => out.spans.push(span.mono().bg(mc.code_chip, 0.0)),
            Style::Math => out.spans.push(span.mono()),
            Style::Heading => out.spans.push(span.bold().size(16.0)),
            Style::Link => out.spans.push(span.color(mc.link).underline(mc.link)),
            Style::Strike => out.strikes.push(inner.clone()),
        }
        // Leave the syntax editable wherever the selection touches it.
        if !edit.focused || selection.end < outer.start || selection.start > outer.end {
            if outer.start < inner.start {
                out.conceal.push(outer.start..inner.start);
            }
            if inner.end < outer.end {
                out.conceal.push(inner.end..outer.end);
            }
        }
    };
    let math = if only_code { Vec::new() } else { rune_kit::markdown::math_delimiters(src) };
    let parse = if math.is_empty() {
        Cow::Borrowed(src)
    } else {
        let mut masked = src.as_bytes().to_vec();
        for [open, close] in &math {
            decorate(&mut out, open.start..close.end, open.end..close.start, Style::Math);
            for byte in &mut masked[open.start..close.end] {
                if !byte.is_ascii_whitespace() {
                    *byte = b'x';
                }
            }
        }
        Cow::Owned(String::from_utf8(masked).expect("masked source preserves UTF-8"))
    };
    let mut link: Option<(Range<usize>, LinkType, usize)> = None;
    for (event, range) in
        Parser::new_ext(&parse, Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES).into_offset_iter()
    {
        if let Some((_, _, end)) = &mut link
            && !matches!(event, Event::End(TagEnd::Link))
        {
            *end = (*end).max(range.end);
        }
        match event {
            Event::Start(Tag::Strong) => paired(&mut out, &mut decorate, range, 2, Style::Bold),
            Event::Start(Tag::Emphasis) => paired(&mut out, &mut decorate, range, 1, Style::Italic),
            Event::Start(Tag::Strikethrough) => {
                let n = if src[range.clone()].starts_with("~~") { 2 } else { 1 };
                paired(&mut out, &mut decorate, range, n, Style::Strike);
            }
            Event::Code(_) => {
                let content = &src[range.clone()];
                let n = content.bytes().take_while(|&b| b == b'`').count();
                if let Some(body) = content.get(n..content.len().saturating_sub(n)) {
                    let trim = usize::from(
                        body.starts_with([' ', '\n']) && body.ends_with([' ', '\n']) && !body.trim().is_empty(),
                    );
                    paired(&mut out, &mut decorate, range, n + trim, Style::Code);
                }
            }
            Event::Start(Tag::Heading { .. }) => {
                let raw = src[range.clone()].trim_end_matches(['\n', '\r']);
                let depth = raw.bytes().take_while(|&b| b == b'#').count();
                let body = if depth != 0 {
                    let rest = raw[depth..].trim_start();
                    let end = rest.trim_end();
                    let content = end.trim_end_matches('#');
                    if content.ends_with([' ', '\t']) { content.trim_end() } else { end }
                } else {
                    raw.rsplit_once('\n').map_or(raw, |(body, _)| body.trim_end())
                };
                let start = if depth == 0 {
                    range.start
                } else {
                    range.start + depth + raw[depth..].len() - raw[depth..].trim_start().len()
                };
                decorate(&mut out, range.start..range.start + raw.len(), start..start + body.len(), Style::Heading);
            }
            Event::Start(Tag::Link { link_type, .. }) => link = Some((range.clone(), link_type, range.start + 1)),
            Event::End(TagEnd::Link) => {
                let Some((outer, kind, label_end)) = link.take() else { continue };
                if matches!(kind, LinkType::Autolink | LinkType::Email) {
                    paired(&mut out, &mut decorate, outer, 1, Style::Link);
                } else if src[outer.clone()].starts_with('[')
                    && let Some(close) = src.get(label_end..outer.end).and_then(|s| s.find(']'))
                {
                    decorate(&mut out, outer.clone(), outer.start + 1..label_end + close, Style::Link);
                }
            }
            _ => {}
        }
    }
    out.spans.sort_by_key(|s| (s.start, s.end));
    out.conceal.sort_unstable_by_key(|r| r.start);
    out
}

#[derive(Clone, Copy)]
enum Style {
    Bold,
    Italic,
    Code,
    Math,
    Heading,
    Link,
    Strike,
}

fn paired(
    out: &mut Decorations,
    decorate: &mut impl FnMut(&mut Decorations, Range<usize>, Range<usize>, Style),
    range: Range<usize>,
    n: usize,
    style: Style,
) {
    if range.len() > 2 * n {
        decorate(out, range.clone(), range.start + n..range.end - n, style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_its_words_and_its_code_blocks() {
        let words = Part::Words;
        assert_eq!(parts("Why `a` * b?"), [words("Why `a` * b?")]);
        assert_eq!(
            parts("Fix this:\n\n```rust\nfn a() {\n\n    b()\n}\n```\nand *that*"),
            [words("Fix this:"), Part::Code("fn a() {\n\n    b()\n}", "rust".into()), words("and *that*"),]
        );
        // A fence that was never closed runs to the end, as it does in an answer.
        assert_eq!(parts("```\n日本\n"), [Part::Code("日本", String::new())]);
        // One inside a list, or with nothing in it, stays as it was written.
        assert_eq!(parts("- a\n  ```\n  b\n  ```"), [words("- a\n  ```\n  b\n  ```")]);
        assert_eq!(parts("```\n```"), [words("```\n```")]);
    }

    #[test]
    fn a_plain_message_only_has_its_code_drawn() {
        let mc = crate::theme::colors(true);
        let d = decorations(&TextEdit::new("**two** `a_b` ~~x~~ $y$"), true, &mc);
        assert_eq!(d.conceal, [8..9, 12..13]);
        assert_eq!((d.spans.len(), d.strikes.len()), (1, 0));
    }

    #[test]
    fn decorations_preserve_raw_markdown_and_utf8_byte_offsets() {
        let src = "# Résumé ##\n\n***étoile***, ` 日本語 `, [**café**](https://example.com/a(b)), ~~été~~, $x^2$, \\(α\\).\n\n\\[β^2\\]";
        let edit = TextEdit::new(src);
        let mc = crate::theme::colors(true);
        let d = decorations(&edit, false, &mc);
        assert_eq!(edit.text, src);
        for r in d.conceal.iter().chain(&d.strikes) {
            assert!(r.start < r.end && src.get(r.clone()).is_some());
        }
        let styled = |body, test: fn(&Span) -> bool| {
            d.spans
                .iter()
                .any(|s| test(s) && src.get(s.start as usize..s.end as usize).is_some_and(|text| text == body))
        };
        assert!(styled("Résumé", |s| s.size.is_some()));
        assert!(styled("**étoile**", |s| s.italic));
        assert!(styled("étoile", |s| s.weight.is_some()));
        assert!(styled("日本語", |s| s.mono && s.bg.is_some()));
        assert!(styled("**café**", |s| s.underline.is_some()));
        assert!(styled("x^2", |s| s.mono));
        assert!(styled("α", |s| s.mono));
        assert!(styled("β^2", |s| s.mono));
        assert_eq!(d.strikes.iter().map(|r| &src[r.clone()]).collect::<Vec<_>>(), ["été"]);
        assert!(d.spans.iter().all(|s| src.get(s.start as usize..s.end as usize).is_some()));
        let mut visible = String::new();
        let mut at = 0;
        for r in &d.conceal {
            if r.start > at {
                visible.push_str(&src[at..r.start]);
            }
            at = at.max(r.end);
        }
        visible.push_str(&src[at..]);
        assert_eq!(visible, "Résumé\n\nétoile, 日本語, café, été, x^2, α.\n\nβ^2");
    }

    #[test]
    fn unfinished_syntax_and_currencies_stay_raw_and_selected_markers_remain_editable() {
        let mc = crate::theme::colors(false);
        for src in ["", "open **café", "It costs $5 and $10.", "`not closed", "\\(not closed", "    **code** $x$"] {
            let d = decorations(&TextEdit::new(src), false, &mc);
            assert!(d.spans.is_empty() && d.conceal.is_empty() && d.strikes.is_empty(), "{src}");
        }
        let mut edit = TextEdit::new("**é** & *ö*");
        edit.focused = true;
        edit.set_selection(2, 4);
        let d = decorations(&edit, false, &mc);
        assert_eq!(d.spans.len(), 2);
        assert_eq!(d.conceal, [9..10, 12..13]);
        assert_eq!((edit.anchor, edit.focus), (2, 4));
        assert_eq!(edit.text, "**é** & *ö*");
    }
}
