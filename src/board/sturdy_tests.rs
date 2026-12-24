//! A person and an agent at the same board, doing whatever comes up.

use rune::{ClipboardContent, Key, Runtime};
use serde_json::{Map, Value, json};

use super::agent::tests::{asked, call};
use super::input::tests::{at, settle, ui, with};
use super::input::*;
use super::model::{Author, Board, Card, CardId, End, Kind};
use super::*;
use crate::tests::press;

pub(super) struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn to(&mut self, n: usize) -> usize {
        (self.next() >> 11) as usize % n
    }
    fn of<T: Clone>(&mut self, all: &[T]) -> T {
        all[self.to(all.len())].clone()
    }
    fn within(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * (self.to(10_000) as f32 / 10_000.0)
    }
}

fn board(rt: &Runtime<Molly>) -> &Board {
    rt.state.board(Some(1)).unwrap()
}

fn an_edit(d: &mut Dice, ids: &[CardId]) -> Value {
    let id = |d: &mut Dice| if ids.is_empty() || d.to(8) == 0 { json!(d.of(&["a", "b"])) } else { json!(d.of(ids)) };
    let place = |d: &mut Dice, e: &mut Map<String, Value>| {
        if d.to(3) > 0 {
            e.insert("x".into(), json!(d.within(0.0, 900.0).round()));
            e.insert("y".into(), json!(d.within(0.0, 500.0).round()));
        }
    };
    let words = [
        "Beside",
        "- [ ] one\n- [x] two",
        "A longer line that wraps over more than one line in a card this narrow, so it grows",
        "# Head\n\nBody",
        "",
    ];
    let what = d.of(&[
        "note", "note", "text", "shape", "arrow", "arrow", "group", "group", "widget", "set", "set", "set", "move",
        "move", "arrange", "front", "back", "remove", "remove", "chat", "drawing",
    ]);
    let mut e = Map::from_iter([("do".to_owned(), json!(what))]);
    match what {
        "note" | "text" | "shape" => {
            e.insert("text".into(), json!(d.of(&words)));
            if d.to(3) == 0 {
                e.insert("as".into(), json!(d.of(&["a", "b"])));
            }
            if d.to(4) == 0 {
                e.insert("into".into(), id(d));
            } else {
                place(d, &mut e);
            }
        }
        "chat" => {
            e.insert("chat".into(), json!(2));
            place(d, &mut e);
        }
        "drawing" => {
            e.insert("svg".into(), json!("<svg viewBox='0 0 40 20'><rect width='40' height='20' fill='red'/></svg>"));
            place(d, &mut e);
        }
        "arrow" => {
            e.insert("from".into(), id(d));
            e.insert("to".into(), if d.to(5) == 0 { json!([300, 300]) } else { id(d) });
        }
        "group" => {
            e.insert("title".into(), json!("Agent's group"));
            if d.to(2) == 0 {
                let n = 1 + d.to(3);
                e.insert("ids".into(), json!((0..n).map(|_| id(d)).collect::<Vec<_>>()));
            } else {
                place(d, &mut e);
            }
        }
        "widget" => {
            e.insert(
                "widget".into(),
                json!({ "parts": [{ "part": "checklist", "id": "done", "items": ["Name", "Site"] }] }),
            );
        }
        "set" => {
            e.insert("id".into(), id(d));
            match d.to(3) {
                0 => {
                    e.insert("text".into(), json!(d.of(&words[..4])));
                }
                1 => {
                    e.insert("w".into(), json!(d.within(120.0, 600.0).round()));
                }
                _ => {
                    e.insert("tone".into(), json!(d.of(&["blue", "plain", "pink"])));
                }
            }
        }
        "move" => {
            e.insert("id".into(), id(d));
            if d.to(3) == 0 {
                e.insert("into".into(), if d.to(2) == 0 { json!("out") } else { id(d) });
            } else {
                e.insert("x".into(), json!(d.within(0.0, 900.0).round()));
                e.insert("y".into(), json!(d.within(0.0, 500.0).round()));
            }
        }
        "arrange" => {
            let n = 2 + d.to(4);
            e.insert("ids".into(), json!((0..n).map(|_| id(d)).collect::<Vec<_>>()));
            e.insert("how".into(), json!(d.of(&["row", "column", "grid"])));
        }
        _ => {
            let n = 1 + d.to(3);
            e.insert("ids".into(), json!((0..n).map(|_| id(d)).collect::<Vec<_>>()));
        }
    }
    Value::Object(e)
}

