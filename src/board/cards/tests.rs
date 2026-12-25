use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use rune::{Cx, Env, Ime, Key, KeyEvent, Mods, Runtime};

use super::*;
use crate::board::model::{Board, MAX_TEXT, MAX_TITLE};
use crate::board::widget::Widget;
use crate::clock;
use crate::thread::{ApprovalOption, ApprovalState, Attachment, ContextKind, ContextRef, Item, OptionKind};
use crate::thread::{Thread, ThreadStatus};

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
    /// Draws what's on each note without its card, to see how tall it comes out by itself.
    static BARE: RefCell<Vec<Card>> = const { RefCell::new(Vec::new()) };
}

/// The new chat's board on a bare page, its cards where they lie.
fn page(s: &Molly, cx: &mut Cx<Molly>) -> El {
    theme::with_appearance(s, || {
        streamer::begin(s, cx);
        let dark = cx.system_dark();
        let (k, mc) = (theme::kit(dark, true), theme::colors(dark));
        let bare = BARE.with_borrow(|all| {
            all.iter()
                .enumerate()
                .map(|(n, c)| {
                    let writing = s
                        .boards
                        .get(&None)
                        .and_then(|ui| ui.editing.as_ref())
                        .filter(|(id, _)| *id == c.id)
                        .map(|(_, edit)| edit);
                    el().absolute(0.0, 0.0)
                        .child(col().key(format!("bare-{n}")).child(note(s, None, c, writing, MAX_H, &k, &mc)))
                })
                .collect::<Vec<_>>()
        });
        let selected = |id| s.boards.get(&None).is_some_and(|ui| ui.selected.contains(&id));
        let cards = if bare.is_empty() { s.new_board.cards.as_slice() } else { &[] }.iter().map(|c| {
            let look = Look { selected: selected(c.id), scale: SCALE.get(), ..Default::default() };
            el().key(format!("place-{}", c.id)).absolute(c.x, c.y).child(card(s, None, c, look, &k, dark))
        });
        el().key("page").focusable(true).w_full().h_full().fill(mc.page_card).children(bare).children(cards)
    })
}

/// `Runtime::update`, with what it came to.
fn tell<R>(rt: &mut Runtime<Molly>, f: impl FnOnce(&mut Molly, &mut rune::Tx) -> R) -> R {
    let mut out = None;
    rt.update(|s, tx| out = Some(f(s, tx)));
    out.expect("it ran")
}

fn showing(kinds: Vec<Kind>) -> Runtime<Molly> {
    with(crate::tests::hermetic(), kinds)
}

fn with(mut s: Molly, kinds: Vec<Kind>) -> Runtime<Molly> {
    SCALE.set(1.0);
    BARE.with_borrow_mut(Vec::clear);
    for (n, kind) in kinds.into_iter().enumerate() {
        let r = [24.0 + 280.0 * n as f32, 24.0, 240.0, 160.0];
        s.edit_board(None, Author::You, "Set up", |b| b.add(kind, r, Author::You));
    }
    s.boards.entry(None).or_default().history = Default::default();
    s.new_board.open = true;
    let mut rt = Runtime::new(s, page, (1_700.0, 900.0), Env::new(false, 2.0));
    rt.set_system_reduced_motion(true);
    rt.frame(0.0);
    rt
}

fn write_in(rt: &mut Runtime<Molly>, id: CardId) {
    rt.update(|s, _| start_editing(s, None, id));
    rt.frame(0.0);
    rt.update(|s, tx| {
        if let Some(key) = s.pending_focus.take() {
            tx.focus(key, false)
        }
    });
    rt.frame(0.0);
    assert!(
        rt.state.boards[&None].editing.as_ref().is_some_and(|(open, edit)| *open == id && edit.focused),
        "the caret is in {id}"
    );
}

/// Makes a note as a double click does: blank, and ready to write in.
fn new_note(rt: &mut Runtime<Molly>) -> CardId {
    let id = tell(rt, |s, _| {
        let id = s
            .edit_board(None, Author::You, "Add note", |b| {
                b.add(Kind::note(""), [24.0, 400.0, 240.0, 44.0], Author::You)
            })
            .flatten()
            .unwrap();
        s.boards.get_mut(&None).unwrap().fresh = Some(id);
        id
    });
    write_in(rt, id);
    id
}

fn press(rt: &mut Runtime<Molly>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(0.0);
}

fn type_in(rt: &mut Runtime<Molly>, words: &str) {
    press(rt, Key::Text(words.into()), Mods::default());
}

/// Takes out all the words there are, as Select All and Delete do.
fn empty(rt: &mut Runtime<Molly>) {
    rt.update(|s, _| {
        if let Some((_, edit)) = &mut s.boards.get_mut(&None).unwrap().editing {
            {
                let all = edit.text.len();
                edit.set_selection(0, all)
            }
        }
    });
    rt.frame(0.0);
    press(rt, Key::Backspace, Mods::default());
}

fn click(rt: &mut Runtime<Molly>, x: f32, y: f32) {
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
}

fn click_on(rt: &mut Runtime<Molly>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on the page"));
    click(rt, x, y);
}

fn rect(rt: &Runtime<Molly>, key: &str) -> [f32; 4] {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{key} is drawn")).rect
}

/// Where the text that shows `said` is.
fn place_of(rt: &Runtime<Molly>, said: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some(said))
        .unwrap_or_else(|| panic!("{said:?} is drawn"))
        .rect
}

fn drawn(rt: &Runtime<Molly>) -> Vec<String> {
    rt.elements().into_iter().filter(|e| !e.exiting).filter_map(|e| e.text).filter(|t| !t.is_empty()).collect()
}

fn label_of(rt: &Runtime<Molly>, id: CardId) -> String {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(&format!("board-card-{id}")))
        .and_then(|e| e.label)
        .unwrap()
}

fn said(rt: &Runtime<Molly>, id: CardId) -> String {
    match &rt.state.new_board.get(id).unwrap_or_else(|| panic!("{id} is on the board")).kind {
        Kind::Note { text, .. } => text.clone(),
        Kind::Group { title } => title.clone(),
        other => panic!("{other:?} says nothing"),
    }
}

fn steps(rt: &Runtime<Molly>) -> Vec<&'static str> {
    rt.state.boards[&None].history.steps().map(|s| s.what).collect()
}

fn writing(rt: &Runtime<Molly>) -> bool {
    rt.state.boards[&None].editing.is_some()
}

