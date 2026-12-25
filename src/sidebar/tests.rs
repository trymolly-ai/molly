//! The sidebar's lines: headings, icons and the avatar start together, marks and times end
//! together, and a chat's facts never move its title.

use rune::{ElementInfo, Env, Runtime};

use crate::shell::view;
use crate::state::{ColorMode, Molly, SettingsSection};
use crate::tests::{click, hermetic};
use crate::theme;
use crate::thread::{Item, Thread, ThreadStatus};

/// Rows sit 11pt in and keep 8pt inside; ink starts a point into the mark slot there.
const LINE: f32 = super::SIDE_PAD_L + theme::GUTTER + theme::MARK_INSET;
/// Where marks, counts and times end: the default sidebar less the same two insets.
const END: f32 = 240.0 - super::SIDE_PAD_R - theme::GUTTER;

fn sidebar(set: impl FnOnce(&mut Molly)) -> Runtime<Molly> {
    let mut s = hermetic();
    set(&mut s);
    let mut rt = Runtime::new(s, view, (1240.0, 1000.0), Env::new(true, 2.0));
    rt.set_system_reduced_motion(true);
    rt.frame(0.0);
    rt.frame(0.0);
    rt
}

fn chats(n: usize) -> Runtime<Molly> {
    sidebar(|s| super::chats_scene(s, n))
}

fn keyed(rt: &Runtime<Molly>, key: &str) -> ElementInfo {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{key} is drawn"))
}

/// The text inside the element with this key.
fn said(rt: &Runtime<Molly>, key: &str, words: &str) -> ElementInfo {
    let inside = format!("/{key}/");
    rt.elements()
        .into_iter()
        .find(|e| e.path.contains(&inside) && e.text.as_deref() == Some(words))
        .unwrap_or_else(|| panic!("{key} says {words}"))
}

/// The window as drawn, to find where ink really starts and ends: a glyph's box can sit on a
/// line that its drawing doesn't.
struct Drawn {
    width: usize,
    scale: f32,
    rgba: Vec<u8>,
}

impl Drawn {
    fn of(rt: &mut Runtime<Molly>) -> Drawn {
        let (width, _, rgba) = rt.capture_subtree_pixels("molly-root").unwrap().to_rgba().unwrap();
        Drawn { width: width as usize, scale: width as f32 / 1240.0, rgba: rgba.to_vec() }
    }

    fn at(&self, x: usize, y: usize) -> [i32; 3] {
        let i = (y * self.width + x) * 4;
        [0, 1, 2].map(|c| i32::from(self.rgba[i + c]))
    }

    /// The first and last column inside `rect` that differ from the ground just outside it.
    fn ink(&self, [x, y, w, h]: [f32; 4]) -> (f32, f32) {
        let px = |v: f32| (v * self.scale).round() as usize;
        let (left, right, top, bottom) = (px(x), px(x + w), px(y), px(y + h));
        let ground = self.at(left - 2, (top + bottom) / 2);
        let drawn = |cx: usize| {
            (top..bottom).any(|cy| self.at(cx, cy).iter().zip(ground).map(|(a, b)| (a - b).abs()).sum::<i32>() > 90)
        };
        let first = (left..right).find(|&cx| drawn(cx)).expect("something is drawn");
        let last = (left..right).rev().find(|&cx| drawn(cx)).unwrap();
        (first as f32 / self.scale, (last + 1) as f32 / self.scale)
    }
}

/// Everything that starts a line in a sidebar, by name.
fn leading(rt: &Runtime<Molly>, headings: &[&str]) -> Vec<(String, [f32; 4])> {
    let mut found = Vec::new();
    for e in rt.elements() {
        let [x, _, w, _] = e.rect;
        if x + w > 240.0 || x > LINE + 1.0 {
            continue;
        }
        let heading = e.text.as_deref().filter(|t| headings.contains(t));
        let icon = e.role == "icon" && (12.0..=16.0).contains(&w);
        if heading.is_some() || icon {
            found.push((heading.map_or_else(|| e.path.clone(), str::to_owned), e.rect));
        }
    }
    found
}

