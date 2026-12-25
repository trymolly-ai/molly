//! One reusable sequence per chat. The chat owns the prompts, agent and checkpoint history.
use crate::agent::{acp::Acp, composer_drives_mode};
use crate::state::{InteractionMode, Molly, Overlay, Permission};
use crate::thread::{Choice, Control, ControlKind, Item, Prompt, Thread};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
pub enum Phase {
    #[default]
    Ready,
    Running,
    Joining,
    Review,
    Interrupted,
    Scheduled(i64),
    Complete,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Workflow {
    pub steps: Vec<String>,
    pub review: bool,
    pub interval: Option<i64>,
    pub phase: Phase,
    pub cursor: usize,
    pub completed: usize,
    pub provider: String,
    pub model: Option<String>,
    pub start: usize,
    pub children: Vec<usize>,
    /// Each failed subtask with the one the agent started to replace it.
    #[serde(skip)]
    pub replaced: Vec<(usize, usize)>,
    /// The subtasks that answered. Their chats may be deleted before the step is over.
    #[serde(skip)]
    pub answered: Vec<usize>,
    /// The agent's own Plan mode comes back once the step is over (`leave_plan_mode`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan_after: bool,
    /// The next step starts by itself once the chat is free. Never saved: after a restart the
    /// person starts it.
    #[serde(skip)]
    pub waiting: bool,
    /// Why it paused, when the chat doesn't show it after the step.
    #[serde(skip)]
    pub why: Option<&'static str>,
    /// Where the chat ended when the step last went on after being cut short (`resume_step`).
    /// What cut it short stands before this and says nothing about how the step ended.
    #[serde(skip)]
    pub resumed: usize,
}

#[derive(Default)]
pub struct Editor {
    /// The chat it edits.
    chat: Option<usize>,
    pub steps: Vec<rune::TextEdit>,
    pub review: bool,
    pub cadence: usize,
    pub error: Option<String>,
    /// What it opened with.
    opened: (Vec<String>, bool, usize),
    /// Counts added, removed and moved steps, so a control drawn before one of those can't
    /// act on whichever step has its place now.
    pub shape: u32,
    /// Takes what a field drawn before then still sends.
    spare: rune::TextEdit,
}

/// A workflow being edited, as it's saved.
#[derive(Serialize, Deserialize)]
pub(crate) struct Edits {
    chat: usize,
    steps: Vec<String>,
    review: bool,
    cadence: usize,
}

impl Edits {
    pub(crate) fn chat(&self) -> usize {
        self.chat
    }
}

impl Editor {
    fn new(chat: usize, steps: Vec<String>, review: bool, cadence: usize) -> Self {
        Editor {
            chat: Some(chat),
            steps: steps.iter().map(|p| rune::TextEdit::new(p.clone())).collect(),
            opened: (steps, review, cadence),
            review,
            cadence,
            ..Default::default()
        }
    }

    /// The chat's workflow as it's saved, or an empty first step.
    fn of(t: &Thread) -> Self {
        let Some(w) = t.workflow.as_ref().filter(|w| !w.steps.is_empty()) else {
            return Editor::new(t.id, vec![String::new()], true, 0);
        };
        let cadence = match w.interval {
            Some(3600) => 1,
            Some(86400) => 2,
            _ => 0,
        };
        Editor::new(t.id, w.steps.clone(), w.review, cadence)
    }

    /// What's written and not saved.
    pub(crate) fn edits(&self) -> Option<Edits> {
        let chat = self.chat.filter(|_| self.changed())?;
        Some(Edits {
            chat,
            steps: self.steps.iter().map(|p| p.text.clone()).collect(),
            review: self.review,
            cadence: self.cadence,
        })
    }

    /// The editor as it was left, over what `t` has saved.
    pub(crate) fn resume(t: &Thread, edits: Edits) -> Self {
        let mut e = Editor::of(t);
        e.steps = edits.steps.into_iter().map(rune::TextEdit::new).collect();
        (e.review, e.cadence) = (edits.review, edits.cadence);
        e
    }

