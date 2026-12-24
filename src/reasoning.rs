//! How hard the agent thinks: the composer model's levels, or an ACP agent's own reasoning
//! control, offered as a menu of named choices with the current one checked.

use crate::agent::models::{ModelOption, effort_label, effort_note};
use crate::effort_glyph::Glyph;
use crate::state::Molly;
use crate::thread::ControlKind;

/// One choice: what is sent, and what the menu calls it.
pub struct Level {
    pub value: String,
    pub name: String,
    pub description: String,
}

pub struct Reasoning {
    pub levels: Vec<Level>,
    pub current: String,
    /// The chat and control id of an agent's own setting; `None` is Molly's level for the model.
    pub agent: Option<(usize, String)>,
    /// Ultracode runs on top of the level.
    pub ultracode: bool,
}

/// A model's levels as a menu names them. Codex's say what they do beyond thinking longer.
fn named(levels: Vec<String>, notes: bool) -> Vec<Level> {
    levels
        .into_iter()
        .map(|l| Level {
            name: effort_label(&l),
            description: if notes { effort_note(&l).to_owned() } else { String::new() },
            value: l,
        })
        .collect()
}

impl Reasoning {
    pub fn is_current(&self, level: &Level) -> bool {
        level.value.eq_ignore_ascii_case(&self.current)
    }

    /// The icon of the level `value`.
    pub fn glyph(&self, value: &str) -> Glyph {
        let levels: Vec<(&str, &str)> = self.levels.iter().map(|l| (l.value.as_str(), l.name.as_str())).collect();
        Glyph::new(&levels, value)
    }

    /// The icon of the level in use, with what runs on top of it.
    pub fn current_glyph(&self) -> Glyph {
        let glyph = self.glyph(&self.current);
        if self.ultracode { glyph.with_mode() } else { glyph }
    }

    pub fn current_name(&self) -> String {
        self.levels.iter().find(|l| self.is_current(l)).map_or_else(|| effort_label(&self.current), |l| l.name.clone())
    }
}

impl Molly {
    /// What `m`'s card offers: the composer's own choice for its model, and for any other the
    /// levels a message would have to pick from after switching to it.
    pub fn reasoning_for(&self, m: &ModelOption) -> Option<Reasoning> {
        if self.is_composer_model(m) {
            return self.reasoning();
        }
        let levels = self.model_efforts(m);
        (levels.len() >= 2).then(|| Reasoning {
            current: self.effort_among(&levels),
            levels: named(levels, m.provider == "codex"),
            agent: None,
            ultracode: self.ultracode && m.ultracode,
        })
    }

    /// What the reasoning picker offers, while the model has more than one level to pick from.
    pub fn reasoning(&self) -> Option<Reasoning> {
        if self.composer_signed_out() {
            return None;
        }
        let agent = self
            .current_thread()
            .filter(|t| !t.provider.is_empty())
            .and_then(|t| t.control(ControlKind::Effort).map(|c| (t.id, c)))
            .filter(|(_, c)| !c.boolean && c.choices.len() >= 2);
        let codex = self.composer_agent() == Some("codex");
        let ultracode = self.ultracode && self.composer_caps().is_some_and(|m| m.ultracode);
        let reasoning = match agent {
            Some((id, c)) => Reasoning {
                levels: c
                    .choices
                    .iter()
                    .map(|ch| Level {
                        value: ch.value.clone(),
                        name: ch.name.clone(),
                        description: ch.description.clone(),
                    })
                    .collect(),
                current: self.next_control(id, &c.id).unwrap_or(&c.current).to_owned(),
                agent: Some((id, c.id.clone())),
                ultracode,
            },
            None => Reasoning {
                levels: named(self.effort_levels(), codex),
                current: self.turn_effort(),
                agent: None,
                ultracode,
            },
        };
        (reasoning.levels.len() >= 2).then_some(reasoning)
    }

    /// Picks the reasoning level for the next turn.
    pub fn pick_reasoning(&mut self, agent: Option<&(usize, String)>, value: &str) {
        match agent {
            Some((thread, id)) => self.set_agent_control(*thread, id, value),
            None => self.set_effort(value.to_owned()),
        }
    }
}
