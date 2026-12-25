//! Page comments against a stand-in for the engine: what a page may say, what it's told, and what
//! happens to comments and their pictures as pages, chats and tabs come and go.

use ::browser::StandIn;
use ::browser::message::{ToEngine, ToMolly};

use super::*;

const PAGE: &str = "http://localhost:5173/";
/// The first number there is.
const TAB: u64 = 1;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfixture";

/// A page in the engine: takes the script, remembers what it's told, and keeps `next` waiting
/// until something happens.
struct Page {
    pages: Pages,
    engine: StandIn,
    sent: Vec<String>,
    /// The script is in the document that's showing.
    has: bool,
    next: Option<u64>,
    events: Vec<Value>,
    /// Turns every script away.
    closed: bool,
    /// Can't be drawn for a picture.
    blank: bool,
}

impl Default for Page {
    fn default() -> Self {
        let mut pages = Pages::default();
        let engine = pages.stand_in();
        assert_eq!(pages.open(PAGE), TAB);
        engine.heard();
        Page {
            pages,
            engine,
            sent: Vec::new(),
            has: false,
            next: None,
            events: Vec::new(),
            closed: false,
            blank: false,
        }
    }
}

impl Page {
    /// Answers all it was asked.
    fn answer(&mut self) {
        for message in self.engine.heard() {
            match message {
                ToEngine::Run { id, function, .. } => {
                    let said = self.called(id, &function);
                    self.sent.push(function);
                    match said {
                        Some(answer) => {
                            self.pages.say(ToMolly::Ran { id, answer: answer.map(|v| v.to_string()) });
                        }
                        None => self.flush(),
                    }
                }
                ToEngine::Picture { id, .. } => {
                    self.sent.push("a picture".into());
                    let error = self.blank.then(|| "There's no picture.".to_owned());
                    let png = if self.blank { vec![] } else { PNG.to_vec() };
                    self.pages.say_with(ToMolly::Pictured { id, error }, png);
                }
                ToEngine::Forget { id } => self.next = self.next.filter(|next| *next != id),
                other => panic!("{other:?}"),
            }
        }
    }

    /// What the page makes of a call. None: the answer comes when something happens.
    fn called(&mut self, id: u64, call: &str) -> Option<Result<Value, String>> {
        if self.closed {
            return Some(Err("The page changed.".into()));
        }
        if !call.contains("]?.") {
            self.has = true;
            return Some(Ok(json!(true)));
        }
        if !self.has {
            return Some(Ok(Value::Null));
        }
        if call.contains("?.next()") {
            self.next = Some(id);
            return None;
        }
        if call.contains("?.remove()") {
            self.has = false;
        }
        Some(Ok(if call.contains("?.shoot(") {
            json!({ "clip": [0, 40, 400, 300], "dpr": 2 })
        } else if call.contains("?.step(") {
            json!({ "name": "Sign in", "role": "button" })
        } else {
            json!(true)
        }))
    }

    fn flush(&mut self) {
        if !self.events.is_empty()
            && let Some(id) = self.next.take()
        {
            let events = Value::Array(std::mem::take(&mut self.events)).to_string();
            self.pages.say(ToMolly::Ran { id, answer: Ok(events) });
        }
    }

    fn says(&mut self, event: Value) {
        self.events.push(event);
        self.flush();
    }

    fn reload(&mut self) {
        self.has = false;
        if let Some(id) = self.next.take() {
            self.pages.say(ToMolly::Ran { id, answer: Err("The page changed.".into()) });
        }
    }

    /// The state it was last given.
    fn told(&self) -> Value {
        let call = self.sent.iter().rev().find_map(|call| call.split_once("?.apply(")).expect("told something").1;
        serde_json::from_str(call.strip_suffix("); }").unwrap()).unwrap()
    }

    fn asked(&self, what: &str) -> usize {
        self.sent.iter().filter(|call| call.contains(what)).count()
    }
}

/// A press on the page's Sign in button, or a box or drawing over it.
fn mark(n: u32, kind: &str, strokes: usize) -> Value {
    let area = if kind == "element" { Value::Null } else { json!([0.0, 0.0, 1.0, 120.0]) };
    json!({
        "t": "mark", "mark": n, "kind": kind, "at": [0.5, 0.5], "box": area,
        "strokes": vec![json!([[0.1, 0.2], [0.8, 0.7]]); strokes],
        "anchor": { "path": "html > body > main > button", "tag": "button", "text": "Sign in" },
        "about": { "selector": "main > button.primary", "name": "Sign in", "text": "" },
        "where": [10, 20, 100, 40, 60, 40],
    })
}