    pub fn changed(&self) -> bool {
        self.chat.is_some()
            && ((self.review, self.cadence) != (self.opened.1, self.opened.2)
                || !self.steps.iter().map(|p| p.text.trim()).eq(self.opened.0.iter().map(|p| p.trim())))
    }

    /// Whether saving over `w` runs its finished steps again.
    pub fn starts_over(&self, w: &Workflow) -> bool {
        let steps: Vec<&str> = self.steps.iter().map(|p| p.text.trim()).collect();
        w.cursor > 0 && !w.keeps_place(&steps)
    }

    pub fn step(&mut self, shape: u32, i: usize) -> &mut rune::TextEdit {
        if shape != self.shape {
            return &mut self.spare;
        }
        self.steps.get_mut(i).unwrap_or(&mut self.spare)
    }

    pub fn add(&mut self) {
        self.steps.push(rune::TextEdit::new(""));
        self.reshaped();
    }

    pub fn remove(&mut self, shape: u32, i: usize) -> bool {
        let ok = shape == self.shape && self.steps.len() > 1 && i < self.steps.len();
        if ok {
            self.steps.remove(i);
            self.reshaped();
        }
        ok
    }

    pub fn move_up(&mut self, shape: u32, i: usize) -> bool {
        let ok = shape == self.shape && i > 0 && i < self.steps.len();
        if ok {
            self.steps.swap(i, i - 1);
            self.reshaped();
        }
        ok
    }

