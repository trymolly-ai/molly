//! The round send key, and the words it grows while a shortcut's keys are held: what Enter would
//! do now, when that isn't what the key already shows. Holding ⌘ while Codex works widens it to
//! "Send now"; let go and it's round again. It grows to the left over its neighbours, which fade, so
//! nothing beside it moves.

use std::time::Duration;

use rune::{Curve, Easing, El, Icon, Mods, Spring, Tx, WakeKey, icon, row, text};
use rune_kit::Kit;

use crate::icons;
use crate::onboarding::sheet::Missing;
use crate::overlays::dialogs::primary_shell;
use crate::state::FollowupBehavior::{self, Queue, Steer};
use crate::state::{Molly, SendShortcut};
use crate::theme::{self, MollyColors};

pub(crate) const SIDE: f32 = 28.0;
/// How long the keys are held before the words show, so ⌘C or a quick ⌘Enter never flashes them.
const PATIENCE: f64 = 0.28;
/// The words come and go this fast.
const GROW: f32 = 0.2;
const WAKE: WakeKey = WakeKey::new(0x6d6f_6c6c_7973_6e64);

/// The keys held with Enter that Molly has a use for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Chord {
    Command,
    ShiftCommand,
}

/// The modifier being held, and whether the key shows it.
#[derive(Default)]
pub struct Hold {
    /// The field with the keyboard when the keys went down: only its own send key answers.
    field: Option<String>,
    chord: Option<Chord>,
    /// When they've been down long enough.
    due: f64,
    /// Another key was pressed with them: they're part of that shortcut until let go.
    spent: bool,
    shown: Option<Chord>,
}

impl Hold {
    fn wants(&self, now: f64) -> Option<Chord> {
        // A wake can land a hair before the time it was asked for.
        self.chord.filter(|_| !self.spent && self.field.is_some() && now >= self.due - 0.005)
    }

    fn down(&mut self, chord: Option<Chord>, field: impl FnOnce() -> Option<String>, now: f64) {
        match chord {
            None => *self = Hold { shown: self.shown, ..Hold::default() },
            Some(_) if self.chord.is_some() => self.chord = chord,
            Some(_) => *self = Hold { field: field(), chord, due: now + PATIENCE, spent: false, shown: self.shown },
        }
    }
}

fn chord(mods: Mods) -> Option<Chord> {
    let command = if cfg!(target_os = "macos") { mods.cmd && !mods.ctrl } else { mods.ctrl && !mods.logo };
    (command && !mods.alt).then_some(if mods.shift { Chord::ShiftCommand } else { Chord::Command })
}

/// The box the keyboard is in, by the name its send key asks for.
fn focused_box(s: &Molly, tx: &Tx) -> Option<String> {
    if let Some(window) = tx.window_key().filter(|window| s.detached.contains_key(*window)) {
        return tx.focus_within("detached-composer-input").then(|| window.to_owned());
    }
    let main = crate::browser::COMPOSER_KEY;
    if tx.focus_within(main) {
        return Some(main.to_owned());
    }
    let docked = s.panes.tree.as_ref().map(crate::panes::Node::ids).unwrap_or_default();
    docked.into_iter().map(|id| format!("pane-{id}-composer-input")).find(|field| tx.focus_within(field))
}

/// The modifiers changed. What that means for the send key is worked out in the next poll, which
/// can animate it.
pub(crate) fn modifiers(s: &mut Molly, mods: Mods, tx: &mut Tx) {
    let field = focused_box(s, tx);
    s.send_hold.down(chord(mods), || field, tx.clock());
    let hold = &s.send_hold;
    match hold.chord {
        Some(_) if hold.field.is_none() || hold.spent => {}
        Some(_) => tx.wake_after_key(WAKE, Duration::from_secs_f64((hold.due - tx.clock()).max(0.0))),
        None if hold.shown.is_some() => tx.wake_after_key(WAKE, Duration::ZERO),
        None => tx.cancel_wake(WAKE),
    }
}

/// Any key pressed while they're held.
pub(crate) fn key_down(s: &mut Molly, tx: &mut Tx) {
    let hold = &mut s.send_hold;
    if hold.chord.is_none() || hold.spent {
        return;
    }
    hold.spent = true;
    if hold.shown.is_some() { tx.wake_after_key(WAKE, Duration::ZERO) } else { tx.cancel_wake(WAKE) }
}