#[test]
fn headings_icons_and_the_avatar_start_on_one_line() {
    for mode in [ColorMode::Dark, ColorMode::Light] {
        let screens: [(&[&str], usize, Runtime<Molly>); 2] = [
            (
                &["Projects", "No project", "Snoozed", "Settled"],
                16,
                sidebar(|s| {
                    super::chats_scene(s, 12);
                    s.settings.color_mode = mode;
                    s.threads[4].snoozed_until = Some(crate::clock::now() + 7_200);
                    s.threads[5].settled = true;
                }),
            ),
            (
                &[],
                6,
                sidebar(|s| {
                    s.settings.color_mode = mode;
                    s.open_settings(SettingsSection::General);
                }),
            ),
        ];
        for (headings, least, mut rt) in screens {
            let mut marks = leading(&rt, headings);
            assert!(marks.len() >= least, "{} of {least} marks found", marks.len());
            for heading in headings {
                let (_, rect) =
                    marks.iter().find(|(name, _)| name == heading).unwrap_or_else(|| panic!("{heading} shows"));
                assert_eq!(rect[0], LINE - theme::LETTER_INSET, "{heading}");
            }
            let profile = keyed(&rt, "sidebar-settings").rect;
            let drawn = Drawn::of(&mut rt);
            // The avatar is a picture: its box says where it starts.
            marks.push(("avatar".into(), [profile[0] + theme::GUTTER, profile[1], 24.0, profile[3]]));
            for (name, rect) in marks {
                // Icons are centred in one slot, so a gear starts a point early, a narrow logo a
                // point late and a plug later still. Headings and the avatar have no such excuse.
                let slack = match () {
                    _ if name.contains("settings-nav-agents") => 1.8,
                    _ if name.contains('/') => 1.1,
                    _ => 0.7,
                };
                let (start, _) = drawn.ink(rect);
                assert!((start - LINE).abs() <= slack, "{mode:?}: {name} starts at {start}, not {LINE}");
            }
        }
    }
}

/// Beside a glyph, a logo or the person's picture, in the list of chats and of settings.
#[test]
fn words_beside_a_mark_start_on_one_line() {
    let starts = |rt: &Runtime<Molly>, words: &str| {
        rt.elements().iter().find(|e| e.text.as_deref() == Some(words)).unwrap_or_else(|| panic!("{words} shows")).rect
            [0]
    };
    let rt = sidebar(|s| super::chats_scene(s, 3));
    let line = starts(&rt, "New chat");
    assert_eq!(starts(&rt, "Settings"), line);
    let rt = sidebar(|s| s.open_settings(SettingsSection::General));
    for words in ["Appearance", "Close Settings"] {
        assert_eq!(starts(&rt, words), line, "{words}");
    }
    let search =
        rt.elements().iter().find(|e| e.path.ends_with("settings-search/value/input")).expect("the search field").rect;
    assert_eq!(search[0], line, "what's written in the search field");
}

#[test]
fn marks_counts_and_times_end_on_one_line() {
    let mut rt = sidebar(|s| {
        super::chats_scene(s, 12);
        s.threads[4].snoozed_until = Some(crate::clock::now() + 7_200);
        // A folded project keeps its chats' marks on their line.
        s.collapsed_projects.insert(2);
        s.threads[9].unread = true;
    });
    let folded = said(&rt, "project-2", "1 unread").rect;
    let mut ends = vec![
        ("status-waiting", keyed(&rt, "status-waiting").rect),
        ("status-unread", keyed(&rt, "status-unread").rect),
        ("folded project", folded),
        ("chat time", said(&rt, "thread-1", "2m").rect),
    ];
    let chevron =
        rt.elements().into_iter().rfind(|e| e.role == "icon" && e.path.contains("/sidebar-snoozed/")).unwrap();
    ends.push(("snoozed chevron", chevron.rect));
    let drawn = Drawn::of(&mut rt);
    for (name, rect) in ends {
        let (_, end) = drawn.ink(rect);
        assert!((end - END).abs() <= 1.2, "{name} ends at {end}, not {END}");
    }
}