    fn reshaped(&mut self) {
        self.shape = self.shape.wrapping_add(1);
        self.error = None;
    }
}

/// A subtask's words, to tell whether a new one asks for all that a failed one did.
fn words(text: &str) -> std::collections::HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// Whether one of the agent's own modes only plans.
fn plans(choice: &Choice) -> bool {
    Acp::plan_or_work(std::slice::from_ref(choice), true).is_some()
}

fn in_plan_mode(mode: &Control) -> bool {
    mode.choices.iter().any(|c| c.value == mode.current && plans(c))
}

/// The agent's own mode a step works in: the one for supervised access, else the first that
/// neither plans nor says it goes on without asking.
fn work_mode(choices: &[Choice]) -> Option<String> {
    let unasked = |c: &Choice| {
        let name = format!("{} {}", c.value, c.name).to_lowercase();
        ["auto", "allow", "accept", "bypass", "full", "yolo"].iter().any(|w| name.contains(w))
    };
    let working: Vec<Choice> = choices.iter().filter(|c| !plans(c)).cloned().collect();
    Acp::permission_mode(&working, Permission::Supervised, false)
        .or_else(|| working.iter().find(|c| !unasked(c)).map(|c| c.value.clone()))
}

/// Why a step can't start.
enum Block {
    /// The chat is busy; it can start later.
    Busy(&'static str),
    /// Someone has to change something first.
    Stuck(&'static str),
}

impl Workflow {
    fn problem(&self) -> Option<&'static str> {
        if self.cursor >= self.steps.len() || self.steps.iter().any(|s| s.trim().is_empty()) {
            Some("Edit the workflow to replace the missing step.")
        } else if self.interval.is_some_and(|seconds| seconds <= 0) {
            Some("Edit the workflow to choose a repeat interval.")
        } else {
            None
        }
    }

    pub fn status(&self, use_24h: bool) -> String {
        if let Some(reason) = self.problem() {
            return reason.into();
        }
        let progress = format!("{} of {}", self.cursor + 1, self.steps.len());
        match self.phase {
            Phase::Review if self.waiting => format!("Step {progress} starts when this chat is free"),
            Phase::Scheduled(at) if at <= crate::clock::now() => "Due now · starts when this chat is free".into(),
            Phase::Ready if self.cursor > 0 => format!("Ready at step {progress}"),
            Phase::Ready => "Ready".into(),
            Phase::Joining => format!("Waiting for subagents · step {progress}"),
            Phase::Running => format!("Running step {progress}"),
            Phase::Review => format!("Review before step {progress}"),
            Phase::Interrupted => format!("Paused at step {progress}"),
            Phase::Scheduled(at) => {
                format!("Next run {}", crate::limits::when(at, crate::clock::now(), use_24h, &crate::clock::Local))
            }
            Phase::Complete => "Complete".into(),
        }
    }

    /// The finished steps stay finished while they're the same and another one follows.
    fn keeps_place<T: AsRef<str>>(&self, steps: &[T]) -> bool {
        steps.len() > self.cursor
            && self
                .steps
                .get(..self.cursor)
                .is_some_and(|done| done.iter().map(String::as_str).eq(steps[..self.cursor].iter().map(AsRef::as_ref)))
    }

    /// How often it repeats, for the list.
    pub fn repeats(&self) -> Option<String> {
        Some(match self.interval? {
            3600 => "Every hour".into(),
            86400 => "Every day".into(),
            s if s % 3600 == 0 => format!("Every {}h", s / 3600),
            s => format!("Every {} min", (s / 60).max(1)),
        })
    }

    /// Moves on after a step that finished. Returns whether another one follows by itself.
    fn finish_step(&mut self, now: i64) -> bool {
        if self.problem().is_some() {
            self.phase = Phase::Interrupted;
            return false;
        }
        if self.cursor + 1 == self.steps.len() {
            self.completed = self.completed.saturating_add(1);
            self.cursor = 0;
            self.phase = match self.interval {
                None => Phase::Complete,
                Some(seconds) => now.checked_add(seconds).map_or(Phase::Interrupted, Phase::Scheduled),
            };
            return false;
        }
        self.cursor += 1;
        self.phase = Phase::Review;
        self.waiting = !self.review;
        self.waiting
    }
}

impl Thread {
    /// Pauses a workflow that is running or about to go on. A step still waiting to be sent
    /// goes too: Retry sends it, never the person's next message.
    pub fn interrupt_workflow(&mut self) {
        if let Some(w) =
            self.workflow.as_mut().filter(|w| w.waiting || matches!(w.phase, Phase::Running | Phase::Joining))
        {
            w.phase = Phase::Interrupted;
            w.waiting = false;
            w.why = None;
            self.held.retain(|p| !p.workflow);
            if self.held.is_empty() {
                self.clear_checkpoint_failure();
            }
            self.touch();
        }
    }

    /// Why its workflow is paused, from what the chat shows after the step.
    pub fn workflow_pause(&self) -> Option<String> {
        let w = self.workflow.as_ref().filter(|w| w.phase == Phase::Interrupted && w.problem().is_none())?;
        if let Some(why) = w.why {
            return Some(why.into());
        }
        let after = match self.items.get(w.start..) {
            Some([Item::User { text, .. }, rest @ ..]) if w.steps.get(w.cursor) == Some(text) => rest,
            _ => return Some("It stopped before this step ran.".into()),
        };
        let end = after.iter().position(|i| matches!(i, Item::User { .. }));
        let turn = &after[..end.unwrap_or(after.len())];
        let said = turn.iter().rev().find_map(|i| match i {
            Item::Notice { text, error, action } => {
                Some(crate::agent::first_line(crate::trouble::plainly(text, *error, *action)).to_owned())
            }
            _ => None,
        });
        Some(said.map(|s| if s.ends_with(['.', '!', '?', '…']) { s } else { s + "." }).unwrap_or_else(|| {
            if end.is_some() {
                "You sent a message during this step, so Molly can’t tell whether it finished.".into()
            } else if turn.iter().any(|i| matches!(i, Item::Assistant { text } if !text.trim().is_empty())) {
                "It stopped before this step finished.".into()
            } else {
                "The agent didn’t reply.".into()
            }
        }))
    }