fn only(rt: &Runtime<Molly>) -> CardId {
    rt.state.new_board.cards[0].id
}

fn file(path: &str) -> Attachment {
    Attachment { path: path.into(), name: files::name(path).into(), image: None }
}

fn about(title: &str) -> ContextRef {
    ContextRef {
        kind: ContextKind::Page,
        title: title.into(),
        source: "example.com".into(),
        body: String::new(),
        note: String::new(),
        picture: None,
    }
}

fn waits() -> Item {
    Item::Approval {
        request_id: "r".into(),
        tool: "Bash".into(),
        summary: String::new(),
        detail: String::new(),
        state: ApprovalState::Pending,
        options: Vec::new(),
        diffs: Vec::new(),
        choice: None,
    }
}

/// A folder of its own, gone with the test.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("molly-board-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }

    fn at(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn awkward() -> Vec<String> {
    let long = "The quick brown fox jumps over the lazy dog. ".repeat(200).chars().take(MAX_TEXT).collect::<String>();
    [
        "Buy milk",
        "# Launch plan\nShip the **board** on *Friday*, then `cargo run --release` and rest.\n\nSee https://example.com/a/very/long/address/that/goes/on?with=a&query=string",
        "- one item that is long enough to wrap over a line or two\n- two\n  - deeper and also quite long, so that it wraps\n1. first\n2. second\n10. tenth, longer than the rest of them by far",
        "- [ ] milk\n- [x] eggs, a dozen, the ones from the farm shop on the corner\n[ ] bread",
        "Before\n```rust\nfn main() { println!(\"a line of code that is long enough to wrap\"); }\n\n\tlet tab = 1;\n```\nAfter",
        "```\n```",
        "> A quote that runs on for a while and wraps\n> twice\n\n---\n\n***",
        "supercalifragilisticexpialidocious".repeat(12).as_str(),
        "👩‍👩‍👧‍👦👍🏽🇫🇷 emoji 🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉",
        "هذه ملاحظة طويلة باللغة العربية، وهي تلتف على عدة أسطر لأنها **طويلة** جدا.\n- عنصر أول طويل بما يكفي ليلتف على سطرين\n- [ ] مهمة",
        "这是一条很长的中文笔记，它会在卡片里换行，因为它**很长**很长很长很长很长很长很长。\n1. 第一\n2. 第二，很长很长很长很长很长很长很长很长很长",
        "a\n\n\n\n\n\n\n\n\n\n\n\nb",
        "one\r\ntwo\r\n\r\n- three\r\n",
        "\tindented\n\t\ttwice\tand\tacross\n- \ttabbed",
        "a `chip` b `another chip here` c `and one that is long enough that it has to wrap somewhere`",
        "                                                                    spaces                                        ",
        "x",
    ].into_iter().map(str::to_owned).chain([long]).collect()
}

fn notes(w: f32) -> Vec<Card> {
    let with = [(1, 0), (0, 1), (3, 2)].map(|(files, context)| Kind::Note {
        text: if files == 1 { String::new() } else { "Look at **these**".into() },
        files: (0..files).map(|n| file(&format!("/nowhere/notes {n}.txt"))).collect(),
        context: (0..context).map(|n| about(&format!("Page {n}"))).collect(),
    });
    awkward()
        .into_iter()
        .map(Kind::note)
        .chain([Kind::note("")])
        .chain(with)
        .enumerate()
        .map(|(n, kind)| Card {
            id: n as CardId + 1,
            x: 0.0,
            y: 0.0,
            w,
            h: 40.0,
            by: Author::You,
            tone: Default::default(),
            kind,
        })
        .collect()
}

fn whole_height(c: &Card) -> f32 {
    let Kind::Note { text, files, context } = &c.kind else { panic!("only notes") };
    note_height(note::height(text, c.w - 2.0 * PAD), files.len() + context.len(), c.w)
}

const WIDTHS: [f32; 9] = [120.0, 121.0, 137.5, 160.0, 240.0, 333.3, 480.0, 777.0, 1_600.0];

#[test]
fn a_note_is_as_tall_as_it_says() {
    let mut rt = showing(vec![]);
    for w in WIDTHS {
        let all = notes(w);
        BARE.with_borrow_mut(|bare| *bare = all.clone());
        rt.update(|_, _| {});
        rt.frame(0.0);
        for (n, c) in all.iter().enumerate() {
            // An empty one draws nothing; its card is still a line tall.
            if matches!(&c.kind, Kind::Note { text, files, context } if text.is_empty() && files.is_empty() && context.is_empty())
            {
                assert_eq!(natural_height(&c.kind, w), Some(2.0 * PAD + 20.0));
                continue;
            }
            let [_, _, wide, tall] = rect(&rt, &format!("bare-{n}"));
            let says = whole_height(c);
            // Past the tallest a card can be, the rest isn't drawn at all.
            assert!(
                (tall - says).abs() < 0.5 || tall.min(says) >= MAX_H,
                "note {n}, {w} wide: drawn {tall}, says {says}\n{:?}",
                c.kind
            );
            assert_eq!(natural_height(&c.kind, w), Some(says.clamp(MIN_H, MAX_H)));
            assert!((wide - w).abs() < 0.5, "note {n} is {wide} wide, not {w}");
        }
    }
}

#[test]
fn a_note_longer_than_its_card_fades_out_over_what_comes_with_it() {
    let long = (1..=400).map(|n| format!("Line {n}")).collect::<Vec<_>>().join("\n");
    let file = Attachment { path: "/plan.txt".into(), name: "plan.txt".into(), image: None };
    let mut rt = showing(vec![]);
    for (text, files) in [(long.as_str(), vec![]), (&long, vec![file.clone()]), ("Short", vec![file])] {
        let count = files.len();
        let kind = Kind::Note { text: text.into(), files, context: Vec::new() };
        let mut c = notes(NOTE_W).remove(0);
        c.kind = kind;
        BARE.with_borrow_mut(|bare| *bare = vec![c.clone()]);
        rt.update(|_, _| {});
        rt.frame(0.0);
        let [_, top, _, tall] = rect(&rt, "bare-0");
        assert!((tall - natural_height(&c.kind, NOTE_W).unwrap()).abs() < 0.5, "{count} files: {tall}");
        let cut = rt.elements().iter().filter(|e| e.clips && e.rect[3] > MAX_H / 2.0).count();
        assert_eq!(cut, usize::from(text != "Short"), "{count} files");
        if count > 0 {
            let [_, y, _, h] = rect(&rt, &format!("board-tile-{}-0", c.id));
            assert!(y + h <= top + MAX_H, "the file is on the card");
        }
    }
}

#[test]
fn writing_is_as_tall_as_it_says() {
    let mut rt = showing(vec![]);
    for w in [120.0, 240.0, 777.0] {
        for c in notes(w) {
            let Kind::Note { text, .. } = &c.kind else { continue };
            // With the caret at the end, and in the middle of whatever is there.
            for at in [text.len(), text.len() / 2, 0] {
                BARE.with_borrow_mut(|bare| *bare = vec![c.clone()]);
                rt.update(|s, _| {
                    let mut edit = TextEdit::new(note::lines(text));
                    edit.set_selection(at, at);
                    s.boards.entry(None).or_default().editing = Some((c.id, edit));
                });
                rt.frame(0.0);
                rt.settle_all();
                rt.frame(0.0);
                let [_, _, _, tall] = rect(&rt, "bare-0");
                let says = shown_height(&rt.state, None, &c);
                assert!((tall - says).abs() < 0.5, "{w} wide, caret at {at}: drawn {tall}, says {says}\n{:?}", c.kind);
            }
        }
    }
}

#[test]
fn heights_are_sound_for_any_width() {
    for kind in [Kind::note("a word"), Kind::note(""), Kind::Widget(Widget::default())] {
        for w in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -4.0, 0.0, 1.0, 1.0e9] {
            let h = natural_height(&kind, w).unwrap();
            assert!((MIN_H..=MAX_H).contains(&h), "{w}: {h}");
        }
    }
    assert_eq!(natural_height(&Kind::Group { title: "G".into() }, 240.0), None);
    // A chat is as tall as it's pulled, and never too short for its title.
    assert_eq!(natural_height(&Kind::Chat { chat: 1 }, 240.0), None);
    assert_eq!(least_height(&Kind::Chat { chat: 1 }, 240.0), chat::LINES);
    assert_eq!(natural_height(&Kind::File { path: "/a.png".into() }, 240.0), None);
}

