//! The calling thread owns its tasks, independent of which window or project is visible.
use serde_json::{Value, json};

use crate::browser_agent::Call;
use crate::state::Molly;
use crate::thread::{Attachment, Item, NoticeAction, Prompt, ShownKind, Thread, ThreadStatus, title_from_prompt};

/// Files one message carries, and the most text `chat_send` takes.
const MAX_FILES: usize = 8;
const SEND_TEXT_MAX: usize = 4_000;

/// The pictures and files a child showed while it worked on one answer: the items after the
/// message that started it, up to the next message.
pub(crate) fn child_files(items: &[Item], answer: usize) -> Vec<String> {
    let at = answer.min(items.len());
    let start = items[..at].iter().rposition(|i| matches!(i, Item::User { .. })).map_or(0, |p| p + 1);
    let end = items[at..].iter().position(|i| matches!(i, Item::User { .. })).map_or(items.len(), |p| at + p);
    items[start..end]
        .iter()
        .filter_map(|i| match i {
            Item::Shown { what: ShownKind::Image | ShownKind::File, target, .. } => Some(target.clone()),
            _ => None,
        })
        .collect()
}

/// A child's answer, with the paths of what it showed and where the work it did is.
fn with_work(mut reply: Value, t: &Thread, answer: usize) -> Value {
    let files = child_files(&t.items, answer);
    if !files.is_empty() {
        reply["files"] = json!(files);
    }
    if let Some(place) = own_copy(t) {
        reply["changes"] = json!(place);
    }
    reply
}

/// Where the work of a child with its own copy of the project is. The chat that asked for it
/// works somewhere else and sees none of it.
fn own_copy(t: &Thread) -> Option<String> {
    let branch = t.worktree_branch.as_deref()?;
    match t.cwd.as_deref().filter(|_| !t.worktree_parked) {
        Some(folder) => Some(format!(
            "Any it made are in its own copy only: {folder}, on branch {branch}. What it didn’t commit is on no branch."
        )),
        None => Some(format!("Any it made are on branch {branch} only.")),
    }
}

/// What a chat said last, when its last turn ended with that.
fn last_answer(items: &[Item]) -> Option<(usize, &str)> {
    let (at, text) = items
        .iter()
        .enumerate()
        .rev()
        .take_while(|(_, i)| !matches!(i, Item::User { .. } | Item::Notice { .. }))
        .find_map(|(at, i)| match i {
            Item::Assistant { text } if !text.trim().is_empty() => Some((at, text.as_str())),
            _ => None,
        })?;
    Some((at, text))
}

/// What a task came to when it was last asked to go on, after its answer at `first`.
enum Later<'a> {
    Said(usize, &'a str),
    /// It broke off, and why.
    CutShort(&'a str),
    Nothing,
}

/// `None` when nobody asked it anything since its first answer.
fn later(items: &[Item], first: usize) -> Option<Later<'_>> {
    let asked = items.iter().rposition(|i| matches!(i, Item::User { .. })).filter(|at| *at > first)?;
    for (at, item) in items.iter().enumerate().skip(asked + 1).rev() {
        match item {
            Item::Notice { text, error, action }
                if *error
                    || text == "Stopped"
                    || matches!(action, Some(NoticeAction::SendAgain | NoticeAction::CancelResume { .. })) =>
            {
                return Some(Later::CutShort(text));
            }
            Item::SignIn { done: false, .. } => return Some(Later::CutShort("The user has to sign in to its agent.")),
            Item::Assistant { text } if !text.trim().is_empty() => return Some(Later::Said(at, text)),
            _ => {}
        }
    }
    Some(Later::Nothing)
}

/// Why a task that had answered didn't finish what it was asked afterwards.
fn cut_short(t: &Thread) -> Option<&str> {
    let Some(Ok(first)) = t.delegate_result else { return None };
    match later(&t.items, first)? {
        Later::CutShort(why) => Some(why),
        _ => None,
    }
}