    pub fn workflow_answered(&mut self, now: i64) -> bool {
        let Some(w) = self.workflow.as_mut().filter(|w| w.phase == Phase::Running) else { return false };
        let reply = match self.items.get(w.start..) {
            Some([Item::User { text, .. }, rest @ ..]) if w.steps.get(w.cursor) == Some(text) => rest,
            _ => &[],
        };
        let lately = reply.get(w.resumed.saturating_sub(w.start.saturating_add(1))..).unwrap_or_default();
        let more = if reply.iter().any(|i| matches!(i, Item::User { .. }))
            || lately.iter().any(|i| matches!(i, Item::Notice { error: true, .. }))
            || !lately.iter().any(|i| matches!(i, Item::Assistant { text } if !text.trim().is_empty()))
        {
            w.phase = Phase::Interrupted;
            false
        } else if !w.children.is_empty() {
            w.phase = Phase::Joining;
            false
        } else {
            w.finish_step(now)
        };
        self.touch();
        more
    }
}

impl Molly {
    pub fn edit_workflow(&mut self, id: usize) {
        let Some(t) = self.threads.iter().find(|t| t.id == id && !t.archived && t.host.is_none()) else { return };
        if t.workflow.as_ref().is_some_and(|w| matches!(w.phase, Phase::Running | Phase::Joining | Phase::Scheduled(_)))
        {
            return;
        }
        let saved = Editor::of(t);
        // Closing the dialog keeps what was typed until it's saved or discarded.
        let left = std::mem::take(&mut self.workflow_editor);
        if let Some(chat) = left.chat.filter(|_| left.changed()) {
            self.workflow_drafts.insert(chat, left);
        }
        self.workflow_editor = self.workflow_drafts.remove(&id).unwrap_or(saved);
        self.overlay = Some(Overlay::EditWorkflow(id));
        // A new one is ready to write in, as a step added with "Add step" is.
        if matches!(self.workflow_editor.steps.as_slice(), [only] if only.text.is_empty()) {
            self.pending_focus = Some("workflow-step-0");
        }
    }

    /// Whether the chat's workflow has edits that aren't saved.
    pub fn workflow_unsaved(&self, id: usize) -> bool {
        self.workflow_drafts.contains_key(&id)
            || self.workflow_editor.chat == Some(id) && self.workflow_editor.changed()
    }

    pub fn discard_workflow_edits(&mut self, id: usize) {
        self.workflow_drafts.remove(&id);
        if self.workflow_editor.chat == Some(id) {
            self.workflow_editor = Editor::default();
        }
    }

    pub fn save_workflow(&mut self, id: usize) {
        let provider = self.threads.iter().find(|t| t.id == id).and_then(|t| self.turn_provider(t)).unwrap_or_default();
        let e = &mut self.workflow_editor;
        let steps: Vec<_> = e.steps.iter().map(|p| p.text.trim().to_owned()).collect();
        let Some(&interval) = [None, Some(3600), Some(86400)].get(e.cadence) else {
            e.error = Some("Choose when to repeat this workflow.".into());
            return;
        };
        if steps.is_empty() {
            e.error = Some("Add a step to this workflow.".into());
            return;
        }
        if let Some(i) = steps.iter().position(String::is_empty) {
            e.error = Some(if steps.len() == 1 {
                "Write a prompt for the first step.".into()
            } else {
                format!("Write a prompt for step {} or remove it.", i + 1)
            });
            return;
        }
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id && !t.archived && t.host.is_none()) else {
            e.error = Some("This chat is no longer available. Cancel to return to Workflows.".into());
            return;
        };
        if t.workflow.as_ref().is_some_and(|w| matches!(w.phase, Phase::Running | Phase::Joining | Phase::Scheduled(_)))
        {
            e.error = Some("Pause the workflow before editing its steps.".into());
            return;
        }
        let review = e.review;
        let old = t.workflow.take().unwrap_or_default();
        let same = old.steps == steps;
        let unchanged = same
            && old.problem().is_none()
            && (old.review, old.interval, old.provider.as_str(), &old.model) == (review, interval, provider, &t.model);
        t.workflow = Some(if unchanged {
            old
        } else {
            let cursor = if old.keeps_place(&steps) { old.cursor } else { 0 };
            let phase = match old.phase {
                Phase::Complete if same => Phase::Complete,
                Phase::Review if cursor > 0 && review => Phase::Review,
                _ => Phase::Ready,
            };
            Workflow {
                steps,
                review,
                interval,
                phase,
                cursor,
                provider: provider.to_owned(),
                model: t.model.clone(),
                completed: old.completed,
                start: old.start,
                plan_after: old.plan_after,
                ..Default::default()
            }
        });
        if !unchanged {
            t.touch();
        }
        self.discard_workflow_edits(id);
        self.overlay = Some(Overlay::Workflows);
    }

