use super::*;

/// What a note shows: each part's mark and words.
fn shows(src: &str) -> Vec<String> {
    read(src)
        .parts
        .iter()
        .map(|p| {
            let mark = match &p.shape {
                Shape::Words => "",
                Shape::Beside(Mark::Dot) => "• ",
                Shape::Beside(Mark::Number(n)) => return format!("{n} {}", p.said.text),
                Shape::Beside(Mark::Tick { done: true, .. }) => "[done] ",
                Shape::Beside(Mark::Tick { .. }) => "[to do] ",
                Shape::Beside(Mark::Quote) => "> ",
                Shape::Code { .. } => "code: ",
                Shape::Rule => "rule",
            };
            if p.shape == Shape::Rule { mark.to_owned() } else { format!("{mark}{}", p.said.text) }
        })
        .collect()
}

/// The stretches of a note drawn as `ink`.
fn inked(src: &str, ink: Ink) -> Vec<String> {
    read(src)
        .parts
        .iter()
        .flat_map(|p| {
            p.said
                .inks
                .iter()
                .filter(|(_, i)| *i == ink)
                .map(|(r, _)| p.said.text[r.clone()].to_owned())
                .collect::<Vec<_>>()
        })
        .collect()
}

fn links(src: &str) -> Vec<(String, String)> {
    read(src)
        .parts
        .iter()
        .flat_map(|p| {
            p.said.links.iter().map(|(r, url)| (p.said.text[r.clone()].to_owned(), url.clone())).collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn marks_are_drawn_and_never_shown() {
    for (src, shown) in [
        ("", &[][..]),
        ("  \n\n", &[]),
        ("Buy milk", &["Buy milk"]),
        ("One\nTwo\n\nThree\n\n\n", &["One\nTwo\n\nThree"]),
        ("One\r\nTwo\rThree", &["One\nTwo\nThree"]),
        ("# Plan\nShip **it** *now*, `cargo run`", &["Plan\nShip it now, cargo run"]),
        ("## Plan ##", &["Plan"]),
        ("#hashtag and #1", &["#hashtag and #1"]),
        ("####### seven", &["####### seven"]),
        ("#", &["#"]),
        ("- one\n* two\n+ three", &["• one", "• two", "• three"]),
        ("  - deep\n\t- deeper", &["• deep", "• deeper"]),
        ("-no\n*no\n-", &["-no\n*no\n-"]),
        ("- ", &["-"]),
        ("1. one\n2) two\n1986. A year", &["1. one", "2) two", "1986. A year"]),
        ("1.5 litres\n12345678901. no", &["1.5 litres\n12345678901. no"]),
        (
            "- [ ] milk\n- [x] eggs\n[X] bread\n1. [ ] tea",
            &["[to do] milk", "[done] eggs", "[done] bread", "[to do] tea"],
        ),
        ("- [x](https://a.dev)", &["• x"]),
        ("- [y] no", &["• [y] no"]),
        ("> said\n>> twice", &["> said", "> twice"]),
        ("a\n---\nb\n* * *", &["a", "rule", "b", "rule"]),
        ("--", &["--"]),
        ("```rust\nlet a = *b*;\n\n# not a heading\n```\nafter", &["code: let a = *b*;\n\n# not a heading", "after"]),
        ("```\nnever closed\n- x", &["code: never closed\n- x"]),
        ("```\n```", &["code: "]),
        ("~~~\n```\n~~~", &["code: ```"]),
        ("```inline``` code", &["inline code"]),
        ("***both*** and **a *b* c**", &["both and a b c"]),
        ("snake_case_name and 2 * 3 * 4", &["snake_case_name and 2 * 3 * 4"]),
        ("**not closed and `not closed", &["**not closed and `not closed"]),
        (r"\*kept\* and C:\path", &[r"*kept* and C:\path"]),
        ("~~old~~ new", &["old new"]),
        ("``a ` b`` and ` c `", &["a ` b and c"]),
        ("[the docs](https://a.dev/x), <https://b.dev>", &["the docs, https://b.dev"]),
        ("![a cat](cat.png)", &["a cat"]),
        ("**![a cat](cat.png)** and [![b](b.png)](https://a.dev)", &["a cat and b"]),
        ("[](https://a.dev) and ![](cat.png)", &["[](https://a.dev) and ![](cat.png)"]),
        ("<b>kept</b> a < b", &["<b>kept</b> a < b"]),
        ("# **Bold** title", &["Bold title"]),
        ("مرحبا **بالعالم**\n你好 `世界` 👩‍👩‍👧‍👦", &["مرحبا بالعالم\n你好 世界 👩‍👩‍👧‍👦"]),
    ] {
        assert_eq!(shows(src), shown, "{src:?}");
    }
}

#[test]
fn words_are_drawn_as_their_marks_say() {
    let src = "# Plan **b**\n**strong** *slant* `chip` ~~gone~~ - [ ] text\n- [x] ticked **b**\n> quoted";
    assert_eq!(inked(src, Ink::Title(1)), ["Plan b"]);
    assert_eq!(inked(src, Ink::Strong), ["b", "strong", "b"]);
    assert_eq!(inked(src, Ink::Slant), ["slant"]);
    assert_eq!(inked(src, Ink::Chip), ["chip"]);
    assert_eq!(inked(src, Ink::Quiet), ["ticked b", "quoted"], "what's done is quieter");
    assert_eq!(read(src).parts[0].said.strikes.len(), 1);
}

#[test]
fn links_open_what_they_name() {
    let of = |src: &str| links(src).into_iter().map(|(said, url)| format!("{said} -> {url}")).collect::<Vec<_>>();
    assert_eq!(
        of("[docs](https://a.dev/x_y) and [mine](src/main.rs)"),
        ["docs -> https://a.dev/x_y", "mine -> src/main.rs"]
    );
    assert_eq!(
        of("See https://a.dev/a_b_(c), or (http://b.dev/?q=1&r=2)."),
        ["https://a.dev/a_b_(c) -> https://a.dev/a_b_(c)", "http://b.dev/?q=1&r=2 -> http://b.dev/?q=1&r=2"]
    );
    assert_eq!(
        of("**https://a.dev** `https://b.dev` <ada@example.com>"),
        ["ada@example.com -> mailto:ada@example.com", "https://a.dev -> https://a.dev"]
    );
    assert_eq!(of("[https://a.dev](https://b.dev)"), ["https://a.dev -> https://b.dev"], "one address, not two");
    assert!(of("https:// and xhttps://a.dev and http and [none]()").is_empty());
    assert_eq!(of("- https://a.dev/你好"), ["https://a.dev/你好 -> https://a.dev/你好"]);
}

#[test]
fn a_tick_knows_its_place() {
    let src = "é\n  - [ ] milk\n- [x] eggs";
    let at: Vec<&str> = read(src)
        .parts
        .iter()
        .filter_map(|p| match p.shape {
            Shape::Beside(Mark::Tick { at, .. }) => Some(&src[at..=at]),
            _ => None,
        })
        .collect();
    assert_eq!(at, [" ", "x"]);
}

#[test]
fn the_first_line_is_the_first_with_words() {
    let of = |src: &str| read(src).first_line().map(str::to_owned);
    assert_eq!(of("\n\n---\n# **Plan** for `Q3`\nmore").as_deref(), Some("Plan for Q3"));
    assert_eq!(of("- [ ] milk").as_deref(), Some("milk"));
    assert_eq!(of("```\nlet a;\n```").as_deref(), Some("let a;"));
    assert_eq!(of("***").as_deref(), Some("***"));
    assert_eq!(of("👍").as_deref(), Some("👍"));
    assert_eq!(of(" \n"), None);
}

#[test]
fn any_text_reads_and_measures() {
    // Every start of a source full of marks, cut anywhere, as it is while it's typed.
    let src = "# é **b\n- [ ] `c` ~~d~~\n```x\n**\n```\n> [l](u) ![i](p) \\* <a@b.co>\n1. https://a.dev/(x\n\t* *k*_j_";
    for (end, _) in src.char_indices() {
        for start in src.char_indices().map(|(i, _)| i).filter(|i| *i <= end).step_by(7) {
            let part = &src[start..end];
            assert!(height(part, 96.0).is_finite());
            let source = Source::read(part);
            let shown = source.said(0..part.len(), |_| true);
            for r in shown.inks.iter().map(|(r, _)| r).chain(&shown.strikes).chain(shown.links.iter().map(|(r, _)| r)) {
                assert!(shown.text.get(r.clone()).is_some(), "{part:?} {r:?}");
            }
            assert!(source.hidden.windows(2).all(|w| w[0].at.end <= w[1].at.start), "{part:?} {:?}", source.hidden);
        }
    }
}

#[test]
fn a_fence_shows_only_while_its_code_is_written() {
    /// What isn't shown with the caret at `|`.
    fn hidden(said: &str) -> Vec<String> {
        let at = said.find('|').unwrap();
        let mut edit = TextEdit::new(said.replace('|', ""));
        edit.set_selection(at, at);
        let page = Page::new(&edit, 200.0);
        // Code with no line at all is read as if it had one.
        if !edit.text.contains("```\n```") {
            assert_eq!(page.tall(), height(&edit.text, 200.0), "{said:?} is as tall as it's read");
        }
        page.hidden(&page.source).map(|r| edit.text[r].to_owned()).collect()
    }
    for (said, gone) in [
        ("|a\n```rust\nlet b;\n```\nc", &["```rust", "```"][..]),
        ("a\n```rust\nlet b;\n```\n|c", &["```rust", "```"]),
        ("a\n|```rust\nlet b;\n```\nc", &[]),
        ("a\n```rust\nlet |b;\n```\nc", &[]),
        ("a\n```rust\nlet b;\n```|\nc", &[]),
        ("|a\n```\n```", &["```", "```"]),
        ("a\n```\n|\n```", &[]),
        ("|a\n~~~\n```\n~~~\n```\nx\n```", &["~~~", "~~~", "```", "```"]),
    ] {
        assert_eq!(hidden(said), gone, "{said:?}");
    }
}