#[test]
fn a_card_is_drawn_at_the_height_it_has() {
    let mut rt = showing(awkward().into_iter().take(5).map(Kind::note).collect());
    rt.settle_all();
    for c in rt.state.new_board.cards.clone() {
        let [_, _, w, h] = rect(&rt, &format!("board-card-{}", c.id));
        assert!((w - c.w).abs() < 0.5 && (h - c.h).abs() < 0.5, "{w}x{h}, not {}x{}", c.w, c.h);
        assert_eq!(shown_height(&rt.state, None, &c), c.h);
    }
}

#[test]
fn words_stay_put_when_writing_starts_and_ends() {
    let mut rt =
        showing(vec![Kind::note("Plain words that go on for long enough to wrap onto a second line.\n\nMore")]);
    let id = only(&rt);
    let text = said(&rt, id);
    let (before, card) = (place_of(&rt, &text), rect(&rt, &format!("board-card-{id}")));
    write_in(&mut rt, id);
    rt.settle_all();
    let (while_writing, field) = (place_of(&rt, &text), rect(&rt, &format!("board-card-{id}")));
    assert_eq!(before[..2], while_writing[..2]);
    assert!(
        (before[3] - while_writing[3]).abs() < 0.5 && (before[2] - while_writing[2]).abs() < 0.5,
        "{before:?} {while_writing:?}"
    );
    assert_eq!(card, field);
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(place_of(&rt, &text), before);

    // A group's title too.
    let mut rt = showing(vec![Kind::Group { title: "Ideas".into() }]);
    let before = place_of(&rt, "Ideas");
    let id = only(&rt);
    write_in(&mut rt, id);
    rt.settle_all();
    let after = place_of(&rt, "Ideas");
    assert!((before[0] - after[0]).abs() < 0.51 && (before[1] - after[1]).abs() < 0.51, "{before:?} {after:?}");
}

#[test]
fn a_card_grows_as_its_words_do() {
    let mut rt = showing(vec![Kind::note("One")]);
    let id = only(&rt);
    write_in(&mut rt, id);
    let tall = |rt: &Runtime<Molly>| rect(rt, &format!("board-card-{id}"))[3];
    assert_eq!(tall(&rt), 44.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(tall(&rt), 64.0, "Return is a new line");
    type_in(&mut rt, "Two");
    assert_eq!(tall(&rt), 64.0);
    press(&mut rt, Key::Enter, Mods { cmd: true, ..Mods::default() });
    assert!(!writing(&rt));
    assert_eq!(
        (said(&rt, id).as_str(), rt.state.new_board.cards[0].h, steps(&rt)),
        ("One\nTwo", 64.0, vec!["Edit note"])
    );
}

#[test]
fn a_note_that_grew_lies_on_what_is_below_it() {
    let mut rt = showing(vec![Kind::note("One"), Kind::note("Below")]);
    let ids: Vec<CardId> = rt.state.new_board.cards.iter().map(|c| c.id).collect();
    let order = |rt: &Runtime<Molly>| rt.state.new_board.cards.iter().map(|c| c.id).collect::<Vec<_>>();
    write_in(&mut rt, ids[0]);
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(order(&rt), ids, "looking moves nothing");
    write_in(&mut rt, ids[0]);
    type_in(&mut rt, "\nTwo\nThree");
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(order(&rt), [ids[1], ids[0]]);
    tell(&mut rt, |s, _| s.step_board(None, false));
    assert_eq!(order(&rt), ids);
}

#[test]
fn typing_is_one_step_of_undo() {
    let mut rt = showing(vec![Kind::note("One")]);
    let id = only(&rt);
    // Looking changes nothing.
    write_in(&mut rt, id);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!writing(&rt) && steps(&rt).is_empty());

    write_in(&mut rt, id);
    for word in [" two", " three", "  \n\n"] {
        type_in(&mut rt, word);
    }
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!((said(&rt, id).as_str(), steps(&rt)), ("One two three", vec!["Edit note"]));
    tell(&mut rt, |s, _| s.step_board(None, false));
    assert_eq!(said(&rt, id), "One");
    tell(&mut rt, |s, _| s.step_board(None, true));
    assert_eq!(said(&rt, id), "One two three");

    // Typing and taking it back is no change either.
    let had = steps(&rt).len();
    write_in(&mut rt, id);
    type_in(&mut rt, "!");
    press(&mut rt, Key::Backspace, Mods::default());
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!((said(&rt, id).as_str(), steps(&rt).len()), ("One two three", had));
}