    fn step_block(&self, t: &Thread, w: &Workflow) -> Option<Block> {
        use Block::{Busy, Stuck};
        let provider = self.turn_provider(t);
        if let Some(reason) = w.problem() {
            return Some(Stuck(reason));
        }
        if !w.provider.is_empty() && provider.is_some_and(|p| p != w.provider) || t.model != w.model {
            return Some(Stuck(
                "The agent or model changed. Edit and save the workflow to use this chat’s current model.",
            ));
        }
        if provider.and_then(|p| self.provider_bin(p)).is_none() {
            return Some(Stuck(if t.provider.is_empty() {
                "No agent is ready. Install one or turn one on in Settings › Agents."
            } else {
                "Turn on this chat’s agent in Settings › Agents before running the workflow."
            }));
        }
        if self.turn_running(t.id) {
            return Some(Busy("This chat is still working. Run the step when it finishes."));
        }
        if t.has_pending_approval() {
            return Some(Busy("Answer the request in this chat before running the step."));
        }
        if !t.followups.is_empty() {
            return Some(Busy("Send or remove this chat’s queued messages before running the step."));
        }
        if !t.held.is_empty() || t.waiting_for_folder() {
            return Some(Busy("A message in this chat is still waiting. Send or cancel it before running the step."));
        }
        if t.resume_at.is_some() {
            return Some(Busy("This chat is waiting for its usage limit to reset."));
        }
        if self.delegated.contains_key(&t.id) || w.children.iter().any(|child| self.delegated.contains_key(child)) {
            return Some(Busy("Wait for this chat’s subagents to finish before running the step."));
        }
        if let Some(away) = self.chat_away(Some(t.id)) {
            return Some(Busy(away.ask()));
        }
        // A worktree that isn't there yet is made before the step is sent.
        if !t.worktree_pending
            && !self.worktree_needs_restore(t.id)
            && !t.cwd.as_ref().is_some_and(|p| std::path::Path::new(p).is_dir())
        {
            return Some(Stuck("The workflow needs its original chat folder."));
        }
        if t.control(ControlKind::Mode).is_some_and(|m| in_plan_mode(m) && work_mode(&m.choices).is_none()) {
            return Some(Stuck(
                "This chat’s agent is only planning. Choose another mode in the chat before running the workflow.",
            ));
        }
        None
    }

    /// Whether this turn is a workflow's work: a step, or a subtask one waits for. It works
    /// whatever the composer's Plan mode says; other turns follow it.
    pub(crate) fn works_for_workflow(&self, id: usize, prompt: &Prompt) -> bool {
        prompt.workflow
            || self.delegated.contains_key(&id)
                && self
                    .threads
                    .iter()
                    .filter_map(|t| t.workflow.as_ref())
                    .any(|w| matches!(w.phase, Phase::Running | Phase::Joining) && w.children.contains(&id))
    }

