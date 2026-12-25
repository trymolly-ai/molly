use super::*;

const AT: At = (Some(1), 7);

fn run(html: &str) -> Run {
    let now = Instant::now();
    Run {
        tab: 1,
        at: Some(AT),
        page: PageId::of(html),
        html: html.into(),
        key: "k".into(),
        sizes: vec![([390.0, 844.0], 2.0)],
        manner: Manner { inside: Some(Inside::Edit), ink: "red".into(), px: 1.0 },
        quick: false,
        served: Vec::new(),
        met: true,
        misses: 0,
        hear: None,
        hear_at: now,
        beat: None,
        beat_at: now,
        beaten: now,
        toil: Duration::ZERO,
        drawn: None,
        ready: true,
        settled: true,
        plain: true,
        quiet: now,
        posing: false,
        shot: None,
        screens: Vec::new(),
        stands: None,
        scroll: Vec::new(),
        picked: None,
        pick: Value::Null,
        typing: None,
        renamed: false,
        stale: false,
        hidden: None,
        frozen: false,
    }
}

fn says(run: &mut Run, event: Value) -> Out {
    let mut out = Out::default();
    heard(run, &event, Instant::now(), &mut HashSet::new(), &mut out);
    out
}

fn shown(id: u32, size: [f32; 2], zoom: f32) -> Shown {
    Shown { at: (None, id), page: PageId::of("x"), size, zoom, inside: None }
}

impl Live {
    /// A page that runs with `picked` picked in it, for tests of what's done with that.
    pub(crate) fn stand(&mut self, at: At, page: PageId, picked: Picked) {
        self.runs.retain(|r| r.at != Some(at));
        self.runs.push(Run { at: Some(at), page, picked: Some(picked), ..run("") });
    }

    pub(crate) fn next_pick(&self, at: At) -> Option<&Value> {
        self.picks.get(&at)
    }
}

#[test]
fn the_bridge_goes_after_the_doctype_so_a_page_keeps_its_mode() {
    let page = run("\n<!-- made by hand -->\n<!DOCTYPE html>\n<html><body>Hi</body></html>").dressed();
    let (doctype, bridge) = (page.find("<!DOCTYPE html>").unwrap(), page.find("<script>").unwrap());
    assert!(doctype < bridge && bridge < page.find("<html").unwrap());
    // A page without one gets the bridge first, and stays without one.
    assert!(run("<p>Hi").dressed().starts_with("<meta charset=\"utf-8\"><script>"));
}

#[test]
fn nothing_in_the_page_or_its_settings_ends_the_bridges_script_early() {
    let mut run = run("<!doctype html><p>Hi");
    run.manner.ink = "</script><b>".into();
    let page = run.dressed();
    assert_eq!(page.matches("</script>").count(), 1);
    assert!(!BRIDGE.contains("</script"));
}

#[test]
fn what_a_page_says_is_bounded() {
    let mut run = run("<p>Hi");
    let out = says(
        &mut run,
        json!({ "t": "picked", "el": { "n": -4, "tag": "x".repeat(900), "text": "y".repeat(900), "rect": [1e300, "no", null], "path": 7, "look": { "font": -3, "weight": 9e9 } } }),
    );
    let [Event::Picked { picked: Some(p), .. }] = &out.events[..] else { panic!("{:?}", out.events) };
    assert_eq!((p.n, p.tag.len(), p.text.len(), p.rect), (None, 40, 200, [1e6, 0.0, 0.0, 0.0]));
    assert_eq!((p.look.font, p.look.weight, p.selector.as_str()), (0.0, 1000, ""));
    assert!(says(&mut run, json!({ "t": "open", "url": "https://example.test" })).events.is_empty());
    assert!(says(&mut run, json!("typed")).events.is_empty());
}

#[test]
fn a_look_says_what_there_is_to_change() {
    let look = |v: Value| look(&v);
    let none = look(json!({ "corner": -1, "between": -1, "inside": [4, -2, "x"] }));
    assert_eq!((none.corner, none.between, none.inside), (None, None, [4.0, 0.0, 0.0, 0.0]));
    assert_eq!(look(json!({})).corner, None, "nothing said is nothing known");
    let some = look(json!({ "corner": 0, "between": 12, "align": "center", "art": true, "run": true }));
    assert_eq!(
        (some.corner, some.between, some.align.as_str(), some.art, some.run),
        (Some(0.0), Some(12.0), "center", true, true)
    );
}

#[test]
fn a_page_that_loads_again_is_told_what_was_picked() {
    let mut run = run("<p>Hi");
    assert!(run.dressed().contains("\"pick\":null"));
    run.pick = json!({ "n": 0, "tag": "p", "text": "</script>" });
    let page = run.dressed();
    assert!(page.contains("\"pick\":{") && page.matches("</script>").count() == 1);
}

#[test]
fn delete_and_duplicate_are_for_what_is_picked_and_not_while_writing() {
    let (mut live, mut pages) = (Live::default(), Pages::default());
    let press = |live: &mut Live, pages: &mut Pages, key| {
        live.key(pages, AT, &KeyEvent { key, mods: Mods::default() }, None, true, false)
    };
    live.stand(AT, PageId::of("x"), Picked { n: Some(1), ..Default::default() });
    assert_eq!(press(&mut live, &mut pages, Key::Backspace), Taken::Part(Part::Remove));
    assert_eq!(press(&mut live, &mut pages, Key::Command('d')), Taken::Part(Part::Copy));
    live.stand(AT, PageId::of("x"), Picked::default());
    assert_eq!(press(&mut live, &mut pages, Key::Backspace), Taken::Yes, "a script made it");
    assert_eq!(press(&mut live, &mut pages, Key::Command('d')), Taken::No, "the board's");
    live.stand(AT, PageId::of("x"), Picked { n: Some(1), ..Default::default() });
    live.runs[0].typing = Some(Typing { place: true, caret: [0.0; 4] });
    assert!(!matches!(press(&mut live, &mut pages, Key::Backspace), Taken::Part(_)));
}