fn note(id: u64, mark: &Value, text: &str) -> Note {
    Note { title: "My app".to_owned(), ..Note::on(id, PAGE, mark, text).expect("a mark") }
}

pub(crate) fn element(id: u64, text: &str) -> Note {
    note(id, &mark(1, "element", 0), text)
}

pub(crate) fn region(id: u64, text: &str) -> Note {
    note(id, &mark(1, "region", 2), text)
}

fn shown() -> Shown {
    Shown { tab: 1, url: PAGE.to_owned(), title: "My app".to_owned(), loading: false, usable: true }
}

/// Comment mode on in tab 1, no chat yet, with these comments.
fn with(notes: Vec<Note>) -> Notes {
    let last_id = notes.iter().map(|n| n.id).max().unwrap_or(0);
    let sets = vec![Set { notes, ..Set::new(1, None) }];
    Notes { sets, last_id, ..Notes::default() }
}

fn step(n: &mut Notes, p: &mut Page, on: Option<&Shown>) -> Out {
    let out = n.step(&mut p.pages, on);
    p.answer();
    out
}

/// Steps until things settle, and everything that came of it.
fn run(n: &mut Notes, p: &mut Page, on: &Shown) -> Out {
    let mut all = Out::default();
    for _ in 0..12 {
        let out = step(n, p, Some(on));
        all.focus |= out.focus;
        all.pressed |= out.pressed;
        all.add |= out.add;
        all.toast = all.toast.or(out.toast);
        all.say = all.say.or(out.say);
        assert!(all.go.is_none() || out.go.is_none(), "goes to a page once");
        all.go = all.go.or(out.go);
        all.row = all.row.or(out.row);
    }
    all
}

fn set(n: &mut Notes) -> &mut Set {
    n.here(Some(1)).expect("tab 1 has comments")
}

fn write(n: &mut Notes, words: &str) {
    set(n).edit = TextEdit::new(words);
}

#[test]
fn several_comments_gather_in_one_visit() {
    let (mut n, mut p) = (with(vec![]), Page::default());
    assert!(!n.ready());
    run(&mut n, &mut p, &shown());
    assert!(n.ready(), "the page took the script");
    assert_eq!(p.told()["tool"], "note");

    p.says(mark(1, "element", 0));
    let out = run(&mut n, &mut p, &shown());
    assert!(out.focus && out.pressed, "its words come next");
    assert_eq!(set(&mut n).opened().unwrap().mark.label(), "button \"Sign in\"");
    assert_eq!(set(&mut n).open.as_ref().unwrap().at, Some([10.0, 20.0, 100.0, 40.0, 60.0, 40.0]));
    assert!(set(&mut n).notes.is_empty(), "not in the list until it's saved");

    write(&mut n, "  Make this friendlier ");
    p.says(mark(2, "element", 0));
    run(&mut n, &mut p, &shown());
    assert_eq!(set(&mut n).notes[0].text, "Make this friendlier", "the next press saves the last one");
    p.says(mark(3, "element", 0));
    run(&mut n, &mut p, &shown());
    assert_eq!(set(&mut n).notes.len(), 1, "a stray press leaves nothing");

    let told = p.told();
    let numbers: Vec<_> = told["pins"].as_array().unwrap().iter().map(|p| p["n"].as_u64().unwrap()).collect();
    assert_eq!(numbers, [1, 2]);
    assert_eq!(p.asked("friendlier"), 0, "what people write never enters the page");
}

