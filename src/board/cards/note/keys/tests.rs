use rune::Mods;

use super::*;

/// A field from what it says, with `|` where the caret is, or `‹` and `›` around what's picked.
fn field(shown: &str) -> TextEdit {
    let at = |c: char| {
        shown.replace(['|', '‹', '›'].into_iter().filter(|o| *o != c).collect::<Vec<_>>().as_slice(), "").find(c)
    };
    let caret = at('|').unwrap_or_default();
    let (from, to) = (at('‹').unwrap_or(caret), at('›').unwrap_or(caret));
    let mut edit = TextEdit::new(shown.replace(['|', '‹', '›'], ""));
    edit.set_selection(from, to);
    edit
}

fn shown(edit: &TextEdit) -> String {
    let (from, to) = edit.range();
    let text = &edit.text;
    if from == to {
        return format!("{}|{}", &text[..from], &text[from..]);
    }
    format!("{}‹{}›{}", &text[..from], &text[from..to], &text[to..])
}

fn bare(key: Key) -> KeyEvent {
    KeyEvent { key, mods: Mods::default() }
}

fn chord(c: char, shift: bool) -> KeyEvent {
    KeyEvent {
        key: Key::Command(c),
        mods: Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), shift, ..Mods::default() },
    }
}

/// Presses `ev` in each field, and checks what it says then. `None`: the key is any field's.
fn check(ev: &KeyEvent, cases: &[(&str, Option<&str>)]) {
    for (before, after) in cases {
        let mut edit = field(before);
        let took = key(&mut edit, ev);
        assert_eq!(took.then(|| shown(&edit)).as_deref(), *after, "{ev:?} in {before:?}");
        if !took {
            continue;
        }
        // One step back is where it began.
        let (steps, _) = edit.history_len();
        assert!(steps <= 1, "{before:?} took {steps} steps");
        if steps == 1 {
            edit.undo();
        }
        assert_eq!(edit.text, field(before).text, "undone from {before:?}");
    }
}

#[test]
fn a_list_goes_on_in_the_next_line() {
    check(
        &bare(Key::Enter),
        &[
            ("- milk|", Some("- milk\n- |")),
            ("* milk|\n* eggs", Some("* milk\n* |\n* eggs")),
            ("  - [x] milk|", Some("  - [x] milk\n  - [ ] |")),
            ("[X] milk|", Some("[X] milk\n[ ] |")),
            ("> said|", Some("> said\n> |")),
            ("-   wide|", Some("-   wide\n-   |")),
            ("- milk| and eggs", Some("- milk\n- |and eggs")),
            ("- m‹il›k", Some("- m\n- |k")),
            ("- ‹milk\n- eggs› and tea", Some("- \n- |and tea")),
            ("- é 👩‍👩‍👧‍👦|", Some("- é 👩‍👩‍👧‍👦\n- |")),
            // Not a list, or not in its words yet.
            ("milk|", None),
            ("|- milk", Some("- \n- |milk")),
            ("-| milk", Some("- \n- |milk")),
            ("# Plan|", None),
            ("|", None),
            ("---|", None),
        ],
    );
}

#[test]
fn marks_end_with_their_line() {
    check(
        &bare(Key::Enter),
        &[
            ("- **milk|**", Some("- **milk**\n- |")),
            ("- **milk**|", Some("- **milk**\n- |")),
            ("**milk|**", Some("**milk**\n|")),
            ("- ***milk|***", Some("- ***milk***\n- |")),
            ("- **milk | and eggs**", Some("- **milk**\n- **|and eggs**")),
            ("~~milk| *and* eggs~~", Some("~~milk~~\n~~|*and* eggs~~")),
            ("- **a *b|c***", Some("- **a *b***\n- ***|c***")),
            ("**|milk**", Some("\n|**milk**")),
            ("- **|**", Some("|")),
            ("Buy **|**", Some("Buy \n|")),
            ("`a|b`", Some("`a`\n`|b`")),
            ("**milk**|", None),
        ],
    );
}