/// What an agent does with a turn at the board.
fn agent(rt: &mut Runtime<Molly>, d: &mut Dice) -> String {
    let ids: Vec<CardId> = board(rt).cards.iter().map(|c| c.id).collect();
    let edits: Vec<Value> =
        if d.to(6) == 0 { vec![json!({ "do": "undo" })] } else { (0..1 + d.to(3)).map(|_| an_edit(d, &ids)).collect() };
    let writing = ui(rt).editing.as_ref().map(|(id, edit)| (*id, edit.text.clone()));
    let mine: Vec<Card> = board(rt).cards.iter().filter(|c| c.by == Author::You).cloned().collect();
    let args = json!({ "edits": edits });
    let undo = edits[0]["do"] == "undo";
    let mut answer = None;
    rt.update(|s, _| answer = Some(call(s, "board_edit", args.clone())));
    let answer = answer.unwrap().try_recv();
    let mut how = format!("{answer:?}");
    if answer.is_err() {
        let request = asked(&rt.state).expect("it waits on a card").0;
        let yes = d.to(2) == 0;
        rt.update(|s, _| s.answer_approval(1, &request, if yes { "allow" } else { "deny" }));
        how = format!("asked, {yes}");
    } else if !undo {
        for c in &mine {
            let now = board(rt).get(c.id).unwrap_or_else(|| panic!("the person's {c:?} went unasked: {args}"));
            let blank = c.kind.text().is_some_and(|text| text.trim().is_empty());
            assert!(blank || now.kind.text() == c.kind.text(), "the person's {c:?} was rewritten unasked: {args}");
        }
    }
    let now = ui(rt).editing.as_ref().map(|(id, edit)| (*id, edit.text.clone()));
    assert_eq!(now, writing, "what's being written stays: {args} {how} {:?} {:?}", board(rt).cards, mine);
    settle(rt);
    format!("agent {args} {how:.60}")
}

fn a_point(rt: &Runtime<Molly>, d: &mut Dice) -> (f32, f32) {
    let b = board(rt);
    if b.cards.is_empty() || ui(rt).paper.is_some() || d.to(4) == 0 {
        return (d.within(420.0, 1200.0), d.within(120.0, 560.0));
    }
    let c = &b.cards[d.to(b.cards.len())];
    let (x, y) = match d.to(5) {
        0 => (c.x + c.w, c.y + c.h / 2.0),
        1 => (c.x + 12.0, c.y + 8.0),
        _ => (c.x + c.w * d.within(0.1, 0.9), c.y + c.h * d.within(0.1, 0.9)),
    };
    at(rt, x, y)
}

