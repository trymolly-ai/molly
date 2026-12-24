//! Setting up an agent from the chat box. With nobody to send to, the key in send's place says so
//! before anything is written, and opens this: the agents as setup lists them (`view.rs`),
//! over a chat that stays where it is. What was written waits in the box. Once an agent is ready the
//! sheet closes by itself and the message goes, which is what the person had asked for.

#[cfg(test)]
mod tests;

use rune::{El, ScrollSpec, col, row, text};
use rune_kit::Kit;

use super::{AGENTS_TITLE, Step, view};
use crate::agent::provider_name;
use crate::overlays::dialogs;
use crate::pages::welcome::AgentState;
use crate::state::{ComposerMenuKind, Molly, Overlay, ProviderInfo};
use crate::theme::{self, GUTTER, MollyColors};

/// Why a message has no agent to go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Missing {
    /// No agent on this computer can take one.
    Any,
    /// The chat's own can't, and another could.
    Own(&'static str),
}

impl Missing {
    /// What an empty box says about it. `told` where the key in send's place has words, which say
    /// all there is to a missing agent.
    pub(crate) fn ask(self, told: bool) -> Option<String> {
        match self {
            Missing::Any => (!told).then(|| "Set up an agent first".into()),
            Missing::Own(id) => Some(format!("{} isn’t available", provider_name(id))),
        }
    }

    /// What the key in send's place does.
    pub(crate) fn act(self) -> &'static str {
        match self {
            Missing::Any => "Set up an agent",
            Missing::Own(_) => "Choose an agent",
        }
    }
}

impl Molly {
    /// What keeps a message in chat `id`, or in a new one, from reaching an agent.
    pub(crate) fn missing_agent(&self, id: Option<usize>) -> Option<Missing> {
        let chat = id.and_then(|id| self.threads.iter().find(|t| t.id == id));
        // Another machine has its own agents, one at work or asking something is there, and a chat
        // that can't be saved says that first.
        if chat.is_some_and(|t| t.host.is_some() || t.has_pending_approval() || self.turn_running(t.id))
            || self.draft_protection(id).is_some()
        {
            return None;
        }
        let own = id
            .and_then(|id| self.next_agent(id))
            .or_else(|| chat.and_then(|t| crate::agent::spec(&t.provider)).map(|spec| spec.id));
        if own.is_some_and(|own| self.provider_bin(own).is_some()) {
            return None;
        }
        match (own, self.providers.iter().any(|p| self.may_take_one(p))) {
            (Some(own), true) => Some(Missing::Own(own)),
            (None, true) => None,
            (_, false) => Some(Missing::Any),
        }
    }

    /// An agent that can run a chat, or hasn't said yet that it can't.
    pub(super) fn may_take_one(&self, p: &ProviderInfo) -> bool {
        let unsaid = || self.agent_auth.get(p.id).is_none_or(|auth| auth.signed_in.is_none());
        self.usable_agent(p) || self.agent_state(p) == AgentState::Checking && unsaid()
    }

    /// Where a message for chat `id` has no agent to go to, opens the way to one. Says whether it
    /// did, and then the message stays where it was written. `send` is for the chat box's own: it
    /// goes with the sheet's last key.
    pub(crate) fn find_agent(&mut self, id: Option<usize>, send: bool) -> bool {
        match self.missing_agent(id) {
            None => return false,
            Some(Missing::Any) => {
                self.overlay = Some(Overlay::Agents { send });
                (self.onboarding.others, self.onboarding.more_agents) = (false, false);
                self.pending_focus = Some(AGENTS_TITLE);
                self.check_agents();
                self.read_login_path_again();
            }
            Some(Missing::Own(_)) => {
                // The menu is the chat box's.
                if let Some(id) = id.filter(|_| self.active_thread != id) {
                    self.open_chat(id);
                }
                if self.overlay != Some(Overlay::ComposerMenu(ComposerMenuKind::Model)) {
                    self.toggle_model_menu(false);
                }
            }
        }
        true
    }

    /// The agents' list is on screen, in setup or over a chat.
    pub(crate) fn agents_shown(&self) -> bool {
        self.onboarding.step == Some(Step::Agents) || self.agents_sheet()
    }

    /// The page that lists them covers what is beside the chat.
    pub(super) fn agents_over(&self) -> bool {
        self.onboarding.is_open() || self.agents_sheet()
    }

    pub(crate) fn agents_sheet(&self) -> bool {
        matches!(self.overlay, Some(Overlay::Agents { .. }))
    }

    /// An agent is ready. A chat whose own is still missing goes on with the one set up here.
    pub(super) fn finish_agents(&mut self, send: bool) {
        self.settle_default_agent();
        if matches!(self.missing_agent(self.active_thread), Some(Missing::Own(_)))
            && let Some(id) = self.starting_agent()
        {
            self.choose_model(&format!("{id}:default"));
        }
        self.overlay = None;
        self.onboarding.leading = false;
        self.focus_composer_soon();
        if send {
            crate::pages::composer::send_written(self);
        }
    }
}

pub(crate) fn build(s: &Molly, send: bool, k: &Kit, dark: bool) -> El {
    let colors = theme::colors(dark);
    // Its rows are filled as what they stand on is.
    let mc = &MollyColors { page_card: colors.popover_bg, ..colors };
    let lead = s.lead();
    let (title, about) = view::words(s, Step::Agents);
    let about = match &lead {
        Some(lead) => lead.about(send),
        None if send => "Your message goes as soon as one is ready.".into(),
        None => about.into(),
    };
    // Rows start their marks under the title.
    let inset = 1.5 * GUTTER;
    let list = lead.is_none().then(|| {
        col()
            .key("agents-list")
            .min_h(0.0)
            .shrink()
            .padding(theme::RING)
            .mx(-inset - theme::RING)
            .my(-theme::RING)
            .gap(theme::ITEM_GAP)
            .children(view::agents(s, view::COLUMN, k, mc, dark))
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(2.0 * GUTTER)
    });
    let words = text(about)
        .key(AGENTS_TITLE)
        .font(k.ty.ui)
        .color(mc.text_muted)
        .wrap()
        .focusable(true)
        .keyboard_focus_only()
        .tab_index(-1)
        .no_focus_ring();
    let body = col().w_full().min_h(0.0).shrink().gap(1.5 * GUTTER);
    // Large words in a small window scroll, so the keys under them stay.
    let body =
        if lead.is_some() { body.child(words).scroll(ScrollSpec::default()) } else { body.child(words) }.children(list);
    let keys = lead.map(|lead| {
        row()
            .w_full()
            .min_w(0.0)
            .shrink_by(0.0)
            .flex_wrap()
            .justify_end()
            .gap(GUTTER)
            .child(lead.other(k, mc))
            .child(lead.key(s, "agents-sheet-install", k, mc))
    });
    dialogs::modal_frame(
        "agents-sheet",
        title.into(),
        view::COLUMN + 2.0 * (theme::SETTINGS_PAD - inset),
        k,
        mc,
        body,
        keys,
    )
}
