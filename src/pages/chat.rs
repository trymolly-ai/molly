//! Chat page: the centered chat box of a new chat, or a live thread transcript, the current
//! turn’s controls and the bottom composer. (The chat card's header is `shell::chat_header`.)

use crate::agent::models::{display_parts, short_name};
use crate::streamer::{self, one_line, text};
use rune::{El, ScrollSpec, Tx, col, icon, row};
use rune_kit::{Kit, TextInput};

use crate::icons;
use crate::overlays::dialogs::quiet_labeled;
use crate::pages::{ask, composer, launch, send_button, timeline};
use crate::state::Molly;
use crate::theme::{self, MollyColors};
use crate::thread::{Item, LinkKind, NoticeAction, Thread};

/// The transcript with the room at its sides: its words and the chat box share both their edges.
pub const COLUMN_W: f32 = COMPOSER_W + 2.0 * timeline::SIDE_INSET;
/// What the header, the message box and some air take from the lines beside a chat.
const LINES_CLEAR: f32 = 280.0;
pub const COMPOSER_W: f32 = theme::DRAFT_W;

/// A 24pt icon key for a link chip.
pub(crate) fn tiny_key(
    key: String,
    glyph: &'static rune::Icon,
    label: impl Into<String>,
    k: &Kit,
    mc: &MollyColors,
    on: impl Fn(&mut Molly) + 'static,
) -> El {
    icon_key(key, glyph, label, k, mc).on_press(on)
}

pub(crate) fn icon_key(
    key: String,
    glyph: &'static rune::Icon,
    label: impl Into<String>,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    led_key(key, icon(glyph, 12.0).color(k.c.text_muted), label, mc)
}