    /// Takes an agent with modes of its own out of Plan for a step. The others are told with
    /// each message.
    fn leave_plan_mode(&mut self, id: usize) {
        let toggled = self.mode == InteractionMode::Plan;
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else { return };
        let mode = t.control(ControlKind::Mode);
        let planning = mode.is_some_and(in_plan_mode);
        // The composer's toggle decides until the agent says what modes it has.
        let follows = toggled && (mode.is_none() || composer_drives_mode(&t.provider));
        let work = mode.filter(|_| planning).and_then(|m| Some((m.id.clone(), work_mode(&m.choices)?)));
        if let Some(w) = &mut t.workflow {
            w.plan_after |= planning || follows;
        }
        if let Some((mode, value)) = work {
            self.set_agent_control(id, &mode, &value);
        }
    }

    /// Puts the agent back in Plan after a step took it out, unless the person has chosen
    /// another mode since.
    pub(crate) fn restore_plan_mode(&mut self, id: usize) {
        let Some(t) = self.threads.iter().find(|t| t.id == id) else { return };
        if !t.workflow.as_ref().is_some_and(|w| w.plan_after && w.phase != Phase::Running) || self.turn_running(id) {
            return;
        }
        let wanted = self.mode == InteractionMode::Plan || !composer_drives_mode(&t.provider);
        let plan = t
            .control(ControlKind::Mode)
            .filter(|m| wanted && work_mode(&m.choices).as_ref() == Some(&m.current))
            .and_then(|m| Some((m.id.clone(), Acp::plan_or_work(&m.choices, true)?)));
        if let Some(w) = self.threads.iter_mut().find(|t| t.id == id).and_then(|t| t.workflow.as_mut()) {
            w.plan_after = false;
        }
        if let Some((mode, value)) = plan {
            self.set_agent_control(id, &mode, &value);
        }
    }

    /// The failed subtask of chat `id`'s step that a new one with this prompt replaces: one that
    /// had already failed by itself, whose every word the new prompt repeats, and that nothing
    /// has replaced yet. So one success never covers two failures, and neither another task nor
    /// one that was already running counts. A subtask someone stopped, archived or left to
    /// resume after its usage limit is never replaced.
    pub(crate) fn replaced_subtask(&self, id: usize, prompt: &str) -> Option<usize> {
        let w = self.threads.iter().find(|t| t.id == id)?.workflow.as_ref().filter(|w| w.phase == Phase::Running)?;
        let asked = words(prompt);
        w.children.iter().copied().find(|child| {
            !w.replaced.iter().any(|(failed, _)| failed == child)
                && self.threads.iter().find(|t| t.id == *child).is_some_and(|t| {
                    let wanted = match t.items.first() {
                        Some(Item::User { text, .. }) => words(text),
                        _ => return false,
                    };
                    !t.archived
                        && t.resume_at.is_none()
                        && matches!(&t.delegate_result, Some(Err(why)) if why != crate::delegation::STOPPED)
                        && !wanted.is_empty()
                        && wanted.is_subset(&asked)
                })
        })
    }

    /// The person's Run, Retry or Run next step.
    pub fn run_step(&mut self, id: usize) {
        if let Some(Block::Busy(reason)) = self.start_step(id, false) {
            self.notify(reason);
        }
    }

    /// Picks a step up that something outside it cut short. The agent goes on from there if it
    /// had begun, so nothing it did happens twice.
    pub(crate) fn resume_step(&mut self, id: usize) {
        if let Some(Block::Busy(reason)) = self.start_step(id, true) {
            self.notify(reason);
        }
    }

