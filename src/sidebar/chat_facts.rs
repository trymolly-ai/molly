//! The quiet line under a chat's title: what it needs from you, what it came back with until you
//! read it, or where it runs, and when it
//! last changed. Every fact is already in memory, so a row never runs git or reads the disk.

use std::path::Path;

use crate::streamer::{one_line, text};
use rune::{Color, El, row};
use rune_kit::Kit;

use crate::activity::{Attention, preview, running_for};
use crate::state::{EnvMode, Molly};
use crate::theme::{self, MollyColors};
use crate::thread::{ApprovalState, FormState, Item, LinkKind, Thread, ThreadLink, ThreadStatus};

/// At most three facts, most important first. The time is always the last one, at the row's end.
pub(super) struct Facts<'a> {
    /// What it waits for, is getting ready or came back with, or where it runs: gives way when room is short.
    lead: String,
    pull: Option<&'a ThreadLink>,
    time: Option<String>,
    /// What the time counts, for a screen reader and a tooltip.
    counts: &'static str,
    urgent: bool,
    /// The line says what the chat came back with, unread.
    pub(super) news: bool,
    /// The line says why the last turn failed.
    failed: bool,
}

/// What an unanswered chat asks for, short enough to read whole in a narrow sidebar.
pub(crate) fn need(t: &Thread, use_24h: bool) -> String {
    t.items
        .iter()
        .rev()
        .find_map(|item| match item {
            Item::Approval { tool, summary, diffs, state: ApprovalState::Pending, .. } => {
                Some(crate::activity::wants(tool, summary, diffs))
            }
            Item::Form { state: FormState::Pending, .. } if item.questions().is_some() => t.open_question(),
            Item::Form { source, url, state: FormState::Pending, .. } => {
                Some(format!("{} {}", if url.is_some() { "Open the page for" } else { "Details for" }, preview(source)))
            }
            _ => None,
        })
        .unwrap_or_else(|| {
            if t.status == ThreadStatus::Idle && crate::project_folders::keeps_message(t) {
                "Waits for its folder".into()
            } else if t.status == ThreadStatus::Idle && !t.held.is_empty() && t.waiting_for_folder() {
                t.folder_trouble().into()
            } else if t.status == ThreadStatus::Waiting && t.open_question().is_none() {
                "Needs your answer".into()
            } else {
                t.activity_detail(use_24h)
            }
        })
}

/// Where a chat runs, saying only what the headings above it don't.
pub(crate) fn place(s: &Molly, t: &Thread, under_project: bool) -> String {
    let project = t.project.and_then(|pid| s.projects.iter().find(|p| p.id == pid));
    if let Some(p) = project.filter(|_| !under_project) {
        return p.name.clone();
    }
    if let Some(host) = s.hosts.iter().find(|h| Some(&h.id) == t.host.as_ref()) {
        return host.name.clone();
    }
    if let Some(branch) = &t.worktree_branch {
        // Every branch Molly makes starts with its own name; what follows tells them apart.
        // The tooltip has it whole.
        return branch.strip_prefix("molly/").unwrap_or(branch).to_owned();
    }
    if t.in_worktree() {
        return EnvMode::Worktree.label().into();
    }
    let folder = t.cwd.as_deref().filter(|dir| project.is_none_or(|p| p.path != *dir));
    if let Some(dir) = folder.filter(|dir| rune::dirs::home().is_none_or(|home| home != Path::new(dir)))
        && let Some(name) = Path::new(dir).file_name()
    {
        return name.to_string_lossy().into_owned();
    }
    match project {
        None => "Home folder".into(),
        // A folder without git has no branch to name; the model is what sets its chats apart.
        Some(p) => s.project_branches.get(&p.id).cloned().unwrap_or_else(|| model(s, t)),
    }
}

fn model(s: &Molly, t: &Thread) -> String {
    // "Default model" names nothing; the agent it belongs to does.
    s.thread_model(t)
        .filter(|m| !m.auto)
        .map(|m| m.name.clone())
        .or_else(|| t.model.clone())
        .unwrap_or_else(|| crate::agent::provider_name(&t.provider).to_owned())
}