#[test]
fn a_new_note_and_its_words_are_one_step() {
    let mut rt = showing(vec![]);
    let id = new_note(&mut rt);
    type_in(&mut rt, "Call Ada");
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!((said(&rt, id).as_str(), steps(&rt)), ("Call Ada", vec!["Add note"]));
    tell(&mut rt, |s, _| s.step_board(None, false));
    assert!(rt.state.new_board.cards.is_empty());
    tell(&mut rt, |s, _| s.step_board(None, true));
    assert_eq!(said(&rt, id), "Call Ada");
}

#[test]
fn a_list_is_written_without_its_marks() {
    let mut rt = showing(Vec::new());
    let id = new_note(&mut rt);
    let enter = |rt: &mut Runtime<Molly>| press(rt, Key::Enter, Mods::default());
    type_in(&mut rt, "[]");
    type_in(&mut rt, " ");
    type_in(&mut rt, "Book flights");
    enter(&mut rt);
    type_in(&mut rt, "Pack");
    enter(&mut rt);
    press(&mut rt, Key::Tab, Mods::default());
    assert!(writing(&rt), "Tab stays in the note");
    press(&mut rt, Key::Command('b'), Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() });
    type_in(&mut rt, "Charger");
    enter(&mut rt);
    enter(&mut rt);
    enter(&mut rt);
    type_in(&mut rt, "Done by Friday");
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(said(&rt, id), "- [ ] Book flights\n- [ ] Pack\n    - [ ] **Charger**\nDone by Friday");
    assert_eq!(steps(&rt), ["Add note"]);
}

#[test]
fn marks_are_drawn_in_their_place_while_writing() {
    let src = "Plan\n- one that is long enough to go onto a second line of its note\n- [ ] milk\n    - [x] eggs, a dozen, from the farm shop on the corner\n\n- [ ] bread\nEnd";
    let writing_in = |src: &str| {
        let mut rt = showing(vec![Kind::note(src)]);
        let id = only(&rt);
        let ticks = |rt: &Runtime<Molly>| [2, 3, 5].map(|n| rect(rt, &format!("board-tick-{id}-{n}")));
        let before = ticks(&rt);
        write_in(&mut rt, id);
        rt.settle_all();
        assert_eq!(ticks(&rt), before);
        (rt, id, before[0][0])
    };
    let (.., right) =
        writing_in("خطة\n- عنصر أول طويل بما يكفي ليلتف على سطرين\n- [ ] مهمة\n    - [x] مهمة\n\n- [ ] مهمة");
    let (mut rt, id, left) = writing_in(src);
    assert!(right > left + 150.0, "on the side its words start");

    // One is ticked as it's written, and writing goes on where it was.
    click_on(&mut rt, &format!("board-tick-{id}-2"));
    click_on(&mut rt, &format!("board-tick-{id}-3"));
    type_in(&mut rt, "!");
    assert!(writing(&rt));
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(said(&rt, id), format!("{}!", src.replace("[ ] milk", "[x] milk").replace("[x] eggs", "[ ] eggs")));
    assert_eq!(steps(&rt), ["Edit note"]);
}

#[test]
fn the_caret_goes_around_marks() {
    let src = "one\n- two\n    - [ ] three\n> four";
    let (bare, shift) = (Mods::default(), Mods { shift: true, ..Mods::default() });
    let x = || (Key::Text("x".into()), bare);
    // On a Mac, Home goes to the start of the whole note, and ⌘← to the start of the line.
    let line_start = |shift| {
        if cfg!(target_os = "macos") {
            (Key::Left, Mods { cmd: true, shift, ..Mods::default() })
        } else {
            (Key::Home, Mods { shift, ..Mods::default() })
        }
    };
    for (at, keys, then) in [
        (9, vec![line_start(false), x()], "one\n- x|two\n    - [ ] three\n> four"),
        (6, vec![(Key::Left, bare), x()], "onex|\n- two\n    - [ ] three\n> four"),
        (3, vec![(Key::Right, bare), x()], "one\n- x|two\n    - [ ] three\n> four"),
        (0, vec![(Key::Down, bare), x()], "one\n- x|two\n    - [ ] three\n> four"),
        (4, vec![x()], "one\n- x|two\n    - [ ] three\n> four"),
        (9, vec![line_start(true), x()], "one\n- x|\n    - [ ] three\n> four"),
        (6, vec![(Key::Left, shift), x()], "onex|two\n    - [ ] three\n> four"),
        (src.len(), vec![line_start(false), (Key::Backspace, bare)], "one\n- two\n    - [ ] three\n|four"),
    ] {
        let mut rt = showing(vec![Kind::note(src)]);
        let id = only(&rt);
        write_in(&mut rt, id);
        rt.update(|s, _| s.boards.get_mut(&None).unwrap().editing.as_mut().unwrap().1.set_selection(at, at));
        rt.frame(0.0);
        let pressed = format!("{keys:?} at {at}");
        for (key, mods) in keys {
            press(&mut rt, key, mods);
        }
        let edit = &rt.state.boards[&None].editing.as_ref().unwrap().1;
        let (from, to) = edit.range();
        assert_eq!(format!("{}|{}", &edit.text[..from], &edit.text[to..]), then, "{pressed}");
    }
}

#[test]
fn marks_nothing_was_written_in_go() {
    let mut rt = showing(vec![Kind::note("Milk")]);
    let id = only(&rt);
    write_in(&mut rt, id);
    type_in(&mut rt, " ");
    press(&mut rt, Key::Command('b'), Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() });
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(said(&rt, id), "Milk");
}

#[test]
fn an_address_pasted_on_words_links_them() {
    let mut rt = showing(vec![Kind::note("See the docs")]);
    let id = only(&rt);
    write_in(&mut rt, id);
    rt.update(|s, _| s.boards.get_mut(&None).unwrap().editing.as_mut().unwrap().1.set_selection(4, 12));
    rt.frame(0.0);
    rt.paste("https://a.dev/x");
    rt.frame(0.0);
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(said(&rt, id), "See [the docs](https://a.dev/x)");
}