    /// Starts the current step, or with `again` picks up the one that is there. One that can't start
    /// pauses the workflow, unless the chat is only busy: then nothing changes and it can start later.
    fn start_step(&mut self, id: usize, again: bool) -> Option<Block> {
        let t = self.threads.iter().find(|t| t.id == id && !t.archived && t.host.is_none())?;
        let w = t.workflow.as_ref().filter(|w| !matches!(w.phase, Phase::Running | Phase::Joining))?;
        let blocked = self.step_block(t, w);
        let provider = self.turn_provider(t);
        let t = self.threads.iter_mut().find(|t| t.id == id).unwrap();
        let w = t.workflow.as_mut().unwrap();
        match blocked {
            Some(Block::Busy(_)) => return blocked,
            Some(Block::Stuck(reason)) => {
                w.phase = Phase::Interrupted;
                w.waiting = false;
                w.why = Some(reason);
                t.notice(reason, false);
                self.notify_chat(id, "needs attention before its workflow can run");
                return blocked;
            }
            None => {}
        }
        if let Some(provider) = provider.filter(|_| w.provider.is_empty()) {
            w.provider = provider.to_owned();
        }
        w.waiting = false;
        w.why = None;
        w.phase = Phase::Running;
        w.resumed = t.items.len();
        let messages = t.items.iter().filter(|item| matches!(item, Item::User { .. })).count();
        let step = w.steps[w.cursor].clone();
        let since = match t.items.get(w.start..) {
            Some([Item::User { text, .. }, rest @ ..])
                if again && *text == step && !rest.iter().any(|i| matches!(i, Item::User { .. })) =>
            {
                Some(rest)
            }
            _ => None,
        };
        // The step's own message stands, with its checkpoint, however often it is tried.
        let (text, ordinal) = if let Some(since) = since {
            let begun = since.iter().any(|i| matches!(i, Item::Assistant { .. } | Item::Tool { .. }));
            (if begun { crate::limits::FOLLOW_UP.to_owned() } else { step }, messages - 1)
        } else {
            w.start = t.items.len();
            w.children.clear();
            w.replaced.clear();
            w.answered.clear();
            t.push(Item::User { text: step.clone(), attachments: vec![], context: vec![], checkpoint: None });
            (step, messages)
        };
        self.unsettle(id);
        let mut prompt = Prompt::new(text, vec![]);
        prompt.workflow = true;
        prompt.checkpoint_message = Some(ordinal);
        prompt.access = Some((Permission::Supervised, false));
        self.leave_plan_mode(id);
        self.dispatch_turn(id, prompt);
        None
    }

    /// Goes on with the next automatic step, now or once the chat is free.
    pub(crate) fn continue_workflow(&mut self, id: usize) {
        self.start_step(id, false);
    }

    pub fn settle_workflow_children(&mut self, id: usize) {
        let Some(parent) = self.threads.iter().find(|t| t.id == id && !t.archived) else { return };
        let Some(w) = parent.workflow.as_ref().filter(|w| w.phase == Phase::Joining) else { return };
        if w.children.iter().any(|child| self.delegated.contains_key(child)) {
            return;
        }
        // A replacement always starts after what it replaces, so this ends.
        let successful = w.children.iter().all(|&child| {
            let mut last = child;
            while let Some(&(_, next)) = w.replaced.iter().find(|(failed, _)| *failed == last) {
                last = next;
            }
            match self.threads.iter().find(|t| t.id == last) {
                Some(t) => t.delegated_from == Some(id) && matches!(t.delegate_result, Some(Ok(_))),
                None => w.answered.contains(&last),
            }
        });
        let parent = self.threads.iter_mut().find(|t| t.id == id).unwrap();
        if !successful {
            parent.interrupt_workflow();
            parent.notice("A subagent didn’t finish its part of this step. Look at its chat before you retry.", false);
            self.notify_chat(id, "has a paused workflow");
            return;
        }
        let more = parent.workflow.as_mut().unwrap().finish_step(crate::clock::now());
        parent.touch();
        if more {
            self.continue_workflow(id);
        } else {
            self.notify_chat(id, "finished a workflow step");
        }
    }

    pub fn stop_workflow(&mut self, id: usize) {
        let Some(w) = self.threads.iter().find(|t| t.id == id).and_then(|t| t.workflow.as_ref()) else { return };
        let children = w.children.clone();
        self.stop_turn(id);
        for child in children {
            if self.delegated.contains_key(&child) {
                self.stop_turn(child);
            }
        }
    }

