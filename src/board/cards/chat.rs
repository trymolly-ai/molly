//! A chat on a board: what it's doing and, on a card with the room, what was said last and a
//! line to answer from. A question that fits on the card is answered there too.

use rune::{El, Key, TextEdit, Tx, col, el, icon, row};
use rune_kit::Kit;

use super::{PAD, note, title};
use crate::activity::{Attention, running_for};
use crate::board::input::CANVAS;
use crate::board::model::{Author, Card, CardId, Kind};
use crate::board::{BoardKey, view};
use crate::pages::choices;
use crate::state::{Contrast, Molly, SendShortcut};
use crate::streamer::{self, one_line, text};
use crate::theme::{self, MollyColors};
use crate::thread::{Item, Thread, ThreadStatus};
use crate::{clock, icons, panes};

/// A chat's title, the line under it, and the room around them: all there is on a small card.
pub(crate) const LINES: f32 = 64.0;
/// From this height on there's room for what was said and for an answer.
const OPEN: f32 = 136.0;
/// What the line to answer from takes, and how the words over it go out.
const ANSWER: f32 = 50.0;
const FADE: f32 = 2.0 * theme::GUTTER;
/// How large a chat comes onto the board.
pub(crate) const SIZE: [f32; 2] = [320.0, 248.0];
/// The number of a chat that starts with its first message. No chat has it.
pub(crate) const NEW: usize = 0;
/// As much of a message as the tallest card shows.
const SAID: usize = 6_000;

/// What a chat is doing, in the sidebar's words, and whether it waits for an answer.
pub(super) fn state(s: &Molly, t: &Thread) -> (String, bool) {
    let now = clock::now();
    let hours = s.settings.use_24h_time;
    match t.attention() {
        Some(Attention::Input) => (crate::sidebar::chat_facts::need(t, hours), true),
        Some(Attention::Running) => {
            let since = t.turn_since.filter(|_| t.status == ThreadStatus::Working);
            let doing = t.activity_detail(hours);
            (since.map_or(doing.clone(), |since| format!("{doing} · {}", running_for(since, now))), false)
        }
        _ if t.updated_at == 0 => ("Not started".into(), false),
        _ => {
            let when = crate::pull_requests::ago(t.updated_at as i64, now);
            let said = match when.as_str() {
                "now" => "Just now".into(),
                _ if when.starts_with(|c: char| c.is_ascii_digit()) => format!("{when} ago"),
                _ => when,
            };
            (said, false)
        }
    }
}

/// Says a chat waits for an answer.
pub(super) fn dot(size: f32, mc: &MollyColors) -> El {
    el().size(size, size).shrink_by(0.0).radius(theme::RADIUS_FULL).fill(mc.attention).label(Attention::Input.label())
}

/// The last thing said in a chat, and whether the person said it.
pub(crate) fn last_said(t: &Thread) -> Option<(&str, bool)> {
    let now = Some(t.streaming.as_str()).filter(|said| !said.trim().is_empty()).map(|said| (said, false));
    now.or_else(|| {
        t.items.iter().rev().find_map(|item| match item {
            Item::Assistant { text } if !text.trim().is_empty() => Some((text.as_str(), false)),
            Item::User { text, .. } if !text.trim().is_empty() => Some((text.as_str(), true)),
            _ => None,
        })
    })
}

/// Where the answer written on a card is kept. A chat has one, wherever it's written.
pub(crate) fn draft_key(key: BoardKey, card: CardId, chat: usize) -> String {
    if chat == NEW { format!("board-start-{}-{card}", key.unwrap_or(0)) } else { panes::text_key(chat) }
}

pub(crate) fn field_key(card: CardId) -> String {
    format!("board-answer-to-{card}")
}

/// Sends what's written on a chat's card, and starts the chat when it hasn't been.
pub(crate) fn send(s: &mut Molly, key: BoardKey, card: CardId) {
    let Some(Kind::Chat { chat }) = s.board(key).and_then(|b| b.get(card)).map(|c| c.kind.clone()) else { return };
    let draft = draft_key(key, card, chat);
    if chat != NEW {
        return s.send_draft_from(&draft, chat);
    }
    let said = s.window_text.get(&draft).map(|edit| edit.text.trim().to_owned()).unwrap_or_default();
    if said.is_empty() || s.find_agent(None, false) {
        return;
    }
    s.window_text.remove(&draft);
    let id = s.create_beside(key, &said);
    s.edit_board(key, Author::You, "Start chat", |b| {
        if let Some(Kind::Chat { chat }) = b.get_mut(card).map(|c| &mut c.kind) {
            *chat = id;
        }
    });
    s.send_to_chat(id, said, Vec::new(), Vec::new());
}