#[test]
fn a_page_pasted_keeps_its_format() {
    let copied = || rune::ClipboardContent::new("Trip\n\nBags").with_html("<h2>Trip</h2><ul><li>Bags</li></ul>");
    let mut rt = showing(vec![Kind::note("Plan\n")]);
    let id = only(&rt);
    write_in(&mut rt, id);
    rt.paste_content(copied());
    rt.frame(0.0);
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(said(&rt, id), "Plan\n## Trip\n- Bags");
    assert_eq!(steps(&rt).len(), 1);
    // The same on the board itself makes a note of it.
    tell(&mut rt, |s, tx| crate::board::input::paste(s, None, &copied(), None, tx));
    assert_eq!(
        rt.state.new_board.cards.iter().filter_map(|c| c.kind.text()).next_back().map(String::as_str),
        Some("## Trip\n- Bags")
    );
}

#[test]
fn a_new_note_left_empty_never_was() {
    for words in ["", "   \n "] {
        let mut rt = showing(vec![Kind::note("Before")]);
        tell(&mut rt, |s, _| s.edit_board(None, Author::You, "Move", |b| b.cards[0].x += 8.0));
        let id = new_note(&mut rt);
        if !words.is_empty() {
            type_in(&mut rt, words);
        }
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.new_board.get(id).is_none() && !writing(&rt));
        assert_eq!(steps(&rt), ["Move"], "Undo takes back what came before it");
    }
    // The same when an agent did something meanwhile.
    let mut rt = showing(vec![]);
    let id = new_note(&mut rt);
    let theirs = tell(&mut rt, |s, _| {
        s.edit_board(None, Author::Agent, "Agent's changes", |b| b.add(Kind::note("Mine"), [0.0; 4], Author::Agent))
            .flatten()
            .unwrap()
    });
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.new_board.get(id).is_none() && rt.state.new_board.get(theirs).is_some());
    assert_eq!(steps(&rt), ["Agent's changes"]);
}

#[test]
fn a_note_emptied_goes_away_and_comes_back() {
    let mut rt = showing(vec![
        Kind::note("Old"),
        Kind::Note { text: "With a file".into(), files: vec![file("/nowhere/a.txt")], context: Vec::new() },
    ]);
    let ids: Vec<CardId> = rt.state.new_board.cards.iter().map(|c| c.id).collect();
    for &id in &ids {
        write_in(&mut rt, id);
        empty(&mut rt);
        press(&mut rt, Key::Escape, Mods::default());
    }
    assert!(rt.state.new_board.get(ids[0]).is_none());
    assert_eq!(said(&rt, ids[1]), "", "its file still says something");
    assert_eq!(steps(&rt), ["Delete note", "Edit note"]);
    rt.update(|s, _| {
        s.step_board(None, false);
        s.step_board(None, false);
    });
    assert_eq!((said(&rt, ids[0]).as_str(), said(&rt, ids[1]).as_str()), ("Old", "With a file"));
}

#[test]
fn a_press_somewhere_else_keeps_the_words() {
    let mut rt = showing(vec![Kind::note("One"), Kind::note("Other")]);
    let ids: Vec<CardId> = rt.state.new_board.cards.iter().map(|c| c.id).collect();
    write_in(&mut rt, ids[0]);
    type_in(&mut rt, "!");
    click(&mut rt, 900.0, 700.0);
    assert!(!writing(&rt));
    assert_eq!(said(&rt, ids[0]), "One!");
    // Going straight on to another one leaves that one open.
    write_in(&mut rt, ids[0]);
    type_in(&mut rt, "!");
    write_in(&mut rt, ids[1]);
    type_in(&mut rt, "?");
    assert_eq!(said(&rt, ids[0]), "One!!");
    rt.update(|_, tx| tx.focus("page", false));
    rt.frame(0.0);
    assert!(!writing(&rt));
    assert_eq!(said(&rt, ids[1]), "Other?");
    // So does quitting.
    write_in(&mut rt, ids[0]);
    type_in(&mut rt, "!");
    rt.update(|s, _| finish_all(s));
    assert_eq!(said(&rt, ids[0]), "One!!!");
}

#[test]
fn what_an_agent_does_meanwhile_never_costs_the_persons_words() {
    let set = |rt: &mut Runtime<Molly>, id, to: &'static str| {
        tell(rt, |s, _| {
            s.edit_board(None, Author::Agent, "Agent's changes", |b| {
                if let Some(Kind::Note { text, .. }) = b.get_mut(id).map(|c| &mut c.kind) {
                    *text = to.into();
                }
            })
        })
    };
    // Typed in: theirs is one Undo away.
    let mut rt = showing(vec![Kind::note("One")]);
    let id = only(&rt);
    write_in(&mut rt, id);
    type_in(&mut rt, " mine");
    set(&mut rt, id, "Theirs");
    rt.frame(0.0);
    type_in(&mut rt, " too");
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(said(&rt, id), "One mine too");
    tell(&mut rt, |s, _| s.step_board(None, false));
    assert_eq!(said(&rt, id), "Theirs");
    // Only opened: theirs stays.
    write_in(&mut rt, id);
    set(&mut rt, id, "Theirs again");
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(said(&rt, id), "Theirs again");

    // Taken away: it stays while it's written in, and only it.
    let remove = |rt: &mut Runtime<Molly>| {
        tell(rt, |s, _| s.edit_board(None, Author::Agent, "Agent's changes", |b| b.cards.clear()))
    };
    let mut rt = showing(vec![Kind::note("Under"), Kind::note("One"), Kind::note("Over")]);
    let id = rt.state.new_board.cards[1].id;
    write_in(&mut rt, id);
    type_in(&mut rt, " mine");
    remove(&mut rt);
    rt.frame(0.0);
    type_in(&mut rt, " too");
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!((rt.state.new_board.cards.len(), said(&rt, id).as_str()), (1, "One mine too"));
    remove(&mut rt);
    assert!(rt.state.new_board.cards.is_empty(), "once it's done with, it can go");
}

#[test]
fn undo_takes_back_words_still_being_written() {
    let mut rt = showing(vec![Kind::note("One")]);
    let id = only(&rt);
    write_in(&mut rt, id);
    type_in(&mut rt, " two");
    assert_eq!(tell(&mut rt, |s, _| s.step_board(None, false)), Some("Edit note"));
    assert_eq!(said(&rt, id), "One");
    assert!(!writing(&rt));
    tell(&mut rt, |s, _| s.step_board(None, true));
    assert_eq!(said(&rt, id), "One two");
}

#[test]
fn a_word_being_put_together_is_kept() {
    let mut rt = showing(vec![Kind::note("")]);
    let id = only(&rt);
    write_in(&mut rt, id);
    rt.ime(Ime::Preedit("にほん".into(), None, Vec::new()));
    rt.frame(0.0);
    let c = rt.state.new_board.cards[0].clone();
    assert_eq!(shown_height(&rt.state, None, &c), 44.0);
    rt.update(|s, _| finish_editing(s, None));
    assert_eq!(said(&rt, id), "にほん");
}