    /// When the next schedule after `now` comes due.
    pub fn next_workflow(&self, now: i64) -> Option<i64> {
        self.threads
            .iter()
            .filter(|t| !t.archived && t.host.is_none())
            .filter_map(|t| match t.workflow.as_ref()?.phase {
                Phase::Scheduled(at) if at > now => Some(at),
                _ => None,
            })
            .min()
    }

    /// A step that is due or next still waits for its chat to be free.
    pub fn workflow_waits(&self, now: i64) -> bool {
        self.threads
            .iter()
            .filter(|t| !t.archived && t.host.is_none())
            .filter_map(|t| t.workflow.as_ref())
            .any(|w| w.waiting || matches!(w.phase, Phase::Scheduled(at) if at <= now))
    }

    /// `workflows_due`, once the computer has settled: a step that fails because it only just
    /// woke pauses its workflow until someone looks. Asked after `resume_tick`, which notices.
    pub fn workflow_tick(&mut self, now: i64) -> bool {
        now >= self.resume_clock.1 && self.workflows_due(now)
    }

    /// When to look again at a step that waits.
    pub fn next_workflow_look(&self, now: i64) -> i64 {
        if now < self.resume_clock.1 { self.resume_clock.1 } else { now + 30 }
    }

    /// Starts every step that is due, or next and automatic, in a chat that is free. Returns
    /// whether any workflow changed.
    pub fn workflows_due(&mut self, now: i64) -> bool {
        let ids: Vec<_> = self
            .threads
            .iter()
            .filter(|t| {
                !t.archived
                    && t.host.is_none()
                    && t.workflow.as_ref().is_some_and(|w| {
                        (w.waiting || matches!(w.phase, Phase::Scheduled(at) if at <= now))
                            // Asked here, a busy chat costs no lookups through every chat.
                            && !matches!(self.step_block(t, w), Some(Block::Busy(_)))
                    })
            })
            .map(|t| t.id)
            .collect();
        let mut changed = false;
        for id in ids {
            changed |= !matches!(self.start_step(id, false), Some(Block::Busy(_)));
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn only_the_recorded_turn_can_complete_once(
            start in prop_oneof![0usize..4, Just(usize::MAX)],
            cursor in prop_oneof![0usize..3, Just(usize::MAX)],
            matching in any::<bool>(), extra_user in any::<bool>(), error in any::<bool>(),
            empty in any::<bool>(), restart in any::<bool>(),
            completed in prop_oneof![any::<usize>(), Just(usize::MAX)],
            now in prop_oneof![any::<i64>(), Just(i64::MAX)],
            seconds in prop_oneof![any::<i64>(), Just(0i64), Just(3600i64)]
        ) {
            let mut t = Thread::new(1, String::new(), None);
            t.workflow = Some(Workflow {
                steps: vec!["check".into()], review: false, interval: Some(seconds),
                phase: Phase::Running, cursor, completed, provider: String::new(),
                model: None, start, ..Default::default()
            });
            let user = |s: &str| Item::User { text: s.into(), attachments: vec![], context: vec![], checkpoint: None };
            t.push(user(if matching { "check" } else { "other" }));
            t.push(Item::Assistant { text: if empty { "  " } else { "done" }.into() });
            if extra_user { t.push(user("other")); }
            if error { t.notice("failed", true); }
            if restart { t.interrupt_workflow(); }
            for _ in 0..2 { prop_assert!(!t.workflow_answered(now)); }
            let w = t.workflow.unwrap();
            let success = start == 0 && cursor == 0 && matching && !extra_user && !error && !empty && !restart && seconds > 0;
            let due = i128::from(now) + i128::from(seconds);
            let scheduled = success && due <= i128::from(i64::MAX);
            prop_assert_eq!(w.phase, if scheduled { Phase::Scheduled(due as i64) } else { Phase::Interrupted });
            prop_assert_eq!(w.completed, completed.saturating_add(usize::from(success)));
            prop_assert!(!w.status(false).is_empty());
        }
    }
}
