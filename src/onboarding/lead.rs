//! The first agent. Someone with none is offered one that is free and asks for no account, by
//! itself: a choice between agents is no question for a person who doesn't know what one is. The
//! others wait behind one line, for whoever pays for Claude or ChatGPT already. The key that
//! installs it fills up as it does, and once the agent is ready what it was for goes on by itself.
//!
//! Setup's step and the chat box's sheet (`sheet.rs`) share it.

#[cfg(test)]
mod tests;

use std::time::Duration;

use rune::{El, el, row, text};
use rune_kit::{Kit, Spinner};

use super::install::Stage;
use super::view::{KEY_H, NEXT_H, NEXT_PAD, ghost, installable};
use super::{AGENTS_TITLE, Step};
use crate::installer;
use crate::overlays::dialogs;
use crate::state::Molly;
use crate::theme::{self, GUTTER, MollyColors};

/// A press this soon after another that changed what is here is the second of a double one.
const DOUBLE: Duration = Duration::from_millis(500);

pub(super) struct Lead {
    id: &'static str,
    name: &'static str,
    at: At,
}

enum At {
    Offered,
    /// How much of it is here, in percent, once its installer says.
    Installing(Option<u8>),
    /// The same, and it has stood still for a while.
    Slow(Option<u8>),
    Failed(&'static str),
}

impl Molly {
    /// The agent offered by itself, while there is no other and nobody asked for one.
    pub(super) fn lead(&self) -> Option<Lead> {
        let ob = &self.onboarding;
        let p = self
            .providers
            .iter()
            .find(|p| installer::starts_free(p.id) && installer::command(p.id, cfg!(windows)).is_some())?;
        let other = self
            .providers
            .iter()
            .any(|other| other.id != p.id && (other.path.is_some() || self.install_of(other.id).is_some()));
        if ob.others || other {
            return None;
        }
        let at = if !installable(p) {
            // It's here, and what it was for goes on once it has said that it's ready.
            if !ob.leading || !self.may_take_one(p) {
                return None;
            }
            At::Installing(Some(100))
        } else {
            match self.install_of(p.id) {
                None => At::Offered,
                Some(install) => match install.stage {
                    Stage::Failed(why) => At::Failed(why),
                    Stage::Looking => At::Installing(Some(100)),
                    Stage::Running if install.slow => At::Slow(self.install_share(install)),
                    Stage::Running => At::Installing(self.install_share(install)),
                },
            }
        };
        Some(Lead { id: p.id, name: p.name, at })
    }

    /// The agent asked for in setup's step is ready, so there is nothing left to do there.
    pub(super) fn led_to_one(&self) -> bool {
        self.onboarding.leading
            && self.onboarding.step == Some(Step::Agents)
            && self.overlay.is_none()
            && self.providers.iter().any(|p| installer::starts_free(p.id) && self.usable_agent(p))
    }

    /// This press may be the second of a double one, which was for the key that was here before.
    pub(super) fn doubled(&self) -> bool {
        self.onboarding.stepped.is_some_and(|at| at.elapsed() < DOUBLE)
    }

    /// Goes on with no agent.
    pub(super) fn skip_agents(&mut self) {
        if !self.doubled() {
            self.next_step();
        }
    }

    pub(super) fn install_lead(&mut self, id: &'static str) {
        if self.doubled() {
            return;
        }
        self.onboarding.leading = true;
        self.install_agent(id);
    }

    pub(super) fn show_others(&mut self) {
        (self.onboarding.others, self.onboarding.leading) = (true, false);
        self.onboarding.stepped = Some(std::time::Instant::now());
        self.pending_focus = Some(AGENTS_TITLE);
    }
}

impl Lead {
    /// What it costs, or what went wrong, a line for each sentence. Over a chat with something written
    /// in it, what matters is when that goes.
    pub(super) fn about(&self, send: bool) -> String {
        // It changes while someone looks, so it takes as many lines either way.
        let free = match self.at {
            At::Slow(_) => format!("{}.", installer::SLOW.join(" ")),
            _ => format!("{} is free to start and needs no account.", self.name),
        };
        match self.at {
            At::Failed(why) => why.replacen(". ", ".\n", 1),
            _ if send => format!("{free}\nYour message goes as soon as it’s ready."),
            _ => free,
        }
    }

    /// The main key. Pressed, it says how far the install is where it stands.
    pub(super) fn key(&self, s: &Molly, id: &'static str, k: &Kit, mc: &MollyColors) -> El {
        let (agent, name) = (self.id, self.name);
        let going = format!("Installing {name}");
        // Over a chat it is the size of any dialog's key. Return may be the second one of someone
        // sending a message there.
        let setup = s.onboarding.is_open();
        let (high, pad) = if setup { (NEXT_H, NEXT_PAD) } else { (KEY_H, 1.5 * GUTTER) };
        // As wide as its longest words, so it holds still when they change.
        let wide = rune::text::advance(&going, k.ty.ui_medium).ceil() + 2.0 * pad;
        let (At::Installing(share) | At::Slow(share)) = self.at else {
            let label = if matches!(self.at, At::Failed(_)) { "Try again".into() } else { format!("Install {name}") };
            let key = dialogs::primary_shell(id, label, false, k, mc)
                .label(format!("Install {name}"))
                .w(wide)
                .px(0.0)
                .h(high)
                .on_press(move |s: &mut Molly| s.install_lead(agent));
            return if setup { key.default_button() } else { key.press_on_return() };
        };
        let bar = row()
            .key(id)
            .role("progressbar")
            .label(going.clone())
            .focusable(true)
            .keyboard_focus_only()
            .w(wide)
            .h(high)
            .center()
            .radius(theme::RADIUS_ROW)
            .clip_rounded(theme::RADIUS_ROW)
            .fill(mc.hover)
            .children(share.map(|share| {
                el().key("share")
                    .pin(Some(0.0), Some(0.0), None, Some(0.0))
                    .w_frac(f32::from(share) / 100.0)
                    .fill(mc.selected)
            }))
            // While nothing says how far it is, or it's all here and being looked at.
            .children(share.is_none_or(|share| share == 100).then(|| {
                row()
                    .key("busy")
                    .pin(Some(if setup { GUTTER } else { theme::ITEM_GAP }), Some(0.0), None, Some(0.0))
                    .center_y()
                    .child(Spinner::new().size(theme::ICON_DETAIL).color(mc.text_muted).build(k))
            }))
            .child(text(going).font(k.ty.ui_medium).color(mc.text));
        match share {
            Some(share) => bar.range_value(share.into(), 0.0, 100.0).a11y_value(format!("{share}%")),
            None => bar,
        }
    }

    /// The quiet key under it.
    pub(super) fn other(&self, k: &Kit, mc: &MollyColors) -> El {
        let agent = self.id;
        match self.at {
            At::Installing(_) | At::Slow(_) => {
                ghost("onboarding-lead-cancel", "Cancel", k, mc).on_press_tx(move |s: &mut Molly, tx| {
                    if tx.focus_within("onboarding-lead-cancel") {
                        tx.focus_when_shown("onboarding-others", true);
                    }
                    s.onboarding.leading = false;
                    s.end_install(agent);
                    s.say("Install canceled");
                })
            }
            _ => ghost("onboarding-others", "Use Claude, ChatGPT or another", k, mc).on_press(Molly::show_others),
        }
    }
}