#[test]
fn a_note_holds_only_so_much() {
    let mut rt = showing(vec![Kind::note("x".repeat(MAX_TEXT - 2))]);
    let id = only(&rt);
    write_in(&mut rt, id);
    for _ in 0..4 {
        type_in(&mut rt, "é");
    }
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(said(&rt, id).chars().count(), MAX_TEXT);
}

/// The words of a card once `pasted` came in where `picked` is, and what Molly said about it.
fn after_paste(kind: Kind, picked: std::ops::Range<usize>, pasted: &str) -> (String, Option<String>) {
    let mut rt = showing(vec![kind]);
    let id = only(&rt);
    write_in(&mut rt, id);
    tell(&mut rt, |s, _| {
        s.boards.get_mut(&None).unwrap().editing.as_mut().unwrap().1.set_selection(picked.start, picked.end)
    });
    rt.paste(pasted);
    rt.frame(0.0);
    press(&mut rt, Key::Escape, Mods::default());
    let words = rt.state.new_board.get(id).and_then(|c| c.kind.text()).cloned().unwrap_or_default();
    (words, rt.state.toast.take().map(|t| t.message))
}

#[test]
fn what_is_too_long_to_paste_stays_out_and_molly_says_why() {
    let text = |said: &str| Kind::Text { text: said.into(), size: Default::default() };
    let shape = |said: &str| Kind::Shape { form: Form::Box, text: said.into() };
    let kinds: [(&dyn Fn(&str) -> Kind, usize, &str); 3] = [
        (
            &|said| Kind::note(said),
            MAX_TEXT,
            "Nothing was pasted: a note holds up to 8,000 characters. Paste it in parts.",
        ),
        (&text, MAX_TEXT, "Nothing was pasted: text on the board holds up to 8,000 characters. Paste it in parts."),
        (&shape, MAX_TITLE, "Nothing was pasted: a shape holds up to 200 characters. Paste it in a note instead."),
    ];
    for &(kind, most, why) in &kinds {
        let end = |pasted: &str| after_paste(kind("ab"), 2..2, pasted);
        let (words, said) = end(&"x".repeat(most - 1));
        assert_eq!((words.chars().count(), said.as_deref()), (2, Some(why)));
        assert_eq!(end(&"x".repeat(most - 2)), (format!("ab{}", "x".repeat(most - 2)), None), "just what fits");
        // What's picked makes way for it.
        assert_eq!(after_paste(kind("ab"), 0..2, &"é".repeat(most)), ("é".repeat(most), None));
    }

    let mut rt = showing(vec![]);
    let words = "word ".repeat(2_000);
    tell(&mut rt, |s, tx| crate::board::input::paste(s, None, &rune::ClipboardContent::new(&words), None, tx));
    assert!(rt.state.new_board.cards.is_empty() && steps(&rt).is_empty());
    assert_eq!(rt.state.toast.take().unwrap().message, kinds[0].2);
}

#[test]
fn a_group_is_named_in_place() {
    let mut rt = showing(vec![Kind::Group { title: "Ideas".into() }]);
    let id = only(&rt);
    write_in(&mut rt, id);
    type_in(&mut rt, "  for\tlater ");
    press(&mut rt, Key::Enter, Mods::default());
    assert!(!writing(&rt));
    assert_eq!((said(&rt, id).as_str(), steps(&rt)), ("Ideas for later", vec!["Rename group"]));
    // With no name it draws none.
    write_in(&mut rt, id);
    empty(&mut rt);
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(said(&rt, id), "");
    assert!(drawn(&rt).is_empty());
    assert_eq!(label_of(&rt, id), "Untitled group");
}

#[test]
fn writing_in_what_isnt_written_does_nothing() {
    let mut rt = showing(vec![Kind::File { path: "/nowhere/a.txt".into() }, Kind::Chat { chat: 9 }]);
    let ids: Vec<CardId> = rt.state.new_board.cards.iter().map(|c| c.id).chain([999]).collect();
    for id in ids {
        rt.update(|s, _| {
            start_editing(s, None, id);
            start_editing(s, Some(404), id);
        });
        assert!(!writing(&rt) && rt.state.pending_focus.is_none());
    }
    rt.update(|s, _| {
        finish_editing(s, None);
        finish_editing(s, Some(404));
    });
}

#[test]
fn a_tick_is_ticked_where_it_is() {
    let mut rt = showing(vec![Kind::note("To buy\r\n- [ ] milk\r\n- [x] eggs")]);
    let id = only(&rt);
    let [x, y, w, h] = rect(&rt, &format!("board-tick-{id}-1"));
    assert!(w >= 24.0 && h >= 24.0 && x > 24.0 && y > 24.0);
    click_on(&mut rt, &format!("board-tick-{id}-1"));
    click_on(&mut rt, &format!("board-tick-{id}-2"));
    assert_eq!(
        (said(&rt, id).as_str(), steps(&rt)),
        ("To buy\n- [x] milk\n- [ ] eggs", vec!["Edit note", "Edit note"])
    );
    rt.update(|s, _| {
        s.step_board(None, false);
        s.step_board(None, false);
    });
    assert_eq!(said(&rt, id), "To buy\r\n- [ ] milk\r\n- [x] eggs");
}

#[test]
fn a_link_opens() {
    let mut rt = showing(vec![Kind::note("[the docs](https://example.com/docs)")]);
    rt.state.settings.open_links_in_molly = false;
    let [x, y, ..] = place_of(&rt, "the docs");
    click(&mut rt, x + 12.0, y + 10.0);
    assert_eq!(rt.take_url_requests(), ["https://example.com/docs"]);
    assert!(!writing(&rt));
}