#[test]
fn a_chats_facts_never_move_its_title_or_its_row() {
    // In the order they were started: by activity, a chat with no time goes last.
    let mut rt = sidebar(|s| {
        super::chats_scene(s, 3);
        s.chat_sort = crate::state::ChatSort::NewestFirst;
    });
    let title = "Fix the login redirect";
    let (row, words) = (keyed(&rt, "thread-1").rect, said(&rt, "thread-1", title).rect);
    assert_eq!(row[3], theme::CHAT_ROW_H);
    let now = crate::clock::now();
    let states: [fn(&mut Thread, i64); 6] = [
        |t, _| t.worktree_branch = None,
        |t, now| (t.status, t.turn_since) = (ThreadStatus::Working, Some(now - 4_000)),
        |t, _| (t.status, t.turn_since) = (ThreadStatus::Waiting, None),
        |t, _| (t.status, t.unread) = (ThreadStatus::Idle, true),
        |t, _| t.links.clear(),
        |t, _| t.updated_at = 0,
    ];
    for (i, set) in states.into_iter().enumerate() {
        rt.update(|s, _| set(&mut s.threads[0], now));
        rt.frame(0.0);
        assert_eq!(keyed(&rt, "thread-1").rect, row, "state {i}");
        let after = said(&rt, "thread-1", title).rect;
        assert_eq!((after[0], after[1], after[3]), (words[0], words[1], words[3]), "state {i}");
    }
}

#[test]
fn a_long_branch_gives_way_to_the_time_in_the_narrowest_sidebar() {
    let mut rt = chats(12);
    rt.update(|s, _| s.sidebar.set_width(theme::SIDEBAR_MIN_W));
    rt.frame(0.0);
    rt.frame(0.0);
    let row = keyed(&rt, "thread-4").rect;
    let branch = said(&rt, "thread-4", "keep-the-sidebar-width-when-the-window-gets-small");
    let (pull, time) = (said(&rt, "thread-4", "#1304"), said(&rt, "thread-4", "40m"));
    assert!(branch.text_cut && !pull.text_cut && !time.text_cut);
    assert!(branch.rect[2] >= 48.0, "a cut branch still reads: {:?}", branch.rect);
    assert!(branch.rect[0] + branch.rect[2] <= pull.rect[0] && pull.rect[0] + pull.rect[2] <= time.rect[0]);
    assert_eq!(time.rect[0] + time.rect[2], row[0] + row[2] - theme::GUTTER);
}

/// The parent says where they run, so a run of subagent chats doesn't push the list away.
#[test]
fn subagent_chats_stay_one_line_under_their_parent() {
    let rt = sidebar(crate::chat_org::sidebar_scene);
    assert_eq!(keyed(&rt, "thread-1").rect[3], theme::CHAT_ROW_H);
    for key in ["thread-2", "thread-3"] {
        assert_eq!(keyed(&rt, key).rect[3], 28.0, "{key}");
    }
}

/// Under its parent a chat at work has its name and one mark. The time is in the tooltip.
#[test]
fn a_subagent_chats_name_has_the_line_to_itself() {
    let rt = sidebar(|s| {
        crate::pages::trail_scenes::team(s);
        s.active_thread = Some(3);
    });
    let words: Vec<String> =
        rt.elements().into_iter().filter(|e| e.path.contains("/thread-3/")).filter_map(|e| e.text).collect();
    assert_eq!(words, ["Translate the page to German"]);
}

#[test]
fn a_screen_reader_hears_the_facts_the_row_shows() {
    let rt = chats(12);
    let described = |key: &str| {
        fn find(n: &serde_json::Value, key: &str) -> Option<String> {
            if n["key"] == key {
                return n["description"].as_str().map(str::to_owned);
            }
            n["children"].as_array()?.iter().find_map(|c| find(c, key))
        }
        find(&rt.accessibility_json(), key).unwrap_or_else(|| panic!("{key} is described"))
    };
    assert!(described("thread-1").starts_with("redirect-after-sign-in, pull request 128, Last changed 2m"));
    assert!(described("thread-2").starts_with("Run this command?"));
}