impl<'a> Facts<'a> {
    pub(super) fn of(s: &Molly, t: &'a Thread, under_project: bool, now: i64) -> Facts<'a> {
        let attention = t.attention();
        let urgent = attention == Some(Attention::Input);
        // A moment of preparation leaves the row as it was.
        let step = t.preparing.as_ref().and_then(|p| p.slow()).filter(|_| attention == Some(Attention::Running));
        // Only then: it reads the answer's Markdown, and every row is drawn often.
        let result = (attention == Some(Attention::Unread) && t.resume_at.is_none()).then(|| t.result()).flatten();
        let news = result.is_some();
        let failed = news && t.ended_in_error();
        let lead = if urgent {
            need(t, s.settings.use_24h_time)
        } else if let Some(step) = step {
            preview(step)
        } else if t.resume_at.is_some() {
            if t.limit_wait.guess { "Tries again" } else { "Resumes at reset" }.into()
        } else if let Some(result) = result {
            result
        } else {
            place(s, t, under_project)
        };
        // The newest one still open, or the last one once they're all done.
        let pulls = || t.links.iter().rev().filter(|l| l.kind == LinkKind::PullRequest);
        let pull = pulls()
            .find(|l| l.state == "OPEN")
            .or_else(|| pulls().next())
            .filter(|_| !urgent && step.is_none() && t.resume_at.is_none());
        let running = t.turn_since.filter(|_| t.status == ThreadStatus::Working);
        let (time, counts) = if let Some(at) = t.snoozed_until {
            (Some(crate::chat_org::wakes_in(at, now)), "Wakes")
        } else if let Some(since) = running {
            (Some(running_for(since, now)), "Working for")
        } else if let Some(at) = t.resume_at {
            (Some(crate::chat_org::wakes_in(at, now)), "Continues")
        } else {
            ((t.updated_at > 0).then(|| crate::pull_requests::ago(t.updated_at as i64, now)), "Last changed")
        };
        Facts { lead, pull, time, counts, urgent, news, failed }
    }

    /// `agents`: the way to the agents the chat started, right after where it runs.
    pub(super) fn line(&self, agents: Option<El>, ink: Color, k: &Kit, mc: &MollyColors) -> El {
        let font = k.ty.small;
        let lead = one_line(self.lead.clone())
            .font(font)
            .color(if self.failed {
                mc.ground_danger
            } else if self.urgent {
                mc.text
            } else {
                ink
            })
            .min_w(0.0);
        row()
            .w_full()
            .h(font.line_px())
            .gap(theme::GUTTER)
            .center_y()
            .child(if agents.is_some() { lead.shrink() } else { lead.grow(1.0) })
            .children(agents.map(|agents| row().grow(1.0).shrink_by(0.0).pl(theme::GUTTER / 2.0).child(agents)))
            .children(self.pull.map(|l| {
                text(format!("#{}", l.number))
                    .font(font)
                    .color(if failing(l) { mc.ground_danger } else { ink })
                    .shrink_by(0.0)
            }))
            .children(self.timer(ink, k))
    }

    fn timer(&self, ink: Color, k: &Kit) -> Option<El> {
        self.time.clone().map(|time| text(time).font(k.ty.small).color(ink).shrink_by(0.0))
    }

    /// The line as a screen reader says it.
    pub(super) fn spoken(&self) -> String {
        let mut out = self.lead.clone();
        if let Some(l) = self.pull {
            out.push_str(&format!(", pull request {}", l.number));
        }
        if let Some(time) = self.timed() {
            out.push_str(&format!(", {time}"));
        }
        out
    }

    /// The time with what it counts.
    pub(super) fn timed(&self) -> Option<String> {
        self.time.as_ref().map(|time| format!("{} {time}", self.counts))
    }
}

/// When the time on a chat's row next says something else. A turn at work counts seconds, which
/// `Molly::elapsed_tick` keeps.
pub(crate) fn time_changes(t: &Thread, now: i64) -> Option<i64> {
    match t.snoozed_until.or(t.resume_at) {
        _ if t.status == ThreadStatus::Working && t.turn_since.is_some() => None,
        Some(at) => crate::chat_org::wakes_in_changes(at, now),
        None => (t.updated_at > 0).then(|| crate::pull_requests::ago_changes(t.updated_at as i64, now))?,
    }
}

fn failing(l: &ThreadLink) -> bool {
    l.ended().is_none() && l.checks.as_deref() == Some("fail")
}

/// What the row leaves out, one line each: the checkout a branch belongs to (whole, where the
/// row may cut it), the agent and model, the pull request's title, and what a turn is doing
/// or exactly when it goes on.
pub(super) fn more(s: &Molly, t: &Thread) -> Vec<String> {
    let mut lines = Vec::new();
    if t.attention() == Some(Attention::Unread)
        && let Some(result) = t.result()
    {
        // The row says the result, and may cut it.
        lines.push(result);
        if t.worktree_branch.is_none() {
            lines.push(place(s, t, false));
        }
    }
    if t.worktree_branch.is_some() {
        lines.push(crate::pages::composer::chat_env_label(t));
    }
    let (agent, model) = (crate::agent::provider_name(&t.provider), model(s, t));
    lines.push(if model == agent { model } else { format!("{agent} · {model}") });
    for l in t.links.iter().filter(|l| l.kind == LinkKind::PullRequest) {
        let checks = if failing(l) { " · Checks failed" } else { "" };
        lines.push(format!("#{} {}{checks}", l.number, l.title));
    }
    if t.attention() == Some(Attention::Running) && t.preparing.is_none() {
        // The row's spinner already says it's working; add what on.
        lines.extend(Some(t.activity_detail(s.settings.use_24h_time)).filter(|doing| doing != "Working"));
    }
    if let Some(at) = t.resume_at {
        lines.push(crate::limits::waiting_text(
            at,
            t.limit_wait.guess,
            crate::clock::now(),
            s.settings.use_24h_time,
            &crate::clock::Local,
        ));
    }
    lines
}

/// Chats in every state the facts line has words for, for `--scene sidebar-chats`; `n` of them,
/// so the list can be seen short and long.
pub(crate) fn scene(s: &mut Molly, n: usize) {
    use crate::state::Project;
    let now = crate::clock::now();
    let home = rune::dirs::home().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default();
    s.projects.push(Project { id: 1, name: "Molly".into(), path: format!("{home}/Molly") });
    s.projects.push(Project { id: 2, name: "Field notes".into(), path: format!("{home}/Field notes") });
    s.project_icon_asked.extend([1, 2]);
    s.project_branches.insert(1, "main".into());
    let chats: [(&str, &str, Option<usize>, Option<&str>, i64); 12] = [
        ("Fix the login redirect", "claude", Some(1), Some("molly/redirect-after-sign-in"), 120),
        ("Read the auth module", "codex", Some(1), Some("molly/auth-module"), 240),
        ("Speed up the test suite", "opencode", Some(1), Some("molly/faster-tests"), 95),
        (
            "Keep the sidebar’s width when the window gets small",
            "cursor",
            Some(1),
            Some("molly/keep-the-sidebar-width-when-the-window-gets-small"),
            2_400,
        ),
        ("Add dark mode to settings", "pi", Some(1), None, 3 * 3_600),
        ("Write the release notes", "claude", Some(1), None, 26 * 3_600),
        ("Compare three icon sets", "claude", Some(1), None, 8),
        ("Rename the export command", "codex", Some(1), Some("molly/export-command"), 5 * 86_400),
        ("Plan the September issue", "claude", Some(2), None, 1_500),
        ("Sort last year’s photographs", "codex", Some(2), None, 90 * 86_400),
        ("Convert 40 miles to kilometres", "claude", None, None, 700),
        ("Clean up the download folder", "gemini", None, None, 4_000),
    ];
    for i in 0..n {
        let (title, provider, project, branch, ago) = chats[i % chats.len()];
        let mut t = Thread::new(i + 1, title.into(), project);
        t.push(Item::User { text: title.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
        t.provider = provider.into();
        t.worktree_branch = branch.map(Into::into);
        t.cwd = match (branch, project, i % chats.len()) {
            (Some(b), ..) => Some(format!("{home}/.molly/worktrees/{}", b.replace('/', "-"))),
            (None, Some(p), _) => Some(s.projects[p - 1].path.clone()),
            (.., 11) => Some(format!("{home}/Downloads")),
            _ => Some(home.clone()),
        };
        if i < chats.len() {
            mark(&mut t, i, now, ago);
        }
        t.updated_at = (now - ago) as u64;
        s.threads.push(t);
    }
    s.active_thread = Some(1);
    s.next_thread_id = n + 1;
}

/// The same chats, one of which stopped on an error nobody has read yet.
pub(crate) fn failed_scene(s: &mut Molly) {
    scene(s, 12);
    let t = &mut s.threads[4];
    t.unread = true;
    t.push(Item::Notice { text: "Pi stopped responding, so Molly stopped it.".into(), error: true, action: None });
}

/// What sets the scene's first chats apart: a linked pull request, a question, a running turn.
fn mark(t: &mut Thread, i: usize, now: i64, ago: i64) {
    let pull = |number, title: &str, checks: &str| {
        let repo = "acme/molly";
        let url = format!("https://github.com/{repo}/pull/{number}");
        let mut link = crate::links::placeholder(LinkKind::PullRequest, repo, number, &url);
        (link.title, link.state, link.checks) = (title.into(), "OPEN".into(), Some(checks.into()));
        link
    };
    match i {
        0 => t.links.push(pull(128, "Send people back where they were", "pass")),
        1 => {
            t.status = ThreadStatus::Waiting;
            t.push(Item::Approval {
                request_id: "1".into(),
                tool: "Bash".into(),
                summary: "cargo check".into(),
                detail: String::new(),
                state: ApprovalState::Pending,
                options: Vec::new(),
                diffs: Vec::new(),
                choice: None,
            });
        }
        2 => (t.status, t.turn_since) = (ThreadStatus::Working, Some(now - ago)),
        3 => t.links.push(pull(1_304, "Hold the sidebar at its minimum width", "fail")),
        5 => {
            t.unread = true;
            t.push(Item::Assistant { text: "Done. **14 changes** are in.\n\nTwo still need a picture.".into() });
        }
        6 => {
            (t.status, t.turn_since, t.preparing) = (
                ThreadStatus::Working,
                Some(now - ago),
                Some(crate::thread::Preparing::from("Making its own copy").been_going()),
            )
        }
        7 => t.pinned = true,
        8 => t.resume_at = Some(now + 5_400),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(s: &Molly, id: usize) -> String {
        let t = s.threads.iter().find(|t| t.id == id).unwrap();
        Facts::of(s, t, t.project.is_some(), crate::clock::now()).spoken()
    }

    #[test]
    fn a_row_says_the_result_until_it_is_read() {
        let mut s = crate::tests::hermetic();
        scene(&mut s, 12);
        assert!(said(&s, 6).starts_with("Done. 14 changes are in, "), "{}", said(&s, 6));
        s.open_chat(6);
        assert!(said(&s, 6).starts_with("main, "), "{}", said(&s, 6));
    }

    #[test]
    fn a_row_says_that_its_chat_failed_until_it_is_read() {
        let mut s = crate::tests::hermetic();
        failed_scene(&mut s);
        let now = crate::clock::now();
        let failed =
            |s: &Molly, id: usize| Facts::of(s, s.threads.iter().find(|t| t.id == id).unwrap(), true, now).failed;
        assert!(said(&s, 5).starts_with("Pi stopped responding"), "{}", said(&s, 5));
        assert!(failed(&s, 5) && !failed(&s, 6), "an answer isn't a failure");
        s.open_chat(5);
        assert!(!failed(&s, 5));
    }

    #[test]
    fn a_row_says_what_needs_you_before_where_it_runs() {
        let mut s = crate::tests::hermetic();
        scene(&mut s, 12);
        let place = |id: usize| said(&s, id).split(", ").next().unwrap().to_owned();
        assert_eq!(place(1), "redirect-after-sign-in");
        assert_eq!(place(2), "Run this command?", "a question comes before the branch");
        assert_eq!(place(5), "main", "a chat in the project's own folder is on that folder's branch");
        assert_eq!(place(7), "Making its own copy");
        assert_eq!(said(&s, 9), "Resumes at reset, Continues in 1h");
        assert_eq!(place(10), "Codex", "a folder without git has no branch to make up");
        assert_eq!(place(11), "Home folder");
        assert_eq!(place(12), "Downloads");
        assert!(said(&s, 3).contains("Working for 1m"));
    }

    #[test]
    fn a_question_nobody_named_still_says_it_waits() {
        let mut t = Thread::new(1, "Chat".into(), None);
        t.status = ThreadStatus::Waiting;
        assert_eq!(need(&t, false), "Needs your answer");
    }

    /// Snoozed and Settled mix projects, so there the project is where a chat is.
    #[test]
    fn a_chat_away_from_its_project_heading_names_the_project() {
        let mut s = crate::tests::hermetic();
        scene(&mut s, 3);
        let t = &s.threads[0];
        assert_eq!(place(&s, t, false), "Molly");
        assert_eq!(place(&s, t, true), "redirect-after-sign-in");
    }

    #[test]
    fn the_tooltip_adds_to_the_row() {
        let mut s = crate::tests::hermetic();
        scene(&mut s, 5);
        let lines = |id: usize| more(&s, &s.threads[id - 1]);
        assert_eq!(
            lines(1),
            ["Own copy · molly/redirect-after-sign-in", "Claude Code", "#128 Send people back where they were"]
        );
        assert_eq!(lines(4).last().unwrap(), "#1304 Hold the sidebar at its minimum width · Checks failed");
        assert_eq!(lines(5), ["Pi"], "nothing the row or its heading already says");
    }

    #[test]
    fn the_open_pull_request_wins_over_a_finished_one() {
        let mut s = crate::tests::hermetic();
        scene(&mut s, 1);
        let mut old = s.threads[0].links[0].clone();
        (old.number, old.state) = (140, "MERGED".into());
        s.threads[0].links.push(old);
        assert!(said(&s, 1).contains("pull request 128"));
        s.threads[0].links[0].state = "CLOSED".into();
        assert!(said(&s, 1).contains("pull request 140"));
    }
}
