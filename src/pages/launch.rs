//! The new-chat workspace. Keep the draft and its destination together, then show where to resume.
use super::composer;
use crate::activity::Attention;
use crate::onboarding::arrival::{self, Part};
use crate::state::Molly;
use crate::streamer::{self, one_line, text};
use crate::theme::{self, MollyColors};
use rune::{El, ScrollSpec, col, icon, row};
use rune_kit::Kit;

/// What stands under the chat box: a list as wide as the box, a line for each thing to start from.
fn list(key: &'static str, label: &'static str) -> El {
    col()
        .key(key)
        .role("group")
        .label(label)
        .w_full()
        .padding(theme::TRAY_INSET)
        .radius(theme::RADIUS_PANEL + theme::TRAY_INSET)
}

/// One line of that list. `words` lays out what it says.
fn line(key: impl Into<String>, words: El, mc: &MollyColors) -> El {
    row()
        .key(key.into())
        .role("button")
        .focusable(true)
        .w_full()
        .min_h(theme::PICKER_ROW_H)
        .py(6.0)
        .px(2.0 * theme::GUTTER)
        .center_y()
        .radius(theme::RADIUS_PANEL)
        .hover(mc.hover)
        .press(mc.press)
        .child(words.grow(1.0).min_w(0.0).shrink())
}

fn title(words: impl Into<String>, k: &Kit, mc: &MollyColors) -> El {
    one_line(words).font(k.ty.ui_medium).color(mc.text).min_w(0.0).shrink()
}

/// A title, and what's said about it at the other end, or under it in a narrow pane.
fn words_in(across: bool) -> El {
    if across { row().center_y().justify_between().gap(theme::SETTINGS_PAD) } else { col().gap(theme::ITEM_GAP) }
}

/// The chats New chat lists to go back to, with a draft waiting in one.
fn resumable(s: &Molly) -> Vec<(&crate::thread::Thread, Option<&str>)> {
    let mut chats = Vec::with_capacity(3);
    for t in s.threads.iter().filter(|t| !t.archived && !t.settled && t.snoozed_until.is_none()) {
        if s.active_project.is_some() && s.active_project != t.project {
            continue;
        }
        let attention = t.attention();
        let draft = s.chat_draft(t.id);
        // The sidebar says the rest on the chat itself, but not a draft, or a question out of its sight.
        if s.sidebar_visible()
            && !if attention == Some(Attention::Input) {
                crate::sidebar::out_of_sight(s, t.id)
            } else {
                draft.is_some()
            }
        {
            continue;
        }
        // Decisions come first, then unfinished work, before passive status updates.
        let order = (
            attention != Some(Attention::Input),
            draft.is_none(),
            attention.is_none(),
            attention,
            std::cmp::Reverse((t.updated_at, t.id)),
        );
        let at = chats.partition_point(|(key, _, _)| *key <= order);
        if at < 3 {
            if chats.len() == 3 {
                chats.pop();
            }
            chats.insert(at, (order, t, draft));
        }
    }
    chats.into_iter().map(|(_, t, draft)| (t, draft)).collect()
}

fn resume(s: &Molly, k: &Kit, dark: bool, mc: &MollyColors, width: f32) -> Option<El> {
    let chats = resumable(s);
    if chats.is_empty() {
        return None;
    }
    // One line a chat: its name, then what it waits for. A narrow pane gives each its own line.
    let across = width >= theme::CHAT_COMFORT_W;
    let list = list("launch-recent", "Resume a chat").children(chats.into_iter().map(|(t, draft)| {
        let id = t.id;
        let attention = t.attention();
        let detail = if attention == Some(Attention::Input) {
            t.activity_detail(s.settings.use_24h_time)
        } else if let Some(text) = draft {
            let preview = crate::activity::plain(&crate::activity::preview(text.trim()));
            if preview.is_empty() { "Unsent draft".into() } else { format!("Draft · {preview}") }
        } else if attention.is_some() {
            t.activity_detail(s.settings.use_24h_time)
        } else {
            crate::sidebar::chat_place(s, t, s.active_project.is_some())
        };
        let hint = [t.title.as_str(), &detail, crate::agent::provider_name(&t.provider)]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let detail = (!detail.is_empty()).then(|| {
            let line = row()
                .center_y()
                .gap(6.0)
                .min_w(0.0)
                .shrink()
                .children((attention == Some(Attention::Input)).then(|| {
                    rune::el()
                        .size(6.0, 6.0)
                        .radius(theme::RADIUS_FULL)
                        .fill(mc.attention)
                        .label(Attention::Input.label())
                }))
                .child(one_line(detail).font(k.ty.small).color(mc.text_muted).min_w(0.0).shrink());
            if across { line.max_w(width * 0.5) } else { line }
        });
        line(format!("resume-{id}"), words_in(across).child(title(t.title.clone(), k, mc)).children(detail), mc)
            .label(streamer::plain(&format!("Resume {hint}")))
            .help(streamer::plain(&hint))
            .on_press(move |s: &mut Molly| s.open_chat(id))
    }));
    Some(crate::backdrop::frosted(s, list, dark, mc.card_panel, mc.text_muted))
}