fn person(rt: &mut Runtime<Molly>, d: &mut Dice) -> String {
    let cmd = Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() };
    let none = Mods::default();
    let shift = Mods { shift: true, ..none };
    let cmd_shift = Mods { shift: true, ..cmd };
    match d.to(11) {
        0 | 1 => {
            let p = a_point(rt, d);
            let twice = d.to(3) == 0;
            rt.frame(1.0);
            for _ in 0..1 + usize::from(twice) {
                rt.pointer_down(p.0, p.1);
                rt.frame(0.0);
                rt.pointer_up(p.0, p.1);
                settle(rt);
            }
            format!("click {p:?} twice {twice}")
        }
        2 | 3 => {
            let (p, q) = (a_point(rt, d), a_point(rt, d));
            rt.frame(1.0);
            rt.pointer_down(p.0, p.1);
            rt.frame(0.0);
            rt.pointer_move((p.0 + q.0) / 2.0, (p.1 + q.1) / 2.0);
            rt.frame(1.0 / 60.0);
            let mut said = String::new();
            if d.to(3) == 0 {
                said = agent(rt, d);
            }
            if d.to(8) == 0 {
                press(rt, Key::Command('z'), cmd);
                settle(rt);
                said += " undo in hand";
            }
            rt.pointer_move(q.0, q.1);
            rt.frame(1.0 / 60.0);
            rt.pointer_up(q.0, q.1);
            settle(rt);
            format!("drag {p:?} to {q:?} [{said}]")
        }
        4 | 5 => {
            let (key, mods) = d.of(&[
                (Key::Text("n".into()), none),
                (Key::Text("t".into()), none),
                (Key::Text("r".into()), none),
                (Key::Text("a".into()), none),
                (Key::Text("p".into()), none),
                (Key::Text("]".into()), none),
                (Key::Text("[".into()), none),
                (Key::Text(" word".into()), none),
                (Key::Backspace, none),
                (Key::Delete, none),
                (Key::Escape, none),
                (Key::Enter, none),
                (Key::Tab, none),
                (Key::Tab, shift),
                (Key::Left, none),
                (Key::Down, none),
                (Key::Right, cmd),
                (Key::Down, cmd),
                (Key::Command('d'), cmd),
                (Key::Command('g'), cmd),
                (Key::Command('g'), cmd_shift),
                (Key::Command('a'), cmd),
                (Key::Command('x'), cmd),
                (Key::Command('c'), cmd),
            ]);
            press(rt, key.clone(), mods);
            settle(rt);
            format!("press {key:?} {mods:?}")
        }
        6 => {
            let words = d.of(&["Milk", " and eggs", "- one", "\n", "[ ] ", " "]);
            press(rt, Key::Text(words.into()), none);
            settle(rt);
            format!("type {words:?}")
        }
        7 => {
            let words = d.of(&["Pasted words", "https://example.com/", "a\nb\nc"]);
            rt.update(|s, tx| paste(s, Some(1), &ClipboardContent::new(words), None, tx));
            settle(rt);
            format!("paste {words:?}")
        }
        8 => {
            let redo = d.to(3) == 0;
            press(rt, Key::Command('z'), if redo { cmd_shift } else { cmd });
            settle(rt);
            format!("keys redo {redo}")
        }
        9 => {
            let redo = d.to(2) == 0;
            rt.update(|s, tx| step(s, Some(1), redo, tx));
            settle(rt);
            format!("button redo {redo}")
        }
        _ => {
            rt.update(|s, tx| if d.to(2) == 0 { tidy_up(s, Some(1), tx) } else { take_out(s, Some(1), tx) });
            settle(rt);
            "tidy up or take out".into()
        }
    }
}

fn sound(rt: &Runtime<Molly>) {
    let b = board(rt);
    let mut tidy = b.clone();
    tidy.tidy();
    assert_eq!(&tidy, b, "the board is sound");
    let read: Board = serde_json::from_value(serde_json::to_value(b).unwrap()).unwrap();
    assert_eq!(&read, b, "it saves as it is");
    let ui = ui(rt);
    let there = |id: &CardId| b.get(*id).is_some();
    assert!(ui.selected.iter().all(there), "selected {:?}", ui.selected);
    assert!(ui.kept.iter().all(there), "kept {:?}", ui.kept);
    assert!(ui.editing.iter().all(|(id, _)| there(id)), "writing in nothing");
    assert!(ui.news.keys().all(there) && ui.fresh.iter().all(there), "news {:?} fresh {:?}", ui.news, ui.fresh);
}