/// The scene's asked question, answered: the row goes back to saying where the chat runs.
#[test]
fn an_answer_puts_the_branch_back() {
    let mut rt = chats(3);
    said(&rt, "thread-2", "Run this command?");
    rt.update(|s, _| {
        s.threads[1].items.retain(|i| !matches!(i, Item::Approval { .. }));
        s.threads[1].status = ThreadStatus::Idle;
    });
    rt.frame(0.0);
    said(&rt, "thread-2", "auth-module");
}

/// 200 chats in one project, the last of them with two chats of its own.
fn long_list() -> Runtime<Molly> {
    sidebar(|s| {
        s.projects.push(crate::state::Project { id: 1, name: "Search".into(), path: "/nonexistent/search".into() });
        s.active_project = Some(1);
        for id in 1..=202 {
            let mut t = Thread::new(id, format!("Chat {id}"), Some(1));
            t.items.push(Item::Assistant { text: "Done.".into() });
            t.updated_at = 1_790_000_000 - id as u64 * 60;
            t.delegated_from = (id > 200).then_some(200);
            s.threads.push(t);
        }
        s.expanded_chats.insert(200);
        s.next_thread_id = 203;
        s.active_thread = Some(1);
    })
}

fn listed(rt: &Runtime<Molly>) -> usize {
    rt.elements()
        .iter()
        .filter(|e| {
            e.key.as_deref().and_then(|k| k.strip_prefix("thread-")).is_some_and(|id| id.parse::<usize>().is_ok())
        })
        .count()
}

/// Whether a chat's row is in sight in the list.
#[track_caller]
fn in_sight(rt: &Runtime<Molly>, id: usize) {
    let [_, y, _, h] = keyed(rt, &format!("thread-{id}")).rect;
    assert!(y >= 0.0 && y + h <= 1000.0, "chat {id} is in sight, not at {y}");
}

#[test]
fn a_long_list_draws_only_the_chats_near_what_shows() {
    let mut rt = long_list();
    in_sight(&rt, 1);
    assert!((20..80).contains(&listed(&rt)), "{} rows are drawn", listed(&rt));
    // All the way down: the last chats are there, under the chat they belong to.
    for _ in 0..40 {
        rt.wheel(100.0, 500.0, -400.0);
        rt.frame(1.0 / 60.0);
    }
    for id in [200, 201, 202] {
        in_sight(&rt, id);
    }
    assert!(!rt.elements().iter().any(|e| e.key.as_deref() == Some("thread-1")), "the first ones are not");
    assert!(super::out_of_sight(&rt.state, 1) && !super::out_of_sight(&rt.state, 200));
}

