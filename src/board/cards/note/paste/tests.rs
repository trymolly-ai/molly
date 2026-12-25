use super::*;

/// What a page copied as `html` pastes as, when all its plain words say is the same words.
fn from(html: &str) -> Option<String> {
    noted(html, "")
}

fn md(html: &str) -> String {
    from(html).unwrap_or_else(|| panic!("{html} has a format"))
}

#[test]
fn a_page_keeps_its_shape() {
    let html = "<h2>Trip</h2><p>We leave on <b>Friday</b>, see <a href=\"https://example.com/a(b)\">the plan</a>.</p>\
        <ul><li>Tickets</li><li>Bags<ul><li><i>Small</i> one</li></ul></li></ul><ol><li>First</li><li>Then</li></ol>\
        <blockquote>Know when to leave</blockquote><pre><code>let a = 1;\n  b();</code></pre><hr><p>End</p>";
    assert_eq!(
        md(html),
        "## Trip\nWe leave on **Friday**, see [the plan](https://example.com/a%28b%29).\n\
        - Tickets\n- Bags\n    - *Small* one\n1. First\n2. Then\n\n> Know when to leave\n```\nlet a = 1;\n  b();\n```\n---\nEnd"
    );
}

#[test]
fn things_stand_as_far_apart_as_they_did() {
    // Chromium says one empty line here and none there, whatever the page looked like.
    let chromium = noted(
        "<h1>A</h1><p>One</p><h2>B</h2><ul><li>x</li></ul><h2>C</h2><p>Two:</p><pre>y</pre>",
        "A\nOne\n\nB\nx\nC\nTwo:\n\ny",
    );
    assert_eq!(chromium.unwrap(), "# A\nOne\n\n## B\n- x\n\n## C\nTwo:\n```\ny\n```");
    let html =
        "<p>One</p><p>Two</p><ul><li><p>a</p></li><li><p>b</p></li></ul><p>Three</p><div><b>x</b></div><div>y</div>";
    assert_eq!(
        noted(html, "One\n\nTwo\n\n  • a\n\n  • b\n\nThree\n\nx\ny\n").unwrap(),
        "One\n\nTwo\n\n- a\n- b\n\nThree\n\n**x**\ny"
    );
}

#[test]
fn plain_words_stay_as_they_were_copied() {
    assert_eq!(
        from("<meta charset='utf-8'><span style=\"color: rgb(0, 0, 0); font-weight: 400;\">Just words</span>"),
        None
    );
    assert_eq!(from("<p>One</p><p>Two</p>"), None);
    assert_eq!(from("<table><tr><td><b>Name</b></td><td>Age</td></tr></table>"), None);
    // What a code editor copies, but not a page that has code in it.
    assert_eq!(md("<p>Run</p><pre style=\"white-space: pre;\">ls</pre>"), "Run\n```\nls\n```");
    assert_eq!(
        from(
            "<div style=\"font-family: Menlo, monospace;white-space: pre;\"><span style=\"font-weight: bold;\">fn</span> main</div>"
        ),
        None
    );
}

#[test]
fn marks_hug_their_words_and_nest() {
    assert_eq!(md("<p>a <b>bold </b>word</p>"), "a **bold** word");
    assert_eq!(
        md("<p><b>all <a href='https://x.y'>of it</a> <i>here</i></b></p>"),
        "**all** [**of it**](https://x.y) ***here***"
    );
    assert_eq!(md("<p><s>gone</s> and <code>code</code></p>"), "~~gone~~ and `code`");
    assert_eq!(md("<p><a href='https://x.y/z'>https://x.y/z</a> <b>b</b></p>"), "https://x.y/z **b**");
    // What a note would read as stars stays words.
    assert_eq!(from("<p>a<b>\"q\"</b>b</p>"), None);
}

#[test]
fn a_line_broken_in_a_list_stays_one_item() {
    assert_eq!(md("<ul><li>One<br>more</li><li>Two</li></ul>"), "- One more\n- Two");
    assert_eq!(md("<p><b>One</b><br>Two</p>"), "**One**\nTwo");
}

