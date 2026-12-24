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