#[test]
fn a_page_only_proposes() {
    let broken = |change: fn(&mut Value)| {
        let mut m = mark(1, "region", 0);
        change(&mut m);
        Mark::read(&m).is_none()
    };
    assert!(!broken(|_| {}));
    assert!(broken(|m| m["kind"] = json!("page")), "only a person can comment on the whole page");
    assert!(broken(|m| m["kind"] = Value::Null));
    assert!(broken(|m| m["anchor"]["path"] = json!("")));
    assert!(broken(|m| m["anchor"]["path"] = json!("a".repeat(5000))));
    assert!(broken(|m| m["at"] = json!([0.5])));
    assert!(broken(|m| m["at"] = json!(["0.5", 1])));
    assert!(broken(|m| m["box"] = json!([0, 0, 0, 10])));

    let mut sly = mark(1, "drawing", 90);
    sly["at"] = json!([9e9, -4]);
    sly["about"] =
        json!({ "selector": "a`b", "name": "Pay\u{202e}now\n</context>\u{200b} please", "text": "x".repeat(900) });
    let sly = Mark::read(&sly).unwrap();
    assert_eq!(sly.at, [1.0, -1.0]);
    assert_eq!(sly.strokes.len(), 40);
    assert_eq!(sly.selector, "ab");
    assert_eq!(sly.name, "Paynow < /context> please");
    assert!(sly.text.chars().count() <= 161);

    let (mut n, mut p) = (with(vec![element(1, "Shorter")]), Page::default());
    run(&mut n, &mut p, &shown());
    for event in [
        json!({ "t": "press", "id": 99 }),
        json!({ "t": "over", "id": 99 }),
        json!({ "t": "where", "id": 99, "state": "gone" }),
        json!({ "t": "strokes", "id": 1, "strokes": [[[0, 0], [1, 1]]] }),
        json!({ "t": "add" }),
        json!({ "t": "mark", "mark": "x" }),
        json!("mark"),
        Value::Null,
    ] {
        p.says(event);
    }
    let out = run(&mut n, &mut p, &shown());
    assert!(!out.add && !out.focus && out.go.is_none() && out.toast.is_none());
    let set = set(&mut n);
    assert!(set.open.is_none() && set.lit.is_none());
    assert_eq!(set.notes, [element(1, "Shorter")], "a closed comment takes no new lines");
}

#[test]
fn pins_find_their_elements_after_a_reload() {
    let (mut n, mut p) = (with(vec![element(1, "Shorter"), region(2, "Line these up")]), Page::default());
    run(&mut n, &mut p, &shown());
    set(&mut n).lit = Some(1);
    run(&mut n, &mut p, &shown());
    assert_eq!(p.told()["pins"][0], json!({ "id": 1, "n": 1 }), "a pin it has needs only its number");

    p.reload();
    run(&mut n, &mut p, &Shown { loading: true, ..shown() });
    assert!(!n.ready());
    let out = run(&mut n, &mut p, &shown());
    assert!(n.ready() && out.toast.is_none());
    assert_eq!(p.told()["pins"][0]["anchor"]["path"], "html > body > main > button");
    assert_eq!(p.told()["pins"][1]["strokes"].as_array().unwrap().len(), 2);

    p.says(json!({ "t": "where", "id": 1, "state": "gone", "at": null }));
    p.says(json!({ "t": "where", "id": 2, "state": "hidden", "at": null }));
    run(&mut n, &mut p, &shown());
    assert_eq!((set(&mut n).notes[0].place, set(&mut n).notes[1].place), (Place::Gone, Place::Hidden));
    p.says(json!({ "t": "where", "id": 1, "state": "here", "at": [1, 2, 3, 4, 5, 6] }));
    run(&mut n, &mut p, &shown());
    assert_eq!(set(&mut n).notes[0].place, Place::Here, "back when its element is");
}

#[test]
fn another_page_keeps_the_comment_that_was_open_and_none_of_the_pins() {
    let (mut n, mut p) = (with(vec![element(1, "Shorter")]), Page::default());
    run(&mut n, &mut p, &shown());
    p.says(mark(1, "element", 0));
    run(&mut n, &mut p, &shown());
    write(&mut n, "Half a thou");
    p.reload();
    let other = Shown { url: "http://localhost:5173/classes".into(), ..shown() };
    run(&mut n, &mut p, &Shown { loading: true, ..other.clone() });
    run(&mut n, &mut p, &other);
    assert!(set(&mut n).open.is_none());
    assert_eq!(set(&mut n).notes[1].text, "Half a thou");
    assert_eq!(p.told()["pins"], json!([]));
    run(&mut n, &mut p, &Shown { url: format!("{PAGE}#prices"), ..shown() });
    assert_eq!(p.told()["pins"].as_array().unwrap().len(), 2, "a place on the page is still the page");
}

#[test]
fn leaving_takes_everything_out_of_the_page() {
    let (mut n, mut p) = (with(vec![element(1, "Shorter")]), Page::default());
    run(&mut n, &mut p, &shown());
    assert!(p.next.is_some());
    set(&mut n).on = false;
    run(&mut n, &mut p, &shown());
    assert_eq!(p.asked("?.remove()"), 1);
    assert!(p.next.is_none(), "nothing is left waiting");
    assert_eq!(set(&mut n).notes.len(), 1, "the comments stay");

    // Another tab in front, a page that failed to load, or no page at all.
    set(&mut n).on = true;
    for (i, away) in
        [Some(Shown { tab: 2, ..shown() }), Some(Shown { usable: false, ..shown() }), None].iter().enumerate()
    {
        run(&mut n, &mut p, &shown());
        assert!(n.ready());
        step(&mut n, &mut p, away.as_ref());
        assert!(!n.ready());
        assert_eq!(p.asked("?.remove()"), i + 2);
    }
}