/// Either of them does one thing.
fn a_turn(rt: &mut Runtime<Molly>, d: &mut Dice) -> String {
    let said = if d.to(4) == 0 { agent(rt, d) } else { person(rt, d) };
    // A chat on the board opens on a press: back to the board.
    if rt.state.board_key() != Some(1) || !rt.state.board_showing() {
        rt.update(|s, _| {
            s.overlay = None;
            s.route = crate::state::Route::Chat;
            s.open_chat(1);
            s.show_board(true);
        });
        settle(rt);
    }
    if rt.state.overlay.is_some() {
        rt.update(|s, _| s.overlay = None);
        settle(rt);
    }
    sound(rt);
    said
}

fn a_run(seed: u64, turns: usize) {
    let mut d = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut rt = with(vec![
        (Kind::note("Mine"), [0.0, 0.0, 240.0, 44.0]),
        (Kind::Group { title: "Week".into() }, [300.0, 0.0, 400.0, 300.0]),
        (Kind::note("In it"), [320.0, 60.0, 240.0, 44.0]),
    ]);
    rt.state.browser_agent.allowed.insert(1, true);
    let start = board(&rt).cards.clone();
    let mut log: Vec<String> = Vec::new();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for _ in 0..turns {
            log.push(a_turn(&mut rt, &mut d));
        }
        rt.update(|s, _| cards::finish_editing(s, Some(1)));
        log.push("the end".into());
        sound(&rt);
        let end = board(&rt).cards.clone();
        assert!(ui(&rt).history.done() < model::UNDO_STEPS, "too long a run to go all the way back");
        // What Redo still holds belongs to another end.
        let there = ui(&rt).history.done();
        for way in 0..2 {
            for _ in 0..there {
                rt.update(|s, _| assert!(s.step_board(Some(1), false).is_some()));
                sound(&rt);
            }
            assert_eq!(board(&rt).cards, start, "all taken back, {way}");
            for _ in 0..there {
                rt.update(|s, _| assert!(s.step_board(Some(1), true).is_some()));
                sound(&rt);
            }
            assert_eq!(board(&rt).cards, end, "all put back, {way}");
        }
    }));
    if let Err(why) = result {
        println!("seed {seed}, after {} turns:", log.len());
        for (n, line) in log.iter().enumerate() {
            println!("  {n} {line}");
        }
        std::panic::resume_unwind(why);
    }
}

#[test]
fn whatever_two_do_at_once_the_board_stays_sound_and_undo_goes_all_the_way_back() {
    many(12, |seed| a_run(seed, 40));
}

