//! The turn worker is the only authority on which requests are still open.
//! Socket handlers wait for its receipt without holding the live-turn lock.

use super::{AgentEvent, Cmd, Control};
use std::collections::HashMap;
use std::sync::mpsc;

pub(super) struct Delivery {
    pub control: Control,
    pub receipt: mpsc::Sender<bool>,
}

enum Pending {
    Approval(Vec<String>),
    Form,
}

#[derive(Default)]
pub(super) struct Requests {
    // A delayed viewer may still hold any id issued earlier in this run.
    run: String,
    issued: u64,
    pending: HashMap<String, (String, Pending)>,
}

impl Requests {
    pub fn new(run: String) -> Self {
        Self { run, ..Self::default() }
    }

    pub fn observe(&mut self, event: &mut AgentEvent) -> bool {
        let (id, kind) = match event {
            AgentEvent::Approval { request_id, options, .. } => {
                (request_id, Pending::Approval(options.iter().map(|o| o.id.clone()).collect()))
            }
            AgentEvent::Form { request_id, .. } => (request_id, Pending::Form),
            AgentEvent::ApprovalGone { request_id } => {
                let Some((wire, _)) = self.pending.remove(request_id) else { return false };
                *request_id = wire;
                return true;
            }
            AgentEvent::TurnDone { .. } => {
                self.pending.clear();
                return true;
            }
            _ => return true,
        };
        if self.pending.contains_key(id) || self.issued == u64::MAX {
            *event = AgentEvent::StartFailed {
                why: "Molly couldn’t tell the agent’s questions apart. Look over the folder on that machine before you try again.".into(),
            };
            return true;
        }
        self.issued += 1;
        let original = std::mem::replace(id, format!("{}:{}", self.run, self.issued));
        self.pending.insert(original, (id.clone(), kind));
        true
    }

    fn resolve(&self, wire: &str) -> Option<(&String, &Pending)> {
        self.pending.iter().find_map(|(id, (key, kind))| (key == wire).then_some((id, kind)))
    }

    pub fn take(&mut self, control: Control) -> Option<(Cmd, Option<AgentEvent>)> {
        match control {
            Control::Stop => {
                self.pending.clear();
                Some((Cmd::Cancel, None))
            }
            Control::Answer { request_id, option_id } => {
                let (id, Pending::Approval(ids)) = self.resolve(&request_id)? else { return None };
                if !ids.contains(&option_id) {
                    return None;
                }
                let original = id.clone();
                self.pending.remove(&original);
                let cmd = Cmd::Answer { request_id: original, option_id: option_id.clone() };
                Some((cmd, Some(AgentEvent::ApprovalAnswered { request_id, option_id })))
            }
            Control::Form { request_id, reply } => {
                let (id, Pending::Form) = self.resolve(&request_id)? else { return None };
                let accepted = match reply["action"].as_str()? {
                    "accept" => true,
                    "decline" => false,
                    _ => return None,
                };
                let original = id.clone();
                self.pending.remove(&original);
                let cmd = Cmd::Form { request_id: original, reply };
                Some((cmd, Some(AgentEvent::FormAnswered { request_id, accepted })))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn delayed_approval_cannot_answer_a_reissued_id(actions in prop::collection::vec(any::<bool>(), 2..24)) {
            use crate::thread::{ApprovalOption, OptionKind};
            let mut requests = Requests::default();
            let mut retired = Vec::new();
            let answer = |request_id| Control::Answer { request_id, option_id: "yes".into() };
            for withdraw in actions {
                let mut issue = AgentEvent::Approval {
                    request_id: "id".into(), options: vec![ApprovalOption::new("yes", "Allow", OptionKind::AllowOnce)],
                    tool: "Edit".into(), summary: String::new(), detail: String::new(), diffs: vec![],
                };
                assert!(requests.observe(&mut issue));
                let AgentEvent::Approval { request_id, .. } = issue else { unreachable!() };
                for old in retired.iter().cloned() { prop_assert!(requests.take(answer(old)).is_none()); }
                if withdraw {
                    let mut gone = AgentEvent::ApprovalGone { request_id: "id".into() };
                    assert!(requests.observe(&mut gone));
                    let AgentEvent::ApprovalGone { request_id: wire } = gone else { unreachable!() };
                    prop_assert_eq!(&wire, &request_id);
                } else {
                    let Some((Cmd::Answer { request_id: original, .. }, Some(AgentEvent::ApprovalAnswered { request_id: wire, .. })))
                        = requests.take(answer(request_id.clone())) else { panic!("valid answer lost") };
                    prop_assert_eq!(original, "id");
                    prop_assert_eq!(&wire, &request_id);
                }
                retired.push(request_id);
            }
        }

        #[test]
        fn each_open_form_accepts_only_its_first_valid_answer(
            actions in prop::collection::vec((0..6u8, 0..10u8), 1..100)
        ) {
            let mut requests = Requests::default();
            let mut open = 0xffu16;
            let mut wires = Vec::new();
            for id in 0..8 {
                let mut issue = AgentEvent::Form {
                    request_id: id.to_string(), source: String::new(), message: String::new(),
                    fields: vec![], url: None,
                };
                assert!(requests.observe(&mut issue));
                let AgentEvent::Form { request_id, .. } = issue else { unreachable!() };
                wires.push(request_id);
            }
            for (action, id) in actions {
                let request_id = wires.get(id as usize).cloned().unwrap_or_default();
                let bit = 1 << id;
                match action {
                    0 => {
                        requests.observe(&mut AgentEvent::ApprovalGone { request_id: id.to_string() });
                        open &= !bit;
                    }
                    1 => {
                        prop_assert!(requests.take(Control::Stop).is_some());
                        open = 0;
                    }
                    2 => {
                        let wrong = Control::Answer { request_id, option_id: "allow".into() };
                        prop_assert!(requests.take(wrong).is_none());
                    }
                    _ => {
                        let value = ["accept", "decline", "unknown"][action as usize - 3];
                        let reply = serde_json::json!({"action":value});
                        let sent = requests.take(Control::Form { request_id: request_id.clone(), reply });
                        let expected = action != 5 && open & bit != 0;
                        prop_assert_eq!(sent.is_some(), expected);
                        if expected {
                            let Some((Cmd::Form { request_id: cmd, .. },
                                Some(AgentEvent::FormAnswered { request_id: event, accepted }))) = sent else {
                                return Err(TestCaseError::fail("missing form acknowledgement"));
                            };
                            prop_assert_eq!(cmd, id.to_string());
                            prop_assert_eq!(event, request_id);
                            prop_assert_eq!(accepted, action == 3);
                            open &= !bit;
                        }
                    }
                }
            }
        }
    }
}