pub(super) fn card(
    s: &Molly,
    key: BoardKey,
    c: &Card,
    chat: usize,
    h: f32,
    selected: bool,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    let t = s.threads.iter().find(|t| t.id == chat);
    let open = h >= OPEN && (t.is_some() || chat == NEW);
    let head = head(s, c, t, chat, open, k, mc);
    if !open {
        return head;
    }
    let w = c.w - 2.0 * PAD;
    let asked = t.filter(|t| t.attention() == Some(Attention::Input) || t.has_pending_approval());
    // Until someone turns to the chat, what it said has the whole card. The line to answer from comes
    // over the last of it, for the pointer and for the keyboard.
    let turned = chat == NEW
        || selected
        || s.boards.get(&key).is_some_and(|ui| ui.answering == Some(c.id))
        || s.window_text.get(&draft_key(key, c.id, chat)).is_some_and(|edit| !edit.text.is_empty());
    let (foot, tall) = match asked {
        Some(t) => question(s, t, c, h, k, mc),
        None if t.is_some_and(|t| t.archived) => (el(), 0.0),
        None => {
            let line = col()
                .key(format!("board-line-{}", c.id))
                .w(c.w)
                .shrink_by(0.0)
                .child(answer(s, key, c, chat, t, k, mc));
            if turned {
                (line, ANSWER)
            } else {
                let fade = el()
                    .absolute(0.0, -FADE)
                    .size(c.w, FADE)
                    .gradient(mc.composer_surface.alpha(0.0), mc.composer_surface)
                    .a11y_hidden();
                (
                    line.pin(Some(0.0), None, None, Some(0.0))
                        .fill(mc.composer_surface)
                        .child(fade)
                        .group_opacity(0.0, 1.0),
                    0.0,
                )
            }
        }
    };
    // Less than two lines of it would be a scrap.
    let said = t.and_then(last_said).filter(|_| h - LINES - tall >= 40.0).map(|(said, yours)| {
        let end = said.char_indices().nth(SAID).map_or(said.len(), |(at, _)| at);
        let ink = if yours { MollyColors { text: mc.text_muted, ..*mc } } else { *mc };
        note::shown(key, c.id, &said[..end], w, k, &ink)
    });
    col()
        .size(c.w, h)
        .hover_group()
        .child(head)
        .child(col().w(c.w).px(PAD).grow(1.0).h(0.0).min_h(0.0).clip_soft(theme::GUTTER).children(said))
        .child(foot)
}

fn head(s: &Molly, c: &Card, t: Option<&Thread>, chat: usize, open: bool, k: &Kit, mc: &MollyColors) -> El {
    let line = |words: El| words.grow(1.0).min_w(0.0);
    let lines = col().w(c.w).h(LINES).shrink_by(0.0).px(PAD).py(PAD).gap(4.0);
    let mark = |mark: El| row().size(theme::ICON_TOOL, 20.0).shrink_by(0.0).center().child(mark);
    let plain = |ink| icon(&icons::COMMENT, theme::ICON_TOOL).color(ink).a11y_hidden();
    let name = title(s, c);
    let Some(t) = t else {
        let ink = if chat == NEW { mc.text } else { mc.text_muted };
        let font = if chat == NEW { k.ty.ui_medium } else { k.ty.ui };
        let lines = if open { lines } else { lines.justify_center() };
        return lines.child(
            row()
                .h(20.0)
                .gap(theme::GUTTER)
                .center_y()
                .child(mark(plain(ink)))
                .child(line(one_line(name).font(font).color(ink))),
        );
    };
    let agent = if t.provider.is_empty() {
        plain(mc.text)
    } else {
        let number = if t.host.is_none() { s.account_number(&t.provider, s.thread_account(t)) } else { None };
        crate::shell::account_mark(&t.provider, number, theme::ICON_TOOL, mc.text, k, mc)
    };
    let (doing, asks) = state(s, t);
    lines
        .child(
            row()
                .h(20.0)
                .gap(theme::GUTTER)
                .center_y()
                .child(mark(agent))
                .child(line(one_line(name).font(k.ty.ui_medium).color(mc.text))),
        )
        .child(
            row()
                .h(16.0)
                .pl(theme::ICON_TOOL + theme::GUTTER)
                .gap(6.0)
                .center_y()
                .children(asks.then(|| dot(6.0, mc)))
                .child(line(one_line(doing).font(k.ty.small).color(if asks { mc.text } else { mc.text_muted }))),
        )
}