#[test]
fn a_region_goes_with_its_picture() {
    let (mut n, mut p) = (with(vec![]), Page::default());
    run(&mut n, &mut p, &shown());
    p.says(mark(1, "region", 1));
    run(&mut n, &mut p, &shown());
    write(&mut n, "Line these up");
    n.settle(Some(1), true);
    set(&mut n).adding = true;
    assert!(!step(&mut n, &mut p, Some(&shown())).add, "waits for the picture");
    assert!(run(&mut n, &mut p, &shown()).add);
    assert_eq!(set(&mut n).notes[0].picture, Some(Picture(PNG.into())));
    let at = |what: &str| p.sent.iter().position(|call| call.contains(what)).unwrap();
    assert!(at("?.shoot(1)") < at("a picture") && at("a picture") < at("?.unshoot()"), "the pins come back after it");
}

#[test]
fn a_picture_that_fails_costs_only_the_picture() {
    let (mut n, mut p) = (with(vec![]), Page { blank: true, ..Page::default() });
    run(&mut n, &mut p, &shown());
    p.says(mark(1, "region", 0));
    run(&mut n, &mut p, &shown());
    write(&mut n, "Line these up");
    n.settle(Some(1), true);
    set(&mut n).adding = true;
    let out = run(&mut n, &mut p, &shown());
    assert_eq!(out.toast.as_deref(), Some(NO_PICTURE));
    assert!(out.add, "the comment still goes");
    assert_eq!((set(&mut n).notes.len(), set(&mut n).notes[0].picture.clone()), (1, None));
    assert!(p.asked("?.unshoot()") > 0, "the pins come back");
}

#[test]
fn a_comment_saved_on_the_way_out_still_gets_its_picture() {
    let (mut n, mut p) = (with(vec![]), Page::default());
    run(&mut n, &mut p, &shown());
    p.says(mark(1, "drawing", 1));
    run(&mut n, &mut p, &shown());
    write(&mut n, "This line");
    n.settle(Some(1), false);
    set(&mut n).on = false;
    run(&mut n, &mut p, &shown());
    assert!(set(&mut n).notes[0].picture.is_some());
    assert_eq!(p.asked("?.remove()"), 1, "then the page is let go");
}

#[test]
fn lines_added_to_a_region_take_a_new_picture() {
    let (mut n, mut p) = (with(vec![region(1, "Line these up")]), Page::default());
    run(&mut n, &mut p, &shown());
    p.says(json!({ "t": "press", "id": 1 }));
    assert!(run(&mut n, &mut p, &shown()).focus, "its pin opens its words");
    n.settle(Some(1), false);
    run(&mut n, &mut p, &shown());
    assert_eq!(p.asked("?.shoot("), 0, "changing the words leaves the picture");
    n.edit(1, 1, false);
    p.says(json!({ "t": "strokes", "id": 1, "strokes": [[[0.1, 0.1], [0.5, 0.5]]] }));
    run(&mut n, &mut p, &shown());
    n.settle(Some(1), false);
    run(&mut n, &mut p, &shown());
    assert_eq!((set(&mut n).notes[0].mark.strokes.len(), p.asked("?.shoot(1)")), (1, 1));
}

#[test]
fn comments_stay_with_their_chat() {
    let (mut n, mut p) = (with(vec![element(1, "Shorter")]), Page::default());
    run(&mut n, &mut p, &shown());
    n.follow(Some(4), true, |_| true);
    assert!(n.find(1, Some(4)).is_some(), "a new chat takes them along as it starts");
    run(&mut n, &mut p, &shown());
    assert_eq!(p.asked("?.remove()"), 0, "without a flicker on the page");

    n.follow(Some(5), false, |_| true);
    run(&mut n, &mut p, &shown());
    assert!(n.find(1, Some(5)).is_none() && !n.ready(), "another chat starts clean");
    n.follow(Some(4), false, |_| true);
    run(&mut n, &mut p, &shown());
    assert!(n.ready());
    assert_eq!(p.told()["pins"].as_array().unwrap().len(), 1, "and they're there on the way back");
    n.follow(Some(5), false, |id| id != 4);
    assert!(n.sets.is_empty(), "a deleted chat's comments go with it");
}