fn led_key(key: String, glyph: El, label: impl Into<String>, mc: &MollyColors) -> El {
    let label = label.into();
    row()
        .key(key)
        .role("button")
        .label(streamer::plain(&label))
        .help(streamer::plain(&label))
        .focusable(true)
        .size(24.0, 24.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .hover(mc.hover)
        .press(mc.press)
        .child(glyph)
}

/// The pull requests and issues linked to this chat, with what gh last said of them, and the
/// key that opens the link field.
fn linked_row(s: &Molly, k: &Kit, mc: &MollyColors) -> Option<El> {
    let t = s.current_thread()?;
    if t.links.is_empty() && !s.linking {
        return None;
    }
    let mut r = row().key("chat-links").w_full().flex_wrap().gap(4.0).center_y();
    for (at, link) in t.links.iter().enumerate() {
        // Merged has the mark of its own page. Closed is said: its cross would lie beside Unlink's.
        let ended = link.ended();
        let (glyph, ink) = match ended {
            Some("Merged") => (&icons::CIRCLE_CHECK, mc.merged_text),
            _ if link.kind == LinkKind::PullRequest => (&icons::PULL_REQUEST, k.c.text_muted),
            _ => (&icons::CIRCLE, k.c.text_muted),
        };
        use crate::links::Refresh;
        // Read again every minute, and what was known stands meanwhile.
        let current = match link.refresh {
            Refresh::Current => true,
            Refresh::Reading(_) => !link.state.is_empty(),
            _ => false,
        };
        let status = match link.refresh {
            Refresh::Reading(_) if !current => "Refreshing",
            Refresh::Unverified => "Not refreshed",
            Refresh::Failed(why) => why,
            _ if ended == Some("Merged") => &link.title,
            _ if ended.is_some() => "Closed",
            _ => match link.checks.as_deref() {
                Some("cancel") => "Checks canceled",
                Some("skipped") => "Checks skipped",
                Some("unknown") => "Checks unknown",
                _ => &link.title,
            },
        };
        let mark = match link.checks.as_deref().filter(|_| current && ended.is_none()) {
            Some("pass") => Some((&icons::CHECK, mc.success_text, "Checks passed")),
            Some("fail") => Some((&icons::ALERT, mc.danger_text, "Checks failed")),
            Some("pending") => Some((&icons::CLOCK, mc.text_muted, "Checks running")),
            _ => None,
        };
        let mut detail = format!("{}#{}", link.repo, link.number);
        if link.title != detail {
            detail.push_str(&format!(" · {}", link.title));
        }
        if ended == Some("Merged") {
            detail.push_str(" · Merged");
        }
        // A chat's own pull request often has its title, which is on screen already: then it's how it stands.
        let same = link.kind == LinkKind::PullRequest && !t.title.is_empty() && link.title.starts_with(&t.title);
        let words = if same && status == link.title {
            ended.or(mark.map(|(_, _, label)| label)).unwrap_or("Open")
        } else {
            status
        };
        let number = if link.own { format!("#{}", link.number) } else { format!("{}#{}", link.repo, link.number) };
        let summary = mark.map_or(status, |(_, _, label)| label);
        if summary != link.title {
            detail.push_str(&format!(" · {summary}"));
        }
        let mut body = row()
            .key(format!("chat-link-body-{at}"))
            .shrink()
            .min_w(0.0)
            .label(streamer::plain(&format!("{} {detail}", link.kind.noun())))
            .help(streamer::plain(&detail))
            .h(26.0)
            .pl(8.0)
            .pr(4.0)
            .gap(4.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .child(icon(glyph, 14.0).color(ink))
            .child(text(number).font(k.ty.ui).color(k.c.text_base).truncate_middle().shrink().min_w(0.0))
            .child(one_line(words.to_owned()).font(k.ty.ui).color(k.c.text_muted).shrink().min_w(0.0).max_w(200.0));
        if let Some((glyph, ink, _)) = mark {
            body = body.child(icon(glyph, 12.0).color(ink));
        }
        if current {
            let url = link.url.clone();
            body = body
                .role("link")
                .focusable(true)
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(move |s: &mut Molly, tx| s.open_link(&url, tx));
        }
        let signed_out = link.refresh == Refresh::Failed(crate::links::SIGNED_OUT);
        if signed_out {
            body = body
                .role("button")
                .label(crate::links::SIGNED_OUT)
                .focusable(true)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(|s: &mut Molly| s.sign_in_to_github());
        }
        let mut chip = row()
            .key(format!("chat-link-{at}"))
            .shrink()
            .min_w(0.0)
            .h(28.0)
            .pr(2.0)
            .gap(2.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .border(1.0, mc.card_edge)
            .child(body);
        let answers = crate::links::rerun_key(&link.url);
        // It stays through asking and its check, whatever the link reads meanwhile.
        if s.rerunning.as_ref() == Some(&link.url) {
            let spinner = rune_kit::Spinner::new().size(theme::ICON_DETAIL).color(k.c.text_muted).build(k);
            chip = chip.child(
                led_key(format!("chat-link-rerun-{at}"), spinner, "Asking GitHub to re-run the failed checks", mc)
                    .busy(true),
            );
        } else if s.morphs.answered(&answers)
            || current && ended.is_none() && matches!(link.checks.as_deref(), Some("fail" | "cancel"))
        {
            let glyph = s.morphs.answering(answers, &icons::REFRESH, theme::ICON_DETAIL, [mc.text_muted, mc.text]);
            chip = chip.child(
                led_key(format!("chat-link-rerun-{at}"), glyph, "Re-run the failed checks", mc)
                    .on_press(move |s: &mut Molly| s.rerun_checks(at)),
            );
        } else if !signed_out && matches!(link.refresh, Refresh::Failed(_) | Refresh::Unverified) {
            chip = chip.child(tiny_key(
                format!("chat-link-refresh-{at}"),
                &icons::REFRESH,
                "Refresh linked items",
                k,
                mc,
                Molly::refresh_links,
            ));
        }
        chip = chip.child(tiny_key(format!("chat-link-remove-{at}"), &icons::CLOSE, "Unlink", k, mc, move |s| {
            s.unlink_item(at)
        }));
        r = r.child(chip);
    }
    if !s.linking {
        r = r.child(
            icon_key("chat-link-open".into(), &icons::PLUS, "Link a pull request or issue", k, mc).on_press_tx(
                |s: &mut Molly, tx| {
                    s.linking = true;
                    // What's pasted next is the link, not part of the message.
                    tx.focus_when_shown("chat-link-input", false);
                },
            ),
        );
    }
    Some(r)
}

/// Links what's in the field. Once that's done the keyboard is back in the message.
fn link_typed(s: &mut Molly) {
    s.link_from_input();
    if !s.linking {
        s.focus_composer_soon();
    }
}

/// Shuts the field with nothing linked.
fn link_nothing(s: &mut Molly) {
    s.linking = false;
    s.link_input = rune::TextEdit::new("");
    s.focus_composer_soon();
}

/// The field for linking a pull request or issue by its GitHub URL.
fn link_field(s: &Molly, k: &Kit, mc: &MollyColors) -> Option<El> {
    if !s.linking {
        return None;
    }
    Some(
        row()
            .key("chat-link-row")
            .w_full()
            .gap(4.0)
            .center_y()
            .child(
                TextInput::new(&s.link_input)
                    .label("Pull request or issue link")
                    .height(28.0)
                    .width(None)
                    .placeholder("https://github.com/owner/repo/pull/12")
                    .on_edit(|s: &mut Molly| &mut s.link_input)
                    .on_submit(|s: &mut Molly, _| link_typed(s))
                    .build(k)
                    .key("chat-link-input")
                    .on_escape(|s: &mut Molly, _| link_nothing(s))
                    .w(0.0)
                    .min_w(0.0)
                    .grow(1.0),
            )
            .child(quiet_labeled("chat-link-ok", "Link", k, mc, link_typed))
            .child(quiet_labeled("chat-link-cancel", "Cancel", k, mc, link_nothing)),
    )
}

/// Chat `id`'s transcript scroll.
pub fn timeline_key(id: usize) -> String {
    format!("timeline-wrap-{id}")
}

/// Brings chat `id`'s transcript to its latest message (a glide; a jump under reduced motion).
pub fn scroll_to_latest(s: &mut Molly, id: usize, tx: &mut rune::Tx) {
    s.timeline_scrolled_up = None;
    tx.scroll_to_bottom(timeline_key(id));
}

/// How big the key back to the latest message is.
const JUMP: f32 = 28.0;

/// The question the agent waits on at the end of the chat.
fn question_below(t: &Thread) -> Option<String> {
    t.open_question().filter(|_| t.has_pending_approval() && !t.items.iter().any(Item::asked_on_box))
}

/// The key over the transcript's foot while it's scrolled up: back to the latest message. While
/// the agent waits on an answer down there, it says what the question is. When an answer was
/// finished down there, it says so, and goes to where that answer starts.
fn jump_to_latest(s: &Molly, t: &Thread, k: &Kit, mc: &MollyColors) -> El {
    let id = t.id;
    let answered = super::place::new_answer(s, t);
    let key = row().key("jump-to-latest").role("button").focusable(true).h(JUMP).center();
    let key = if let Some(question) = question_below(t) {
        key.label(streamer::plain(&format!("Jump to question · {question}")))
            .help("Jump to question")
            .max_w(360.0)
            .min_w(0.0)
            .px(theme::GUTTER)
            .gap(6.0)
            .child(rune::el().size(6.0, 6.0).radius(theme::RADIUS_FULL).fill(mc.attention).shrink_by(0.0).a11y_hidden())
            .child(one_line(question).font(k.ty.ui).color(k.c.text_base).min_w(0.0).shrink())
    } else if answered {
        // Its own key, so it leaves whole instead of shrinking to the arrow.
        key.key("jump-to-answer")
            .label("Jump to new answer")
            .px(theme::GUTTER)
            .gap(6.0)
            .child(text("New answer").font(k.ty.ui).color(k.c.text_base))
    } else {
        key.label("Jump to latest message").help("Jump to latest").w(JUMP)
    };
    key.radius(theme::RADIUS_ROW)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(
            move |s: &mut Molly, tx| {
                if answered { super::place::to_answer(s, id, tx) } else { scroll_to_latest(s, id, tx) }
            },
        )
        .child(icon(&icons::ARROW_DOWN, 16.0).color(k.c.text_base))
}

/// Opens a chat in its own window, sharing Molly's state: the window draws just that chat
/// with a separate draft and the same submission queue.
pub fn open_chat_window(s: &mut Molly, tx: &mut Tx, id: usize) {
    let Some(title) = s.threads.iter().find(|t| t.id == id).map(|t| t.title.clone()) else { return };
    let key = format!("chat-{id}");
    s.window_buttons.forget(&key);
    s.detached.insert(key.clone(), id);
    s.window_text.entry(key.clone()).or_insert_with(|| rune::TextEdit::new(""));
    // The same window chrome as the main window: lights on the header line, content under them.
    let window =
        rune::SharedWindowSpec::new(key, window_title(&title, s.settings.streamer_mode), (820.0, 720.0), detached_view)
            .chrome(crate::window_buttons::CHROME)
            .poll(poll_window)
            .on_focus(|s: &mut Molly, focused, tx| s.window_focused(tx.window_key(), focused));
    #[cfg(target_os = "macos")]
    let window = window
        .titlebar(crate::window_buttons::titlebar(s.shows_window_buttons(), s.window_buttons.zoom()))
        .on_created(|window| crate::window_buttons::attach(&window))
        .on_key_capture(|_, ev, tx| crate::window_buttons::full_screen_key(ev, tx))
        .on_frame_drawn(crate::window_buttons::drawn);
    tx.open_shared_window(window);
}

/// What the system calls a chat's window, in the Window menu and Mission Control. Nothing can be
/// drawn over an address there.
pub(crate) fn window_title(chat: &str, hidden: bool) -> String {
    format!("{} · Molly", if hidden { streamer::masked(chat) } else { chat.into() })
}

/// Run on every poll of a chat's window: its name follows the chat's title and streamer mode.
fn poll_window(s: &mut Molly, t: f64, tx: &mut Tx) -> bool {
    let hidden = s.settings.streamer_mode;
    let chat = tx.window_key().and_then(|key| s.detached.get(key).map(|id| (key, *id)));
    if let Some((key, chat)) = chat.and_then(|(key, id)| Some((key, s.threads.iter().find(|t| t.id == id)?)))
        && s.window_titles.get(key).is_none_or(|(title, was)| *title != chat.title || *was != hidden)
    {
        let (key, title) = (key.to_owned(), chat.title.clone());
        tx.set_title(window_title(&title, hidden));
        s.window_titles.insert(key, (title, hidden));
    }
    crate::window_buttons::poll(s, t, tx)
}

/// The narrowest chat window whose header still has the words of its button.
const OPEN_NAMED_W: f32 = 480.0;

/// A chat's own window, at the Interface size and in the look the main window has.
pub fn detached_view(s: &Molly, cx: &mut rune::Cx<Molly>) -> El {
    // As in the main window.
    cx.press_on_return();
    let zoom = crate::shell::interface_zoom(s, cx);
    theme::with_appearance(s, || detached(s, zoom, cx))
}

/// A shared transcript with a window-local draft.
pub(crate) fn detached(s: &Molly, zoom: f32, cx: &mut rune::Cx<Molly>) -> El {
    streamer::begin(s, cx);
    let Some(key) = cx.window_key().map(str::to_owned) else {
        return rune::col();
    };
    let Some(thread_id) = s.detached.get(&key).copied() else {
        return rune::col();
    };
    let dark = s.is_dark(cx.system_dark());
    let reduced = cx.is_reduced_motion();
    let k = theme::kit(dark, reduced);
    cx.focus_ring(2.0, 0.0, k.c.border_focus);
    let mc = theme::colors(dark);
    // The title starts where the lights end, and takes their place when they go. A spacer glides,
    // since the title's own box also changes with its text.
    let room = crate::shell::lights_end(cx, zoom);
    let line = crate::window_buttons::lead(s, cx, zoom, room, 16.0, false);
    let Some(t) = s.threads.iter().find(|t| t.id == thread_id) else {
        return col()
            .key("detached-chat")
            .w_full()
            .h_full()
            .fill(k.c.bg_base)
            .center()
            .gap(8.0)
            .child(text("This chat was deleted.").font(k.ty.ui).color(k.c.text_muted))
            .child(
                crate::overlays::dialogs::quiet_shell("detached-close", "Close window", &mc)
                    .hover(mc.hover)
                    .press(mc.press)
                    .on_press_tx(|_: &mut Molly, tx| tx.close_window())
                    .child(text("Close window").font(k.ty.ui).color(k.c.text_base)),
            );
    };
    // A narrow window, or a large Interface size, leaves the words' room to the title.
    let open = crate::overlays::dialogs::quiet_shell("detached-chat-focus", "Open in main window", &mc)
        .hover(mc.hover)
        .press(mc.press);
    let open = if cx.window_size().0 >= OPEN_NAMED_W {
        open.child(text("Open in main window").font(k.ty.ui).color(k.c.text_base))
    } else {
        open.w(28.0)
            .px(0.0)
            .help("Open in main window")
            .child(icon(&icons::EXTERNAL, theme::ICON_TOOL).color(k.c.text_base))
    };
    let head = row()
        .key("detached-chat-head")
        .w_full()
        .h(theme::PANE_HEADER_H + theme::GUTTER)
        .pt(theme::GUTTER)
        .pr(16.0)
        .gap(8.0)
        .center_y()
        .window_drag()
        .motion(crate::shell::sheet_spring(&k))
        .child(rune::el().key("detached-chat-inset").w(line.start - 8.0).h(theme::PANE_HEADER_H))
        .child(
            one_line(t.title.clone())
                .key("detached-chat-title")
                .drawn_rect_into(&line.drawn)
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .grow(1.0)
                .min_w(0.0),
        )
        .children(crate::context_card::ring_button(s, t, Some(&key), &k, &mc))
        .child(open.on_press_tx(move |s: &mut Molly, tx| {
            s.open_chat(thread_id);
            tx.focus_window("main");
            // The chat now lives in the main window; the small one has done its job.
            tx.close_window();
        }));
    let root = col()
        .key("detached-chat")
        .w_full()
        .h_full()
        .fill(k.c.bg_base)
        .child(head)
        .child(super::progress::clear(
            s,
            t,
            col()
                .key(format!("detached-timeline-{thread_id}"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .items_center()
                .child(timeline::build(s, t, &k, dark, cx.window_size().0))
                .scroll(ScrollSpec::stick_bottom()),
            &k,
        ))
        .child(detached_composer(s, &key, cx.window_size().0, &k, &mc))
        .children(crate::context_card::layer(s, Some(&key), cx.window_size(), zoom, &k, &mc))
        .children(crate::window_buttons::layer(s, cx));
    #[cfg(target_os = "linux")]
    let root = root.children(crate::overlays::native_popup(s, &k, cx.window_key()));
    root
}

/// The detached window's own composer: its text lives per window, and it sends into the chat
/// the window shows without touching the main window's draft.
fn detached_composer(s: &Molly, key: &str, width: f32, k: &Kit, mc: &MollyColors) -> El {
    let Some(&id) = s.detached.get(key) else {
        return row().key("detached-composer").w_full().px(16.0).pb(12.0);
    };
    let send = key.to_owned();
    compact_composer(s, "detached", key, id, width, k, mc, move |s| s.send_window_message(&send))
}

/// The writing area's height with one line in it: the line, 8pt clear above and below.
const ONE_LINE: f32 = 22.0 + 2.0 * theme::GUTTER;

/// The usage limit a chat stopped at, with the ways on: a strip tucked behind its box, which the
/// conversation leaves it to. Gone once the chat goes on. `width`: the chat's own. With less room,
/// as in a split, it says the same in fewer words, still on one line.
pub(crate) fn limit_line(s: &Molly, t: &Thread, width: f32, k: &Kit, mc: &MollyColors) -> Option<El> {
    if t.archived || s.turn_running(t.id) {
        return None;
    }
    let at = crate::limits::standing(t)?;
    let Item::Notice { text: said, action, .. } = &t.items[at] else { return None };
    let id = t.id;
    let short = crate::limits::in_short(said);
    let longer = short.chars().count().saturating_sub("Resets at 3:40 PM.".len()) as f32 * LIMIT_LETTER;
    let tight = width < LIMIT_WIDE + longer;
    let fit = |full: &'static str, short: &'static str| if tight { short } else { full };
    let key = |name: &str, label: &str, press: fn(&mut Molly, usize, usize)| {
        crate::motion::piece(quiet_labeled(format!("limit-{name}-{id}"), label, k, mc, move |s| press(s, id, at)))
            .shrink_by(0.0)
    };
    // The clock stands for the limit where only the time fits.
    let mut shown = if tight { short.to_owned() } else { said.clone() };
    // Beside a long time in a very narrow chat, the key says what happens then.
    let bare = (width < LIMIT_RESETS + longer).then(|| crate::limits::only_time(&shown)).flatten();
    let resume = if bare.is_some() { "Resume then" } else { "Resume at reset" };
    if let Some(time) = bare {
        shown = time;
    }
    // Another model chosen since isn't held by the limit: the chat can go on with it at once.
    let waits = matches!(action, Some(NoticeAction::CancelResume { .. }));
    let free = (waits || matches!(action, Some(NoticeAction::ResumeAtReset { .. })))
        && crate::limits::elsewhere(t)
        && s.can_send_again(t, NoticeAction::SendAgain);
    let asks = free && !waits;
    if asks {
        shown = match s.thread_model(t).filter(|m| !m.auto && !tight) {
            Some(m) => format!("Resume with {}?", display_parts(short_name(m.provider, &m.name)).0),
            None => "Resume with this model?".to_owned(),
        };
    }
    let go_on = match *action {
        Some(NoticeAction::ResumeAtReset { .. }) if free => None,
        Some(NoticeAction::ResumeAtReset { at }) => {
            let label = if at > crate::clock::now() { resume } else { "Resume now" };
            Some(key("resume", label, |s, id, at| s.resume_at_reset(id, at)))
        }
        Some(NoticeAction::CancelResume { .. }) => {
            Some(key("cancel", fit("Cancel resume", "Cancel"), |s, id, _| s.cancel_resume(id)))
        }
        Some(action @ NoticeAction::SendAgain) if s.can_send_again(t, action) => {
            Some(key("again", fit("Send message again", "Send again"), |s, id, at| s.send_again(id, at)))
        }
        _ => None,
    };
    // A chat in its own window has no model menu to open. In the tightest room the box's own does.
    let room = width >= if waits { LIMIT_CANCEL } else { LIMIT_MODEL } + longer || go_on.is_none();
    let now = free.then(|| {
        key("now", if asks && width < LIMIT_RESETS { "Resume" } else { "Resume now" }, |s, id, _| s.resume_now(id))
    });
    let go_on = go_on.filter(|_| room || now.is_none());
    let switch = (!free && room && t.remote.is_none() && !s.detached.values().any(|chat| *chat == id)).then(|| {
        key("model", fit("Choose another model", "Change model"), |s, id, _| {
            s.focus_pane(id);
            s.toggle_model_menu(false);
        })
    });
    let words = row()
        .grow(1.0)
        .min_w(if tight { LIMIT_TIME } else { LIMIT_WORDS })
        .gap(if tight { 4.0 } else { theme::GUTTER })
        .center_y()
        .help(streamer::plain(if asks { &shown } else { said }))
        .children(
            (!asks).then(|| icon(&icons::CLOCK, theme::ICON_ROW).color(mc.text_muted).shrink_by(0.0).a11y_hidden()),
        )
        .child(streamer::prose(
            text(shown.clone()).font(k.ty.ui).color(mc.text).wrap().min_w(0.0).shrink(),
            &format!("{id}/{at}"),
            &shown,
        ));
    Some(
        row()
            .key(format!("limit-{id}"))
            .role("status")
            .w_full()
            .min_h(28.0)
            .pl(theme::GUTTER)
            .gap(4.0)
            .center_y()
            .flex_wrap()
            .child(words)
            .child(
                row().min_w(0.0).shrink().gap(theme::GUTTER).flex_wrap().children(go_on).children(now).children(switch),
            ),
    )
}

/// Room for the limit's words beside its keys. With less, the keys go under them.
const LIMIT_WORDS: f32 = 220.0;
const LIMIT_TIME: f32 = 140.0;
/// The narrowest chat with room for all the words and keys on one line, when the time is as short
/// as "Resets at 3:40 PM.", and the room each letter more takes, as in "tomorrow at 10:00 AM".
const LIMIT_WIDE: f32 = 656.0;
const LIMIT_LETTER: f32 = 8.0;
/// The narrowest with room for the model's key beside the way on.
const LIMIT_MODEL: f32 = 480.0;
/// The same for the shorter Cancel beside Resume now.
const LIMIT_CANCEL: f32 = 428.0;
/// The narrowest with room for "Resets" before the time.
const LIMIT_RESETS: f32 = 368.0;

/// A one-line composer for a chat the main window isn't focused on (a detached window, a docked
/// pane): its text lives under `text_key`, and `send` sends it. Keys start with `prefix`.
pub(crate) fn compact_composer(
    s: &Molly,
    prefix: &str,
    text_key: &str,
    id: usize,
    width: f32,
    k: &Kit,
    mc: &MollyColors,
    send: impl Fn(&mut Molly) + Clone + 'static,
) -> El {
    // A pane that has not been typed in has no field of its own yet.
    let blank = rune::TextEdit::new("");
    let edit = s.window_text.get(text_key).unwrap_or(&blank);
    let Some(thread) = s.threads.iter().find(|t| t.id == id) else { return col() };
    if thread.archived {
        return row().w_full().px(16.0).pb(12.0).child(quiet_labeled(
            format!("{prefix}-restore"),
            "Restore chat",
            k,
            mc,
            move |s| s.open_chat(id),
        ));
    }
    let busy = s.turn_running(id);
    let blocked = send_button::blocker(s, Some(id));
    let missing = s.missing_agent(Some(id)).filter(|_| blocked.is_none());
    // A docked pane edits its chat's draft, whose files go with the text.
    let draft = s.drafts.get(&Some(id)).filter(|_| text_key == crate::panes::text_key(id));
    let attached = draft.map_or(0, |d| d.attachments.len() + d.context.len());
    // A limit, a question and the work under way sit on the box, so the box shows with them. While
    // something is asked, the work waits its turn.
    let asked = ask::line(s, thread, width, &edit.text, k, mc);
    let (work, drawer) = if asked.is_some() {
        (None, None)
    } else {
        (super::progress::line(s, thread, width, k, mc), super::progress::drawer(s, thread, width, k, mc))
    };
    let lines: Vec<El> = limit_line(s, thread, width, k, mc).into_iter().chain(asked).chain(work).collect();
    let passive = prefix != "detached"
        && lines.is_empty()
        && edit.text.is_empty()
        && attached == 0
        && !busy
        && blocked.is_none()
        && missing.is_none();
    let (edit_key, submit) = (text_key.to_owned(), send);
    let chord_key = text_key.to_owned();
    let field = crate::draft_markdown::apply(rune_kit::TextArea::new(edit), edit, s.settings.rich_text_composer, mc)
        .plain()
        .return_inserts_newline(s.settings.send_shortcut == crate::state::SendShortcut::CmdEnterSends)
        .label(streamer::plain(&format!("Message in {}", thread.title)))
        .auto_grow(1, 6)
        .width(None)
        .placeholder(
            blocked
                .or_else(|| ask::placeholder(s, id))
                .map(str::to_owned)
                .or_else(|| missing.and_then(|missing| missing.ask(false)))
                .unwrap_or_else(|| "Send a follow-up".into()),
        )
        .on_edit(move |s: &mut Molly| s.window_text.entry(edit_key.clone()).or_insert_with(|| rune::TextEdit::new("")))
        .on_submit(move |s: &mut Molly, _| {
            if !s.remote_blocked(id) {
                submit(s);
            }
        })
        .on_key_preview(move |s: &mut Molly, ev, _| {
            if send_button::asks_for_opposite(s, ev)
                && s.turn_running(id)
                && !s.window_text.get(&chord_key).is_some_and(rune::TextEdit::is_composing)
            {
                if !s.remote_blocked(id) {
                    s.send_draft_with(&chord_key, id, s.settings.followup_behavior.opposite());
                }
                return true;
            }
            false
        })
        .build(k)
        .key(format!("{prefix}-composer-input"))
        .on_focus_within_change({
            let key = format!("{prefix}-composer-input");
            // As the open chat's.
            move |_: &mut Molly, focused, tx| {
                if focused && tx.focus_visible() {
                    tx.scroll_into_view(key.clone());
                }
            }
        });
    let empty = edit.text.trim().is_empty() && attached == 0 && !ask::ticks(s, id);
    // Which box the keyboard is in, as `send_button` names it: two windows share a field's key.
    let place = if prefix == "detached" { text_key.to_owned() } else { format!("{prefix}-composer-input") };
    let held = send_button::held(s, &place, Some(id)).filter(|_| !empty && blocked.is_none());
    let (says, press_key) = (held.is_some(), text_key.to_owned());
    let (send_key, box_key) = (format!("{prefix}-composer-send"), format!("{prefix}-composer-input"));
    let send = if let Some(missing) = missing {
        send_button::find(format!("{prefix}-composer-find-agent"), missing, k, mc, move |s| {
            s.find_agent(Some(id), false);
        })
    } else {
        send_button::build(
            send_key.clone(),
            send_button::action(s, Some(id), &edit.text),
            held,
            false,
            blocked,
            !empty,
            None,
            k,
            mc,
            move |s, tx| {
                send_button::back_to(&send_key, &box_key, tx);
                s.send_draft_with(&press_key, id, send_button::clicked(s, &place, Some(id)));
            },
        )
    };
    // The same box as the open chat's, on one line: the words, then its keys.
    let controls =
        row()
            .key(format!("{prefix}-composer-keys"))
            .h(ONE_LINE)
            .pl(theme::GUTTER)
            .pr(theme::GUTTER - theme::TRAY_INSET + 1.0)
            .gap(4.0)
            .center_y()
            .shrink_by(0.0)
            .children(composer::acts_unasked(s, Some(thread)).map(|may| {
                text(may).key(format!("{prefix}-permission")).font(k.ty.small).color(k.c.text_muted).pr(4.0)
            }))
            .children(busy.then(|| {
                send_button::covered(
                    tiny_key(format!("{prefix}-stop"), &icons::STOP, "Stop the agent", k, mc, move |s| s.stop_chat(id))
                        .size(28.0, 28.0)
                        .radius(send_button::SIDE / 2.0)
                        .fill(mc.composer_pill),
                    says,
                    k,
                )
            }))
            .children((!busy || !empty).then_some(if passive { send.group_opacity(0.0, 1.0) } else { send }));
    // Its words start as far in as the open chat's, so nothing shifts as either is opened.
    let writing = col()
        .key(format!("{prefix}-composer-writing"))
        .grow(1.0)
        .min_w(0.0)
        .pl(theme::GUTTER)
        .children(
            draft
                .and_then(|d| super::attachments::pane_row(s, id, &d.attachments, &d.context, k, mc))
                .map(|tiles| row().w_full().px(theme::GUTTER).pt(theme::GUTTER).child(tiles)),
        )
        .child(field.w_full().min_w(0.0));
    let surface = row()
        .key(format!("{prefix}-composer"))
        .w_full()
        .max_w(COMPOSER_W)
        .padding(theme::TRAY_INSET)
        .border(1.0, if passive { mc.transparent } else { mc.box_edge })
        .focus_visible_within_ring(1.0, -1.0, k.c.border_focus)
        .focus_within_ring_except(format!("{prefix}-composer-keys"))
        .items_end()
        .radius(theme::RADIUS_TRAY)
        .hover_group()
        .fill(if passive { mc.transparent } else { mc.composer_tray })
        .hover(if passive { mc.hover } else { mc.transparent })
        .child(writing)
        .child(controls);
    let shelf = (!passive).then(|| composer::shelf(prefix, drawer, lines, k, mc));
    let stack = col().w_full().max_w(COMPOSER_W).gap(theme::GUTTER).children(shelf).child(surface);
    let dock = col()
        .key(format!("{prefix}-dock"))
        .w_full()
        .items_center()
        .px(timeline::SIDE_INSET)
        .pt(4.0)
        .pb(timeline::SIDE_INSET)
        .child(stack);
    if passive { dock.group_opacity(0.0, 1.0) } else { dock }
}

/// The chat box, with what belongs to it above: the run, the links, `said` and what `/` and `@`
/// offer. Suggestions get their own space, so the page over the box can scroll clear of the list
/// while the editor stays at the bottom of the window. A board's cards pass behind it all, so
/// there the lines over the box stand on a strip of their own (`composer::shelf`).
pub(crate) fn dock(s: &Molly, k: &Kit, dark: bool, width: f32, said: Option<El>) -> El {
    dock_with(s, k, dark, width, said, composer::picker(s, k, &theme::colors(dark)))
}

/// Whether the line behind the chat box says the notice.
pub(crate) fn on_box(s: &Molly) -> bool {
    s.toast.is_some() && !s.onboarding.is_open()
}

/// The least of a chat that shows over its box: two lines.
const LEAST: f32 = 48.0;

/// Whether the box keyed `dock`, with all that's on it, leaves the chat above too little of `room`,
/// as a low pane of a split does. Its own end, with the send key, would be out of reach.
pub(super) fn crowded(room: &str, dock: &str) -> bool {
    let height = |key: &str| rune::memo::layout_size(key).map(|[_, h]| h);
    height(room).zip(height(dock)).is_some_and(|(room, dock)| room - dock < LEAST)
}

/// The box at the end of what scrolls, so all of both can be reached. It still rests at the bottom
/// under a chat that doesn't fill the page, and an open list of the work has its room between them.
pub(super) fn over_box(s: &Molly, t: &Thread, k: &Kit, scroll: El, dock: El) -> El {
    scroll.child(super::progress::clear(s, t, rune::el().grow(1.0), k)).child(dock)
}

fn dock_with(s: &Molly, k: &Kit, dark: bool, width: f32, said: Option<El>, picker: Option<composer::Picker>) -> El {
    let mc = theme::colors(dark);
    let thread = s.current_thread();
    let editor = composer::build(s, k, dark, width - 2.0 * timeline::SIDE_INSET, picker.as_ref());
    let on_board = s.board_showing();
    // The strip stands in from the box, so the run's own way in would be one too many there.
    let run = thread
        .and_then(|t| super::run_panel::build(s, t, k, &mc))
        .map(|run| if on_board { row().w_full().child(run.grow(1.0).min_w(0.0).mx(-theme::GUTTER)) } else { run });
    let lines =
        run.into_iter().chain(linked_row(s, k, &mc)).chain(thread.and_then(|_| link_field(s, k, &mc))).chain(said);
    let picker = picker.map(|p| p.card);
    // On a board, a permission is asked beside what it's about, or in the board's own line.
    let asked = thread
        .filter(|t| !on_board || t.items.iter().any(|i| i.asked_on_box() && i.questions().is_some()))
        .and_then(|t| ask::line(s, t, width, &s.composer.text, k, &mc));
    let working = thread.filter(|_| asked.is_none());
    let drawer = working.and_then(|t| super::progress::drawer(s, t, width, k, &mc));
    // A notice comes and goes on top, so what's under it holds still.
    let stuck = crate::overlays::toast::line(s, asked.is_some(), k, &mc)
        .into_iter()
        .chain(super::storage_line::build(s, k, &mc))
        .chain(thread.and_then(|t| limit_line(s, t, width, k, &mc)))
        .chain(working.and_then(|_| crate::copy_back::line(s, k, &mc)))
        .chain(if asked.is_none() { crate::overlays::toast::waiting(s, |_| false, k, &mc) } else { None })
        .chain(asked)
        .chain(working.and_then(|t| super::progress::line(s, t, width, k, &mc)));
    let above: Vec<El> = if on_board {
        picker.into_iter().chain([composer::shelf("composer", drawer, lines.chain(stuck).collect(), k, &mc)]).collect()
    } else {
        lines.chain(picker).chain([composer::shelf("composer", drawer, stuck.collect(), k, &mc)]).collect()
    };
    let stack = col()
        .w_full()
        .max_w(if thread.is_some() { COMPOSER_W } else { theme::DRAFT_W })
        .gap(theme::GUTTER)
        .children(above)
        .child(editor);
    let dock = crate::motion::beside(col(), k);
    // A box on its way here from New chat is seen all along, so it doesn't fade in, and what the
    // agent sends meanwhile doesn't cut its way short.
    let (dock, stack) = if thread.is_some_and(|t| s.just_begun(t.id)) {
        (crate::motion::leaves(dock), crate::motion::leaves(stack))
    } else if composer::grows(s) {
        (dock.motion(crate::motion::settle(k)), stack)
    } else {
        (dock.instant_changes(), stack)
    };
    dock.key("chat-dock").w_full().items_center().px(timeline::SIDE_INSET).pt(4.0).pb(timeline::SIDE_INSET).child(stack)
}

pub fn build(s: &Molly, k: &Kit, dark: bool, width: f32, show_toast: bool) -> El {
    let c = &k.c;
    let mc = theme::colors(dark);

    match s.current_thread() {
        None => launch::build(s, k, dark, width),
        Some(t) => {
            let list = timeline::build(s, t, k, dark, width);

            // Keyed per chat, so switching chats doesn't carry one's scroll offset to another.
            let id = t.id;
            let scroll = crate::motion::beside(crate::motion::page(col()), k)
                .key(timeline_key(id))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .items_center()
                .child(list)
                // Revealing a final decision must reach the padded end to resume bottom-follow, and
                // what Tab reaches must stop clear of the key over the foot.
                .scroll_margin(
                    (timeline::TAIL_INSET + timeline::CARD_PAD).max(s.find_room(id)).max(JUMP + 2.0 * theme::GUTTER),
                )
                .on_selection_change(move |s: &mut Molly, change, tx| s.pick_words(id, change, tx))
                .scroll(if s.message_match().is_some() { ScrollSpec::default() } else { ScrollSpec::stick_bottom() })
                .on_scroll_offset(s.resume.follow())
                .on_mount(move |s: &mut Molly, tx| super::resume::arrive(s, id, tx))
                .on_at_bottom_if(move |s: &mut Molly, at_bottom| {
                    let was = s.timeline_scrolled_up;
                    if !at_bottom {
                        if was != Some(id) {
                            let there = s.threads.iter().find(|t| t.id == id).map_or(0, |t| t.items.len());
                            s.timeline_read.set((id, there));
                        }
                        s.timeline_scrolled_up = Some(id);
                    } else if was == Some(id) {
                        s.timeline_scrolled_up = None;
                    }
                    was != s.timeline_scrolled_up
                });

            let picker = composer::picker(s, k, &mc);
            // Suggestions take their room at once: gliding up, a decision would be behind them.
            let scroll = if picker.is_some() { scroll.instant_changes() } else { scroll };
            let dock = dock_with(s, k, dark, width, None, picker);

            // In a short window the editor and transcript would compete for the last line.
            let (scroll, dock) = if s.viewport.get().1 < composer::TINY || crowded("main", "chat-dock") {
                (over_box(s, t, k, scroll, dock), None)
            } else {
                (scroll, Some(dock))
            };
            let jump = (s.timeline_scrolled_up == Some(id)).then(|| jump_to_latest(s, t, k, &mc));
            // A window that's all message box has no room for them.
            let lines =
                dock.as_ref().and_then(|_| super::place::lines(s, t, s.viewport.get().1 - LINES_CLEAR, width, k, &mc));
            // Beside the words where there is room, so none are behind it. A question and a new answer have words of their own.
            let beside = (width - COMPOSER_W) / 2.0 - theme::GUTTER - JUMP;
            let (aside, jump) =
                if beside >= theme::GUTTER && question_below(t).is_none() && !super::place::new_answer(s, t) {
                    (jump, None)
                } else {
                    (None, jump)
                };
            let aside = aside.map(|key| key.pin(None, None, Some(beside), Some(theme::GUTTER)));
            let floating = crate::overlays::toast::dock(s, k, dark, theme::GUTTER, jump, show_toast && !on_box(s));
            // The page keeps to the box as it types, and glides clear of the list that opens on it.
            let above = crate::motion::leaves(rune::el())
                .key("timeline-stack")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(scroll.motion(super::progress::follow(s, k)))
                .children(lines)
                .children(aside)
                .children(super::find::bar(s, t, k, &mc))
                .children(floating);
            let above = if dock.is_some() { super::progress::clear(s, t, above, k) } else { above };

            col()
                .key("main")
                .w_full()
                .h_full()
                // The card under it has the same colour, and New chat's picture is still fading there.
                .fill(if s.just_begun(id) { mc.transparent } else { crate::backdrop::page_fill(s, c.bg_base) })
                .children(s.message_match().map(|_| {
                    let current = s.search.selected.unwrap_or_default() + 1;
                    let button = |key, glyph: &'static rune::Icon, name: String, back| {
                        icon_key(String::from(key), glyph, name, k, &mc)
                            .on_press_tx(move |s: &mut Molly, tx| s.step_match(back, tx))
                    };
                    row()
                        .key("match-bar")
                        .w_full()
                        .h(32.0)
                        .px(12.0)
                        .gap(4.0)
                        .center_y()
                        .child(icon(&icons::SEARCH, 14.0).color(c.text_muted))
                        .child(one_line(s.search.query.clone()).font(k.ty.ui).color(c.text_base).grow(1.0).min_w(0.0))
                        .child(text(format!("{current} of {}", s.search.hits.len())).font(k.ty.ui).color(c.text_muted))
                        .child(button(
                            "match-prev",
                            &icons::CHEVRON_UP,
                            format!("Previous message{}", s.settings.keys.aside("⇧⌘G")),
                            true,
                        ))
                        .child(button(
                            "match-next",
                            &icons::CHEVRON_DOWN,
                            format!("Next message{}", s.settings.keys.aside("⌘G")),
                            false,
                        ))
                        .child(tiny_key("match-close".into(), &icons::CLOSE, "Close search", k, &mc, |s| {
                            s.search = Default::default()
                        }))
                }))
                .child(above)
                .children(dock)
        }
    }
}