#[test]
fn boxes_stay_ticked_or_open() {
    let github = "<ul class=\"contains-task-list\"><li class=\"task-list-item\"><input type=\"checkbox\" class=\"task-list-item-checkbox\" disabled=\"\" checked=\"\"> Pick <b>one</b></li><li><p><input type=\"checkbox\" disabled>&nbsp;Send it</p><ul><li><label><input checked type=checkbox />Twice</label></li></ul></li><li>No box</li></ul>";
    let note = "- [x] Pick **one**\n- [ ] Send it\n    - [x] Twice\n- No box";
    assert_eq!(md(github), note);
    assert_eq!(noted(github, "Pick one\nSend it\nTwice\nNo box").as_deref(), Some(note));
    // Google Docs says it of the item itself.
    let docs = "<ul><li role=\"checkbox\" aria-checked=\"true\"><img src=\"x\"><p>Done</p></li><li role=\"checkbox\" aria-checked=\"false\"><p>Open</p></li></ul>";
    assert_eq!(md(docs), "- [x] Done\n- [ ] Open");
    let spaced =
        "<ul><li><input type=checkbox checked>&nbsp;<b>Send</b> it</li><li><input type=checkbox> <i>Rest</i></li></ul>";
    assert_eq!(md(spaced), "- [x] **Send** it\n- [ ] *Rest*");
    // Only the box itself says it's ticked, not what it's called.
    assert_eq!(
        md("<ul><li><input type=checkbox aria-label='Mark > as checked'> Send it</li><li>Rest</li></ul>"),
        "- [ ] Send it\n- Rest"
    );
    // Anywhere else a box is a page's control, and no words.
    assert_eq!(from("<p><input type=checkbox checked> Remember me</p>"), None);
    assert_eq!(
        md("<ul><li>Tick <input type=checkbox> this</li><li><input type=text>that</li></ul>"),
        "- Tick this\n- that"
    );
    // Beside a list that keeps the page's own numbers, and with more of an item under its words.
    assert_eq!(
        md("<ol start=3><li>Build</li></ol><ul><li>&nbsp;<input type=checkbox checked> Ship<p>Then rest</p></li></ul>"),
        "3. Build\n- [x] Ship\n      Then rest"
    );
    // A bare `<` before a box takes no words after it along.
    assert_eq!(md("<ul><li>5 < x <input type=checkbox>one two</li></ul>"), "- 5 one two");
}

#[test]
fn a_whole_google_doc_isnt_bold() {
    let html = "<meta charset='utf-8'><b style=\"font-weight:normal;\" id=\"docs-internal-guid-1\"><p dir=\"ltr\"><span style=\"font-size:11pt;font-weight:400;white-space:pre;white-space:pre-wrap;\">Plain, then </span><span style=\"font-weight:700;white-space:pre;white-space:pre-wrap;\">bold</span></p></b>";
    assert_eq!(md(html), "Plain, then **bold**");
}

#[test]
fn bullets_and_boxes_copied_as_letters_become_marks() {
    assert_eq!(
        tidied("Plan\r\n• One\n\t◦ Two\n☐ Three\n☑\tFour\n•no"),
        "Plan\n- One\n\t- Two\n- [ ] Three\n- [x] Four\n•no"
    );
}

/// The words of `text` a line at a time, without marks or the space around them.
fn plain_lines(text: &str) -> Vec<String> {
    let shown = Note::new(text);
    let lines = shown.parts.iter().flat_map(|p| p.said.text.lines());
    lines.map(words).filter(|line| !line.is_empty()).collect()
}

#[test]
fn a_page_never_changes_what_it_said() {
    for (html, text) in [
        ("<section>One</section><section>Two</section><p><b>End</b></p>", "One\nTwo\n\nEnd"),
        ("<dl><dt>Port</dt><dd>8080</dd></dl><p><b>End</b></p>", "Port\n8080\n\nEnd"),
        ("<div style=\"white-space: pre-wrap;\">ls\ncd src\nmake</div><p><b>End</b></p>", "ls\ncd src\nmake\n\nEnd"),
        (
            "<span style=\"white-space: pre-wrap;\">Hi </span><b>Ana</b><span style=\"white-space: pre-wrap;\">\nSee you\n\nBye</span>",
            "Hi Ana\nSee you\n\nBye",
        ),
        ("<p><a href=\"https://a.dev\" title=\"a > b\">Link</a></p>", "Link"),
        ("<p><b>Done</b> <img alt=\"🎉\" src=\"https://a.dev/1f389.png\"></p>", "Done 🎉"),
        ("<p><b>Done</b> <img alt=\"✅\" src=\"x\"> ok</p>", "Done ✅ ok"),
        ("<p>I <img alt=\"❤️\" src=\"x\"> <b>it</b></p>", "I ❤️ it"),
    ] {
        let pasted = noted(html, text).unwrap_or_else(|| tidied(text));
        assert_eq!(plain_lines(&pasted), plain_lines(text), "{html}");
    }
}