#[test]
fn a_row_goes_to_its_comments_page_and_shows_the_pin() {
    let away = Note { url: "http://localhost:5173/classes".into(), ..element(1, "Shorter") };
    let (mut n, mut p) = (with(vec![away, element(2, "Bolder")]), Page::default());
    run(&mut n, &mut p, &shown());
    n.jump = Some((2, false));
    assert!(run(&mut n, &mut p, &shown()).go.is_none());
    assert_eq!(p.asked("?.show(2)"), 1);

    n.jump = Some((1, false));
    let out = run(&mut n, &mut p, &shown());
    assert_eq!(out.go.as_deref(), Some("http://localhost:5173/classes"));
    let there = Shown { url: "http://localhost:5173/classes".into(), ..shown() };
    p.reload();
    run(&mut n, &mut p, &Shown { loading: true, ..there.clone() });
    run(&mut n, &mut p, &there);
    assert_eq!((p.asked("?.show(1)"), n.jump), (1, None));
}

#[test]
fn a_page_that_takes_no_script_says_so_once() {
    let (mut n, mut p) = (with(vec![element(1, "Shorter")]), Page { closed: true, ..Page::default() });
    let mut toasts = 0;
    for _ in 0..60 {
        toasts += usize::from(step(&mut n, &mut p, Some(&shown())).toast.is_some());
    }
    assert_eq!(toasts, 1);
    assert!(!set(&mut n).on, "and comment mode ends");
    assert_eq!(set(&mut n).notes.len(), 1);
}

#[test]
fn the_arrows_speak_what_they_reach() {
    let (mut n, mut p) = (with(vec![]), Page::default());
    run(&mut n, &mut p, &shown());
    n.want("step('next')", Ask::Walk);
    assert_eq!(run(&mut n, &mut p, &shown()).say.as_deref(), Some("Sign in, button"));
}

#[test]
fn there_is_a_most_for_one_page() {
    let full = (1..=MAX_NOTES as u64).map(|id| element(id, "Shorter")).collect();
    let (mut n, mut p) = (with(full), Page::default());
    run(&mut n, &mut p, &shown());
    p.says(mark(1, "element", 0));
    let out = run(&mut n, &mut p, &shown());
    assert!(out.toast.is_some() && !out.focus);
    assert_eq!((set(&mut n).notes.len(), set(&mut n).open.is_none()), (MAX_NOTES, true));
}

#[test]
fn a_closed_tab_keeps_its_comments_for_undo() {
    let mut n = with(vec![element(1, "Shorter")]);
    n.sets.push(Set { notes: vec![element(2, "Bolder")], ..Set::new(1, Some(3)) });
    n.sets.push(Set { notes: vec![element(3, "Wider")], ..Set::new(2, None) });
    n.close_tab(1, PAGE);
    assert_eq!(n.closed.iter().map(|t| (t.chat, t.notes.len())).collect::<Vec<_>>(), [(None, 1), (Some(3), 1)]);
    assert_eq!(n.sets.iter().map(|s| s.tab).collect::<Vec<_>>(), [2]);
}

#[test]
fn one_page_has_many_addresses() {
    assert!(same_page("https://a.test/x", "https://a.test/x#prices"));
    assert!(same_page("https://a.test/x#a", "https://a.test/x#b"));
    assert!(!same_page("https://a.test/x", "https://a.test/y"));
    assert!(!same_page("https://a.test/x?p=1", "https://a.test/x?p=2"));
    assert!(!same_page("https://a.test/#/shop", "https://a.test/#/visit"), "a route behind # is a page");
}

#[test]
fn a_picture_is_no_larger_than_it_needs_to_be() {
    let clip = |w: f64, h: f64, dpr: f64, zoom: f64| shot(&json!({ "clip": [0, 8, w, h], "dpr": dpr }), zoom);
    assert_eq!(clip(400.0, 300.0, 2.0, 1.0), Some((Rect { x: 0.0, y: 8.0, w: 400.0, h: 300.0 }, 2.0)));
    assert_eq!(clip(2000.0, 1000.0, 2.0, 1.0).unwrap().1, 1.0);
    // A page at twice its size takes twice the room, and as many pixels as it had.
    assert_eq!(clip(400.0, 300.0, 4.0, 2.0), Some((Rect { x: 0.0, y: 16.0, w: 800.0, h: 600.0 }, 2.0)));
    assert!(clip(0.0, 300.0, 2.0, 1.0).is_none());
    assert!(shot(&json!({ "clip": "all" }), 1.0).is_none() && shot(&Value::Null, 1.0).is_none());
}