#[test]
fn an_item_without_words_ends_the_list() {
    check(
        &bare(Key::Enter),
        &[
            ("- milk\n- |", Some("- milk\n|")),
            ("- [ ] |", Some("|")),
            ("- [ ]|", Some("|")),
            ("> |", Some("|")),
            ("- milk\n    - |", Some("- milk\n- |")),
            ("1. a\n2. |\n\nafter", Some("1. a\n|\n\nafter")),
        ],
    );
}

#[test]
fn numbers_count_on() {
    check(
        &bare(Key::Enter),
        &[
            ("1. one|", Some("1. one\n2. |")),
            ("1) one|\n2) two\n3) three", Some("1) one\n2) |\n3) two\n4) three")),
            ("9. nine|\n10. ten", Some("9. nine\n10. |\n11. ten")),
            ("1. one|\n    1. under\n2. two", Some("1. one\n2. |\n    1. under\n3. two")),
            ("1. [x] one|", Some("1. [x] one\n2. [ ] |")),
            // Numbers someone chose are theirs.
            ("1986. Born|\n1990. Moved", Some("1986. Born\n1987. |\n1990. Moved")),
            ("1. one|\n1. one too", Some("1. one\n2. |\n1. one too")),
            ("1. one|\n\nText\n\n2. two", Some("1. one\n2. |\n\nText\n\n2. two")),
        ],
    );
}

#[test]
fn code_keeps_its_lead_and_nothing_else() {
    check(
        &bare(Key::Enter),
        &[
            ("```\n    let a;|", Some("```\n    let a;\n    |")),
            ("```\n\tlet a;|\n```", Some("```\n\tlet a;\n\t|\n```")),
            ("```\n- not a list|\n```", None),
            ("```|\n```", None),
            // It's closed when it's opened, and three times Return leaves it.
            ("a\n```rust|", Some("a\n```rust\n|\n```")),
            ("```|\nafter", Some("```\n|\n```\nafter")),
            ("``|`", None),
            ("```\nx\n|\n```", None),
            ("```\nx\n\n|\n```", Some("```\nx\n```\n|")),
            ("~~~\nx\n\n|\n~~~\nafter", Some("~~~\nx\n~~~\n|\nafter")),
            ("```\nx\n```\n- list|", Some("```\nx\n```\n- list\n- |")),
        ],
    );
    check(
        &bare(Key::Text("`".into())),
        &[
            ("```\nx\n``|\n```\nafter", Some("```\nx\n```|\nafter")),
            ("```\nx\n`|\n```", None),
            ("```\nx\n``|", None),
            ("``|", None),
        ],
    );
    check(
        &bare(Key::Down),
        &[
            ("```\nx\n|```", Some("```\nx\n```\n|")),
            ("```\nx|\n```", None),
            ("```\nx\n```|\nafter", None),
            ("x|", None),
            ("|", None),
        ],
    );
    check(
        &bare(Key::Tab),
        &[
            ("```\n- x\n- a|\n```", Some("```\n- x\n- a    |\n```")),
            ("```\n|let a;\n```", Some("```\n    |let a;\n```")),
        ],
    );
    check(
        &KeyEvent { key: Key::Tab, mods: Mods { shift: true, ..Mods::default() } },
        &[
            ("```\n      let a|;\n```", Some("```\n  let a|;\n```")),
            ("```\n\t\tlet a|;\n```", Some("```\n\tlet a|;\n```")),
            ("```\n|let a;\n```", Some("```\n|let a;\n```")),
        ],
    );
    check(&chord('b', false), &[("```\nlet ‹a›;\n```", Some("```\nlet ‹a›;\n```"))]);
}

