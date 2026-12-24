//! Words picked in a chat's transcript: a key beside them puts them in the chat box, so the next
//! message can be about just that part.

use rune::{Align, Cx, El, SelectionChange, Side, Tx, el, icon, row};
use rune_kit::Kit;

use crate::browser_pick::snippet;
use crate::icons;
use crate::pages::chat::timeline_key;
use crate::state::{Molly, Route};
use crate::streamer::text;
use crate::theme::{self, MollyColors};
use crate::thread::{ContextKind, ContextRef};

/// Where the words are from, as their tile and the agent have it.
pub(crate) const HERE: &str = "this chat";
/// The most of a long pick the agent is given. It has the whole chat already.
const MOST: usize = 4000;
/// Where the key hangs from: the end of the pick the pointer was let go at.
const PLACE: &str = "ask-words-place";

/// Words are picked in this chat, and the press that picked them is over.
pub struct Picked {
    chat: usize,
    /// They were picked upwards, so the pointer is at their start.
    upwards: bool,
}

fn context(words: &str) -> ContextRef {
    let words = words.trim();
    let body = match words.char_indices().nth(MOST) {
        Some((cut, _)) => format!("{}…", &words[..cut]),
        None => words.to_owned(),
    };
    ContextRef::new(ContextKind::Selection, format!("\"{}\"", snippet(words, 48)), HERE, body)
}

impl Molly {
    pub(crate) fn pick_words(&mut self, chat: usize, change: &SelectionChange, tx: &mut Tx) {
        let picked = Some(change)
            .filter(|change| !change.dragging())
            .and_then(SelectionChange::selection)
            .filter(|words| !words.text().trim().is_empty())
            .map(|words| Picked { chat, upwards: words.backward() });
        // A drag says so at every step, and nothing shows until it's over.
        if picked.is_none() && self.picked.is_none() {
            return tx.live_only();
        }
        self.picked = picked;
    }

    fn words_picked(&self) -> Option<&Picked> {
        self.picked
            .as_ref()
            .filter(|p| Some(p.chat) == self.active_thread && self.route == Route::Chat && !self.board_showing())
    }

    /// Puts the picked words in the chat box, and the caret after them.
    pub(crate) fn ask_about_words(&mut self, tx: &mut Tx) -> bool {
        if self.words_picked().is_none() {
            return false;
        }
        let Some(context) = tx.text_selection().map(|words| context(words.text())) else { return false };
        self.picked = None;
        self.add_to_composer(context, "", tx);
        tx.clear_text_selection();
        true
    }
}

/// The key, over the first picked line or under the last one.
pub fn layer(s: &Molly, cx: &Cx<Molly>, k: &Kit, mc: &MollyColors) -> Vec<El> {
    let Some(picked) = s.words_picked().filter(|_| s.overlay.is_none()) else { return Vec::new() };
    let page = timeline_key(picked.chat);
    let Some([_, top, _, h]) = cx.window_layout(&page) else { return Vec::new() };
    // Of a pick longer than the page, the part in view.
    let lines: Vec<_> =
        cx.selection_rects().into_iter().filter(|line| line[1] + line[3] > top && line[1] < top + h).collect();
    let line = if picked.upwards { lines.first() } else { lines.last() };
    let Some(&[x, y, w, h]) = line else { return Vec::new() };
    let side = if picked.upwards || lines.len() == 1 { Side::Top } else { Side::Bottom };
    let key = row()
        .key("ask-words")
        .role("button")
        .label("Ask about this")
        .help(format!("Ask about this{}", s.settings.keys.aside("⌘L")))
        .focusable(true)
        .h(28.0)
        .px(theme::GUTTER)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .hover(mc.hover)
        .press(mc.press)
        .keeps_text_selection()
        .on_press_tx(|s: &mut Molly, tx| {
            s.ask_about_words(tx);
        })
        .child(icon(&icons::COMMENT, theme::ICON_ROW).color(mc.text_muted))
        .child(text("Ask about this").font(k.ty.ui).color(mc.text));
    vec![
        el().key(PLACE).pin(Some(x), Some(y), None, None).size(w, h),
        key.anchored(PLACE, side, Align::Center, 6.0).anchored_in(page),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    /// Molly with an answer on screen.
    fn molly() -> Runtime<Molly> {
        let mut s = crate::tests::hermetic();
        crate::pages::trail_scenes::web(&mut s);
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(true, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.set_system_reduced_motion(true);
        rest(&mut rt);
        rt
    }

    fn rest(rt: &mut Runtime<Molly>) {
        for _ in 0..4 {
            rt.frame(0.05);
        }
    }

    /// Drags over the answer's first line, up to the release.
    fn drag(rt: &mut Runtime<Molly>) -> (f32, f32) {
        let [x, y, ..] = rt
            .elements()
            .into_iter()
            .find(|e| e.text.as_deref().is_some_and(|t| t.starts_with("Most wait")))
            .unwrap()
            .rect;
        rt.pointer_move(x + 2.0, y + 10.0);
        rt.pointer_down(x + 2.0, y + 10.0);
        for to in [80.0, 160.0, 240.0] {
            rt.pointer_move(x + to, y + 10.0);
            rt.frame(0.05);
        }
        (x + 240.0, y + 10.0)
    }

    fn pick(rt: &mut Runtime<Molly>) {
        let (x, y) = drag(rt);
        rt.pointer_up(x, y);
        rest(rt);
    }

    #[test]
    fn words_picked_in_an_answer_go_to_the_chat_box() {
        let mut rt = molly();
        let (x, y) = drag(&mut rt);
        assert!(rt.find("ask-words").is_none(), "nothing gets in the way of the drag");
        rt.pointer_up(x, y);
        rest(&mut rt);
        let words = rt.text_selection().map(|(_, range)| range.len()).unwrap();
        rt.try_click("ask-words").unwrap();
        rest(&mut rt);
        let [context] = &rt.state.composer_context[..] else { panic!("one piece: {:?}", rt.state.composer_context) };
        assert!(context.body.starts_with("Most wait twice") && context.body.len().abs_diff(words) <= 1, "{context:?}");
        assert_eq!((context.kind, context.source.as_str()), (ContextKind::Selection, HERE));
        assert!(rt.find("ask-words").is_none() && rt.text_selection().is_none());
        rt.update(|_, tx| assert!(tx.focus_within(crate::browser::COMPOSER_KEY)));
    }

    #[test]
    fn the_message_box_shortcut_takes_the_picked_words_along() {
        let mut rt = molly();
        let press = |rt: &mut Runtime<Molly>| {
            rt.key(KeyEvent {
                key: Key::Command('l'),
                mods: Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() },
            });
            rest(rt);
        };
        press(&mut rt);
        assert!(rt.state.composer_context.is_empty(), "nothing is picked");
        pick(&mut rt);
        press(&mut rt);
        assert_eq!(rt.state.composer_context.len(), 1);
    }

    #[test]
    fn picked_words_stay_behind_in_their_chat() {
        let mut rt = molly();
        pick(&mut rt);
        rt.update(|s, _| {
            s.active_thread = None;
        });
        rest(&mut rt);
        assert!(rt.find("ask-words").is_none());
        rt.update(|s, tx| assert!(!s.ask_about_words(tx)));
        assert!(rt.state.composer_context.is_empty());
    }

    #[test]
    fn a_long_pick_is_cut_and_keeps_its_lines() {
        let long = context(&"line\n".repeat(2000));
        assert_eq!(long.body.chars().count(), MOST + 1);
        assert!(long.body.starts_with("line\nline\n") && long.title.chars().count() < 60);
    }
}