#[test]
fn a_number_opens_its_chat_from_far_down_a_long_list() {
    let mut rt = long_list();
    // The third has a chat of its own, so its row is one of two.
    rt.update(|s, _| s.threads[201].delegated_from = Some(3));
    for _ in 0..40 {
        rt.wheel(100.0, 500.0, -400.0);
        rt.frame(1.0 / 60.0);
    }
    let held = rune::Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Default::default() };
    rt.update(|s, tx| {
        assert!(crate::chat_numbers::on_key(s, &rune::KeyEvent { key: rune::Key::Command('3'), mods: held }, tx))
    });
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.active_thread, Some(3));
    in_sight(&rt, 3);
    let numbers = |rt: &Runtime<Molly>| {
        (1..=10)
            .map(|id| {
                rt.elements().iter().any(|e| {
                    e.path.contains(&format!("/thread-{id}/")) && e.text.as_deref() == Some(id.to_string().as_str())
                })
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(numbers(&rt), [false; 10]);
    rt.update(|s, _| s.chat_numbers = crate::chat_numbers::Numbers::held());
    rt.frame(0.0);
    assert_eq!(
        numbers(&rt),
        [true, true, true, true, true, true, true, true, true, false],
        "the numbers show while they're asked for"
    );
}

#[test]
fn the_next_chat_comes_into_sight_however_far_it_is() {
    let mut rt = long_list();
    // Before the first comes the last, which is in the row of the chat above it.
    for (previous, at) in [
        (true, 202),
        (true, 201),
        (true, 200),
        (true, 199),
        (false, 200),
        (false, 201),
        (false, 202),
        (false, 1),
        (false, 2),
    ] {
        rt.update(|s, tx| s.adjacent_chat(previous, tx));
        for _ in 0..90 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.state.active_thread, Some(at));
        in_sight(&rt, at);
    }
}

#[test]
fn the_keyboard_selects_chats_all_through_a_long_list() {
    let mut rt = long_list();
    let down = rune::KeyEvent { key: rune::Key::Down, mods: rune::Mods { shift: true, ..Default::default() } };
    let step = |rt: &mut Runtime<Molly>| {
        rt.key(down.clone());
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
    };
    rt.update(|_, tx| tx.focus("thread-1", true));
    rt.frame(0.0);
    for at in 2..=60 {
        step(&mut rt);
        assert_eq!(rt.presented_focus_key(), Some(format!("thread-{at}").as_str()));
        in_sight(&rt, at);
    }
    // Looking further down the list meanwhile loses neither the selection nor the place.
    for _ in 0..40 {
        rt.wheel(100.0, 500.0, -400.0);
        rt.frame(1.0 / 60.0);
    }
    step(&mut rt);
    assert_eq!(rt.state.selected_chats.len(), 61);
    assert_eq!(rt.presented_focus_key(), Some("thread-61"));
    in_sight(&rt, 61);
}

/// New chat repeats nothing the sidebar shows, and says what the sidebar can't.
#[test]
fn new_chat_lists_a_question_only_while_its_row_cant_be_read() {
    let mut rt = sidebar(|s| {
        super::chats_scene(s, 40);
        (s.active_thread, s.active_project) = (None, None);
        // The oldest chat waits, so it stands last.
        s.threads[39].status = ThreadStatus::Waiting;
        s.threads[39].updated_at = 1;
        s.threads[1].status = ThreadStatus::Idle;
        s.threads[1].items.clear();
    });
    let settle = |rt: &mut Runtime<Molly>| {
        for _ in 0..4 {
            rt.frame(0.05);
        }
    };
    settle(&mut rt);
    assert!(rt.find("resume-40").is_some(), "its row is far below");
    assert!(rt.find("resume-1").is_none(), "nothing else is said twice");
    rt.update(|_, tx| tx.scroll_into_view("thread-40"));
    settle(&mut rt);
    assert!(rt.find("launch-recent").is_none(), "now its own row says it");
    rt.update(|s, _| {
        let project = s.threads[39].project;
        s.collapsed_projects.extend(project);
        s.chat_pinned_only = project.is_none();
    });
    settle(&mut rt);
    assert!(rt.find("resume-40").is_some(), "folded away, only a dot would show");
    click(&mut rt, "sidebar-toggle");
    settle(&mut rt);
    assert_eq!(
        rt.elements()
            .iter()
            .filter(|e| !e.exiting && e.key.as_deref().is_some_and(|k| k.starts_with("resume-")))
            .count(),
        3,
        "without a sidebar it's the way back"
    );
}

#[test]
fn everything_a_screen_reader_can_press_has_a_name() {
    fn nameless(n: &serde_json::Value, found: &mut Vec<String>) {
        let named = ["label", "name"].iter().any(|k| n[k].as_str().is_some_and(|name| !name.trim().is_empty()));
        if n["actions"].to_string().contains("click") && !named {
            found.push(n["key"].to_string());
        }
        n["children"].as_array().into_iter().flatten().for_each(|child| nameless(child, found));
    }
    // Wide, and narrow with the sidebar over the chat.
    for (size, zoom) in [((1240.0, 780.0), 1.0), ((560.0, 480.0), 2.0)] {
        let mut s = hermetic();
        super::chats_scene(&mut s, 12);
        let mut rt = Runtime::new(s, view, size, Env::new(true, 1.0));
        rt.set_system_text_scale(zoom);
        rt.frame(0.0);
        if zoom > 1.0 {
            rt.update(|s, _| s.toggle_sidebar());
            rt.frame(0.0);
            assert!(rt.state.sidebar_drawer());
        }
        let mut found = Vec::new();
        nameless(&rt.accessibility_json(), &mut found);
        assert!(found.is_empty(), "{size:?}: {found:?}");
    }
}

#[test]
fn folding_what_folds_draws_nothing_the_processor_cant() {
    let mut rt = sidebar(|s| {
        super::chats_scene(s, 12);
        s.threads[4].snoozed_until = Some(crate::clock::now() + 7_200);
    });
    rt.set_renderer_kind(rune::RendererKind::Cpu);
    rt.set_system_reduced_motion(false);
    rt.settle_all();
    for key in ["project-1", "project-1", "sidebar-snoozed"] {
        click(&mut rt, key);
        for at in 0..30 {
            rt.frame(1.0 / 60.0);
            let (w, h) = rt.viewport();
            let scene = rune::render::cpu_boot::Scene::new(
                &rt.instances,
                &rt.text.atlas,
                &rt.images,
                (w as u32 * 2, h as u32 * 2),
                rt.clear_color(),
            );
            assert_eq!(scene.needs_gpu(), None, "{key}, frame {at}");
        }
    }
}

/// The chats' rows from the top down, as drawn.
fn drawn_order(rt: &Runtime<Molly>) -> Vec<usize> {
    let mut rows: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| Some((e.rect[1], e.key?.strip_prefix("thread-")?.parse().ok()?)))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter().map(|(_, id)| id).collect()
}