/// Child chats one chat may have running at once.
const MAX_CHILDREN: usize = 4;
/// Why a task someone stopped has no answer, in the words `agent` gives `cancel_delegate`.
pub(crate) const STOPPED: &str = "The subagent was stopped.";
/// What an agent hears that asks another chat for work after Stop.
const STOPPING: &str = "The user stopped this chat, so nothing more is started from it.";
/// Why a task has no answer when its turn ended well.
const NO_ANSWER: &str = "The subagent finished without an answer.";
/// Models listed per agent before "and N more".
const MODELS_SHOWN: usize = 12;

impl Molly {
    /// Enabled agents with each model's id, name and reasoning levels, as short lines.
    fn agents_text(&self, thread: usize) -> String {
        let here = self.threads.iter().find(|t| t.id == thread).map(|t| t.provider.as_str()).unwrap_or_default();
        let mut lines = Vec::new();
        for p in crate::agent::PROVIDERS.iter().filter(|p| self.provider_bin(p.id).is_some()) {
            let mark = if p.id == here { " (this chat)" } else { "" };
            let models: Vec<_> = self.models.iter().filter(|m| m.provider == p.id && !m.auto).collect();
            if models.is_empty() {
                lines.push(format!("{}{mark}: its models aren't listed yet, so leave model and effort out.", p.id));
                continue;
            }
            lines.push(format!("{}{mark}:", p.id));
            // Models that take the same levels share one line.
            let levels: Vec<String> = models.iter().map(|m| self.model_efforts(m).join("/")).collect();
            let shared = levels.windows(2).all(|w| w[0] == w[1]).then(|| levels[0].clone());
            if let Some(shared) = shared.as_ref().filter(|s| !s.is_empty()) {
                lines.push(format!("  levels {shared}"));
            }
            for (m, own) in models.iter().zip(&levels).take(MODELS_SHOWN) {
                let levels =
                    if shared.is_some() || own.is_empty() { String::new() } else { format!(" · levels {own}") };
                let default = m.default_effort.as_deref().map(|d| format!(" (default {d})")).unwrap_or_default();
                lines.push(format!("  {} · {}{levels}{default}", m.id, m.name));
            }
            if models.len() > MODELS_SHOWN {
                lines.push(format!("  and {} more", models.len() - MODELS_SHOWN));
            }
        }
        if lines.is_empty() { "No coding agent is enabled.".into() } else { lines.join("\n") }
    }

    /// The reasoning levels a model takes; with none given, the agent's own pick.
    fn levels_for(&self, provider: &str, model: Option<&crate::agent::models::ModelOption>) -> Vec<String> {
        match model.or_else(|| self.models.iter().find(|m| m.auto && m.provider == provider)) {
            Some(m) => self.model_efforts(m),
            None => crate::agent::models::provider_efforts(provider),
        }
    }