/// What a first message can ask for, what that gets someone, and how the message begins.
type Ask = [&'static str; 4];
const ASKS: [Ask; 3] = [
    [
        "launch-ask-page",
        "Make a web page",
        "See it beside the chat",
        "Make a web page I can open in my browser, about ",
    ],
    ["launch-ask-draft", "Write a first draft", "A letter, a speech, a story", "Write a first draft of "],
    ["launch-ask-plan", "Plan something", "A trip, a week, a party", "Help me plan "],
];
const PROJECT_ASKS: [Ask; 3] = [
    [
        "launch-ask-explain",
        "Explain this project",
        "What it does and how it fits together",
        "Explain what this project does and how it fits together.",
    ],
    [
        "launch-ask-find",
        "Find something to fix",
        "Tells you before it changes anything",
        "Look for a bug in this project. Tell me what you find before you change anything.",
    ],
    ["launch-ask-change", "Make a change", "Say what, in your own words", "Change "],
];

/// For someone who has never had a chat: what one can be about, and what that gets them, in the list
/// recent chats take later. Once the person writes something of their own they go and leave their place.
fn asks(s: &Molly, k: &Kit, dark: bool, mc: &MollyColors, width: f32) -> Option<El> {
    if !offers_asks(s) {
        return None;
    }
    let asks = if s.current_project().is_some() { PROJECT_ASKS } else { ASKS };
    let across = width >= theme::CHAT_COMFORT_W;
    let rows = list("launch-asks", "Things to ask for")
        .children(asks.map(|[key, name, about, words]| {
            let about = one_line(about).font(k.ty.small).color(mc.text_muted).min_w(0.0).shrink();
            line(key, words_in(across).child(title(name, k, mc)).child(about), mc)
                .label(name)
                .on_press(move |s: &mut Molly| s.begin_with(words))
        }))
        .opacity_motion(k.motion.control);
    let rows = crate::backdrop::frosted(s, rows, dark, mc.card_panel, mc.text_muted);
    Some(if s.unwritten() { rows } else { rows.inert().a11y_hidden().opacity(0.0) })
}

/// Nobody has had a chat here yet, and the window has room to say what one can be about.
fn offers_asks(s: &Molly) -> bool {
    s.viewport.get().1 >= composer::SHORT
        && !s.threads.iter().any(|t| !t.items.is_empty())
        && s.draft_protection(None).is_none()
}

impl Molly {
    /// Nothing is in the chat box, or only how a message begins, as it was offered.
    fn unwritten(&self) -> bool {
        self.box_is_empty() || ASKS.iter().chain(&PROJECT_ASKS).any(|[.., words]| self.composer.text == *words)
    }

    /// Writes how a message begins in the chat box. Another such beginning gives way to it.
    fn begin_with(&mut self, words: &str) {
        if self.unwritten() {
            self.composer = rune::TextEdit::new(words);
        }
        self.focus_composer_soon();
    }
}

/// The page's one question. Where the chat runs and what it may do are on the box.
fn heading(s: &Molly, words: &'static str, mc: &MollyColors, width: f32) -> El {
    let font = theme::launch_title(width < theme::CHAT_COMFORT_W);
    let lines = lines(words, font, width - 2.0 * theme::GUTTER);
    let line = text(lines.join("\n"))
        .key("launch-heading")
        .role("heading")
        .label(words)
        .font(font)
        .color(mc.text)
        .wrap()
        .align(rune::Align::Center);
    row().w_full().justify_center().px(theme::GUTTER).child(arrival::heading(s, line, &lines, font))
}

/// `words` on one line, or on lines about as long as each other where `room` is too narrow.
fn lines(words: &'static str, font: rune::TextStyle, room: f32) -> Vec<&'static str> {
    let long = |words| rune::text::advance(words, font);
    if long(words) <= room {
        return vec![words];
    }
    let halves = |at: usize| (&words[..at], &words[at + 1..]);
    let longer = |at: usize| {
        let (a, b) = halves(at);
        long(a).max(long(b))
    };
    let Some(at) = words.match_indices(' ').map(|(at, _)| at).min_by(|a, b| longer(*a).total_cmp(&longer(*b))) else {
        return vec![words];
    };
    let (a, b) = halves(at);
    let mut both = lines(a, font, room);
    both.extend(lines(b, font, room));
    both
}

/// A new chat as Customize background shows it: the page's own heading and box, holding still.
pub(super) fn sample(s: &Molly, k: &Kit, dark: bool, width: f32) -> El {
    let mc = theme::colors(dark);
    let width = (width - 2.0 * theme::SETTINGS_PAD).min(theme::DRAFT_W);
    let pick = |glyph: &'static rune::Icon, words: &'static str| {
        row()
            .h(28.0)
            .gap(4.0)
            .center_y()
            .child(icon(glyph, theme::ICON_ROW).color(mc.text_muted))
            .child(text(words).font(k.ty.ui_compact).color(mc.text_muted))
    };
    let round = |fill| row().size(28.0, 28.0).center().radius(14.0).fill(fill);
    // Sized and placed as the box itself (`composer::build`), so opening the preview moves nothing.
    let editor = col().w_full().h(theme::GUTTER + composer::LAUNCH_LINES as f32 * 22.0 + 2.0 * theme::GUTTER).child(
        row()
            .w_full()
            .h(46.0)
            .pt(theme::GUTTER)
            .px(2.0 * theme::GUTTER)
            .center_y()
            .child(text("Ask anything, / for commands").font(k.ty.body).color(mc.text_muted)),
    );
    let controls = row()
        .w_full()
        .h(44.0)
        .px(theme::GUTTER - theme::TRAY_INSET)
        .gap(4.0)
        .center_y()
        .child(round(mc.transparent).child(icon(&crate::icons::PLUS, theme::ICON_TOOL).color(mc.text_muted)))
        .child(
            pick(&crate::icons::FOLDER, "Home folder")
                .child(icon(&crate::icons::CHEVRON_DOWN, theme::ICON_DETAIL).color(mc.text_quiet))
                .px(theme::GUTTER),
        )
        .child(rune::el().grow(1.0))
        .child(
            round(mc.disabled_send_bg)
                .child(icon(&crate::icons::SEND_ARROW, theme::ICON_ROW).color(mc.disabled_send_fg)),
        );
    let tray = col()
        .w_full()
        .padding(theme::TRAY_INSET)
        .pb(0.0)
        .radius(theme::RADIUS_TRAY)
        .border(1.0, mc.box_edge)
        .box_shadow(mc.elevation.box_contact)
        .box_shadow(mc.elevation.box_ambient)
        .child(editor)
        .child(controls);
    col().w_full().h_full().items_center().px(theme::SETTINGS_PAD).child(above_heading()).child(
        col()
            .w_full()
            .max_w(width)
            .pt(theme::SETTINGS_PAD)
            .gap(theme::SETTINGS_GAP)
            .child(heading(s, QUESTION, &mc, width))
            .child(col().w_full().child(crate::backdrop::frosted(s, tray, dark, mc.composer_tray, mc.text_muted))),
    )
}

const QUESTION: &str = "What should Molly work on?";

/// How far down the page the heading starts. It keeps its place while the box under it grows
/// or recent chats come and go, and gives the space up first in a short window.
const HEADING_AT: f32 = 0.27;

fn above_heading() -> El {
    rune::el().key("launch-above").w_full().h_frac(HEADING_AT).min_h(0.0).shrink_by(1000.0)
}

/// How far the heading goes up for the line on the box, so that a notice doesn't move the box
/// from under the pointer. No more than the room there is.
fn heading_rise() -> f32 {
    let room = rune::memo::layout_size("launch-above").map_or(0.0, |[_, h]| h);
    composer::shelf_rise("composer").min(room)
}

/// The page's words and box, the menu open over them, and whether the heading makes room for a line on the box.
fn ready(s: &Molly, k: &Kit, dark: bool, mc: &MollyColors, width: f32) -> (El, Option<El>, bool) {
    let width = (width - 2.0 * theme::SETTINGS_PAD).min(theme::DRAFT_W);
    let picker = composer::picker(s, k, mc);
    let editor = composer::build(s, k, dark, width, picker.as_ref());
    // What went wrong with the saved files stands on the box, as in a chat.
    // So does news of another chat, unless that chat is listed under it.
    let listed = |id| resumable(s).iter().any(|(t, _)| t.id == id);
    let news = crate::overlays::toast::line(s, false, k, mc)
        .filter(|_| !s.toast.as_ref().and_then(|t| t.open_chat).is_some_and(listed));
    let waiting = crate::overlays::toast::waiting(s, listed, k, mc);
    // A notice comes and goes on top, so the line that stays holds still.
    let lines: Vec<_> = news.into_iter().chain(super::storage_line::build(s, k, mc)).chain(waiting).collect();
    let said = !lines.is_empty();
    let editor = col().w_full().gap(theme::GUTTER).child(composer::shelf("composer", None, lines, k, mc)).child(editor);
    // Keep the space of the list under the box so filtering doesn't move the caret, except in a
    // window so short that the suggestions need that space themselves.
    let tiny = s.viewport.get().1 < composer::TINY;
    let below = resume(s, k, dark, mc, width)
        .or_else(|| asks(s, k, dark, mc, width))
        .filter(|_| !tiny || picker.is_none())
        .map(|list| if picker.is_some() { list.inert().a11y_hidden().opacity(0.0) } else { list });
    let question = if s.store.as_ref().is_some_and(crate::store::Store::write_protected) {
        "Molly can’t save your chats"
    } else {
        QUESTION
    };
    let content = col()
        .role("group")
        .label("New chat")
        .w_full()
        .max_w(theme::DRAFT_W)
        .gap(theme::SETTINGS_PAD)
        .child(
            col()
                .key("launch-entry")
                .w_full()
                .gap(theme::SETTINGS_GAP)
                .child(heading(s, question, mc, width))
                .child(col().w_full().gap(theme::GUTTER).child(arrival::come(s, Part::Box, editor))),
        )
        .children(below.map(|below| arrival::come(s, Part::Recent, below.frame_motion(rune::Anim::INSTANT))));
    // Without that list the scroll view stops at the editor and would clip the picker.
    // In a short one it opens over the heading, which would leave it no room for a whole row.
    let beside = if tiny { "composer" } else { "launch-entry" };
    let overlay = picker.map(|p| {
        p.card
            .w(width)
            .anchored_fit(beside, rune::Side::Bottom, rune::Align::Start, theme::GUTTER)
            .anchored_in("empty-landing")
    });
    (content, overlay, said)
}

pub fn build(s: &Molly, k: &Kit, dark: bool, width: f32) -> El {
    let mc = theme::colors(dark);
    let (content, picker, lifts) = ready(s, k, dark, &mc, width);
    let body = col().w_full().items_center().padding(theme::SETTINGS_PAD).child(content);
    let page = col()
        .key("empty-landing")
        .w_full()
        .h_full()
        .fill(crate::backdrop::page_fill(s, mc.page_card))
        .items_center()
        .child(above_heading().mb(if lifts { -heading_rise() } else { 0.0 }));
    page.child(
        col()
            .key("launch-scroll")
            .w_full()
            .min_h(0.0)
            .shrink()
            // The box stays put as a line comes and goes on it, so the heading's rise can't glide.
            .frame_motion(rune::Anim::INSTANT)
            .child(body)
            .scroll(ScrollSpec::default()),
    )
    .children(picker)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_breaks_into_even_lines_only_where_it_has_no_room() {
        let font = theme::launch_title(true);
        let whole = rune::text::advance(QUESTION, font);
        assert_eq!(lines(QUESTION, font, whole + 1.0), [QUESTION]);
        assert_eq!(lines(QUESTION, font, whole - 1.0), ["What should", "Molly work on?"]);
        for room in [60.0, 90.0, 120.0, 240.0] {
            let broken = lines(QUESTION, font, room);
            assert_eq!(broken.join(" "), QUESTION, "no word is lost at {room}");
            assert!(
                broken.iter().all(|line| !line.contains(' ') || rune::text::advance(line, font) <= room),
                "{broken:?} at {room}"
            );
        }
    }

    fn first_chat() -> rune::Runtime<Molly> {
        let mut s = crate::tests::hermetic();
        crate::scene_first_chat(&mut s, false);
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
        rt.poll = Some(crate::poll);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn a_first_chat_offers_things_to_ask_and_never_sends_them() {
        let mut rt = first_chat();
        rt.settle_all();
        let placed = crate::tests::rect_of(&rt, "composer");
        for [key, _, _, words] in ASKS {
            assert!(rt.find(key).is_some(), "{key} is offered, whichever was pressed before");
            rt.click(key);
            rt.settle_all();
            assert_eq!(rt.state.composer.text, words);
            assert_eq!(rt.presented_focus_key(), Some("input"), "the next key goes on from there");
        }
        assert!(rt.state.threads.is_empty(), "nothing was sent");
        assert_eq!(rt.state.draft_place(), (1, 1), "trying them leaves no drafts behind");
        crate::tests::press(&mut rt, rune::Key::Text("a party".into()), rune::Mods::default());
        rt.settle_all();
        assert_eq!(rt.state.composer.text, "Help me plan a party");
        // They have done their work, and nothing under them moves as they go or come back.
        assert_eq!(crate::tests::rect_of(&rt, "composer"), placed);
        assert!(!rt.accessibility_json().to_string().contains(ASKS[0][1]));
        rt.click(ASKS[0][0]);
        assert_eq!(rt.state.composer.text, "Help me plan a party");
        rt.update(|s, _| s.composer = Default::default());
        rt.settle_all();
        rt.click(ASKS[0][0]);
        assert_eq!((rt.state.composer.text.as_str(), rt.state.draft_place()), (ASKS[0][3], (1, 1)));
        rt.settle_all();
        assert_eq!(crate::tests::rect_of(&rt, "composer"), placed);
    }

    #[test]
    fn the_examples_stand_under_the_box_in_line_with_its_words() {
        for (width, text) in [(1240.0, 1.0), (640.0, 1.0), (640.0, 1.25), (1240.0, 1.35)] {
            let mut rt = first_chat();
            rt.set_system_reduced_motion(true);
            rt.set_viewport((width, 780.0), 1.0);
            rt.set_system_text_scale(text);
            for _ in 0..4 {
                rt.frame(0.016);
            }
            rt.settle_all();
            let [[x, top, w, h], [left, y, across, _]] =
                ["composer", "launch-asks"].map(|key| crate::tests::rect_of(&rt, key));
            assert!(
                (x - left).abs() < 0.5 && (w - across).abs() < 0.5 && y >= top + h,
                "{width} at {text}: {:?} under {:?}",
                (left, across),
                (x, w)
            );
            let elements = rt.elements();
            let word = elements.iter().find(|e| e.text.as_deref() == Some(ASKS[0][1])).unwrap().rect[0];
            // The box's own words start this far into it.
            let typed = crate::tests::rect_of(&rt, "composer-input")[0] + theme::GUTTER;
            assert!(
                (word - typed).abs() < 0.5,
                "{width} at {text}: the words start at {word}, what is typed at {typed}"
            );
            let lines = ASKS.map(|[key, ..]| crate::tests::rect_of(&rt, key));
            assert!(
                lines.iter().all(|line| [0, 2, 3].iter().all(|&i| (line[i] - lines[0][i]).abs() < 0.01)),
                "{width} at {text}: {lines:?}"
            );
        }
    }

    #[test]
    fn the_keyboard_stays_in_the_box_as_the_first_message_goes() {
        for by_the_key in [false, true] {
            let mut rt = first_chat();
            rt.on_key = Some(crate::shell::on_key);
            rt.state.focus_composer_soon();
            rt.frame(0.016);
            rt.settle_all();
            crate::tests::press(&mut rt, rune::Key::Text("Hello".into()), rune::Mods::default());
            rt.frame(0.016);
            assert_eq!(rt.presented_focus_key(), Some("input"));
            if by_the_key {
                rt.update(|_, tx| tx.focus("composer-send", true));
                rt.frame(0.016);
                assert_eq!(rt.presented_focus_key(), Some("composer-send"));
            }
            crate::tests::press(&mut rt, rune::Key::Enter, rune::Mods::default());
            for step in 0..60 {
                rt.frame(0.016);
                assert_eq!(rt.presented_focus_key(), Some("input"), "{step} {by_the_key}");
            }
            assert_eq!(rt.state.threads.len(), 1);
        }
    }

    #[test]
    fn stopping_the_agent_hands_the_keyboard_to_the_message() {
        let mut rt = first_chat();
        rt.update(|s, _| {
            let mut t = crate::thread::Thread::new(1, "Tea shop".into(), None);
            t.preparing = Some("Working".into());
            t.status = crate::state::ThreadStatus::Working;
            s.threads.push(t);
            s.active_thread = Some(1);
        });
        rt.frame(0.016);
        rt.update(|_, tx| tx.focus("composer-stop", true));
        rt.frame(0.016);
        assert_eq!(rt.presented_focus_key(), Some("composer-stop"));
        crate::tests::press(&mut rt, rune::Key::Enter, rune::Mods::default());
        rt.settle_all();
        assert!(rt.find("composer-stop").is_none());
        assert_eq!(rt.presented_focus_key(), Some("input"));
    }

    #[test]
    fn shift_tab_goes_back_from_a_box_that_tab_came_to_and_says_the_mode_otherwise() {
        let size = (1240.0, 780.0);
        let spec = rune::AppSpec::new("Molly", size, crate::tests::hermetic, crate::shell::view);
        let mut rt = crate::molly_app(spec)
            .on_key_capture(crate::shell::on_key_capture)
            .headless_runtime(size, rune::Env::new(false, 1.0));
        rt.poll = None;
        rt.update(|s, _| crate::scene_first_chat(s, false));
        rt.frame(0.0);
        let shift_tab = |rt: &mut rune::Runtime<Molly>| {
            crate::tests::press(rt, rune::Key::Tab, rune::Mods { shift: true, ..Default::default() });
            rt.state.said.take()
        };
        rt.update(|_, tx| tx.focus(crate::browser::COMPOSER_KEY, false));
        assert_eq!(shift_tab(&mut rt).as_deref(), Some("Plan mode"));
        assert_eq!(shift_tab(&mut rt).as_deref(), Some("Chat mode"));
        assert_eq!(rt.presented_focus_key(), Some("input"));

        // All the way round to the box, from what comes after it.
        rt.update(|_, tx| tx.focus("launch-ask-plan", true));
        let mut before = None;
        for _ in 0..40 {
            let from = rt.presented_focus_key().map(str::to_owned);
            crate::tests::press(&mut rt, rune::Key::Tab, Default::default());
            if rt.presented_focus_key() == Some("input") {
                before = from;
                break;
            }
        }
        assert!(before.is_some());
        assert_eq!(shift_tab(&mut rt), None);
        assert_eq!(rt.presented_focus_key(), before.as_deref());
        assert_eq!(rt.state.mode, crate::state::InteractionMode::Chat);

        // With words in the box it's the mode's again.
        crate::tests::press(&mut rt, rune::Key::Tab, Default::default());
        rt.update(|s, _| s.composer.insert_user("Plan a week"));
        assert_eq!(shift_tab(&mut rt).as_deref(), Some("Plan mode"));
    }

    #[test]
    fn a_line_on_the_box_moves_neither_the_box_nor_the_examples() {
        let mut rt = first_chat();
        let placed = |rt: &rune::Runtime<Molly>| ["composer", "launch-asks"].map(|key| crate::tests::rect_of(rt, key));
        rt.settle_all();
        let without = placed(&rt);
        rt.update(|s, _| {
            crate::scene_recovery(s, &[("workspace.json", "{"), ("workspace.json.bak", "{")]);
        });
        for _ in 0..12 {
            rt.frame(0.016);
        }
        rt.settle_all();
        let offered = |rt: &rune::Runtime<Molly>| rt.accessibility_json().to_string().contains(ASKS[0][1]);
        assert_eq!(placed(&rt), without);
        assert!(rt.find("workspace-save-error").is_some() && offered(&rt));
        rt.click("storage-close");
        for step in 0..40 {
            rt.frame(0.016);
            assert_eq!(placed(&rt), without, "{step}");
        }
        rt.settle_all();
        assert!(rt.find("workspace-save-error").is_none() && offered(&rt));
        assert_eq!(placed(&rt), without);
    }

    #[test]
    fn a_project_is_asked_about_as_one_and_a_chat_is_example_enough() {
        let mut rt = first_chat();
        rt.update(|s, _| {
            s.projects.push(crate::state::Project {
                id: 1,
                name: "rocket".into(),
                path: std::env::temp_dir().display().to_string(),
            });
            s.active_project = Some(1);
        });
        rt.frame(0.016);
        assert!(rt.find(PROJECT_ASKS[0][0]).is_some() && rt.find(ASKS[0][0]).is_none());
        rt.update(|s, _| {
            let mut chat = crate::thread::Thread::new(1, "Tea".into(), None);
            chat.push(crate::thread::Item::User {
                text: "Hello".into(),
                attachments: Vec::new(),
                context: Vec::new(),
                checkpoint: None,
            });
            s.threads.push(chat);
        });
        rt.frame(0.016);
        assert!(rt.find("launch-asks").is_none());
    }
}
