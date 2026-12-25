//! How much work Molly does for the things people do all the time, on a workspace much larger
//! than most: hundreds of chats, one of them very long, a full board and a large change.
//!
//! The tests here compare how often each asks for memory with a little there and with a lot, so they
//! say the same on every machine. `scripts/dev.sh speed` times each step in a release build.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Instant;

use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::shell::view;
use crate::state::{Molly, Project, RailTab};
use crate::tests::hermetic;
use crate::thread::{Item, Thread, ThreadStatus, ToolState};

/// Counts what each test's own thread asks for, so tests running beside it don't show.
struct Counting;

thread_local! {
    pub(crate) static ALLOCS: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

#[inline(never)]
fn count(bytes: usize) {
    // Gone while a thread ends.
    let _ = ALLOCS.try_with(|n| {
        let (times, all) = n.get();
        n.set((times + 1, all + bytes as u64));
    });
}

// SAFETY: every call goes on to the system's allocator as it came.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(size);
        unsafe { System.realloc(p, layout, size) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const PROSE: &str = "The **retry** loop sits in `src/net/fetch.rs`, and calls `backoff` between tries:\n\n\
    1. It waits 200 ms, then doubles.\n2. It gives up after three.\n\n\
    ```rust\nfn fetch(url: &str) -> Result<Value> {\n    let body = retry(3, || get(url))?;\n    Ok(serde_json::from_str(&body)?)\n}\n```\n\n\
    See [the notes](docs/net.md) for why the first wait is short, and what a server that asks for more gets.";

/// A chat of `turns` questions, each with some work and an answer.
fn chat(id: usize, turns: usize, output: usize) -> Thread {
    let mut t = Thread::new(id, format!("Check issue #{id} in the search index"), Some(1 + id % 4));
    t.provider = "codex".into();
    t.updated_at = 1_790_000_000 - id as u64 * 60;
    for n in 0..turns {
        t.items.push(Item::User {
            text: format!("What about part {n}?"),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        t.items.push(Item::Thought { text: format!("Part {n} needs a look at the index first.") });
        for step in 0..3 {
            t.items.push(Item::Tool {
                id: format!("{n}-{step}"),
                name: "Read".into(),
                summary: format!("src/part_{n}/{step}.rs"),
                state: ToolState::Done,
                output: "a line of a file\n".repeat(output / 17),
                diffs: Vec::new(),
                steps: Vec::new(),
            });
        }
        t.items.push(Item::Assistant { text: format!("Part {n}. {PROSE}") });
    }
    t.touch();
    t
}

/// `chats` chats in four projects, the first of them `turns` long and open.
fn workspace(chats: usize, turns: usize) -> Molly {
    let mut s = hermetic();
    for id in 1..=4 {
        s.projects.push(Project { id, name: format!("Project {id}"), path: format!("/nonexistent/project-{id}") });
        s.project_icon_asked.insert(id);
    }
    s.active_project = Some(2);
    s.next_project_id = 5;
    s.threads.push(chat(1, turns, 2_000));
    s.threads.extend((2..=chats).map(|id| chat(id, 2, 200)));
    s.next_thread_id = chats + 1;
    s.active_thread = Some(1);
    s
}

/// What one step took: thousandths of a second in the middle of the runs, the slowest twentieth,
/// and what it asked the allocator for.
#[derive(Clone, Copy)]
struct Cost {
    ms: f64,
    slow: f64,
    allocs: u64,
    bytes: u64,
}

fn cost(times: usize, mut step: impl FnMut(usize)) -> Cost {
    let mut ms = Vec::with_capacity(times);
    let from = ALLOCS.get();
    for n in 0..times {
        let at = Instant::now();
        step(n);
        ms.push(at.elapsed().as_secs_f64() * 1_000.0);
    }
    let to = ALLOCS.get();
    ms.sort_by(f64::total_cmp);
    Cost {
        ms: ms[times / 2],
        slow: ms[times * 19 / 20],
        allocs: (to.0 - from.0) / times as u64,
        bytes: (to.1 - from.1) / times as u64,
    }
}

fn open(s: Molly) -> Runtime<Molly> {
    let mut rt = Runtime::new(s, view, (1440.0, 900.0), Env::new(true, 2.0));
    rt.on_key = Some(crate::shell::on_key);
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<Molly>) {
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
}

/// What `main.rs` does before every frame, then the frame.
fn frame(rt: &mut Runtime<Molly>, n: usize) {
    rt.update(|s, tx| {
        crate::poll(s, n as f64 / 60.0, tx);
    });
    rt.frame(1.0 / 60.0);
}

fn typing(s: Molly) -> Cost {
    let mut rt = open(s);
    rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, false));
    settle(&mut rt);
    let cost = cost(60, |n| {
        rt.key(KeyEvent { key: Key::Text(if n % 6 == 5 { " " } else { "a" }.into()), mods: Mods::default() });
        frame(&mut rt, n);
    });
    assert!(rt.state.composer.text.len() >= 60, "the chat box took the words");
    cost
}

fn arriving(mut s: Molly, already: usize) -> Cost {
    s.settings.assistant_streaming = true;
    s.threads[0].status = ThreadStatus::Working;
    s.threads[0].items.push(Item::User {
        text: "And now?".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    s.threads[0].touch();
    s.threads[0].streaming = format!("{PROSE}\n\n").repeat(already);
    let mut rt = open(s);
    let words = ["The ", "next ", "part ", "reads ", "`the index` ", "again.\n\n"];
    cost(120, |n| {
        rt.update(|s, _| s.threads[0].streaming.push_str(words[n % words.len()]));
        frame(&mut rt, n);
    })
}

fn switching(s: Molly) -> Cost {
    let mut rt = open(s);
    cost(40, |n| {
        rt.update(|s, _| s.open_chat(if n % 2 == 0 { 2 } else { 1 }));
        frame(&mut rt, n);
    })
}

fn scrolling(s: Molly) -> Cost {
    let mut rt = open(s);
    cost(240, |n| {
        rt.wheel(800.0, 400.0, if n < 200 { 240.0 } else { -240.0 });
        frame(&mut rt, n);
    })
}

fn scrolling_chats(s: Molly) -> Cost {
    let mut rt = open(s);
    cost(120, |n| {
        rt.wheel(100.0, 500.0, -120.0);
        frame(&mut rt, n);
    })
}

fn resting(s: Molly) -> Cost {
    let mut rt = open(s);
    cost(120, |n| frame(&mut rt, n))
}

fn opening(make: impl Fn() -> Molly) -> Cost {
    let mut all: Vec<Molly> = (0..5).map(|_| make()).collect();
    cost(5, |_| {
        let mut rt = Runtime::new(all.pop().unwrap(), view, (1440.0, 900.0), Env::new(true, 2.0));
        rt.frame(0.0);
    })
}

fn board(mut s: Molly, cards: usize) -> Molly {
    use crate::board::model::{Card, Kind};
    let cards: Vec<Card> = (0..cards)
        .map(|n| Card {
            id: n as u32 + 1,
            x: (n % 25) as f32 * 272.0,
            y: (n / 25) as f32 * 168.0,
            w: 240.0,
            h: 144.0,
            by: Default::default(),
            tone: Default::default(),
            kind: Kind::note(format!(
                "**Note {n}**\n\nWhat the index does with part {n}, and why it matters.\n\n- one\n- two"
            )),
        })
        .collect();
    s.threads[0].board.cards = cards;
    s.show_board(true);
    s
}

/// A board of everything there is, a third of it notes: groups, words, shapes, arrows and pictures.
fn mixed(mut s: Molly, cards: usize) -> Molly {
    use crate::board::model::{Author, Board, End, Form, Kind, TextSize};
    let picture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("packaging/backgrounds/bradford-coast-of-labrador.jpg")
        .to_string_lossy()
        .into_owned();
    let mut b = Board::default();
    for n in 0..cards.div_ceil(10) {
        let [x, y] = [(n % 10) as f32 * 640.0, (n / 10) as f32 * 520.0];
        let mut put =
            |kind, [dx, dy, w, h]: [f32; 4]| b.add(kind, [x + dx, y + dy, w, h], Author::You).expect("there's room");
        put(Kind::Group { title: format!("Part {n}") }, [0.0, 0.0, 600.0, 480.0]);
        let [one, two, three] = [0.0, 1.0, 2.0].map(|row| {
            put(
                Kind::note(format!("**Note {n}.{row}**\n\nWhat it does, and why it matters.\n\n- one\n- two")),
                [16.0, 40.0 + row * 148.0, 240.0, 132.0],
            )
        });
        put(Kind::File { path: picture.clone() }, [320.0, 40.0, 240.0, 150.0]);
        let shape = put(Kind::Shape { form: Form::Diamond, text: "Ready?".into() }, [320.0, 208.0, 160.0, 96.0]);
        let words =
            put(Kind::Text { text: "What comes next".into(), size: TextSize::Large }, [320.0, 330.0, 220.0, 32.0]);
        for (from, to) in [(one, shape), (two, words), (three, words)] {
            put(
                Kind::Arrow {
                    from: End::Card(from),
                    to: End::Card(to),
                    text: String::new(),
                    heads: Default::default(),
                },
                [0.0; 4],
            );
        }
    }
    b.tidy();
    s.threads[0].board = b;
    s.show_board(true);
    s
}

/// An agent putting one more note on the board, and Undo taking it back.
fn agents_note(s: Molly) -> Cost {
    use crate::board::model::{Author, Kind};
    let mut rt = open(s);
    cost(40, |n| {
        rt.update(|s, _| {
            if n % 2 == 1 {
                s.step_board(Some(1), false);
                return;
            }
            s.edit_board(Some(1), Author::Agent, "Agent's changes", |b| {
                b.add(Kind::note("One more"), [-300.0, 0.0, 240.0, 44.0], Author::Agent)
            });
        });
        frame(&mut rt, n);
    })
}

fn panning(s: Molly) -> Cost {
    let mut rt = open(s);
    cost(120, |n| {
        rt.wheel_xy(800.0, 400.0, -40.0, -25.0);
        frame(&mut rt, n);
    })
}

/// Closer and back, as two fingers do.
fn zooming(s: Molly) -> Cost {
    let mut rt = open(s);
    cost(120, |n| {
        rt.magnify_event(rune::MagnifyEvent::new(if n % 60 < 30 { 0.012 } else { -0.012 }).at(800.0, 400.0));
        frame(&mut rt, n);
    })
}

fn change(files: usize, lines: usize) -> Vec<rune_kit::diff::FileDiff> {
    (0..files)
        .map(|f| {
            let old: String = (0..lines)
                .map(|n| format!("    let value_{n} = compute(input, {n}); // line {n} of file {f}\n"))
                .collect();
            let new = old.lines().enumerate().fold(String::new(), |mut out, (n, line)| {
                out.push_str(line);
                if n % 5 == 0 {
                    out.push_str(" changed");
                }
                out.push('\n');
                out
            });
            rune_kit::diff::FileDiff::from_texts(format!("src/file_{f}.rs"), &old, &new)
        })
        .collect()
}

fn changes(mut s: Molly, files: usize) -> Molly {
    // A folder that's there, and reads of it that never land: either would clear the made-up files.
    let here = std::env::temp_dir().to_string_lossy().into_owned();
    s.projects.iter_mut().find(|p| p.path == "/nonexistent/project-2").expect("the open chat's project").path =
        here.clone();
    s.defer_jobs();
    s.rail.toggle();
    s.rail_tab = RailTab::Changes;
    s.sync_auto_refresh(0.0);
    s.land_changes(s.rail_req, &here, "main".into(), change(files, 1_000), files, Vec::new());
    s
}

fn scrolling_changes(s: Molly) -> Cost {
    // Coming back to Changes reads the folder again, and this one isn't there.
    let mut s = s;
    s.auto_refresh.shown = true;
    let mut rt = open(s);
    let (x, y) = rt.find("back-right-page").expect("the changes show");
    let files = rt.state.rail_diffs.files().len();
    // Down and back up, so a short list doesn't spend the runs at its end.
    let cost = cost(120, |n| {
        rt.wheel(x, y, if n / 8 % 2 == 0 { -240.0 } else { 240.0 });
        frame(&mut rt, n);
    });
    assert_eq!(rt.state.rail_diffs.files().len(), files, "nothing read the changes again in between");
    cost
}

/// Saving, as an answer arrives in a long chat.
fn saving(s: Molly) -> Cost {
    let dir = std::env::temp_dir().join(format!("molly-speed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut store, _) = crate::store::Store::open_at(dir.clone());
    let mut s = s;
    s.threads[0].status = ThreadStatus::Working;
    store.sync(&s);
    store.flush();
    let cost = cost(20, |_| {
        s.threads[0].push(Item::Assistant { text: PROSE.into() });
        store.sync(&s);
    });
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
    cost
}

const CMD: Mods = Mods { cmd: true, shift: false, alt: false, ctrl: false, logo: false };

/// As the window hands Molly a key: before what has the caret, then to it.
fn press(rt: &mut Runtime<Molly>, key: Key, mods: Mods) {
    let ev = KeyEvent { key, mods };
    let taken = std::rc::Rc::new(Cell::new(false));
    let (took, first) = (taken.clone(), ev.clone());
    rt.update(move |s, tx| took.set(crate::shell::on_key_capture(s, &first, tx)));
    if !taken.get() {
        rt.key(ev);
    }
}

/// Goes back and forth between two things: only the way there is counted.
fn between(s: Molly, there: impl Fn(&mut Runtime<Molly>), back: impl Fn(&mut Runtime<Molly>)) -> Cost {
    let mut rt = open(s);
    let mut all = Cost { ms: 0.0, slow: 0.0, allocs: 0, bytes: 0 };
    let mut ms = Vec::new();
    for n in 0..20 {
        let one = cost(1, |_| {
            there(&mut rt);
            frame(&mut rt, n);
        });
        ms.push(one.ms);
        (all.allocs, all.bytes) = (all.allocs + one.allocs / 20, all.bytes + one.bytes / 20);
        settle(&mut rt);
        back(&mut rt);
        settle(&mut rt);
    }
    ms.sort_by(f64::total_cmp);
    Cost { ms: ms[10], slow: ms[19], ..all }
}

/// Searching everything, a letter at a time.
fn searching(s: Molly, words: &str) -> Cost {
    let mut rt = open(s);
    press(&mut rt, Key::Command('k'), CMD);
    settle(&mut rt);
    let words: Vec<char> = words.chars().collect();
    cost(words.len(), |n| {
        press(&mut rt, Key::Text(words[n].to_string()), Mods::default());
        frame(&mut rt, n);
    })
}

/// One answer with a very long block of code and as much prose.
fn huge(mut s: Molly, lines: usize) -> Molly {
    let code: String = (0..lines).map(|n| format!("    let value_{n} = compute(input, {n}); // line {n}\n")).collect();
    let t = &mut s.threads[1];
    t.items.push(Item::User {
        text: "Show me all of it.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.items.push(Item::Assistant {
        text: format!("All of it:\n\n```rust\n{code}```\n\n{}", format!("{PROSE}\n\n").repeat(lines / 20)),
    });
    t.touch();
    s
}

fn second(mut s: Molly) -> Molly {
    s.open_chat(2);
    s
}

fn opening_second(s: Molly) -> Cost {
    between(
        s,
        |rt| {
            rt.update(|s, _| s.open_chat(2));
        },
        |rt| {
            rt.update(|s, _| s.open_chat(1));
        },
    )
}

/// An answer arriving inside a long block of code.
fn coding(mut s: Molly, lines: usize) -> Cost {
    s.settings.assistant_streaming = true;
    let t = &mut s.threads[0];
    t.status = ThreadStatus::Working;
    t.items.push(Item::User {
        text: "Write it.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.touch();
    t.streaming = format!(
        "Here:\n\n```rust\n{}",
        (0..lines).map(|n| format!("    let value_{n} = compute(input, {n}); // line {n}\n")).collect::<String>()
    );
    let mut rt = open(s);
    let words = ["    let ", "next ", "= compute", "(input, ", "7); ", "// again\n"];
    cost(120, |n| {
        rt.update(|s, _| s.threads[0].streaming.push_str(words[n % words.len()]));
        frame(&mut rt, n);
    })
}

/// An answer that starts with `already` and goes on with `words`, again and again.
fn growing(mut s: Molly, already: String, words: &[&str]) -> Cost {
    s.settings.assistant_streaming = true;
    let t = &mut s.threads[0];
    t.status = ThreadStatus::Working;
    t.items.push(Item::User { text: "Go on.".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    t.touch();
    t.streaming = already;
    let mut rt = open(s);
    cost(60, |n| {
        rt.update(|s, _| s.threads[0].streaming.push_str(words[n % words.len()]));
        frame(&mut rt, n);
    })
}

/// One list of `rows`, still going.
fn listing(rows: usize) -> Cost {
    let list = (0..rows).map(|n| format!("- **Part {n}**: `value_{n}` is read once, then kept.\n")).collect();
    growing(workspace(4, 2), list, &["- **One** ", "more: ", "`value` ", "is read.\n"])
}

/// One table of `rows`, still going.
fn tabling(rows: usize) -> Cost {
    let rows = (0..rows).map(|n| format!("| part {n} | `value_{n}` | read once, then kept | {n} |\n"));
    let table = format!("| Part | Name | What for | Size |\n| --- | --- | --- | --- |\n{}", rows.collect::<String>());
    growing(workspace(4, 2), table, &["| one more ", "| `value` ", "| read ", "| 7 |\n"])
}

/// One change of `lines`, still going.
fn patching(lines: usize) -> Cost {
    let lines = (0..lines).map(|n| format!("{}    let value_{n} = compute(input, {n});\n", ["+", "-", " "][n % 3]));
    growing(
        workspace(4, 2),
        format!("Here:\n\n```diff\n{}", lines.collect::<String>()),
        &["+    let ", "next ", "= 7;\n"],
    )
}

/// An answer of `parts`, still going, that names files the agent read.
fn naming(parts: usize) -> Cost {
    let mut s = workspace(4, 2);
    for n in 0..40 {
        s.threads[0].items.push(Item::Tool {
            id: format!("named-{n}"),
            name: "Read".into(),
            summary: format!("src/named_{n}.rs"),
            state: ToolState::Done,
            output: "a line of a file\n".into(),
            diffs: Vec::new(),
            steps: Vec::new(),
        });
    }
    let already = (0..parts)
        .map(|n| format!("Part {n} reads `src/named_{}.rs`, and **keeps** what it found there.\n\n", n % 40))
        .collect();
    growing(s, already, &["It ", "also reads ", "`named_7.rs` ", "again.\n\n"])
}

/// Prose and code of `parts`, in which Rust, TypeScript and a pattern write what in Markdown would
/// be a picture, a link's address and a footnote.
fn like_markdown(parts: usize) -> String {
    let part = |n: usize| {
        format!(
            "Part {n} keeps `value_{n}`:\n\n```rust\nlet all = vec![{n}];\n```\n\n\
             ```ts\ntype All = {{\n  [key: string]: number;\n}};\nconst no = /[^a-z{n}]/;\n```\n\n"
        )
    };
    (0..parts).map(part).collect()
}

/// That answer, still going.
fn growing_like_markdown(parts: usize) -> Cost {
    growing(workspace(4, 2), like_markdown(parts), &["It ", "also ", "keeps `b` ", "too.\n\n"])
}

/// Typing under that answer once it's done.
fn typing_under_like_markdown(parts: usize) -> Cost {
    let mut s = workspace(4, 2);
    s.threads[0].items.push(Item::Assistant { text: like_markdown(parts) });
    s.threads[0].touch();
    typing(s)
}

/// An answer of `parts`, still going, about prices and formulas.
fn reckoning(parts: usize) -> Cost {
    let already = (0..parts)
        .map(|n| format!("Part {n} is **$x_{n}$** of `$HOME`, so *all* of it is $a + {n}$ or $5.\n\n"))
        .collect();
    growing(workspace(4, 2), already, &["It ", "costs $7 ", "for `$one` ", "more.\n\n"])
}

/// An agent thinking, `parts` paragraphs in.
fn thinking(parts: usize) -> Cost {
    let mut s = workspace(4, 2);
    let t = &mut s.threads[0];
    t.status = ThreadStatus::Working;
    t.items.push(Item::User {
        text: "Think it through.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.touch();
    t.thinking = (0..parts)
        .map(|n| format!("Part {n} reads `value_{n}`, so **it** has to come first, or nothing does.\n\n"))
        .collect();
    let mut rt = open(s);
    let words = ["Then ", "the next ", "`part` ", "has it.\n\n"];
    cost(60, |n| {
        rt.update(|s, _| s.threads[0].thinking.push_str(words[n % words.len()]));
        frame(&mut rt, n);
    })
}

/// A turn still at work, `steps` thoughts and changes in, with nothing new.
fn at_work(steps: usize) -> Molly {
    let mut s = workspace(4, 2);
    let t = &mut s.threads[0];
    t.items.push(Item::User {
        text: "Go through all of it.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    for n in 0..steps {
        t.items.push(Item::Thought {
            text: format!(
                "**Part {n}**\n\nIt reads `value_{n}` first, so **that** has to stay. Then the rest follows."
            ),
        });
        t.items.push(Item::Tool {
            id: format!("work-{n}"),
            name: "Edit".into(),
            summary: format!("src/part_{n}.rs"),
            state: ToolState::Done,
            output: "done\n".into(),
            diffs: vec![crate::thread::FileDiff {
                path: format!("src/part_{n}.rs"),
                patch: "@@ -1,40 +1,40 @@\n-two\n+2\n".repeat(40),
            }],
            steps: Vec::new(),
        });
    }
    t.status = ThreadStatus::Working;
    t.touch();
    s
}

/// An agent waiting to be allowed a change of `lines`.
fn asking(lines: usize) -> Molly {
    let mut s = workspace(4, 2);
    let t = &mut s.threads[0];
    t.items.push(Item::User {
        text: "Write it.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    let changed = (0..lines).map(|n| format!("{}    let value_{n} = compute(input, {n});\n", ["+", "-", " "][n % 3]));
    t.items.push(Item::Approval {
        request_id: "ask".into(),
        tool: "Edit".into(),
        summary: "src/part.rs".into(),
        detail: String::new(),
        diffs: vec![crate::thread::FileDiff {
            path: "src/part.rs".into(),
            patch: format!("@@ -1,{lines} +1,{lines} @@\n{}", changed.collect::<String>()),
        }],
        options: Vec::new(),
        state: crate::thread::ApprovalState::Pending,
        choice: None,
    });
    t.status = ThreadStatus::Waiting;
    t.touch();
    s
}

/// Finding words in the chat, a letter at a time.
fn finding(s: Molly, words: &str) -> Cost {
    let mut rt = open(s);
    press(&mut rt, Key::Command('f'), CMD);
    settle(&mut rt);
    let words: Vec<char> = words.chars().collect();
    let cost = cost(words.len(), |n| {
        press(&mut rt, Key::Text(words[n].to_string()), Mods::default());
        frame(&mut rt, n);
    });
    assert!(rt.state.find.is_some(), "the field took the words");
    cost
}

/// Each chat for the first time.
fn visiting(s: Molly) -> Cost {
    let mut rt = open(s);
    cost(60, |n| {
        rt.update(|s, _| s.open_chat(n + 2));
        frame(&mut rt, n);
    })
}

/// Each frame of the sidebar closing and opening.
fn folding(s: Molly) -> Cost {
    let mut rt = open(s);
    cost(120, |n| {
        if n % 30 == 0 {
            rt.update(|s, _| s.toggle_sidebar());
        }
        frame(&mut rt, n);
    })
}

fn resizing(s: Molly) -> Cost {
    let mut rt = open(s);
    cost(60, |n| {
        rt.set_viewport((1440.0 - (n % 30) as f32 * 8.0, 900.0), 2.0);
        frame(&mut rt, n);
    })
}

/// A turn that did a great deal, still going.
fn busy(mut s: Molly, steps: usize) -> Molly {
    let t = &mut s.threads[0];
    t.items.push(Item::User {
        text: "Go through all of it.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    for n in 0..steps {
        let diffs = if n % 2 == 0 {
            vec![crate::thread::FileDiff {
                path: format!("src/part_{}.rs", n % 40),
                patch: "@@ -1,2 +1,2 @@\n one\n-two\n+2\n".into(),
            }]
        } else {
            Vec::new()
        };
        t.items.push(Item::Tool {
            id: format!("busy-{n}"),
            name: "Edit".into(),
            summary: format!("src/part_{}.rs", n % 40),
            state: ToolState::Done,
            output: "done\n".into(),
            diffs,
            steps: Vec::new(),
        });
        if n % 10 == 9 {
            t.items.push(Item::Assistant { text: format!("Part {n} is done.") });
        }
    }
    t.status = ThreadStatus::Working;
    t.touch();
    s
}

fn split(mut s: Molly, panes: usize) -> Molly {
    s.panes.tree = Some(crate::panes::Node::Split(
        crate::panes::Axis::Row,
        (1..=panes).map(crate::panes::Node::Pane).collect(),
        Vec::new(),
    ));
    s
}

/// A file of `lines` beside the chat.
fn file(mut s: Molly, lines: usize) -> (Molly, std::path::PathBuf) {
    let path = std::env::temp_dir().join(format!("molly-speed-{}.rs", std::process::id()));
    std::fs::write(
        &path,
        (0..lines).map(|n| format!("    let value_{n} = compute(input, {n}); // line {n}\n")).collect::<String>(),
    )
    .unwrap();
    s.rail.toggle();
    s.rail_tab = RailTab::Files;
    s.open_rail_file(&path.to_string_lossy());
    (s, path)
}

fn reading_file(s: Molly, lines: usize) -> Cost {
    let (s, path) = file(s, lines);
    let cost = scrolling_changes(s);
    let _ = std::fs::remove_file(path);
    cost
}

fn dragging_card(s: Molly) -> Cost {
    let mut rt = open(s);
    let (x, y) = rt.find("board-place-28").or_else(|| rt.find("board-place-1")).expect("a card in sight");
    rt.pointer_down(x, y);
    let cost = cost(100, |n| {
        rt.pointer_move(x + n as f32 * 2.0, y + n as f32);
        frame(&mut rt, n);
    });
    rt.pointer_up(x, y);
    cost
}

fn settings(s: Molly, page: crate::state::SettingsSection) -> Cost {
    use crate::state::Route;
    between(
        s,
        move |rt| {
            rt.update(move |s, _| s.route = Route::Settings(page));
        },
        |rt| {
            rt.update(|s, _| s.route = Route::Chat);
        },
    )
}

#[test]
#[ignore = "timings, for `scripts/dev.sh speed`"]
fn timings() {
    let only = std::env::var("MOLLY_SPEED").unwrap_or_default();
    let show = |name: &str, run: &dyn Fn() -> Cost| {
        if !name.contains(&only) {
            return;
        }
        let c = run();
        println!(
            "{name:<44} {:>8.2} ms  slowest {:>8.2} ms  {:>8} allocations  {:>9} KB",
            c.ms,
            c.slow,
            c.allocs,
            c.bytes / 1024
        );
    };
    show("first frame, 10 chats", &|| opening(|| workspace(10, 10)));
    show("first frame, 1000 chats", &|| opening(|| workspace(1_000, 1_000)));
    show("rest, 1000 chats", &|| resting(workspace(1_000, 1_000)));
    show("type a letter, 10 chats", &|| typing(workspace(10, 10)));
    show("type a letter, 1000 chats", &|| typing(workspace(1_000, 10)));
    show("type a letter, long chat", &|| typing(workspace(10, 1_000)));
    show("switch chat, 10 chats", &|| switching(workspace(10, 10)));
    show("switch chat, 1000 chats", &|| switching(workspace(1_000, 10)));
    show("switch chat, long chat", &|| switching(workspace(10, 1_000)));
    show("scroll a short chat", &|| scrolling(workspace(10, 10)));
    show("scroll a long chat", &|| scrolling(workspace(10, 1_000)));
    show("scroll the chat list, 1000 chats", &|| scrolling_chats(workspace(1_000, 10)));
    show("answer arriving, 10 chats", &|| arriving(workspace(10, 10), 1));
    show("answer arriving, 1000 chats", &|| arriving(workspace(1_000, 10), 1));
    show("answer arriving, long chat", &|| arriving(workspace(10, 1_000), 1));
    show("answer arriving, already very long", &|| arriving(workspace(10, 10), 60));
    show("pan a board of 50", &|| panning(board(workspace(10, 10), 50)));
    show("pan a board of 1000", &|| panning(board(workspace(10, 10), 1_000)));
    show("zoom a board of 50", &|| zooming(board(workspace(10, 10), 50)));
    show("zoom a board of 300", &|| zooming(board(workspace(10, 10), 300)));
    show("type under a board of 1000", &|| typing(board(workspace(10, 10), 1_000)));
    show("scroll a change of 2 files", &|| scrolling_changes(changes(workspace(10, 10), 2)));
    show("scroll a change of 200 files", &|| scrolling_changes(changes(workspace(10, 10), 200)));
    let sixty = |open: bool| {
        let mut s = workspace(10, 10);
        s.active_thread = None;
        crate::review_scene::large(&mut s);
        s.rail_diffs.set_all_collapsed(!open);
        s
    };
    show("scroll 60 closed files", &|| scrolling_changes(sixty(false)));
    show("scroll 60 open files, one of 4000 lines", &|| scrolling_changes(sixty(true)));
    show("type beside a change of 200 files", &|| typing(changes(workspace(10, 10), 200)));
    show("open a change of 200 files", &|| {
        between(
            changes(workspace(10, 10), 200),
            |rt| {
                rt.update(|s, _| s.rail.toggle());
            },
            |rt| {
                rt.update(|s, _| s.rail.toggle());
            },
        )
    });
    show("open a board of 1000", &|| {
        let mut s = board(workspace(10, 10), 1_000);
        s.show_board(false);
        between(
            s,
            |rt| {
                rt.update(|s, _| s.show_board(true));
            },
            |rt| {
                rt.update(|s, _| s.show_board(false));
            },
        )
    });
    show("drag a card on a board of 1000", &|| dragging_card(board(workspace(10, 10), 1_000)));
    for cards in [300, 1_000] {
        let full = || mixed(workspace(10, 10), cards);
        show(&format!("pan a mixed board of {cards}"), &|| panning(full()));
        show(&format!("type under a mixed board of {cards}"), &|| typing(full()));
        show(&format!("open a mixed board of {cards}"), &|| {
            let mut s = full();
            s.show_board(false);
            between(
                s,
                |rt| {
                    rt.update(|s, _| s.show_board(true));
                },
                |rt| {
                    rt.update(|s, _| s.show_board(false));
                },
            )
        });
        show(&format!("drag a card on a mixed board of {cards}"), &|| dragging_card(full()));
        show(&format!("change a mixed board of {cards}"), &|| agents_note(full()));
    }
    show("open search, 1000 chats", &|| {
        between(
            workspace(1_000, 10),
            |rt| press(rt, Key::Command('k'), CMD),
            |rt| press(rt, Key::Escape, Mods::default()),
        )
    });
    show("search 1000 chats", &|| searching(workspace(1_000, 10), "search index"));
    show("search, long chat", &|| searching(workspace(10, 1_000), "first wait"));
    show("fold the sidebar, 1000 chats", &|| folding(workspace(1_000, 10)));
    show("fold the sidebar, long chat", &|| folding(workspace(10, 1_000)));
    show("resize the window, long chat", &|| resizing(workspace(10, 1_000)));
    show("type under a turn of 1000 steps", &|| typing(busy(workspace(10, 10), 1_000)));
    show("answer arriving, turn of 1000 steps", &|| arriving(busy(workspace(10, 10), 1_000), 1));
    show("scroll a turn of 1000 steps", &|| scrolling(busy(workspace(10, 10), 1_000)));
    show("type with four chats side by side", &|| typing(split(workspace(10, 200), 4)));
    show("scroll a file of 20000 lines", &|| reading_file(workspace(10, 10), 20_000));
    for page in [crate::state::SettingsSection::General, crate::state::SettingsSection::Appearance] {
        show(&format!("open settings, {page:?}"), &|| settings(workspace(10, 10), page));
    }
    show("open each chat for the first time", &|| visiting(workspace(100, 10)));
    show("open a huge answer", &|| opening_second(huge(workspace(10, 10), 5_000)));
    show("type under a huge answer", &|| typing(second(huge(workspace(10, 10), 5_000))));
    show("scroll a huge answer", &|| scrolling(second(huge(workspace(10, 10), 5_000))));
    for lines in [100, 1_000, 5_000] {
        show(&format!("code arriving after {lines} lines"), &|| coding(workspace(10, 10), lines));
    }
    for rows in [100, 1_000, 3_000] {
        show(&format!("list arriving after {rows} rows"), &|| listing(rows));
        show(&format!("table arriving after {rows} rows"), &|| tabling(rows));
        show(&format!("change arriving after {rows} lines"), &|| patching(rows));
        show(&format!("answer naming files, after {rows} parts"), &|| naming(rows));
        show(&format!("code like Markdown, after {rows} parts"), &|| growing_like_markdown(rows));
        show(&format!("type under code like Markdown, {rows} parts"), &|| typing_under_like_markdown(rows));
        show(&format!("thinking, after {rows} parts"), &|| thinking(rows));
        show(&format!("rest at work, {rows} steps"), &|| resting(at_work(rows)));
        show(&format!("type at work, {rows} steps"), &|| typing(at_work(rows)));
        show(&format!("rest while asked about {rows} lines"), &|| resting(asking(rows)));
        show(&format!("type while asked about {rows} lines"), &|| typing(asking(rows)));
        show(&format!("answer with formulas, after {rows} parts"), &|| reckoning(rows));
    }
    show("answer arriving, already enormous", &|| arriving(workspace(10, 10), 600));
    show("find in a long chat", &|| finding(workspace(10, 1_000), "first wait"));
    show("find in a huge answer", &|| finding(second(huge(workspace(10, 10), 5_000)), "first wait"));
    show("rest on a huge answer", &|| resting(second(huge(workspace(10, 10), 5_000))));
    show("save, 10 chats", &|| saving(workspace(10, 10)));
    show("save, 1000 chats", &|| saving(workspace(1_000, 10)));
    show("save, long chat", &|| saving(workspace(10, 1_000)));
    show("save, board of 1000", &|| saving(board(workspace(10, 10), 1_000)));
}

/// Allocations are the same on every machine and in every build, and time follows them: a step
/// that starts to look at everything there is shows up here long before anyone can feel it.
#[track_caller]
fn stays(what: &str, few: Cost, many: Cost) {
    assert!(
        many.allocs * 4 <= few.allocs * 5,
        "{what} asks for memory {} times with a little there and {} times with a lot. It should do the same work for both: build only what shows, or keep what didn't change.",
        few.allocs,
        many.allocs
    );
}

#[test]
fn a_thousand_chats_cost_no_more_than_a_hundred() {
    let with = |chats| workspace(chats, 2);
    stays("Typing", typing(with(100)), typing(with(1_000)));
    stays("An answer", arriving(with(100), 1), arriving(with(1_000), 1));
    stays("Switching chats", switching(with(100)), switching(with(1_000)));
}

#[test]
fn a_very_long_chat_costs_no_more_than_a_long_one() {
    // Both have more messages than there's room for lines beside the chat (`pages::place`).
    let with = |turns| workspace(4, turns);
    stays("Typing", typing(with(200)), typing(with(800)));
    stays("An answer", arriving(with(200), 1), arriving(with(800), 1));
    stays("Scrolling", scrolling(with(200)), scrolling(with(800)));
}

#[test]
fn what_already_arrived_costs_next_to_nothing() {
    for (what, answer, most) in [
        ("naming a file", naming as fn(usize) -> Cost, 4),
        ("of prose with a link", (|parts| arriving(workspace(4, 2), parts)) as fn(usize) -> Cost, 4),
    ] {
        let [few, many] = [100, 800].map(|parts| answer(parts).allocs);
        let each = many.saturating_sub(few) / 700;
        assert!(
            each <= most,
            "one more word asks for memory {each} times for each part {what} that came before: read and draw only the end again"
        );
    }
}

#[test]
fn finding_a_longer_word_reads_no_answer_again() {
    let [few, many] = [100, 400].map(|turns| finding(workspace(4, turns), "first wait").allocs);
    let each = many.saturating_sub(few) / 300;
    assert!(each <= 50, "a letter asks for memory {each} times for each answer: look through what was read already");
}

#[test]
fn code_that_looks_like_markdown_costs_what_other_code_does() {
    for (what, answer) in [
        ("arriving", growing_like_markdown as fn(usize) -> Cost),
        ("above the chat box", typing_under_like_markdown as fn(usize) -> Cost),
    ] {
        let [few, many] = [40, 240].map(|parts| answer(parts).allocs);
        let each = many.saturating_sub(few) / 200;
        assert!(each <= 4, "an answer {what} asks for memory {each} times a frame for each part of it");
    }
}

#[test]
fn a_step_that_was_taken_costs_next_to_nothing_as_the_agent_works_on() {
    for (what, frames) in [("Waiting", resting as fn(Molly) -> Cost), ("Typing", typing as fn(Molly) -> Cost)] {
        let [few, many] = [20, 400].map(|steps| frames(at_work(steps)).allocs);
        let each = many.saturating_sub(few) / 380;
        assert!(each <= 16, "{what} asks for memory {each} times a frame for each step the agent already took");
    }
}

#[test]
fn a_question_about_a_large_change_costs_no_more_than_about_a_small_one() {
    stays("Waiting", resting(asking(60)), resting(asking(1_200)));
    stays("Typing", typing(asking(60)), typing(asking(1_200)));
}

#[test]
fn a_fence_names_a_formula_only_on_its_own_line() {
    use rune_kit::math::may_have_math_fence as may;
    assert!(may("Is:\n\n```math\nx\n```") && may("~~~~ LaTeX\nx\n~~~~") && may("```rust\na\n```\n\n````math\nx\n````"));
    assert!(!may("```rust\nlet math = latex;\n```\n\nThe math.") && !may("The math.") && !may(""));
    // Each line is read once, however many fences it has: in an hour, or at once.
    assert!(!may(&"``` ".repeat(1 << 20)));
}

#[test]
fn a_page_of_formulas_is_searched_for_room_once() {
    let mut s = workspace(2, 2);
    let formulas = (0..2_000).map(|n| format!("Part {n} is $y_{{{n}}} + {n}$.\n\n")).collect();
    s.threads[0].items.push(Item::Assistant { text: formulas });
    s.threads[0].touch();
    let before = rune_kit::math::cache_searches();
    let mut rt = Runtime::new(s, view, (1440.0, 900.0), Env::new(true, 2.0));
    rt.frame(0.0);
    let searches = rune_kit::math::cache_searches() - before;
    assert!(searches < 400, "drawing 2000 formulas once looked through all of them {searches} times for one to let go");
}

/// The window once nothing moves in it, with an answer that arrived in `pieces`.
fn arrived(pieces: Vec<String>) -> (u32, u32, Vec<u8>) {
    // A thread of its own keeps nothing that another one drew.
    let draw = move || {
        let mut s = workspace(2, 2);
        s.settings.assistant_streaming = true;
        let t = &mut s.threads[0];
        t.status = ThreadStatus::Working;
        t.items.push(Item::User {
            text: "Go on.".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        t.touch();
        let mut rt = open(s);
        for (n, piece) in pieces.iter().enumerate() {
            rt.update(|s, _| s.threads[0].streaming.push_str(piece));
            frame(&mut rt, n);
        }
        // Formulas are rendered on a thread that every test shares: until one is, its words stand in.
        for tries in 0.. {
            let before = rune_kit::math::drawn_unrendered();
            rt.update(|_, _| {});
            rt.settle_all();
            rt.frame(1.0 / 60.0);
            if rune_kit::math::drawn_unrendered() == before {
                break;
            }
            assert!(tries < 6_000, "the formulas are never rendered");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        rt.capture_subtree_pixels("timeline-wrap-1").expect("the chat draws").to_rgba().expect("it has pixels")
    };
    std::thread::spawn(draw).join().expect("it draws")
}

#[test]
fn an_answer_looks_the_same_as_it_arrives_and_at_once() {
    // Files the chat read and ones it didn't, web links, formulas, emoji, lists, tables and code.
    let all: String = (0..20)
        .map(|n| {
            format!(
                "Part {n} reads `src/part_{}/1.rs`, not `other_{n}.rs`: [notes](https://example.com/{n}), $x_{n}$ :bug:.\n\n\
                 ```ts\n[key: string]: `/[^a-z]/`, vec![{n}]\n```\n\n\
                 - `part_0/2.rs` and [one](https://example.com)\n\n",
                n % 3
            )
        })
        .chain(["![pic](https://example.com/a.png) and [ref][x]\n\n| a | `part_1/0.rs` |\n| - | - |\n| b | ==c== |\n\n```rust\nlet a = 1;\n```\n\nThe end.\n\n[x]:\nhttps://example.com/x\n\nIt is [x].\n".into()])
        .collect();
    let words: Vec<_> = all.split_inclusive(' ').collect();
    let words = words.chunks(3).map(|some| some.concat()).collect();
    assert!(arrived(words) == arrived(vec![all]), "what was kept as it arrived is what's drawn at once");
}

#[test]
fn cards_that_only_stand_there_cost_next_to_nothing() {
    // Every card is in sight, so each is placed again, but what's on it is kept.
    let [few, many] = [100, 1_000].map(|cards| typing(board(workspace(4, 2), cards)).allocs);
    let each = many.saturating_sub(few) / 900;
    assert!(
        each <= 24,
        "a key press asks for memory {each} times for each card on the board: keep the ones that didn't change (`cards::kept`)"
    );
}

#[test]
fn zooming_keeps_what_the_cards_show() {
    let [few, many] = [50, 300].map(|cards| zooming(board(workspace(4, 2), cards)).allocs);
    let each = many.saturating_sub(few) / 250;
    assert!(
        each <= 24,
        "a step of a zoom asks for memory {each} times for each card on the board: build one again only when its lines would look wrong (`cards::kept`)"
    );
}

#[test]
fn arrows_and_all_else_that_only_stand_there_cost_next_to_nothing() {
    let [few, many] = [100, 1_000].map(|cards| typing(mixed(workspace(4, 2), cards)).allocs);
    let each = many.saturating_sub(few) / 900;
    assert!(
        each <= 32,
        "a key press asks for memory {each} times for each thing on the board: keep the ones that didn't change (`cards::kept_arrow`)"
    );
}

#[test]
fn a_card_seen_from_far_away_is_only_its_words() {
    // All of them are painted again on every frame while the board is at any size but its own.
    let [few, many] = [100, 1_000].map(|cards| open(board(workspace(4, 2), cards)).elements().len());
    let each = (many - few) as f32 / 900.0;
    assert!(
        each <= 3.0,
        "{each} things are painted for each card: from far away it's one line on its own ground (`cards::line_on`)"
    );
}

#[test]
fn a_large_change_costs_no_more_than_a_small_one() {
    let mut rt = open(changes(workspace(4, 2), 40));
    for _ in 0..2 {
        rt.update(|s, _| s.rail.toggle());
        frame(&mut rt, 0);
    }
    assert_eq!(rt.state.rail_diffs.files().len(), 40, "the change is still there to measure");
    stays("Typing", typing(changes(workspace(4, 2), 40)), typing(changes(workspace(4, 2), 160)));
}

#[test]
fn saving_a_very_long_chat_copies_only_what_is_new() {
    let [few, many] = [20, 400].map(|turns| saving(workspace(4, turns)));
    // A place in a list for each item, not the item.
    assert!(
        many.bytes < few.bytes + 200 * 1024,
        "a save copies {} KB of a long chat and {} KB of a short one",
        many.bytes / 1024,
        few.bytes / 1024
    );
    stays("Saving", few, many);
}