#[test]
fn tab_puts_an_item_under_the_one_above() {
    check(
        &bare(Key::Tab),
        &[
            ("- a\n- b|", Some("- a\n    - b|")),
            ("- a\n- |b", Some("- a\n    - |b")),
            ("- a\n|- b", Some("- a\n    - |b")),
            ("- a\n  - b\n- c|", Some("- a\n  - b\n  - c|")),
            ("- a\n\t- b\n\t- c|", Some("- a\n\t- b\n\t\t- c|")),
            ("- a\n- ‹b\n- c›", Some("- a\n    - ‹b\n    - c›")),
            // Nothing to go under, or under it already.
            ("- a|", Some("- a|")),
            ("- a\n    - b|", Some("- a\n    - b|")),
            ("Text\n- a|", Some("Text\n- a|")),
            // A note keeps Tab: what's typed next is still for it.
            ("plain|", Some("plain|")),
            ("1. a\n2. b|\n3. c", Some("1. a\n    1. b|\n2. c")),
            ("1. a\n    1. x\n2. b|\n3. c", Some("1. a\n    1. x\n    2. b|\n2. c")),
        ],
    );
    check(
        &KeyEvent { key: Key::Tab, mods: Mods { shift: true, ..Mods::default() } },
        &[
            ("- a\n    - b|", Some("- a\n- b|")),
            ("- a\n  - b|", Some("- a\n- b|")),
            ("- a\n\t- b|", Some("- a\n- b|")),
            ("- a\n    - b\n        - ‹c\n    - d›", Some("- a\n    - b\n    - ‹c\n- d›")),
            ("- a\n  - |", Some("- a\n- |")),
            ("1. a\n    1. b|\n    2. c\n2. d", Some("1. a\n2. b|\n    1. c\n3. d")),
            ("- a|", Some("- a|")),
            ("plain|", Some("plain|")),
        ],
    );
}

#[test]
fn backspace_takes_a_whole_mark() {
    check(
        &bare(Key::Backspace),
        &[
            ("- [ ] |milk", Some("|milk")),
            ("- |", Some("|")),
            ("a\n10. |b", Some("a\n|b")),
            ("- a\n    - |b", Some("- a\n- |b")),
            ("- m|ilk", None),
            ("|milk", None),
            ("- ‹milk›", None),
            ("a\n|b", None),
            // The caret is never in a mark for long.
            ("-| milk", Some("|milk")),
            ("```\n-| milk\n```", None),
        ],
    );
    let word = if cfg!(target_os = "macos") {
        Mods { alt: true, ..Mods::default() }
    } else {
        Mods { ctrl: true, ..Mods::default() }
    };
    check(
        &KeyEvent { key: Key::Backspace, mods: word },
        &[("above\n- |milk", Some("above\n|milk")), ("above\n- milk|", None)],
    );
}

#[test]
fn delete_brings_words_up_without_their_mark() {
    check(
        &bare(Key::Delete),
        &[
            ("- a|\n    - [ ] b", Some("- a|b")),
            ("a|\n> b\nc", Some("a|b\nc")),
            ("a|\nb", None),
            ("|\n- b", None),
            ("a|", None),
            ("a|b\n- c", None),
            ("a‹\n›- b", None),
            ("a|\n```\n- b\n```", None),
            ("```\na|\n- b\n```", None),
        ],
    );
}

#[test]
fn a_heading_begins_and_ends_like_an_item() {
    check(
        &bare(Key::Backspace),
        &[("a\n## |Plan", Some("a\n|Plan")), ("# |", Some("|")), ("#|", None), ("#hash|", None)],
    );
    check(&bare(Key::Enter), &[("# |", Some("|")), ("a\n# |Plan", Some("a\n\n# |Plan")), ("# Plan|", None)]);
    check(&bare(Key::Delete), &[("a|\n# Plan", Some("a|Plan"))]);
}

#[test]
fn return_ends_an_address() {
    check(
        &bare(Key::Enter),
        &[
            ("[a](https://b.dev|) c", Some("[a](https://b.dev)| c")),
            ("[a](|)", Some("[a]()|")),
            ("[a](b)| c", None),
            ("a](b|)", None),
            ("(b|)", None),
        ],
    );
}

#[test]
fn lines_become_what_theyre_made() {
    let to = |shown: &str, line: Line| {
        let mut edit = field(shown);
        let (from, to) = edit.range();
        let done = turned(&edit.text.clone(), from..to, line);
        apply(&mut edit, done);
        super::tests::shown(&edit)
    };
    assert_eq!(to("mi|lk", Line::Tick), "- [ ] mi|lk");
    assert_eq!(to("- [x] mi|lk", Line::Title(2)), "## mi|lk");
    assert_eq!(to("### mi|lk", Line::Plain), "mi|lk");
    assert_eq!(to("|", Line::Title(1)), "# |");
    assert_eq!(to("‹a\n\n- b\n    c›", Line::Number), "1. ‹a\n\n2. b\n    1. c›");
    assert_eq!(to("1. a\n2. |b\n3. c", Line::Plain), "1. a\n|b\n1. c");
    assert_eq!(to("‹a\n```\nb\n```\nc›", Line::Dot), "- ‹a\n```\nb\n```\n- c›");
    assert_eq!(line("- a\n\n- b", 0..8), Some(Line::Dot));
    assert_eq!(line("- a\nb", 0..5), None);
    assert_eq!(line("## a", 4..4), Some(Line::Title(2)));
    assert_eq!(line("", 0..0), Some(Line::Plain));
}