/// What a chat waits for: the answers themselves when all it asks fits on the card, else the way
/// to where it's asked. The question isn't asked again when it stands whole under the chat's name.
fn question(s: &Molly, t: &Thread, c: &Card, h: f32, k: &Kit, mc: &MollyColors) -> (El, f32) {
    let id = t.id;
    let w = c.w - 2.0 * PAD;
    let keys = row().gap(4.0).justify_end();
    let foot = col().w(c.w).px(PAD).pt(theme::GUTTER).pb(PAD).gap(theme::GUTTER).shrink_by(0.0);
    let mut tall = 28.0 + theme::GUTTER + PAD;
    let above = state(s, t).0;
    let asked = |headline: &str| {
        above == headline && rune::text::advance(&above, k.ty.small) <= w - theme::ICON_TOOL - theme::GUTTER - 12.0
    };
    let ask = view::quick_answer(t, f32::INFINITY, k).filter(|ask| {
        let lines = |words: &str, font, w: f32| (rune::text::advance(words, font) / w * 1.15).ceil().max(1.0);
        let shown = ask
            .shown
            .as_deref()
            .map_or(0.0, |shown| 18.0 * lines(shown, k.ty.mono, w - 2.0 * theme::GUTTER) + 3.0 * theme::GUTTER);
        let wide: f32 = ask
            .choices
            .iter()
            .filter(|c| !c.more)
            .map(|c| rune::text::advance(&c.label, k.ty.ui_medium) + 24.0 + theme::GUTTER)
            .sum();
        let words = if asked(&ask.headline) { 0.0 } else { 20.0 * lines(&ask.headline, k.ty.ui, w) + theme::GUTTER };
        let whole = tall + words + shown;
        let fits = wide <= w && LINES + whole <= h;
        if fits {
            tall = whole;
        }
        fits
    });
    let Some(ask) = ask else {
        let open = crate::pages::timeline::button(
            format!("board-open-{}", c.id),
            "Open chat".into(),
            true,
            k,
            mc,
            move |s: &mut Molly| s.open_chat(id),
        );
        return (foot.child(keys.child(open.shrink_by(0.0))), tall);
    };
    let answers = choices::line(
        s,
        &format!("board-answer-{}", c.id),
        id,
        &ask.request,
        &ask.choices,
        None,
        f32::INFINITY,
        Molly::answer_approval,
        k,
        mc,
    );
    let foot = foot
        .children((!asked(&ask.headline)).then(|| text(ask.headline).font(k.ty.ui).color(mc.text).wrap().w(w)))
        .children(ask.shown.map(|shown| {
            row()
                .w(w)
                .px(theme::GUTTER)
                .py(theme::GUTTER)
                .radius(theme::RADIUS_ROW)
                .fill(mc.code_well)
                .child(text(shown).font(k.ty.mono).color(mc.text).wrap_anywhere().grow(1.0).min_w(0.0))
        }))
        .child(answers);
    (foot, tall)
}