pub(crate) fn tick(s: &mut Molly, tx: &mut Tx) -> bool {
    let wants = s.send_hold.wants(tx.clock());
    if wants == s.send_hold.shown {
        return false;
    }
    s.send_hold.shown = wants;
    tx.animated();
    true
}

/// What sending comes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Start,
    /// Start a new chat, and stay on New chat to write the next one.
    StartAndStay,
    /// A turn is running: wait for it, or change it.
    Running(FollowupBehavior),
}

/// What Enter with `chord` does to chat `id` now, or `None` when it sends nothing.
fn enter(s: &Molly, id: Option<usize>, chord: Option<Chord>) -> Option<Act> {
    let running = id.filter(|&id| s.turn_running(id));
    let usual = s.settings.followup_behavior;
    let asked = match (s.settings.send_shortcut, chord) {
        (SendShortcut::EnterSends, None) | (SendShortcut::CmdEnterSends, Some(Chord::Command)) => usual,
        (SendShortcut::EnterSends, Some(Chord::Command)) | (SendShortcut::CmdEnterSends, Some(Chord::ShiftCommand))
            if running.is_some() =>
        {
            usual.opposite()
        }
        (SendShortcut::EnterSends, Some(Chord::Command)) | (SendShortcut::CmdEnterSends, Some(Chord::ShiftCommand))
            if id.is_none() =>
        {
            return Some(Act::StartAndStay);
        }
        _ => return None,
    };
    Some(running.map_or(Act::Start, |id| Act::Running(s.followup_behavior_for(id, asked))))
}

/// The one-off opposite of the usual choice: ⌘Enter, or with ⌘Enter already sending, ⇧⌘Enter.
pub(crate) fn asks_for_opposite(s: &Molly, ev: &rune::KeyEvent) -> bool {
    match s.settings.send_shortcut {
        SendShortcut::EnterSends => crate::keys::is_command_enter(ev),
        SendShortcut::CmdEnterSends => crate::keys::is_shift_command_enter(ev),
    }
}

/// The other way to send, said in New chat's tooltip.
pub(super) fn aside(s: &Molly, id: Option<usize>) -> Option<String> {
    let keys = match s.settings.send_shortcut {
        SendShortcut::EnterSends => crate::keys::command_enter_label(),
        SendShortcut::CmdEnterSends => crate::keys::shift_command_enter_label(),
    };
    id.is_none().then(|| format!("{keys} stays here to start another chat"))
}

/// What the held keys would do, when the round key doesn't already say it.
pub(super) fn held(s: &Molly, field: &str, id: Option<usize>) -> Option<Act> {
    let hold = &s.send_hold;
    let chord = hold.shown.filter(|_| hold.field.as_deref() == Some(field))?;
    // An answer goes the same way whatever is held.
    if id.is_some_and(|id| super::ask::placeholder(s, id).is_some()) {
        return None;
    }
    let act = enter(s, id, Some(chord))?;
    (enter(s, id, None) != Some(act)).then_some(act)
}

/// The behaviour a click asks for: with the keys held, what the key says.
pub(super) fn clicked(s: &Molly, field: &str, id: Option<usize>) -> FollowupBehavior {
    match held(s, field, id) {
        Some(Act::Running(behavior)) => behavior,
        _ => s.settings.followup_behavior,
    }
}

/// What sending does now, in words and as the key's glyph.
pub(super) fn action(s: &Molly, id: Option<usize>, typed: &str) -> (&'static str, &'static Icon) {
    if id.is_some_and(|id| super::ask::takes(s, id, typed)) {
        return ("Send answer", &icons::SEND_ARROW);
    }
    look(
        id.filter(|&id| s.turn_running(id))
            .map_or(Act::Start, |id| Act::Running(s.followup_behavior_for(id, s.settings.followup_behavior))),
    )
}

/// An act in words and as the key's glyph.
pub(crate) fn look(act: Act) -> (&'static str, &'static Icon) {
    match act {
        Act::Start => ("Send message", &icons::SEND_ARROW),
        Act::StartAndStay => ("Send and stay to start another chat", &icons::SEND_ARROW),
        Act::Running(Queue) => ("Send when this answer is done", &icons::SEND_ARROW),
        Act::Running(Steer) => ("Send right away", &icons::STEER),
    }
}