#[test]
fn a_page_nobody_is_inside_picks_nothing() {
    let mut run = run("<p>Hi");
    run.manner.inside = None;
    assert!(says(&mut run, json!({ "t": "picked", "el": { "n": 1 } })).events.is_empty());
}

#[test]
fn trouble_is_told_once_and_again_when_its_over() {
    let (mut run, mut troubled) = (run("<p>Hi"), HashSet::new());
    let mut settle = |lines: Value| {
        let mut out = Out::default();
        heard(&mut run, &json!({ "t": "settled", "lines": lines }), Instant::now(), &mut troubled, &mut out);
        out.events
            .into_iter()
            .map(|e| match e {
                Event::Trouble { lines, .. } => lines,
                e => panic!("{e:?}"),
            })
            .collect::<Vec<_>>()
    };
    assert!(settle(json!([])).is_empty());
    assert_eq!(settle(json!(["a", "b"])), [["a", "b"]]);
    assert!(settle(json!(["a", "b"])).is_empty());
    assert_eq!(settle(json!([])), [Vec::<String>::new()]);
}

#[test]
fn the_largest_in_sight_run_and_the_one_someone_is_inside_always_does() {
    let live = Live::default();
    let mut seen: Vec<Shown> = (1..=6).map(|i| shown(i, [200.0 * i as f32, 800.0], 1.0)).collect();
    seen[0].inside = Some(Inside::Try);
    let ids = |seen: &[Shown]| live.chosen(seen).iter().map(|s| s.at.1).collect::<Vec<_>>();
    assert_eq!(ids(&seen), [1, 6, 5, 4]);
    // Too small on the page to be worth it.
    assert!(ids(&[shown(1, [1280.0, 800.0], 0.1)]).is_empty());
    assert!(ids(&[shown(1, [f32::NAN, 800.0], 1.0), shown(2, [0.0, 800.0], 1.0)]).is_empty());
}

#[test]
fn a_page_that_took_another_name_isnt_loaded_again() {
    let mut live = Live::default();
    live.runs.push(run("<p>Hi"));
    live.show(Shown { at: AT, page: PageId::of("<p>Hi"), size: [390.0, 844.0], zoom: 1.0, inside: None });
    live.became(AT, PageId::of("<p>Hello"));
    assert_eq!(live.front(AT).unwrap().page, PageId::of("<p>Hello"));
    assert_eq!(live.shown.borrow()[0].page, PageId::of("<p>Hello"));
}

#[test]
fn a_page_draws_no_more_than_its_pixels_and_never_less_than_its_own() {
    assert_eq!(fitted([390.0, 844.0], 2.0), 2.0);
    assert_eq!(fitted([1280.0, 800.0], 0.3), 1.0);
    let k = fitted([2560.0, 1600.0], 6.0);
    assert!(k > 1.0 && 2560.0 * 1600.0 * k * k <= PIXELS * 1.001);
}

#[test]
fn a_pictures_size_is_read_from_the_picture() {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend([0, 0, 5, 0, 0, 0, 3, 32]);
    assert_eq!(png_size(&png), Some([1280, 800]));
    assert_eq!(png_size(&png[..20]), None);
    assert_eq!(png_size(b"GIF89a"), None);
}

#[test]
fn the_engine_never_starts_for_a_test() {
    let (mut live, mut pages) = (Live::default(), Pages::default());
    live.show(Shown { at: AT, page: PageId::of("x"), size: [390.0, 844.0], zoom: 1.0, inside: Some(Inside::Try) });
    live.picture_of(PageId::of("x"), [390.0, 844.0]);
    let out = live.step(&mut pages, &Store::default(), true, 2.0);
    assert!(!out.changed && out.events.is_empty() && out.wake.is_none() && *pages.state() == State::Idle);
}

#[test]
fn the_arrows_go_through_the_page_and_tab_goes_on_to_the_keys_beside_it() {
    let (mut live, mut pages) = (Live::default(), Pages::default());
    let press =
        |live: &mut Live, pages: &mut Pages, key, mods| live.key(pages, AT, &KeyEvent { key, mods }, None, true, false);
    live.stand(AT, PageId::of("x"), Picked { n: Some(1), ..Default::default() });
    for key in [Key::Down, Key::Up, Key::Left, Key::Right] {
        assert_eq!(press(&mut live, &mut pages, key, Mods::default()), Taken::Yes);
    }
    assert_eq!(press(&mut live, &mut pages, Key::Tab, Mods::default()), Taken::Beside);
    assert_eq!(
        press(&mut live, &mut pages, Key::Tab, Mods { shift: true, ..Mods::default() }),
        Taken::No,
        "nobody is kept inside"
    );
    assert_eq!(
        press(&mut live, &mut pages, Key::Right, Mods { cmd: true, ..Mods::default() }),
        Taken::No,
        "the board's"
    );
}

#[test]
fn a_picture_of_a_whole_page_is_not_one_of_what_shows() {
    let (mut live, page, size) = (Live::default(), PageId::of("x"), [390.0, 844.0]);
    live.whole_picture_of(page.clone(), size);
    assert!(!live.is_wanted(&page, size));
    live.picture_of(page.clone(), size);
    live.whole_picture_of(page.clone(), size);
    assert!(live.is_wanted(&page, size));
    assert_eq!(live.wants.iter().filter(|w| w.all).count(), 1, "asked twice, it's taken once");
}