#[test]
fn hidden_addresses_stay_hidden_on_every_card() {
    let mut s = crate::tests::hermetic();
    s.settings.streamer_mode = true;
    s.threads.push(Thread::new(7, "Mail ada@example.com".into(), None));
    let secret = "ada@example.com";
    let kinds = vec![
        Kind::note(format!("Write to {secret}\n- [ ] **{secret}**\n[{secret}](mailto:{secret})\n```\n{secret}\n```")),
        Kind::File { path: format!("/home/{secret}/{secret}.txt") },
        Kind::Chat { chat: 7 },
        Kind::Group { title: format!("For {secret}") },
        Kind::Note {
            text: String::new(),
            files: vec![file(&format!("/x/{secret}.txt"))],
            context: vec![about(secret)],
        },
    ];
    let mut rt = with(s, kinds);
    for scale in [1.0, 0.2] {
        SCALE.set(scale);
        rt.update(|_, _| {});
        rt.frame(0.0);
        let heard: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|e| e.role != "mark" && e.label.as_ref().is_some_and(|l| l.contains("@example")))
            .map(|e| (e.key, e.role, e.label))
            .collect();
        assert!(heard.is_empty(), "{scale}: {heard:?}");
        let tree = rt.accessibility_json().to_string();
        assert!(!tree.contains("@example"), "{scale}: {tree}");
    }
    // Pressing one shows it, and doesn't open a letter to it.
    SCALE.set(1.0);
    rt.update(|_, _| {});
    rt.frame(0.0);
    let note = rt
        .state
        .new_board
        .cards
        .iter()
        .find(|c| matches!(&c.kind, Kind::Note { text, .. } if !text.is_empty()))
        .unwrap()
        .id;
    let id = streamer::id_of(&format!("board-new-{note}"), secret);
    let [x, y, w, h] = rect(&rt, &id);
    click(&mut rt, x + w / 2.0, y + h / 2.0);
    rt.frame(0.0);
    assert!(rt.take_url_requests().is_empty());
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains(secret), "{tree}");
}

#[test]
fn a_chat_says_what_it_is_doing() {
    let mut s = crate::tests::hermetic();
    let now = clock::now();
    let chat = |id, title: &str| {
        let mut t = Thread::new(id, title.into(), None);
        t.provider = "claude".into();
        t.updated_at = now as u64;
        t
    };
    let mut asks = chat(1, "Asks");
    asks.status = ThreadStatus::Waiting;
    asks.push(waits());
    let mut works = chat(2, "Works");
    works.status = ThreadStatus::Working;
    works.turn_since = Some(now - 200);
    works.streaming = "Half".into();
    let mut rests = chat(3, "Rests");
    rests.updated_at = now as u64 - 3 * 3_600;
    let mut blank = chat(4, "");
    blank.provider = String::new();
    s.threads = vec![asks, works, rests, blank];
    let rt = with(s, [1, 2, 3, 4, 5].map(|chat| Kind::Chat { chat }).to_vec());
    let texts = drawn(&rt);
    for words in ["Run this command?", "Writing a reply · 3m", "3h ago", "Just now", "New chat", "Deleted chat"] {
        assert!(texts.iter().any(|t| t == words), "{words} in {texts:?}");
    }
    assert_eq!(rt.elements().iter().filter(|e| e.label.as_deref() == Some(Attention::Input.label())).count(), 1);
    assert_eq!(
        rt.state.new_board.cards.iter().map(|c| c.h).collect::<Vec<_>>(),
        [160.0; 5],
        "each as tall as it was put there"
    );
    let ids: Vec<CardId> = rt.state.new_board.cards.iter().map(|c| c.id).collect();
    assert_eq!(label_of(&rt, ids[1]), "Chat: Works. Writing a reply · 3m");
    assert_eq!(label_of(&rt, ids[4]), "Deleted chat");
}

#[test]
fn a_chats_card_asks_its_question_once() {
    let mut s = crate::tests::hermetic();
    let mut chat = Thread::new(1, "Asks".into(), None);
    chat.status = ThreadStatus::Waiting;
    let Item::Approval { mut summary, mut options, .. } = waits() else { unreachable!() };
    summary.push_str("cargo test");
    options.extend([
        ApprovalOption::new("allow", "", OptionKind::AllowOnce),
        ApprovalOption::new("deny", "", OptionKind::RejectOnce),
    ]);
    chat.push(Item::Approval {
        request_id: "r".into(),
        tool: "Bash".into(),
        summary,
        detail: String::new(),
        state: ApprovalState::Pending,
        options,
        diffs: Vec::new(),
        choice: None,
    });
    s.threads = vec![chat];
    s.edit_board(None, Author::You, "Set up", |b| {
        b.add(Kind::Chat { chat: 1 }, [24.0, 24.0, chat::SIZE[0], chat::SIZE[1]], Author::You)
    });
    let rt = with(s, Vec::new());
    let texts = drawn(&rt);
    assert_eq!(texts.iter().filter(|t| *t == "Run this command?").count(), 1, "{texts:?}");
    assert!(texts.iter().any(|t| t == "cargo test") && texts.iter().any(|t| t == "Run command"), "{texts:?}");
}

#[test]
fn a_board_can_hold_the_chat_its_on() {
    let mut s = crate::tests::hermetic();
    s.threads.push(Thread::new(1, "Itself".into(), None));
    s.active_thread = Some(1);
    s.edit_board(Some(1), Author::You, "Add", |b| b.add(Kind::Chat { chat: 1 }, [0.0; 4], Author::You));
    let c = s.board(Some(1)).unwrap().cards[0].clone();
    assert_eq!(title(&s, &c), "Itself");
    assert_eq!(words(&s, &c), "Itself\nJust now");
}

fn look_again(rt: &mut Runtime<Molly>, at: f64) -> bool {
    let changed = tell(rt, |s, tx| s.poll_board_files(at, tx));
    rt.frame(0.0);
    changed
}

#[test]
fn a_file_that_goes_says_so_and_comes_back() {
    let dir = Folder::new("files");
    let (path, folder) = (dir.at("plan.txt"), dir.at("shots"));
    std::fs::write(&path, "one").unwrap();
    std::fs::create_dir(&folder).unwrap();
    let mut rt = showing(vec![
        Kind::File { path: path.clone() },
        Kind::File { path: folder.clone() },
        Kind::Note { text: String::new(), files: vec![file(&path)], context: Vec::new() },
    ]);
    let says = |rt: &Runtime<Molly>, what: &str| drawn(rt).iter().filter(|t| t.starts_with(what)).count();
    let places = |rt: &Runtime<Molly>| {
        rt.state.new_board.cards.iter().map(|c| rect(rt, &format!("board-card-{}", c.id))).collect::<Vec<_>>()
    };
    look_again(&mut rt, 0.0);
    assert_eq!((says(&rt, "Missing"), says(&rt, "Folder"), says(&rt, "plan.txt")), (0, 1, 2));
    let before = places(&rt);

    std::fs::remove_file(&path).unwrap();
    assert!(!look_again(&mut rt, 1.0), "it doesn't look again at once");
    assert!(look_again(&mut rt, 4.0));
    assert_eq!(says(&rt, "Missing"), 2);
    assert!(label_of(&rt, only(&rt)).contains("Missing"));
    assert_eq!(places(&rt), before, "it keeps its place");
    assert!(!look_again(&mut rt, 8.0), "nothing new, nothing drawn again");

    std::fs::write(&path, "two").unwrap();
    assert!(look_again(&mut rt, 12.0));
    assert_eq!(says(&rt, "Missing"), 0);

    // Nobody looks while the board isn't there to see.
    std::fs::remove_file(&path).unwrap();
    rt.state.new_board.open = false;
    assert!(!look_again(&mut rt, 20.0));
    rt.state.new_board.open = true;
    assert!(look_again(&mut rt, 20.1), "and it looks as soon as it is");
}