#[test]
fn a_box_is_typed_as_its_two_sides() {
    check(
        &bare(Key::Text(" ".into())),
        &[("[]|", Some("- [ ] |")), ("a\n  - []|", Some("a\n  - [ ] |")), ("a []|", None), ("[|]", None), ("|", None)],
    );
}

#[test]
fn words_are_made_bold_and_plain_again() {
    let bold = chord('b', false);
    check(
        &bold,
        &[
            ("‹milk› and eggs", Some("**‹milk›** and eggs")),
            ("**‹milk›** and eggs", Some("‹milk› and eggs")),
            ("‹**milk**› and eggs", Some("‹milk› and eggs")),
            ("‹ milk ›and eggs", Some(" **‹milk›** and eggs")),
            ("**milk and ‹eggs›**", Some("**milk and** ‹eggs›")),
            ("**milk ‹and› eggs**", Some("**milk** ‹and› **eggs**")),
            ("‹**milk** and eggs›", Some("**‹milk and eggs›**")),
            ("**mi‹lk** and› eggs", Some("**‹milk and›** eggs")),
            ("*‹milk›*", Some("***‹milk›***")),
            ("***‹milk›***", Some("*‹milk›*")),
            ("**a *b* ‹c›**", Some("a *b* ‹c›")),
            // Each line by itself, and no mark a line starts with.
            ("‹- milk\n\n- [ ] eggs\n# Tea›", Some("- **‹milk**\n\n- [ ] **eggs**\n# **Tea›**")),
            ("- **‹milk**\n- **eggs›**", Some("- ‹milk\n- eggs›")),
            ("‹  \n›", Some("‹  \n›")),
        ],
    );
    check(
        &chord('i', false),
        &[
            ("‹milk›", Some("*‹milk›*")),
            ("*‹milk›*", Some("‹milk›")),
            ("**‹milk›**", Some("***‹milk›***")),
            ("***‹milk›***", Some("**‹milk›**")),
            ("_‹milk›_", Some("‹milk›")),
        ],
    );
    check(
        &chord('x', true),
        &[("‹milk›", Some("~~‹milk›~~")), ("~~‹milk›~~", Some("‹milk›")), ("~‹milk›~", Some("‹milk›"))],
    );
    check(
        &chord('e', false),
        &[
            ("‹milk›", Some("`‹milk›`")),
            ("`‹milk›`", Some("‹milk›")),
            ("`` ‹mi`lk› ``", Some("‹mi`lk›")),
            ("‹mi`lk›", Some("‹mi`lk›")),
        ],
    );
}

#[test]
fn with_nothing_picked_the_next_words_are_bold() {
    let mut edit = field("Buy |");
    for (ev, says) in [
        (chord('b', false), "Buy **|**"),
        (chord('b', false), "Buy |"),
        (chord('b', false), "Buy **|**"),
        (chord('i', false), "Buy ***|***"),
        (chord('i', false), "Buy **|**"),
    ] {
        assert!(key(&mut edit, &ev));
        assert_eq!(shown(&edit), says);
    }
    edit.insert("milk");
    for says in ["Buy **milk**|", "Buy **milk|**"] {
        assert!(key(&mut edit, &chord('b', false)));
        assert_eq!(shown(&edit), says, "out of the marks and back in");
    }
    check(
        &chord('b', false),
        &[
            ("mi|lk", Some("**mi|lk**")),
            ("**mi|lk**", Some("mi|lk")),
            ("milk|", Some("milk**|**")),
            ("|milk", Some("**|**milk")),
        ],
    );
    assert_eq!(without_empty_marks("Buy ****", 6).as_deref(), Some("Buy "));
    assert_eq!(without_empty_marks("Buy ``", 5).as_deref(), Some("Buy "));
    assert_eq!(without_empty_marks("Buy **milk**", 10), None);
    assert_eq!(without_empty_marks("", 0), None);
}