/// The same in one word, for the widened key.
fn word(act: Act) -> &'static str {
    match act {
        Act::Start => "Send",
        Act::StartAndStay => "Send and stay",
        Act::Running(Queue) => "Send next",
        Act::Running(Steer) => "Send now",
    }
}

pub(crate) fn blocker(s: &Molly, id: Option<usize>) -> Option<&'static str> {
    s.draft_protection(id)
        .or_else(|| {
            id.is_some_and(|id| s.remote_blocked(id)).then_some("Reconnect to check the previous turn before sending.")
        })
        .or_else(|| s.chat_away(id).map(crate::project_folders::Away::ask))
}

/// A neighbour the widened key covers. It keeps its place and comes back as the words leave.
pub(super) fn covered(neighbour: El, on: bool, k: &Kit) -> El {
    let neighbour =
        neighbour.opacity(if on { 0.0 } else { 1.0 }).opacity_motion(Curve::tween(GROW * 0.6, Easing::EASE_OUT));
    let neighbour = if on { neighbour.inert() } else { neighbour };
    moving(neighbour.frame_motion(rune::Anim::INSTANT), k)
}

/// Reduce Motion takes the change at once.
fn moving(el: El, k: &Kit) -> El {
    if k.motion.control == Spring::NONE { el.instant_changes() } else { el.animated_changes() }
}

/// Send and Stop go as they're pressed, so the keyboard goes to the message box, not to the menu
/// beside them.
pub(super) fn back_to(key: &str, message: &str, tx: &mut Tx) {
    if tx.focus_within(key) {
        tx.focus(message, tx.focus_visible());
    }
}

/// The round send key. `held` is what it says while a shortcut's keys are down; the row keeps
/// only the round key's place for it.
pub(super) fn build(
    key: impl Into<String>,
    shown: (&'static str, &'static Icon),
    held: Option<Act>,
    choose_folder: bool,
    blocked: Option<&'static str>,
    has_text: bool,
    aside: Option<String>,
    k: &Kit,
    mc: &MollyColors,
    submit: impl Fn(&mut Molly, &mut Tx) + 'static,
) -> El {
    let send = row()
        .key(key)
        .role("button")
        .center_y()
        .h(SIDE)
        .min_w(SIDE)
        .pin(None, Some(0.0), Some(0.0), None)
        .radius(SIDE / 2.0);
    let reason = blocked.or((!has_text).then_some("Write a message first"));
    let send = if let Some(reason) = reason {
        // An empty box says for itself what the key waits for, and after Stop the pointer is still here.
        let send = if blocked.is_some() { send.help(reason) } else { send };
        send.label(format!("{} · {reason}", shown.0))
            .disabled(true)
            .fill(mc.disabled_send_bg)
            .child(face(shown.1, mc.disabled_send_fg))
    } else {
        let act = held.filter(|_| !choose_folder);
        let (what, glyph) =
            if choose_folder { ("Choose a project to copy", &icons::FOLDER_PLUS) } else { act.map_or(shown, look) };
        let help = aside
            .filter(|_| act.is_none() && !choose_folder)
            .map_or_else(|| what.to_owned(), |more| format!("{what}\n{more}"));
        send.label(what)
            .help(help)
            .focusable(true)
            .clip_rounded(SIDE / 2.0)
            .frame_motion(Curve::tween(GROW, Easing::EASE_OUT))
            .fill(mc.primary_key)
            .hover(mc.primary_key_hover)
            .press(mc.primary_key_press)
            .on_press_tx(submit)
            .child(face(glyph, mc.primary_key_fg))
            .children(act.map(|act| {
                let word = word(act);
                fades(
                    text(word)
                        .key(format!("send-says-{word}"))
                        .font(k.ty.ui_medium)
                        .color(mc.primary_key_fg)
                        .shrink_by(0.0)
                        .mr(theme::GUTTER + 4.0)
                        .a11y_hidden(),
                )
            }))
    };
    // Its place lands with the box around it: only what's in it moves on its own.
    moving(row().size(SIDE, SIDE).shrink_by(0.0).frame_motion(rune::Anim::INSTANT).child(send), k)
}