#[test]
fn a_picture_shows_itself_and_follows_the_file() {
    let dir = Folder::new("pictures");
    let path = dir.at("wide.png");
    let paint = |w, h, ink| image::RgbaImage::from_pixel(w, h, image::Rgba(ink)).save(&path).unwrap();
    paint(80, 40, [200, 30, 30, 255]);
    let mut rt = showing(vec![Kind::File { path: path.clone() }]);
    look_again(&mut rt, 0.0);
    until(&mut rt, |rt| files::shown_size(&rt.state, &path) == Some([80.0, 40.0]));
    assert!(drawn(&rt).is_empty(), "its name is in its label");
    assert!(label_of(&rt, only(&rt)).starts_with("wide.png"));
    // Drawn over, it's read again, and the one before stays up until it is.
    paint(40, 40, [30, 30, 200, 255]);
    assert!(look_again(&mut rt, 4.0));
    assert!(files::shown_size(&rt.state, &path).is_some());
    until(&mut rt, |rt| files::shown_size(&rt.state, &path) == Some([40.0, 40.0]));
    // Something that isn't a picture after all shows its name.
    std::fs::write(&path, "not a picture").unwrap();
    assert!(look_again(&mut rt, 8.0));
    until(&mut rt, |rt| drawn(rt).first().is_some_and(|t| t == "wide.png"));
}

/// Draws until `done`, while pictures load on their own threads. One that lands after the frame
/// that asked for it isn't up yet, so it's drawn once more.
fn until(rt: &mut Runtime<Molly>, done: impl Fn(&Runtime<Molly>) -> bool) {
    let draw = |rt: &mut Runtime<Molly>| {
        tell(rt, |s, _| s.sync_pictures());
        rt.frame(0.0);
    };
    for _ in 0..300 {
        draw(rt);
        if done(rt) {
            return draw(rt);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("it never came");
}

#[test]
fn from_far_away_a_card_is_its_first_line_or_plain_paper() {
    let mut s = crate::tests::hermetic();
    let mut asks = Thread::new(1, "Asks".into(), None);
    asks.status = ThreadStatus::Waiting;
    asks.push(waits());
    s.threads = vec![asks, Thread::new(2, "Rests".into(), None)];
    let only_files = Kind::Note { text: String::new(), files: vec![file("/nowhere/a.txt")], context: Vec::new() };
    let mut rt = with(
        s,
        vec![
            Kind::note("# Launch\n- one\n- two\n- three\n- four"),
            Kind::note("Hi"),
            Kind::Group { title: "Ideas".into() },
            Kind::Chat { chat: 1 },
            Kind::Chat { chat: 2 },
            only_files,
            Kind::note(""),
        ],
    );
    for scale in [0.44, 0.3, 0.2, 0.1, 0.02] {
        SCALE.set(scale);
        rt.update(|_, _| {});
        rt.frame(0.0);
        let texts = drawn(&rt);
        assert!(
            texts.iter().all(|t| ["Launch", "Hi", "Ideas", "Asks", "Rests", "a.txt"].contains(&t.as_str())),
            "{scale}: {texts:?}"
        );
        // Whole words, or the pointer has them.
        let asked: Vec<String> = rt.elements().into_iter().filter(|e| !e.exiting).filter_map(|e| e.help).collect();
        for said in ["Launch", "Hi", "Asks", "Rests", "a.txt"] {
            let whole = texts.iter().any(|t| t == said);
            assert!(whole || asked.iter().any(|t| t.contains(said)), "{scale}: {said} in {texts:?} or {asked:?}");
            assert!(whole || scale < 0.2, "{scale}: {said} in {texts:?}");
        }
        let dots = rt
            .elements()
            .into_iter()
            .filter(|e| !e.exiting && e.label.as_deref() == Some(Attention::Input.label()))
            .count();
        assert_eq!(dots, 1, "{scale}: the chat that waits still says so");
        for c in &rt.state.new_board.cards {
            let [_, _, w, h] = rect(&rt, &format!("board-card-{}", c.id));
            assert!((w - c.w).abs() < 0.5 && (h - c.h).abs() < 0.5, "it's as large as ever");
        }
    }
    let size = |scale: f32| larger(theme::kit(false, true).ty.ui, scale, 400.0).size;
    assert!(size(0.4) * 0.4 >= 10.0 && size(0.2) * 0.2 >= 10.0 && size(0.4) < size(0.2));
}

#[test]
fn a_card_can_be_named_and_read_aloud() {
    let mut s = crate::tests::hermetic();
    let mut b = Board::default();
    let mut add = |kind| {
        let id = b.add(kind, [0.0, 0.0, 240.0, 80.0], Author::You).unwrap();
        b.get(id).unwrap().clone()
    };
    let long = add(Kind::note(format!("\n## {}", "word ".repeat(40))));
    let bare = add(Kind::Note { text: " ".into(), files: vec![file("/tmp/a b.txt")], context: vec![] });
    let all = [
        add(Kind::note("")),
        add(Kind::File { path: "/tmp/shots/".into() }),
        add(Kind::Group { title: "  ".into() }),
        add(Kind::Widget(Widget::default())),
    ];
    s.new_board = b;
    let name = title(&s, &long);
    assert!(name.starts_with("word word") && !name.contains('…') && name.chars().count() <= 80 && !name.contains('\n'));
    assert_eq!(title(&s, &bare), "a b.txt");
    assert_eq!(all.each_ref().map(|c| title(&s, c)), ["Empty note", "shots", "Untitled group", "Untitled"]);
    assert_eq!(words(&s, &bare), "/tmp/a b.txt");
    assert!(all.iter().all(|c| !label(&s, c).trim().is_empty()));
}