#[test]
fn a_page_pasted_keeps_its_format() {
    let list = ("Tickets\nBags", "<ul><li><b>Tickets</b></li><li>Bags</li></ul>");
    let title = ("Trip\nFriday", "<h1>Trip</h1><p><b>Friday</b></p>");
    let code = ("let a;", "<pre><code>let a;</code></pre>");
    for (before, (pasted, html), after) in [
        ("|", list, Some("- **Tickets**\n- Bags|")),
        // An item takes the place of an empty one, as deep as it was.
        ("- One\n    - [ ] |", list, Some("- One\n    - **Tickets**\n    - Bags|")),
        ("Bring |", list, Some("Bring **Tickets**\n- Bags|")),
        ("Our |", title, Some("Our Trip\n**Friday**|")),
        ("See ‹this› now", ("a b", "<p>a <b>b</b></p>"), Some("See a **b**| now")),
        ("See |", code, Some("See \n```\nlet a;\n```|")),
        ("| after", code, Some("```\nlet a;\n```\n| after")),
        // Plain words are the field's to paste, and code takes no marks.
        ("|", ("Trip", "<p>Trip</p>"), None),
        ("```\n|\n```", list, None),
        ("- |", ("• Milk\n• Eggs", ""), Some("- Milk\n- Eggs|")),
    ] {
        let mut edit = field(before);
        let html = (!html.is_empty()).then_some(html);
        assert_eq!(paste(&mut edit, pasted, html).then(|| shown(&edit)).as_deref(), after, "{pasted:?} on {before:?}");
        if after.is_some() {
            edit.undo();
            assert_eq!(shown(&edit), before, "one step takes it back");
        }
    }
    let mut full = TextEdit::new("a".repeat(MAX_TEXT - 3));
    assert!(!paste(&mut full, "bold", Some("<b>bold</b>")), "what doesn't fit is cut by the field");
}

#[test]
fn a_link_broken_in_two_is_two_links() {
    check(
        &bare(Key::Enter),
        &[
            (
                "See [the |docs](https://a.dev/(x)) now",
                Some("See [the](https://a.dev/(x))\n[|docs](https://a.dev/(x)) now"),
            ),
            ("- [the| docs](https://a.dev)", Some("- [the](https://a.dev)\n- [|docs](https://a.dev)")),
            ("**[the |docs](https://a.dev)**", Some("**[the](https://a.dev)**\n**[|docs](https://a.dev)**")),
            // At either end of its words it stays whole.
            ("See [the docs|](https://a.dev) now", Some("See [the docs](https://a.dev)\n| now")),
            ("See [|the docs](https://a.dev)", Some("See \n|[the docs](https://a.dev)")),
        ],
    );
}

#[test]
fn words_become_links() {
    check(
        &chord('k', false),
        &[
            ("See ‹the docs› now", Some("See [the docs](|) now")),
            ("‹ docs ›", Some(" [docs](|) ")),
            ("See [the| docs](https://a.dev/(x)) now", Some("See [the docs](‹https://a.dev/(x)›) now")),
            // The command palette's, otherwise.
            ("See | the docs", None),
            ("‹a\nb›", None),
            ("‹see [a](https://a.dev)›", None),
        ],
    );
    for (before, pasted, after) in [
        ("See ‹the docs› now", " https://a.dev/x_(y)\n", Some("See [the docs](https://a.dev/x_(y))| now")),
        ("‹the docs›", "https://a.dev and more", None),
        ("‹the docs›", "https://a.dev/)(", None),
        ("‹the docs›", "a.dev", None),
        ("|the docs", "https://a.dev", None),
        ("‹https://b.dev›", "https://a.dev", None),
        ("```\n‹the docs›\n```", "https://a.dev", None),
    ] {
        let mut edit = field(before);
        assert_eq!(paste(&mut edit, pasted, None).then(|| shown(&edit)).as_deref(), after, "{pasted:?} on {before:?}");
    }
}