#[test]
fn a_pinned_subagent_chat_stands_where_the_keyboard_finds_it() {
    let mut rt = sidebar(crate::chat_org::sidebar_scene);
    assert_eq!(drawn_order(&rt)[..3], [1, 2, 3]);
    rt.update(|s, _| s.pin_chats(&[3], true));
    rt.frame(0.1);
    rt.settle_all();
    assert_eq!(drawn_order(&rt)[..3], [1, 3, 2], "a pinned one comes first");
    assert_eq!(drawn_order(&rt), rt.state.sidebar_order());
}

#[test]
fn settings_and_help_stay_in_the_lowest_window_and_the_rest_scrolls_to() {
    for scene in [(|_| ()) as fn(&mut Molly), |s| super::chats_scene(s, 12)] {
        let mut s = hermetic();
        scene(&mut s);
        let mut rt = Runtime::new(s, view, (560.0, 480.0), Env::new(true, 1.0));
        rt.set_system_text_scale(2.0);
        rt.frame(0.0);
        rt.update(|s, _| s.toggle_sidebar());
        rt.frame(0.0);
        rt.settle_all();
        let (_, h) = rt.viewport();
        for key in ["sidebar-settings", "sidebar-help"] {
            let [_, y, _, tall] = keyed(&rt, key).rect;
            assert!(y + tall <= h, "{key} ends at {} of {h}", y + tall);
        }
        // The last of the list comes clear of the foot.
        let last = rt.state.sidebar_order().last().map_or("sidebar-clone-github".into(), |id| format!("thread-{id}"));
        rt.update(|_, tx| tx.scroll_into_view(&last));
        rt.frame(0.1);
        rt.settle_all();
        let ([_, y, _, tall], [_, foot, _, _]) = (keyed(&rt, &last).rect, keyed(&rt, "sidebar-footer").rect);
        assert!(y >= theme::PANE_HEADER_H && y + tall <= foot + 0.5, "{last} at {y} over {foot}");
        assert!(foot - y >= tall);
    }
}

#[test]
fn a_window_made_lower_and_taller_again_keeps_the_list_where_it_was() {
    let mut rt = sidebar(|s| super::chats_scene(s, 40));
    let last = format!("thread-{}", rt.state.sidebar_order().last().unwrap());
    rt.update(|_, tx| {
        tx.scroll_into_view(&last);
        tx.focus(&last, true);
    });
    rt.set_viewport((1240.0, 480.0), 2.0);
    rt.frame(0.1);
    rt.settle_all();
    let scrolled = |rt: &Runtime<Molly>| keyed(rt, "sidebar-lists").scrolled[1].abs();
    let was = scrolled(&rt);
    assert!(was > 0.0);
    // The pages scroll with the list in the first.
    for height in [200.0, 480.0] {
        rt.set_viewport((1240.0, height), 2.0);
        rt.frame(0.1);
        rt.settle_all();
        assert_eq!(rt.presented_focus_key(), Some(last.as_str()), "{height}");
        assert!(scrolled(&rt) >= was - 0.5, "{height}: {} from {was}", scrolled(&rt));
    }
}