    /// An error for a model the agent doesn't have: the closest ones it does, so a wrong guess
    /// is fixed in one more call and not a search of the whole catalogue.
    fn unknown_model(&self, want: &str, provider: &str) -> String {
        let all: Vec<_> = self.models.iter().filter(|m| m.provider == provider && !m.auto).collect();
        if all.is_empty() {
            return format!(
                "No model called '{want}'. {provider} hasn't listed its models yet, so leave model out for its default."
            );
        }
        let lower = want.to_ascii_lowercase();
        let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 3).collect();
        let mut near: Vec<(usize, &str)> = all
            .iter()
            .map(|m| {
                let hay = format!("{} {}", m.id, m.name).to_ascii_lowercase();
                (words.iter().filter(|w| hay.contains(**w)).count(), m.id.as_str())
            })
            .filter(|(n, _)| *n > 0)
            .collect();
        near.sort_by_key(|n| std::cmp::Reverse(n.0));
        let (label, ids): (&str, Vec<&str>) = if near.is_empty() {
            ("Its models", all.iter().take(MODELS_SHOWN).map(|m| m.id.as_str()).collect())
        } else {
            ("Closest", near.iter().take(3).map(|(_, id)| *id).collect())
        };
        let more = if all.len() > ids.len() {
            format!(" {} models in all; list_agents shows the first {MODELS_SHOWN}.", all.len())
        } else {
            String::new()
        };
        format!("No model called '{want}' for {provider}. {label}: {}.{more} Pick one that exists.", ids.join(", "))
    }

    /// A reasoning level the model takes, or an error naming the ones it does. Never swapped
    /// for the nearest level: a wrong guess should come back to the one who made it.
    fn checked_effort(
        &self,
        asked: Option<&Value>,
        provider: &str,
        model: Option<&crate::agent::models::ModelOption>,
    ) -> Result<Option<String>, String> {
        let want = match asked {
            None | Some(Value::Null) => return Ok(None),
            Some(v) => v.as_str().unwrap_or_default().trim().to_ascii_lowercase(),
        };
        let levels = self.levels_for(provider, model);
        if levels.iter().any(|l| l.eq_ignore_ascii_case(&want)) {
            return Ok(Some(want));
        }
        let name = model.map_or_else(|| format!("{provider}'s default model"), |m| m.id.clone());
        if levels.is_empty() {
            return Err(format!("'{want}' isn't a reasoning level advertised for {name}. Leave effort out."));
        }
        Err(format!(
            "'{want}' isn't a reasoning level for {name}. It takes: {}. Pass one of those, or leave effort out.",
            levels.join(", ")
        ))
    }

    /// The files a call names, as attachments: each must be a file Molly can read. Relative paths
    /// sit in `cwd`.
    pub(crate) fn attachments_arg(&self, asked: Option<&Value>, cwd: Option<&str>) -> Result<Vec<Attachment>, String> {
        let Some(v) = asked.filter(|v| !v.is_null()) else { return Ok(Vec::new()) };
        let list = v.as_array().ok_or("files must be a list of paths.")?;
        if list.len() > MAX_FILES {
            return Err(format!("Send at most {MAX_FILES} files at a time."));
        }
        list.iter()
            .map(|p| {
                let raw = p.as_str().unwrap_or_default();
                Attachment::from_path(&crate::shown::resolve(raw, cwd))
                    .ok_or_else(|| format!("{raw} isn't a file Molly can send."))
            })
            .collect()
    }

    /// `chat_send`: a message, with files, into another chat. A chat the sender started takes it
    /// at once; any other waits on a card in the sender's chat that says what would go where.
    pub(crate) fn ask_chat_send(&mut self, call: Call) {
        let from = call.thread;
        let Some(sender) = self.threads.iter().find(|t| t.id == from) else {
            return call.answer(Err("That chat is gone.".into()));
        };
        if sender.delegated_from.is_some() {
            return call.answer(Err(
                "This chat was started by another chat: answer it, and show the files it should have.".into(),
            ));
        }
        let cwd = self.chat_folder_path(from);
        let to = call.args.get("chat").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok());
        let Some(target) = to.and_then(|id| self.threads.iter().find(|t| t.id == id && !t.archived)) else {
            return call.answer(Err("No such chat. Use an id from chats.".into()));
        };
        if target.id == from {
            return call.answer(Err("That's this chat.".into()));
        }
        if target.host.is_some() || target.remote.is_some() {
            return call.answer(Err("That chat runs on another machine.".into()));
        }
        let text = call.args.get("text").and_then(Value::as_str).unwrap_or_default().trim().to_owned();
        if text.chars().count() > SEND_TEXT_MAX {
            return call.answer(Err(format!("That is too long to send ({SEND_TEXT_MAX} characters at most).")));
        }
        let files = match self.attachments_arg(call.args.get("files"), cwd.as_deref()) {
            Ok(files) => files,
            Err(why) => return call.answer(Err(why)),
        };
        if text.is_empty() && files.is_empty() {
            return call.answer(Err("Give some text or files to send.".into()));
        }
        let (to, title) = (target.id, target.title.clone());
        if target.delegated_from == Some(from) || self.never_asks(from) {
            let result = self.deliver_chat_message(from, to, text, files);
            return call.answer(result.map(|t| json!({ "text": t })));
        }
        self.browser_agent.send_seq += 1;
        let request_id = format!("send-{}", self.browser_agent.send_seq);
        let mut detail = format!("To “{title}”: {}", crate::workspace_agent::visible_text(&text, "\n"));
        for file in &files {
            detail.push_str(&format!("\nFile: {}", file.path));
        }
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == from) {
            t.push(Item::Approval {
                request_id: request_id.clone(),
                tool: "Chat message".into(),
                summary: "Send to another chat".into(),
                detail,
                state: crate::thread::ApprovalState::Pending,
                options: vec![
                    crate::thread::ApprovalOption::new("allow", "Send it", crate::thread::OptionKind::AllowOnce),
                    crate::thread::ApprovalOption::new("deny", "Don't send it", crate::thread::OptionKind::RejectOnce),
                ],
                diffs: Vec::new(),
                choice: None,
            });
        }
        self.browser_agent.sends.push(crate::workspace_agent::PendingSend::new(
            request_id,
            call,
            crate::workspace_agent::SendKind::Chat { to, text, files },
        ));
    }

    /// Puts a message from one chat into another, as that chat's next message: it starts a turn
    /// there, or waits its turn when the chat is busy. The message says whose it is.
    pub(crate) fn deliver_chat_message(
        &mut self,
        from: usize,
        to: usize,
        text: String,
        files: Vec<Attachment>,
    ) -> Result<String, String> {
        let sender = self.threads.iter().find(|t| t.id == from);
        if sender.is_some_and(|t| t.stopping) {
            return Err(STOPPING.into());
        }
        let from_title = sender.map(|t| t.title.clone()).unwrap_or_default();
        let Some(target) = self.threads.iter().find(|t| t.id == to && !t.archived) else {
            return Err("That chat is gone.".into());
        };
        let to_title = target.title.clone();
        let body = if text.is_empty() {
            format!("From the chat “{from_title}”: files for you.")
        } else {
            format!("From the chat “{from_title}”:\n{text}")
        };
        if self.turn_running(to) {
            self.enqueue_draft(
                to,
                crate::drafts::Draft { thread: Some(to), text: body, attachments: files, ..Default::default() },
            );
            Ok(format!("Queued for “{to_title}”: it's busy, so it reads this when it's done."))
        } else {
            self.send_to_chat(to, body, files, Vec::new());
            Ok(format!("Sent to “{to_title}”. It's working on it; chats shows its status."))
        }
    }

    /// `chat_set`: this chat's model and reasoning, from its next message on. Nothing to change
    /// reads back the current ones.
    pub(crate) fn agent_chat_set(&mut self, call: Call) {
        let Some(t) = self.threads.iter().find(|t| t.id == call.thread) else {
            return call.answer(Err("That chat is gone.".into()));
        };
        if t.host.is_some() {
            return call.answer(Err("This chat runs on another machine. Change its model from the composer.".into()));
        }
        let provider = t.provider.clone();
        let current = self.thread_model(t);
        let model = match call.args.get("model") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let want = v.as_str().unwrap_or_default().trim();
                let hit = self.models.iter().find(|m| {
                    !m.auto
                        && m.provider == provider
                        && (m.id.eq_ignore_ascii_case(want) || m.name.eq_ignore_ascii_case(want))
                });
                match hit {
                    Some(m) => Some(m),
                    None => {
                        let why = format!(
                            "{} To use another agent, start a child chat with delegate_task.",
                            self.unknown_model(want, &provider)
                        );
                        return call.answer(Err(why));
                    }
                }
            }
        };
        let effort = match self.checked_effort(call.args.get("effort"), &provider, model.or(current)) {
            Ok(level) => level,
            Err(why) => return call.answer(Err(why)),
        };
        let name = |m: Option<&crate::agent::models::ModelOption>| {
            m.map_or_else(|| "the agent's default model".to_owned(), |m| m.id.clone())
        };
        if model.is_none() && effort.is_none() {
            // A running ACP session's own controls say what it runs with right now.
            let live = |kind| t.controls.iter().find(|c| c.kind == kind).map(|c| c.current.clone());
            let level = live(crate::thread::ControlKind::Effort)
                .or_else(|| t.effort.clone())
                .unwrap_or_else(|| self.turn_effort());
            let on = live(crate::thread::ControlKind::Model).unwrap_or_else(|| name(current));
            return call.answer(Ok(json!({ "text": format!("{provider} on {on}, reasoning {level}.") })));
        }
        let chosen = model.map(|m| m.id.clone());
        let said = format!(
            "{} · reasoning {}",
            name(model.or(current)),
            effort.clone().or_else(|| t.effort.clone()).unwrap_or_else(|| self.turn_effort())
        );
        let thread = call.thread;
        let pending_model = chosen.as_deref().is_some_and(|id| self.queue_live_model(thread, id));
        // An ACP agent keeps its model and reasoning in the running session's own controls.
        let mut live = Vec::new();
        if let Some(t) = self.threads.iter().find(|t| t.id == thread) {
            for c in &t.controls {
                let want = match c.kind {
                    crate::thread::ControlKind::Effort => effort.as_deref(),
                    crate::thread::ControlKind::Model if !pending_model => chosen.as_deref(),
                    _ => None,
                };
                if let Some(choice) = want.and_then(|w| c.choices.iter().find(|ch| ch.value.eq_ignore_ascii_case(w))) {
                    live.push((c.id.clone(), choice.value.clone()));
                }
            }
        }
        for (id, value) in live {
            self.set_agent_control(thread, &id, &value);
        }
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread) {
            if chosen.is_some() && !pending_model {
                t.model = chosen;
            }
            if effort.is_some() {
                t.effort = effort;
            }
            if !pending_model {
                t.notice(format!("Set to {said} for the next message."), false);
            }
            t.touch();
        }
        let text = if pending_model {
            format!("Requested {said}. The model change is waiting for the agent to confirm it.")
        } else {
            format!("Done. The next message runs on {said}. This turn is unchanged.")
        };
        call.answer(Ok(json!({ "text": text })));
    }

    pub fn start_delegate(&mut self, call: Call) {
        if call.tool == "list_agents" {
            let text = self.agents_text(call.thread);
            return call.answer(Ok(json!({ "text": text })));
        }
        if call.tool != "delegate_task" {
            self.manage_delegate(call);
            return;
        }
        let prompt = call.args["prompt"].as_str().unwrap_or_default().trim().to_owned();
        if prompt.is_empty() {
            return call.answer(Err("delegate_task needs a prompt.".into()));
        }
        let Some(parent) = self.threads.iter().find(|t| t.id == call.thread && !t.archived) else {
            return call.answer(Err("The calling chat is no longer available.".into()));
        };
        if parent.stopping {
            return call.answer(Err(STOPPING.into()));
        }
        if parent.delegated_from.is_some() {
            return call.answer(Err(
                "This chat was started by another chat, so it can't start chats of its own. Do the work here.".into(),
            ));
        }
        let live = self
            .threads
            .iter()
            .filter(|c| c.delegated_from == Some(parent.id) && self.delegated.contains_key(&c.id))
            .count();
        if live >= MAX_CHILDREN {
            return call.answer(Err(format!(
                "{live} child chats are still running. task_wait for one, or task_cancel one, before starting another."
            )));
        }
        let background = match call.args.get("mode").map(|v| v.as_str().unwrap_or_default()) {
            None | Some("wait") => false,
            Some("async") => true,
            _ => return call.answer(Err("Choose wait or async.".into())),
        };
        let isolated = match call.args.get("isolation").map(|v| v.as_str().unwrap_or_default()) {
            None => parent.in_worktree(),
            Some("shared") if !parent.in_worktree() => false,
            Some("shared") => return call.answer(Err("A worktree chat requires an isolated child.".into())),
            Some("worktree") => true,
            _ => return call.answer(Err("Choose shared or worktree.".into())),
        };
        let access = parent.turn_access;
        let project = parent.project;
        let cwd = parent.cwd.clone().or_else(|| self.chat_folder(parent.id));
        let Some(dir) = cwd.filter(|d| std::path::Path::new(d).is_dir()) else {
            return call.answer(Err("The calling chat’s folder is unavailable.".into()));
        };
        if parent.host.is_some() || (isolated && project.is_none()) {
            return call.answer(Err("This task needs a local project.".into()));
        }
        let providers = crate::agent::PROVIDERS;
        let enabled = || {
            providers.iter().filter(|p| self.provider_bin(p.id).is_some()).map(|p| p.id).collect::<Vec<_>>().join(", ")
        };
        let requested = match call.args.get("agent") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let name = value.as_str().unwrap_or_default().trim();
                let Some(p) =
                    providers.iter().find(|p| p.id == name.to_ascii_lowercase() || p.name.eq_ignore_ascii_case(name))
                else {
                    let why = format!("Unknown agent '{name}'. Enabled: {}. See list_agents.", enabled());
                    return call.answer(Err(why));
                };
                Some(p.id)
            }
        };
        let model = match call.args.get("model") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let want = value.as_str().unwrap_or_default().trim();
                let hits: Vec<_> = self
                    .models
                    .iter()
                    .filter(|m| {
                        !m.auto
                            && requested.is_none_or(|p| p == m.provider)
                            && (m.id.eq_ignore_ascii_case(want) || m.name.eq_ignore_ascii_case(want))
                    })
                    .collect();
                let Some(m) = hits.first().copied() else {
                    let owner = requested
                        .or_else(|| providers.iter().find(|p| p.id == parent.provider).map(|p| p.id))
                        .or_else(|| self.default_provider())
                        .unwrap_or_default();
                    let why = self.unknown_model(want, owner);
                    return call.answer(Err(why));
                };
                if hits.iter().any(|other| other.provider != m.provider) {
                    let why = format!("Several agents offer '{want}'. Say which with agent.");
                    return call.answer(Err(why));
                }
                Some(m)
            }
        };
        let provider = requested
            .or_else(|| model.map(|m| m.provider))
            .or_else(|| providers.iter().find(|p| p.id == parent.provider).map(|p| p.id))
            .or_else(|| self.default_provider());
        let Some(provider) = provider.filter(|p| self.provider_bin(p).is_some()) else {
            return call.answer(Err(format!("That coding agent isn't available. Enabled: {}.", enabled())));
        };
        let effort = match self.checked_effort(call.args.get("effort"), provider, model) {
            Ok(level) => level,
            Err(why) => return call.answer(Err(why)),
        };
        let plan = call.args.get("plan").and_then(Value::as_bool).unwrap_or(false);
        let parent_folder = parent.cwd.clone().or_else(|| self.chat_folder(parent.id));
        let files = match self.attachments_arg(call.args.get("files"), parent_folder.as_deref()) {
            Ok(files) => files,
            Err(why) => return call.answer(Err(why)),
        };
        let parent_id = parent.id;
        let account = parent.account.clone().filter(|_| parent.provider == provider);
        let model_name = model.map(|m| m.id.clone());
        let selected = model.filter(|m| !m.auto).map(|m| m.id.clone());
        let id = self.allocate_chat_id();
        let mut t = Thread::new(id, title_from_prompt(&prompt), project);
        t.provider = provider.to_owned();
        t.account = account;
        t.model = selected;
        t.effort = effort.clone();
        t.delegated_from = Some(parent_id);
        t.only_its_task = true;
        t.push(Item::User { text: prompt.clone(), attachments: files.clone(), context: vec![], checkpoint: None });
        // What the person allowed for this chat covers the chats it starts, so a child never waits
        // on a card nobody sees.
        self.browser_agent.inherit(parent_id, id);
        let isolated_repo = if isolated {
            t.preparing = Some("Making its own copy".into());
            Some(dir)
        } else {
            t.cwd = Some(dir);
            None
        };
        let replaces = self.replaced_subtask(call.thread, &prompt);
        if let Some(w) = self.threads.iter_mut().find(|t| t.id == call.thread).and_then(|t| t.workflow.as_mut())
            && w.phase == crate::workflow::Phase::Running
        {
            w.children.push(id);
            w.replaced.extend(replaces.map(|failed| (failed, id)));
        }
        self.threads.insert(0, t);
        let waiters = self.delegated.entry(id).or_default();
        if background {
            call.answer(Ok(json!({"taskId":id, "status":"accepted", "agent":provider, "model":model_name, "effort":effort, "plan":plan, "isolated":isolated})));
        } else {
            waiters.push(call);
        }
        let mut prompt = Prompt::new(prompt, files);
        prompt.checkpoint_message = Some(0);
        // A child can be made more careful than its parent, never less.
        prompt.access = match (access, plan) {
            (access, false) => access,
            (Some((permission, _)), true) => Some((permission, true)),
            (None, true) => Some((self.asks(Some(id)), true)),
        };
        self.dispatch_turn(id, prompt);
        if let Some(repo) = isolated_repo {
            self.start_worktree_job(id, Some(repo));
        }
    }

    fn manage_delegate(&mut self, call: Call) {
        let id = call.args["taskId"].as_u64().and_then(|n| usize::try_from(n).ok());
        let Some(t) = self.threads.iter().find(|t| Some(t.id) == id && t.delegated_from == Some(call.thread)) else {
            return call.answer(Err("No such task in this chat.".into()));
        };
        let id = t.id;
        // Asked to go on, it works without anyone waiting for it.
        if self.turn_running(id) {
            self.delegated.entry(id).or_default();
        }
        let Some(t) = self.threads.iter().find(|t| t.id == id) else { return };
        let Some(waiters) = self.delegated.get_mut(&id) else {
            let waits = call.tool == "task_wait";
            let answer = |index: usize| match t.items.get(index) {
                Some(Item::Assistant { text }) if waits => Some(with_work(json!({"taskId":id,"text":text}), t, index)),
                Some(Item::Assistant { text }) => {
                    Some(with_work(json!({"taskId":id,"status":"completed","answer":text}), t, index))
                }
                _ => None,
            };
            let last = last_answer(&t.items);
            let result = match (&t.delegate_result, last) {
                (Some(Ok(first)), last) => match answer(*first) {
                    Some(mut said) => {
                        match later(&t.items, *first) {
                            Some(Later::Said(at, text)) => {
                                said["later"] = with_work(json!({ "text": text }), t, at);
                            }
                            Some(Later::CutShort(why)) => {
                                said["later"] = json!({ "status": "failed", "reason": self.failure(id, why) });
                            }
                            Some(Later::Nothing) => {
                                said["later"] = json!({ "status": "finished", "reason": NO_ANSWER });
                            }
                            None => {
                                if let Some((at, text)) = last.filter(|(at, _)| at > first) {
                                    said["later"] = with_work(json!({ "text": text }), t, at);
                                }
                            }
                        }
                        Ok(said)
                    }
                    None => Err("The original task reply is unavailable.".into()),
                },
                // Cut short, and then somebody had it finish.
                (_, Some((at, _))) => answer(at).ok_or_else(|| "The task’s reply is unavailable.".into()),
                (Some(Err(why)), None) => Ok(json!({"taskId":id,"status":"failed","reason":self.failure(id, why)})),
                (None, None) => Ok(with_work(json!({"taskId":id,"status":"interrupted"}), t, t.items.len())),
            };
            return call.answer(result);
        };
        match call.tool.as_str() {
            "task_wait" => waiters.push(call),
            "task_cancel" => {
                self.stop_turn(id);
                call.answer(Ok(json!({"taskId":id,"status":"stop_requested"})));
            }
            _ => {
                let status = if t.has_pending_approval() || t.status == crate::state::ThreadStatus::Waiting {
                    "waiting"
                } else if t.preparing.is_some() {
                    "preparing"
                } else {
                    "running"
                };
                call.answer(Ok(json!({"taskId":id,"status":status,"agent":t.provider,"branch":t.worktree_branch})));
            }
        }
    }

    /// The tasks a chat's agent started in its last turn, when that turn broke off. An agent that
    /// was waiting for them never heard their ids, and would do it all again.
    pub(crate) fn left_tasks(&self, t: &Thread) -> Option<String> {
        let turn = crate::handoff::broken_turn(t)?;
        let started =
            turn.iter().filter(|i| matches!(i, Item::Tool { name, .. } if name.contains("delegate_task"))).count();
        let mut tasks: Vec<&Thread> = self.threads.iter().filter(|c| c.delegated_from == Some(t.id)).collect();
        tasks.sort_by_key(|c| std::cmp::Reverse(c.id));
        tasks.truncate(started);
        if tasks.is_empty() {
            return None;
        }
        let mut out = "[Your last turn broke off after you had started these tasks. They keep what they did, so don’t start them again unless it says so:".to_owned();
        for c in tasks.iter().rev() {
            let state = if self.turn_running(c.id) {
                "running"
            } else if c.cwd.is_none() {
                "never started, so start it again"
            } else if cut_short(c).is_none()
                && (last_answer(&c.items).is_some() || matches!(c.delegate_result, Some(Ok(_))))
            {
                "completed"
            } else {
                "cut short"
            };
            out.push_str(&format!("\n- taskId {}, “{}”: {state}.", c.id, c.title));
            if let Some(place) = own_copy(c) {
                out.push_str(&format!(" Its changes: {place}"));
            }
        }
        out.push_str("\ntask_wait gives the answer of one that is completed or running. chat_send with its id as chat asks one that was cut short to go on.]");
        Some(out)
    }

    /// Chat `id` was archived or deleted, so nobody reads what the agents it started are at work on:
    /// they end at once, as its own did. One that anybody has said something to since goes on.
    pub(crate) fn end_tasks_of(&mut self, id: usize) {
        let tasks: Vec<usize> = self
            .threads
            .iter()
            .filter(|t| t.delegated_from == Some(id) && t.only_its_task && t.delegate_result.is_none())
            .map(|t| t.id)
            .collect();
        for child in tasks {
            self.end_turn(child);
        }
    }

    pub fn finish_delegate(&mut self, child: usize) {
        if !self.delegated.contains_key(&child) {
            return;
        }
        let Some(t) = self.threads.iter_mut().find(|t| t.id == child) else {
            return self.cancel_delegate(child, "The subagent chat was deleted.");
        };
        // One that was asked again never answers with what it said before.
        let asked = t.items.iter().rposition(|i| matches!(i, Item::User { .. }));
        let from = asked.filter(|_| t.delegate_result.is_some()).unwrap_or(0);
        let answer = t.items.iter().enumerate().skip(from).rev().find_map(|(i, item)| match item {
            Item::Assistant { text } if !text.trim().is_empty() => Some((i, text.clone())),
            _ => None,
        });
        let Some((index, text)) = answer else {
            return self.cancel_delegate(child, NO_ANSWER);
        };
        let parent = t.delegated_from;
        // What it was asked first keeps its answer. One to a later message only goes to who waits.
        if !matches!(t.delegate_result, Some(Ok(_))) {
            t.delegate_result = Some(Ok(index));
        }
        t.touch();
        let reply = with_work(json!({"taskId":child, "text":text}), t, index);
        for w in self.threads.iter_mut().filter_map(|t| t.workflow.as_mut()).filter(|w| w.children.contains(&child)) {
            w.answered.push(child);
        }
        for call in self.delegated.remove(&child).unwrap_or_default() {
            call.answer(Ok(reply.clone()));
        }
        if let Some(id) = parent {
            self.settle_workflow_children(id);
        }
    }

    /// Why a task failed, as its parent's agent is told. A workflow's agent also hears how to
    /// replace it, in the way `replaced_subtask` recognizes.
    fn failure(&self, child: usize, why: &str) -> String {
        let step = self
            .threads
            .iter()
            .filter_map(|t| t.workflow.as_ref())
            .any(|w| w.phase == crate::workflow::Phase::Running && w.children.contains(&child));
        let mut told = why.to_owned();
        if let Some(place) = self.threads.iter().find(|t| t.id == child).and_then(own_copy) {
            told.push_str(&format!("\nIts changes: {place}"));
        }
        if step && why != STOPPED {
            told.push_str("\nTo replace this task, call delegate_task again with its whole prompt.");
        }
        told
    }

    /// Whether the chat that started agent chat `child` is in its turn.
    pub(crate) fn parent_at_work(&self, child: usize) -> bool {
        self.threads
            .iter()
            .find(|t| t.id == child)
            .and_then(|t| t.delegated_from)
            .is_some_and(|parent| self.threads.iter().any(|t| t.id == parent && t.status != ThreadStatus::Idle))
    }

    pub fn cancel_delegate(&mut self, child: usize, why: &str) {
        if let Some(waiters) = self.delegated.remove(&child) {
            let told = self.failure(child, why);
            if let Some(t) = self.threads.iter_mut().find(|t| t.id == child) {
                if !matches!(t.delegate_result, Some(Ok(_))) {
                    t.delegate_result = Some(Err(why.to_owned()));
                }
                t.touch();
                if let Some(id) = t.delegated_from {
                    self.settle_workflow_children(id);
                }
            }
            for call in waiters {
                call.answer(Err(told.clone()));
            }
        }
    }
}