/// In send's place while there is nobody to send to: the way to an agent, in words.
pub(super) fn find(
    key: impl Into<String>,
    missing: Missing,
    k: &Kit,
    mc: &MollyColors,
    press: impl Fn(&mut Molly) + 'static,
) -> El {
    row()
        .shrink_by(0.0)
        .child(primary_shell(key, missing.act().into(), false, k, mc).radius(SIDE / 2.0).on_press(press))
}

/// The glyph keeps to the left end, so it rides the edge as the key widens.
fn face(glyph: &'static Icon, ink: rune::Color) -> El {
    let at = (SIDE - theme::ICON_ROW) / 2.0;
    row()
        .size(SIDE, SIDE)
        .shrink_by(0.0)
        .child(fades(icon(glyph, theme::ICON_ROW).key(glyph.name).color(ink).absolute(at, at)))
}

/// Swapped words and glyphs cross in place.
fn fades(el: El) -> El {
    el.transition(rune::Transition::opacity())
        .transition_motion(Curve::tween(GROW * 0.8, Easing::EASE_OUT), Curve::tween(GROW * 0.5, Easing::EASE_OUT))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command() -> Mods {
        Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() }
    }

    #[test]
    fn only_a_hold_of_its_own_counts() {
        let mut hold = Hold::default();
        hold.down(chord(command()), || Some("composer".into()), 10.0);
        assert_eq!(hold.wants(10.1), None, "a quick shortcut shows nothing");
        assert_eq!(hold.wants(10.0 + PATIENCE), Some(Chord::Command));
        hold.down(chord(Mods { shift: true, ..command() }), || unreachable!(), 11.0);
        assert_eq!(hold.wants(11.0), Some(Chord::ShiftCommand), "adding Shift says the new thing at once");
        hold.spent = true;
        assert_eq!(hold.wants(12.0), None, "⌘C was a copy, not a question");
        hold.down(None, || None, 12.0);
        assert_eq!(hold.wants(20.0), None);
        hold.down(chord(command()), || None, 13.0);
        assert_eq!(hold.wants(20.0), None, "the keyboard is somewhere else");
        assert_eq!(chord(Mods { alt: true, ..command() }), None);
        assert_eq!(chord(Mods { shift: true, ..Mods::default() }), None, "⇧Enter is always a new line");
    }

    #[test]
    fn it_only_says_what_the_round_key_does_not() {
        use crate::thread::Thread;
        let mut s = crate::tests::hermetic();
        s.threads.push(Thread::new(1, "Working chat".into(), None));
        s.settings.followup_behavior = Queue;
        let show = |s: &mut Molly, chord| {
            s.send_hold =
                Hold { field: Some("composer".into()), chord: Some(chord), shown: Some(chord), ..Hold::default() };
            held(s, "composer", Some(1))
        };
        assert_eq!(show(&mut s, Chord::Command), None, "nothing runs: ⌘Enter sends, as Enter does");
        s.settings.send_shortcut = SendShortcut::CmdEnterSends;
        assert_eq!(show(&mut s, Chord::Command), Some(Act::Start), "Enter is a new line here, so ⌘ says Send");
        assert_eq!(held(&s, "pane-2-composer-input", Some(1)), None, "another box's key keeps still");
        assert_eq!(show(&mut s, Chord::ShiftCommand), None);

        s.agents.fake_busy(1, "claude");
        assert_eq!(show(&mut s, Chord::Command), Some(Act::Running(Queue)));
        assert_eq!(
            show(&mut s, Chord::ShiftCommand),
            Some(Act::Running(Queue)),
            "Claude can't be steered, and it never claims to"
        );
        s.settings.send_shortcut = SendShortcut::EnterSends;
        assert_eq!(show(&mut s, Chord::Command), None, "both would queue");

        // Codex takes a message mid-turn, while the turn's settings are still the box's.
        let mut s = crate::tests::hermetic();
        crate::pages::composer_scenes::running(&mut s);
        assert_eq!(action(&s, Some(1), "").0, "Send when this answer is done");
        assert_eq!(show(&mut s, Chord::Command), Some(Act::Running(Steer)));
        assert_eq!(clicked(&s, "composer", Some(1)), Steer, "a click does what the key says");
        s.settings.followup_behavior = Steer;
        assert_eq!(show(&mut s, Chord::Command), Some(Act::Running(Queue)));
        s.mode = crate::state::InteractionMode::Plan;
        assert_eq!(show(&mut s, Chord::Command), None, "a changed mode waits for the next turn, so both queue");
    }
}