/// A board with one of everything on it, as its file has it.
fn one_of_each() -> Value {
    let page = crate::design::PageId::of("<p>Hello</p>");
    let png = concat!(env!("CARGO_MANIFEST_DIR"), "/packaging/Molly-256.png");
    json!({ "open": true, "last": 40, "view": { "scale": 1.0, "x": 400.0, "y": 300.0 }, "cards": [
        { "id": 1, "x": 0, "y": 0, "w": 400, "h": 300, "by": "you", "kind": "group", "title": "Week" },
        { "id": 2, "x": 16, "y": 48, "w": 240, "h": 44, "by": "agent", "tone": "blue", "kind": "note", "text": "# Plan\n\n- [ ] one\n- [x] two" },
        { "id": 3, "x": 420, "y": 0, "w": 240, "h": 90, "by": "you", "kind": "note", "text": "With a file", "files": [{ "path": png, "name": "icon.png", "image": "image/png" }], "context": [{ "kind": "page", "title": "A page", "source": "example.com", "body": "Words", "note": "This one" }] },
        { "id": 4, "x": 700, "y": 0, "w": 240, "h": 160, "by": "you", "kind": "file", "path": png },
        { "id": 5, "x": 700, "y": 200, "w": 240, "h": 90, "by": "agent", "kind": "chat", "chat": 2 },
        { "id": 6, "x": 420, "y": 200, "w": 240, "h": 160, "by": "agent", "kind": "widget", "title": "To do", "parts": [{ "part": "checklist", "id": "done", "items": ["Name", "Site"] }, { "part": "slider", "id": "price", "label": "Price", "min": 1, "max": 9 }] },
        { "id": 7, "x": 0, "y": 340, "w": 220, "h": 32, "by": "you", "kind": "text", "text": "What comes next", "size": "large" },
        { "id": 8, "x": 0, "y": 400, "w": 160, "h": 96, "by": "you", "tone": "pink", "kind": "shape", "form": "diamond", "text": "Ready?" },
        { "id": 9, "x": 200, "y": 400, "w": 60, "h": 40, "by": "you", "kind": "ink", "path": "M0 0Q20 10 40 20L60 40" },
        { "id": 10, "x": 300, "y": 400, "w": 200, "h": 100, "by": "agent", "kind": "drawing", "svg": "<svg viewBox='0 0 40 20'><rect width='40' height='20' fill='red'/></svg>", "title": "A red box" },
        { "id": 11, "x": 0, "y": 540, "w": 640, "h": 400, "by": "agent", "kind": "design", "page": page, "title": "Home", "was": [page] },
        { "id": 12, "x": 700, "y": 540, "w": 4000, "h": 9, "by": "you", "tone": "blue", "kind": "sticker", "of": "a newer Molly" },
        { "id": 13, "by": "you", "x": 0, "y": 0, "w": 1, "h": 1, "kind": "arrow", "from": { "card": 2 }, "to": { "card": 8 }, "text": "then" },
        { "id": 14, "by": "you", "x": 0, "y": 0, "w": 1, "h": 1, "kind": "arrow", "from": { "card": 8 }, "to": { "at": [500.0, 520.0] }, "heads": "both" },
    ] })
}

/// Everywhere there is something in `v`, as `pointer` finds it.
fn places(v: &Value, at: String, out: &mut Vec<String>) {
    let inside: Vec<(String, &Value)> = match v {
        Value::Array(all) => all.iter().enumerate().map(|(n, v)| (n.to_string(), v)).collect(),
        Value::Object(all) => all.iter().map(|(k, v)| (k.clone(), v)).collect(),
        _ => Vec::new(),
    };
    for (key, v) in inside {
        let at = format!("{at}/{key}");
        out.push(at.clone());
        places(v, at, out);
    }
}

/// Puts something else in one place of a board's file, takes it out, or has a card there twice.
fn damage(d: &mut Dice, v: &mut Value) -> String {
    let mut all = Vec::new();
    places(v, String::new(), &mut all);
    let at = d.of(&all);
    let odd = [
        json!(null),
        json!(true),
        json!(0),
        json!(-1),
        json!(1),
        json!(2),
        json!(13),
        json!(0.5),
        json!(1e300),
        json!(-1e300),
        json!(4_294_967_295u32),
        json!(u64::MAX),
        json!(""),
        json!("far"),
        json!("arrow"),
        json!("note"),
        json!("M"),
        json!("M0 0Q"),
        json!("M1e30 0L-1e30 5"),
        json!("<svg"),
        json!("<svg viewBox='0 0 0 0'/>"),
        json!("/"),
        json!("\u{0}\u{202e}\n\r\t"),
        json!("\u{1f469}\u{200d}\u{1f467}".repeat(40)),
        json!("word ".repeat(9_000)),
        json!("x".repeat(30_000)),
        json!([]),
        json!({}),
        json!([1, 2]),
        json!([null, null]),
        json!([1e300, -1e300]),
        json!({ "a": [{}] }),
    ];
    let (inside, key) = at.rsplit_once('/').unwrap();
    let said = |v: &Value| v.to_string().chars().take(60).collect::<String>();
    match (d.to(6), v.pointer_mut(inside).unwrap()) {
        (0, Value::Object(all)) => {
            all.remove(key);
            format!("{at} taken out")
        }
        (0, Value::Array(all)) => {
            all.remove(key.parse().unwrap());
            format!("{at} taken out")
        }
        (1, Value::Array(all)) => {
            let twice = all[key.parse::<usize>().unwrap()].clone();
            all.push(twice);
            format!("{at} twice")
        }
        _ => {
            let to = d.of(&odd);
            let what = format!("{at} is {}", said(&to));
            *v.pointer_mut(&at).unwrap() = to;
            what
        }
    }
}