/// The line a chat is answered from.
fn answer(s: &Molly, key: BoardKey, c: &Card, chat: usize, t: Option<&Thread>, k: &Kit, mc: &MollyColors) -> El {
    let id = c.id;
    let draft = draft_key(key, id, chat);
    let running = t.is_some_and(|t| s.turn_running(t.id));
    let blocked = t.and_then(|t| crate::pages::send_button::blocker(s, Some(t.id)));
    let missing = s.missing_agent(t.map(|t| t.id));
    let name = t.map_or("Start a chat".into(), |t| format!("Answer {}", t.title));
    let written = blocked.is_none() && s.window_text.get(&draft).is_some_and(|edit| !edit.text.trim().is_empty());
    let act = if written {
        let does = missing.map_or(if running { "Send next" } else { "Send" }, |missing| missing.act());
        Some(
            round(&format!("board-send-{id}"), does, &icons::SEND_ARROW, true, mc)
                .on_press(move |s: &mut Molly| send(s, key, id)),
        )
    } else if running {
        Some(
            round(&format!("board-stop-{id}"), "Stop the agent", &icons::STOP, false, mc)
                .on_press(move |s: &mut Molly| s.stop_chat(chat)),
        )
    } else {
        None
    };
    let send = move |s: &mut Molly, _: &mut Tx| send(s, key, id);
    let nobody = || missing.and_then(|missing| missing.ask(false));
    let ready = blocked.is_none() && missing.is_none();
    let placeholder = blocked
        .map(str::to_owned)
        .or_else(nobody)
        .unwrap_or_else(|| if chat == NEW { "What should it do?" } else { "Reply" }.into());
    // Written to from here, it says what it may do without asking, as its own box does.
    let may = crate::pages::composer::acts_unasked(s, t)
        .filter(|_| ready)
        .map(|may| text(may).key(format!("board-may-{id}")).font(k.ty.small).color(mc.text_muted).shrink_by(0.0));
    line(
        s,
        draft,
        field_key(id),
        Line { w: c.w - 2.0 * theme::GUTTER, label: &streamer::plain(&name), placeholder: &placeholder, send: &send },
        may.into_iter().chain(act),
        k,
        mc,
    )
    .mx(theme::GUTTER)
    .mb(theme::GUTTER)
    .mt(theme::GUTTER)
}

/// A line to write to an agent on.
pub(crate) struct Line<'a, F: Fn(&mut Molly, &mut Tx) + Clone + 'static> {
    pub w: f32,
    pub label: &'a str,
    pub placeholder: &'a str,
    pub send: &'a F,
}

/// The line itself, over `window_text[draft]`, with what can be pressed at its end.
pub(crate) fn line<F: Fn(&mut Molly, &mut Tx) + Clone + 'static>(
    s: &Molly,
    draft: String,
    field: String,
    how: Line<F>,
    acts: impl IntoIterator<Item = El>,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    let blank = TextEdit::new("");
    let edit = s.window_text.get(&draft).unwrap_or(&blank);
    let send = how.send.clone();
    let field = rune_kit::TextArea::new(edit)
        .plain()
        .return_inserts_newline(s.settings.send_shortcut == SendShortcut::CmdEnterSends)
        .label(how.label)
        .auto_grow(1, 4)
        .width(None)
        .placeholder(how.placeholder)
        .on_edit(move |s: &mut Molly| s.window_text.entry(draft.clone()).or_insert_with(|| TextEdit::new("")))
        .on_submit(move |s: &mut Molly, tx| send(s, tx))
        .on_key_preview(move |_: &mut Molly, ev, tx| {
            if ev.key != Key::Escape {
                return false;
            }
            tx.focus(CANVAS, true);
            true
        })
        .build(k)
        .key(field);
    let mut acts = acts.into_iter().peekable();
    let end = acts.peek().is_some().then(|| row().h(34.0).pr(5.0).gap(4.0).shrink_by(0.0).center_y());
    row()
        .w(how.w)
        .shrink_by(0.0)
        .items_end()
        .radius(theme::RADIUS_ROW)
        .fill(mc.card_panel)
        .border(1.0, if s.contrast() == Contrast::Standard { mc.transparent } else { mc.composer_edge })
        .focus_within_ring(1.0, -1.0, k.c.border_focus)
        .child(field.grow(1.0).w(0.0).min_w(0.0))
        .children(end.map(|end| end.children(acts)))
}

/// A round key at the end of a line. `strong`: it's the one that sends.
pub(crate) fn round(key: &str, label: &str, glyph: &'static rune::Icon, strong: bool, mc: &MollyColors) -> El {
    let key = row()
        .key(key.to_owned())
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .size(24.0, 24.0)
        .shrink_by(0.0)
        .center()
        .radius(theme::RADIUS_FULL)
        .child(icon(glyph, theme::ICON_DETAIL).color(if strong { mc.primary_key_fg } else { mc.text }));
    if strong {
        key.fill(mc.primary_key).hover(mc.primary_key_hover).press(mc.primary_key_press)
    } else {
        key.fill(mc.selected).hover(mc.hover).press(mc.press)
    }
}
