//! When agents ask before they act. Each chat has its own answer. Settings has the one new chats
//! start with (`Molly::permission`), and a pick on New chat is for the chat about to start.

use crate::agent::models::ModelOption;
use crate::state::{InteractionMode, Molly, Permission};
use crate::thread::Thread;

impl Molly {
    /// What chat `id` may do without asking, or the chat about to start.
    pub(crate) fn asks(&self, id: Option<usize>) -> Permission {
        match id.and_then(|id| self.threads.iter().find(|t| t.id == id)) {
            Some(t) => self.asks_in(t),
            None => self.new_chat_asks.unwrap_or(self.permission),
        }
    }

    /// A chat that another chat's agent started goes by that chat's answer, or by a more careful one.
    pub(crate) fn asks_in(&self, t: &Thread) -> Permission {
        match (t.asks, self.asks_at_most(t)) {
            (Some(own), Some(most)) => own.min(most),
            (own, most) => own.or(most).unwrap_or(self.permission),
        }
    }

    /// The answer of the chat that started `t`, when an agent did.
    pub(crate) fn asks_at_most(&self, t: &Thread) -> Option<Permission> {
        let parent = self.threads.iter().find(|p| Some(p.id) == t.delegated_from && p.id != t.id)?;
        Some(parent.asks.unwrap_or(self.permission))
    }

    /// The person's pick in the message box: for the chat it belongs to and no other.
    pub(crate) fn set_asks(&mut self, id: Option<usize>, asks: Permission) {
        match id.and_then(|id| self.threads.iter_mut().find(|t| t.id == id)) {
            Some(t) => {
                t.asks = Some(asks);
                t.touch();
            }
            None => self.new_chat_asks = Some(asks),
        }
    }

    /// Whether Molly's own tools run without asking in chat `id`.
    pub(crate) fn never_asks(&self, id: usize) -> bool {
        self.asks(Some(id)) == Permission::FullAccess && self.mode != InteractionMode::Plan
    }

    /// What a turn of chat `id` may do, to hold a later message to it.
    pub(crate) fn access(&self, id: usize) -> (Permission, bool) {
        (self.asks(Some(id)), self.mode == InteractionMode::Plan)
    }

    /// `asks` as `model` runs with it. Auto is Claude's own, so anything else asks instead.
    pub(crate) fn permission_for(&self, asks: Permission, model: Option<&ModelOption>) -> Permission {
        if asks == Permission::Auto && !model.and_then(|m| self.model_caps(m)).is_some_and(|m| m.auto_mode) {
            Permission::Supervised
        } else {
            asks
        }
    }

    /// Chats saved while one answer held for them all keep the one they had. Those an agent started
    /// go by the chat that did.
    pub(crate) fn settle_asks(&mut self) {
        let ids: std::collections::HashSet<usize> = self.threads.iter().map(|t| t.id).collect();
        let usual = self.permission;
        for t in
            self.threads.iter_mut().filter(|t| t.asks.is_none() && !t.delegated_from.is_some_and(|p| ids.contains(&p)))
        {
            t.asks = Some(usual);
        }
    }

    /// Chat `id` is about to be deleted. The ones its agent started keep what they may do.
    pub(crate) fn leave_asks(&mut self, id: usize) {
        let kids: Vec<(usize, Permission)> =
            self.threads.iter().filter(|t| t.delegated_from == Some(id)).map(|t| (t.id, self.asks_in(t))).collect();
        for (kid, asks) in kids {
            self.set_asks(Some(kid), asks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::hermetic;

    fn chat(id: usize, from: Option<usize>, asks: Option<Permission>) -> Thread {
        let mut t = Thread::new(id, format!("Chat {id}"), None);
        (t.delegated_from, t.asks) = (from, asks);
        t
    }

    #[test]
    fn a_subagent_never_does_more_than_the_chat_that_started_it_may() {
        use Permission::{AcceptEdits, FullAccess, Supervised};
        let mut s = hermetic();
        s.permission = FullAccess;
        s.threads = vec![
            chat(1, None, Some(AcceptEdits)),
            chat(2, Some(1), None),
            chat(3, Some(1), Some(FullAccess)),
            chat(4, Some(1), Some(Supervised)),
        ];
        let asks = |s: &Molly| [2, 3, 4].map(|id| s.asks(Some(id)));
        assert_eq!(asks(&s), [AcceptEdits, AcceptEdits, Supervised]);
        s.set_asks(Some(1), Supervised);
        assert_eq!(asks(&s), [Supervised; 3], "more care reaches the ones at work too");
        s.set_asks(Some(1), FullAccess);
        assert_eq!(asks(&s), [FullAccess, FullAccess, Supervised]);
        s.set_asks(Some(1), AcceptEdits);
        s.leave_asks(1);
        s.threads.retain(|t| t.id != 1);
        assert_eq!(asks(&s), [AcceptEdits, AcceptEdits, Supervised], "deleting it frees nothing");
    }

    /// Chats from before each had its own answer: all keep the one that held for them.
    #[test]
    fn chats_saved_before_keep_the_answer_they_had() {
        let old = r#"[{"id":1,"title":"One"},{"id":2,"title":"Two","delegated_from":1},{"id":3,"title":"Three","delegated_from":9}]"#;
        let blank = serde_json::to_value(Thread::new(1, String::new(), None)).unwrap();
        assert!(blank.get("asks").is_none(), "an older Molly reads what it always did");
        let threads: Vec<Thread> = serde_json::from_str::<Vec<serde_json::Value>>(old)
            .unwrap()
            .into_iter()
            .map(|t| {
                let mut whole = blank.clone();
                for (k, v) in t.as_object().unwrap() {
                    whole[k] = v.clone();
                }
                serde_json::from_value(whole).unwrap()
            })
            .collect();
        let mut s = hermetic();
        (s.permission, s.threads) = (Permission::AcceptEdits, threads);
        s.settle_asks();
        assert_eq!(
            s.threads.iter().map(|t| t.asks).collect::<Vec<_>>(),
            [Some(Permission::AcceptEdits), None, Some(Permission::AcceptEdits)]
        );
        s.permission = Permission::FullAccess;
        assert_eq!([1, 2, 3].map(|id| s.asks(Some(id))), [Permission::AcceptEdits; 3]);
        // What a chat was given is saved with it.
        s.set_asks(Some(2), Permission::Supervised);
        let saved: Thread = serde_json::from_value(serde_json::to_value(&s.threads[1]).unwrap()).unwrap();
        assert_eq!(saved.asks, Some(Permission::Supervised));
    }
}