/// Opens a damaged board: what wasn't damaged is all there, it's sound and stays so, and everything
/// anyone does with a board can be done with it.
fn opens(seed: u64) {
    let mut d = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut file = one_of_each();
    let done: Vec<String> = (0..1 + d.to(4)).map(|_| damage(&mut d, &mut file)).collect();
    let tried = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let whole = |v: Value| {
            let mut b: Board = serde_json::from_value(v).expect("a board always reads");
            b.tidy();
            b
        };
        let b = whole(file.clone());
        // Each card nobody touched, by all but its number, which another may have now.
        let same = |a: &Card, b: &Card| (a.rect(), a.by, a.tone, &a.kind) == (b.rect(), b.by, b.tone, &b.kind);
        let before = one_of_each();
        for (n, was) in before["cards"].as_array().unwrap().iter().enumerate() {
            let there = file["cards"].as_array().is_some_and(|cards| cards.contains(was));
            let was = whole(before.clone())
                .cards
                .into_iter()
                .find(|c| Some(u64::from(c.id)) == was["id"].as_u64())
                .unwrap_or_else(|| panic!("card {n} is sound"));
            // An arrow goes with what it joined.
            if there && !matches!(was.kind, Kind::Arrow { .. }) {
                assert!(b.cards.iter().any(|c| same(c, &was)), "{was:?} is still there");
            }
        }
        let mut rt = with(Vec::new());
        rt.state.threads[0].board = b;
        rt.state.browser_agent.allowed.insert(1, true);
        rt.state.show_board(true);
        settle(&mut rt);
        sound(&rt);
        rt.update(|s, _| assert!(call(s, "board_read", json!({})).try_recv().is_ok_and(|said| said.is_ok())));
        for _ in 0..8 {
            a_turn(&mut rt, &mut d);
        }
        rt.update(|s, _| cards::finish_editing(s, Some(1)));
        while ui(&rt).history.done() > 0 {
            rt.update(|s, _| assert!(s.step_board(Some(1), false).is_some()));
            sound(&rt);
        }
    }));
    if let Err(why) = tried {
        println!("seed {seed}: {done:#?}");
        std::panic::resume_unwind(why);
    }
}

/// `one` for `usual` seeds, or for as many as `RUNS` says from `SEED` on.
fn many(usual: u64, one: impl Fn(u64) + std::panic::RefUnwindSafe) {
    let set = |name: &str, usual: u64| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(usual);
    let (from, runs) = (set("SEED", 1), set("RUNS", usual));
    let bad = (from..from + runs)
        .filter(|&seed| std::panic::catch_unwind(|| one(seed)).is_err())
        .inspect(|seed| println!("=== seed {seed} failed"))
        .count();
    assert_eq!(bad, 0, "{bad} of {runs} runs");
}

#[test]
fn a_board_is_read_as_it_was_written_with_what_only_a_later_molly_knows() {
    let mut b: Board = serde_json::from_value(one_of_each()).unwrap();
    let later = b.get(12).unwrap().clone();
    b.tidy();
    assert_eq!(b.cards.len(), one_of_each()["cards"].as_array().unwrap().len());
    assert!(matches!(&later.kind, Kind::Later(all) if all["of"] == "a newer Molly"));
    assert_eq!((later.w, later.h, later.tone.name()), (4_000.0, 9.0, "blue"));
    assert_eq!(b.get(12), Some(&later));
}