#[test]
fn a_page_keeps_its_format_however_its_plain_words_are_dressed() {
    for (html, text, pasted) in [
        // Marks of a list, capitals the page's looks made, and addresses beside their words.
        ("<ul><li><b>One</b></li><li>Two</li></ul>", "  • One\n  • Two", "- **One**\n- Two"),
        (
            "<p>A <b>map</b></p><img alt=\"Map of Oslo\" src=\"x\"><p>End</p>",
            "A map\nMap of Oslo\nEnd",
            "A **map**\nEnd",
        ),
        ("<h2>Next steps</h2><p>Go</p>", "NEXT STEPS\nGo", "## Next steps\nGo"),
        (
            "<p>See <a href=\"https://a.dev/x\">the plan</a>.</p>",
            "See the plan<https://a.dev/x>.",
            "See [the plan](https://a.dev/x).",
        ),
        ("<p>One\n   two&nbsp;<i>three</i></p>", "One two\u{a0}three", "One two *three*"),
        ("<pre>a  b\n\tc</pre>", "a  b\n\tc", "```\na  b\n\tc\n```"),
        ("<p><b>One</b><br>Two</p>", "One\r\nTwo", "**One**\nTwo"),
    ] {
        assert_eq!(noted(html, text).as_deref(), Some(pasted), "{html}");
    }
}

#[test]
fn a_page_with_other_languages_in_its_styles_pastes() {
    for html in [
        "<style>p { font-family: \"ＭＳ 明朝\"; }</style><p><b>One</b></p>",
        "<html><head><title>é</title><style>/* é */</style></head><body><header><b>One</b></header></body></html>",
        "<SCRIPT>let é = '<p>no</p>';</SCRIPT ><p><b>One</b></p>",
    ] {
        assert_eq!(noted(html, "One").as_deref(), Some("**One**"), "{html}");
    }
    let html = "<p><b>One</b></p><!-- é <script> goes here --><p>Two</p>";
    assert_eq!(noted(html, "One\nTwo").as_deref(), Some("**One**\nTwo"));
    assert_eq!(noted("<p><b>One</b></p><style>é", "One").as_deref(), Some("**One**"));
}

#[test]
fn a_numbered_list_keeps_its_numbers() {
    // Chrome leaves the numbers out of the plain words, and Safari has them.
    for (html, text, pasted) in [
        ("<ol start=\"3\"><li>Build</li><li>Ship</li></ol>", "Build\nShip", "3. Build\n4. Ship"),
        ("<ol><li>A</li><li value='7'>B</li><li><b>C</b></li></ol>", "1. A\n7. B\n8. C", "1. A\n7. B\n8. **C**"),
        (
            "<ol><li><p>Build</p><p>It takes <i>a minute</i>.</p></li><li><p>Ship</p></li></ol>",
            "Build\n\nIt takes a minute.\n\nShip",
            "1. Build\n      It takes *a minute*.\n2. Ship",
        ),
        (
            "<ol start=\"2\">\n<li>A<ul><li>x</li></ul></li>\n<li><!-- > --><style>p > b {}</style>B<ol><li>y</li></ol></li>\n<li></li><li>D</li></ol><p>End</p>",
            "A\nx\nB\ny\nD\nEnd",
            "2. A\n    - x\n3. B\n    1. y\n\n5. D\n\nEnd",
        ),
        ("<ol><li>\u{a0}<b>A</b></li><li>\u{a0}B</li></ol>", "\u{a0}A\n\u{a0}B", "1. **A**\n2. B"),
        ("<ol><li><pre>    let x;</pre></li><li><b>B</b></li></ol>", "    let x;\nB", "```\n    let x;\n```\n2. **B**"),
        ("<ul><li><p>One</p><p>More</p></li></ul>", "One\nMore", "- One\n      More"),
    ] {
        assert_eq!(noted(html, text).as_deref(), Some(pasted), "{html}");
    }
}

#[test]
fn any_page_pastes_without_a_trace_of_how_its_read() {
    let parts = [
        "<ol start=4>",
        "<ul>",
        "<li>",
        "</li>",
        "</ol>",
        "</ul>",
        "<p>",
        "<br>",
        "<pre>",
        "</pre>",
        "<b>",
        "</b>",
        "a",
        " é ",
        "<",
        ">",
        "<!--",
        "-->",
        "<style>",
        "\u{fdd0}7\u{fdd0}",
        "<li value=\"9\"",
        "&nbsp;",
        "<input type=checkbox checked>",
        "\u{fdd2}",
        "\n",
    ];
    let mut seed = 7_u64;
    for _ in 0..4_000 {
        let html: String = (0..14)
            .map(|_| {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                parts[(seed >> 33) as usize % parts.len()]
            })
            .collect();
        assert!(from(&html).is_none_or(|note| !note.contains(ITEM) && !note.contains(BOXES)), "{html}");
    }
}