#[test]
fn a_note_never_holds_more_than_it_can() {
    let mut edit = TextEdit::new("- ".to_owned() + &"a".repeat(MAX_TEXT - 3));
    let end = edit.text.len();
    edit.set_selection(end, end);
    assert!(key(&mut edit, &bare(Key::Enter)));
    assert_eq!(edit.text.len(), end, "there's no room for another item");
}

#[test]
fn keys_are_sound_anywhere() {
    let src = "# é **b** *c*\n- [ ] `c` ~~d~~\n\t2. x\n```x\n**\n```\n> [l](u) \\* 👩‍👩‍👧‍👦\n1. https://a.dev/(x\n10. ***k***_j_ **";
    let keys = [
        bare(Key::Enter),
        bare(Key::Tab),
        bare(Key::Backspace),
        bare(Key::Delete),
        bare(Key::Text(" ".into())),
        KeyEvent { key: Key::Tab, mods: Mods { shift: true, ..Mods::default() } },
        chord('b', false),
        chord('i', false),
        chord('e', false),
        chord('x', true),
        chord('k', false),
    ];
    let places: Vec<usize> = src.char_indices().map(|(i, _)| i).chain([src.len()]).collect();
    for &from in &places {
        for &to in places.iter().filter(|to| **to >= from).step_by(5) {
            for ev in &keys {
                let mut edit = TextEdit::new(src);
                edit.set_selection(from, to);
                if !key(&mut edit, ev) {
                    continue;
                }
                let (a, b) = edit.range();
                assert!(edit.text.get(a..b).is_some(), "{ev:?} at {from}..{to}");
                let letters = |text: &str| text.chars().filter(|c| c.is_alphabetic()).collect::<String>();
                if !matches!(ev.key, Key::Enter) || from == to {
                    assert_eq!(letters(&edit.text), letters(src), "{ev:?} at {from}..{to} keeps every word");
                }
            }
        }
    }
}

#[test]
fn return_beside_marks_goes_past_them() {
    check(
        &bare(Key::Enter),
        &[
            ("**bold words*|*", Some("**bold words**\n|")),
            ("- **bold words*|*", Some("- **bold words**\n- |")),
            ("**bold words*|* and more", Some("**bold words**\n| and more")),
            ("~~old words~|~", Some("~~old words~~\n|")),
            (r"\``code`|", None),
            (r"say \``code|`", Some("say \\``code`\n|")),
            ("***both**|*", Some("***both***\n|")),
            ("~~**both*|*~~", Some("~~**both**~~\n|")),
            // Marks left empty are taken out, from inside others too.
            ("- a **|**", Some("- a \n- |")),
            ("~~old **|** words~~", Some("~~old~~\n~~|words~~")),
        ],
    );
    // Leaving the note there keeps the words bold.
    for (text, at) in [("**bold words**", 13), ("**bold words**", 1), ("~~old~~", 6), ("**bold****", 8)] {
        assert_eq!(without_empty_marks(text, at), None, "{text:?} at {at}");
    }
}

#[test]
fn keys_are_sound_in_any_mix_of_marks() {
    let bits =
        ["a", "é ", "*", "**", "~~", "`", "[", "](u)", "\n- ", "\\", "**b**", "*c*", "~~d~~", "`e`", "[**f**](u)"];
    let keys = [
        bare(Key::Enter),
        bare(Key::Backspace),
        bare(Key::Delete),
        chord('b', false),
        chord('e', false),
        chord('k', false),
    ];
    let letters = |text: &str| text.chars().filter(|c| c.is_alphabetic() && *c != 'u').collect::<String>();
    let n = bits.len();
    for mix in 0..n.pow(3) {
        let text = [bits[mix / n / n], bits[mix / n % n], bits[mix % n]].concat();
        for at in (0..=text.len()).filter(|at| text.is_char_boundary(*at)) {
            for ev in &keys {
                let mut edit = TextEdit::new(text.as_str());
                edit.set_selection(at, at);
                key(&mut edit, ev);
                assert_eq!(letters(&edit.text), letters(&text), "{ev:?} at {at} in {text:?}");
            }
        }
    }
}