#[test]
fn a_board_opens_whatever_is_wrong_with_its_file() {
    many(60, opens);
}

#[test]
fn undo_takes_back_the_words_just_written_when_something_could_still_be_redone() {
    let mut rt =
        with(vec![(Kind::note("Milk"), [0.0, 0.0, 240.0, 44.0]), (Kind::note("Eggs"), [0.0, 100.0, 240.0, 44.0])]);
    let said = |rt: &Runtime<Molly>| board(rt).get(1).unwrap().kind.text().unwrap().clone();
    for x in [300.0, 600.0] {
        rt.update(|s, _| {
            s.edit_board(Some(1), Author::You, "Move", |b| b.shift(&BTreeSet::from([2]), x, 0.0));
        });
    }
    for _ in 0..2 {
        rt.update(|s, tx| step(s, Some(1), false, tx));
    }
    rt.update(|s, _| cards::start_editing(s, Some(1), 1));
    settle(&mut rt);
    press(&mut rt, Key::Text(" and bread".into()), Mods::default());
    settle(&mut rt);
    rt.update(|s, tx| step(s, Some(1), false, tx));
    assert_eq!(said(&rt), "Milk", "the words just written are what Undo takes back");
    rt.update(|s, tx| step(s, Some(1), true, tx));
    assert_eq!(said(&rt), "Milk and bread");
}

#[test]
fn an_arrow_led_to_a_note_left_blank_goes_with_it() {
    let mut rt = with(vec![(Kind::note("Milk"), [0.0, 0.0, 240.0, 44.0])]);
    rt.update(|s, tx| new_note(s, Some(1), Some([400.0, 300.0]), tx));
    settle(&mut rt);
    let blank = ui(&rt).editing.as_ref().expect("a new note is written in").0;
    rt.update(|s, _| {
        s.edit_board(Some(1), Author::Agent, "Agent's changes", |b| {
            b.add(
                Kind::Arrow {
                    from: End::Card(1),
                    to: End::Card(blank),
                    text: String::new(),
                    heads: Default::default(),
                },
                [0.0; 4],
                Author::Agent,
            )
        });
    });
    assert_eq!(board(&rt).cards.len(), 3);
    rt.update(|s, _| cards::finish_editing(s, Some(1)));
    assert_eq!(board(&rt).cards.iter().map(|c| c.id).collect::<Vec<_>>(), [1]);
    sound(&rt);
}

#[test]
fn an_agent_cant_take_the_arrow_being_written_on_away_with_what_it_joins() {
    let mut rt = with(vec![(Kind::note("Milk"), [0.0, 0.0, 240.0, 44.0])]);
    rt.state.browser_agent.allowed.insert(1, true);
    let ask = |rt: &mut Runtime<Molly>, edits: Value| {
        let mut answer = None;
        rt.update(|s, _| answer = Some(super::agent::tests::edit(s, edits)));
        answer.unwrap()
    };
    ask(&mut rt, json!([{ "do": "note", "text": "Its own" }])).unwrap();
    let arrow = rt
        .state
        .edit_board(Some(1), Author::You, "Add arrow", |b| {
            b.add(
                Kind::Arrow { from: End::Card(1), to: End::Card(2), text: String::new(), heads: Default::default() },
                [0.0; 4],
                Author::You,
            )
        })
        .flatten()
        .unwrap();
    rt.update(|s, _| cards::start_editing(s, Some(1), arrow));
    settle(&mut rt);
    press(&mut rt, Key::Text("then".into()), Mods::default());
    settle(&mut rt);
    let why = ask(&mut rt, json!([{ "do": "remove", "id": 2 }])).unwrap_err();
    assert!(why.contains("is writing in"), "{why}");
    rt.update(|s, _| cards::finish_editing(s, Some(1)));
    assert_eq!(board(&rt).get(arrow).and_then(|c| c.kind.text()).map(String::as_str), Some("then"));
}
