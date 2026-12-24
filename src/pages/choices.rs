//! A permission request: what it asks for, and the ways to answer it side by side. The chat's card
//! and the board draw both from here, so a request reads the same wherever it's answered.

use rune::{El, ScrollSpec, col, icon, row};
use rune_kit::Kit;

use super::timeline::{button, button_frame, output_block, reply, stats_label};
use crate::agent::{acp::OUTSIDE_COMMAND, tilde};
use crate::icon_morph::Morphs;
use crate::icons;
use crate::reply_links::Links;
use crate::state::{Molly, Overlay};
use crate::streamer::{self, text};
use crate::theme;
use crate::thread::{ApprovalOption, ApprovalState, FileDiff, Item, OptionKind};

/// One way to answer a request.
pub(crate) struct Choice {
    pub id: String,
    pub label: String,
    pub kind: OptionKind,
    /// The smallest permission offered, drawn as the main button.
    pub main: bool,
    /// It lasts, or says again what another choice says: behind the arrow on the main button.
    pub more: bool,
    pub press: Press,
}

/// Where a request is answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    /// On the box of this chat.
    Chat(usize),
    /// On this chat's board.
    Board(usize),
}

impl At {
    /// The arrow on the main button.
    pub(crate) fn key(self) -> &'static str {
        match self {
            At::Chat(_) => "ask-more",
            At::Board(_) => "board-ask-more",
        }
    }

    pub(crate) fn chat(self) -> usize {
        let (At::Chat(id) | At::Board(id)) = self;
        id
    }

    /// The request that's answered there now.
    pub(crate) fn asked(self, s: &Molly) -> Option<&Item> {
        let t = s.threads.iter().find(|t| t.id == self.chat())?;
        match self {
            At::Chat(_) => super::ask::permission(s, t),
            At::Board(_) => crate::board::ask::pending(t),
        }
    }

    pub(crate) fn answer(self, s: &mut Molly, request: &str, option: &str) {
        match self {
            At::Chat(id) => s.permit(id, request, option),
            At::Board(id) => s.answer_on_board(id, request, option),
        }
    }
}

/// What an answer that lasts goes on allowing, in the agent's words.
pub(crate) fn covers(option: &ApprovalOption) -> Option<&str> {
    option.rule.as_deref().map(str::trim).filter(|rule| !rule.is_empty())
}

/// What a press has made of the answers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Press {
    /// None is pressed yet.
    Open,
    /// This one was, and says what comes of it.
    Doing(&'static str),
    /// Another one was.
    Passed,
}

/// Marks the answer that was pressed, and what comes of it.
pub(crate) fn press(tool: &str, diffs: &[FileDiff], choices: &mut [Choice], pressed: &str) {
    for c in choices {
        c.press = if c.id != pressed {
            Press::Passed
        } else {
            Press::Doing(match (tool, c.kind) {
                ("ExitPlanMode", kind) => {
                    if kind.allows() {
                        "Starting"
                    } else {
                        "Planning"
                    }
                }
                ("Bash" | "Shell" | OUTSIDE_COMMAND, OptionKind::AllowOnce) => "Running",
                ("Edit" | "Write" | "MultiEdit" | "NotebookEdit", OptionKind::AllowOnce) => {
                    if created(diffs) {
                        "Creating"
                    } else {
                        "Applying"
                    }
                }
                (_, kind) => {
                    if kind.allows() {
                        "Allowed"
                    } else {
                        "Not allowed"
                    }
                }
            })
        };
    }
}

/// Whether every file a change touches is new.
fn created(diffs: &[FileDiff]) -> bool {
    !diffs.is_empty() && diffs.iter().all(FileDiff::is_new)
}

/// What a request asks, and Molly's words for allowing it once, always, and not at all.
pub(crate) fn asks(tool: &str, summary: &str, diffs: &[FileDiff]) -> (String, [&'static str; 3]) {
    let usual = ["Allow once", "Always allow", "Don't allow"];
    let run = ["Run command", "Always allow", "Don't run"];
    match tool {
        "Bash" | "Shell" => ("Run this command?".into(), run),
        OUTSIDE_COMMAND => (format!("Run this command in {}?", tilde(summary)), run),
        "Read" if !summary.is_empty() => (format!("Read {}?", tilde(summary)), usual),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
            let (verb, words) = match (created(diffs), diffs.len()) {
                (true, 1) => ("Create", ["Create file", "Always allow", "Don't create"]),
                (true, _) => ("Create", ["Create files", "Always allow", "Don't create"]),
                _ => ("Edit", ["Apply changes", "Always allow", "Don't apply"]),
            };
            (
                match diffs {
                    [_, _, ..] => format!("{verb} {} files?", diffs.len()),
                    _ if summary.is_empty() => "Apply this edit?".into(),
                    _ => format!("{verb} {}?", tilde(summary)),
                },
                words,
            )
        }
        "ExitPlanMode" => ("Start on this plan?".into(), ["Approve plan", "Always approve plans", "Keep planning"]),
        "Permissions" => ("Allow more access?".into(), usual),
        "Folder" => (format!("Let this agent work in {summary}?"), usual),
        "AskUserQuestion" => (summary.to_owned(), ["Answer", "Always answer", "Skip the question"]),
        "Browser" => ("Let this agent use Molly's browser?".into(), usual),
        "Molly" => ("Let this agent use Molly?".into(), usual),
        "Board" => (format!("{summary}?"), usual),
        _ => (format!("Allow {tool}?"), usual),
    }
}

/// Whether an agent's name for an answer says no more than that it's allowed once, always or not
/// at all. Molly's own words stand in for those, so the buttons read the same for every agent.
fn usual(label: &str, kind: OptionKind) -> bool {
    let plain: &[&str] = match kind {
        OptionKind::AllowOnce => &["", "allow", "allow once", "yes", "approve", "approve once", "accept"],
        OptionKind::AllowAlways => &["", "always", "allow always", "always allow", "always approve", "approve always"],
        OptionKind::RejectOnce => &["", "deny", "reject", "no", "decline", "deny once", "reject once"],
        OptionKind::RejectAlways => &["", "never", "always deny", "deny always", "always reject", "reject always"],
    };
    plain.contains(&label.trim().to_lowercase().as_str())
}

/// The ways to answer, in the order they show: not at all, always, and last the main one.
pub(crate) fn of(tool: &str, summary: &str, diffs: &[FileDiff], options: &[ApprovalOption]) -> Vec<Choice> {
    let (_, names) = asks(tool, summary, diffs);
    let main = options
        .iter()
        .position(|o| o.kind == OptionKind::AllowOnce)
        .or_else(|| options.iter().position(|o| o.kind.allows()));
    let first = |kind| options.iter().position(|o| o.kind == kind);
    let no = first(OptionKind::RejectOnce).or(first(OptionKind::RejectAlways));
    let alone = |kind| options.iter().filter(|o| o.kind == kind).count() == 1;
    let choice = |(i, o): (usize, &ApprovalOption)| {
        let ours = usual(&o.label, o.kind) && (alone(o.kind) || first(o.kind) == Some(i));
        Choice {
            id: o.id.clone(),
            label: if !ours {
                o.label.clone()
            } else {
                match o.kind {
                    OptionKind::AllowOnce => names[0],
                    OptionKind::AllowAlways => names[1],
                    OptionKind::RejectOnce => names[2],
                    OptionKind::RejectAlways => "Never allow",
                }
                .to_owned()
            },
            kind: o.kind,
            main: main == Some(i),
            // One yes and one no stand on their own, and so does each different way to say yes.
            more: main.is_some()
                && main != Some(i)
                && match o.kind {
                    OptionKind::AllowOnce => false,
                    OptionKind::AllowAlways => true,
                    OptionKind::RejectOnce | OptionKind::RejectAlways => no != Some(i),
                },
            press: Press::Open,
        }
    };
    let (allows, denies): (Vec<_>, Vec<_>) = options.iter().enumerate().map(choice).partition(|c| c.kind.allows());
    denies.into_iter().chain(allows.into_iter().rev()).collect()
}

pub(crate) const ALLOWED_ONCE: &str = "Allowed once";

/// How a request was answered, for the trail: Molly's words for the usual answers, or else the
/// agent's own name for the one that was picked.
pub(crate) fn answered(tool: &str, options: &[ApprovalOption], state: ApprovalState, choice: Option<&str>) -> String {
    let allowed = match state {
        ApprovalState::Allowed => true,
        ApprovalState::Denied => false,
        ApprovalState::Sending => return "Sending decision".into(),
        ApprovalState::Pending | ApprovalState::Expired => return "Not answered".into(),
    };
    let label = choice.unwrap_or_default();
    let kind = options
        .iter()
        .find(|o| o.label == label && o.kind.allows() == allowed)
        .map(|o| o.kind)
        .unwrap_or(if allowed { OptionKind::AllowOnce } else { OptionKind::RejectOnce });
    let (verdict, plain) = match (tool, kind) {
        ("ExitPlanMode", OptionKind::AllowAlways) => ("Plans always approved", "Always approve plans"),
        ("ExitPlanMode", _) if allowed => ("Plan approved", "Approve plan"),
        ("ExitPlanMode", _) => ("Kept planning", "Keep planning"),
        ("AskUserQuestion", _) if !allowed => ("Question skipped", "Skip the question"),
        // What it was for says "in this chat".
        ("Molly", OptionKind::AllowAlways) => ("Allowed", "Allow in this chat"),
        (_, OptionKind::AllowOnce) => (ALLOWED_ONCE, "Allow once"),
        (_, OptionKind::AllowAlways) => ("Always allowed", "Always allow"),
        (_, OptionKind::RejectOnce) => ("Not allowed", "Don't allow"),
        (_, OptionKind::RejectAlways) => ("Never allowed", "Never allow"),
    };
    if usual(label, kind) || label == plain {
        verdict.into()
    } else {
        format!("{} · {label}", if allowed { "Allowed" } else { "Not allowed" })
    }
}

/// How wide the arrow on the main button is.
pub(crate) const ARROW: f32 = 28.0;

/// The answers beside each other, the main one last, with an arrow to the ones that last. Up to
/// three stand under each other where they don't fit in `room` with their words on one line.
/// `more`: where that arrow opens, or none where only the plain answers are given.
pub(crate) fn line(
    s: &Molly,
    prefix: &str,
    thread: usize,
    request: &str,
    choices: &[Choice],
    more: Option<At>,
    room: f32,
    answer: fn(&mut Molly, usize, &str, &str),
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let (rest, answers): (Vec<_>, Vec<_>) = choices.iter().partition(|c| c.more);
    // What was picked behind the arrow shows on the button it belongs to.
    let picked = rest.iter().find_map(|c| match c.press {
        Press::Doing(word) => Some(word),
        _ => None,
    });
    let key = |c: &Choice| {
        let (request, id) = (request.to_owned(), c.id.clone());
        let press = match picked {
            Some(word) if c.main => Press::Doing(word),
            _ => c.press,
        };
        if let Press::Doing(word) = press {
            // As wide as the words it had, so nothing beside it moves.
            let said = row().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center().child(
                rune::text(word)
                    .font(k.ty.ui_medium)
                    .color(if c.main { mc.primary_key_fg } else { mc.text })
                    .role("status"),
            );
            return button_frame(format!("{prefix}-{}", c.id), word, c.main, mc)
                .justify_center()
                .inert()
                .opacity(0.6)
                .child(text(c.label.clone()).font(k.ty.ui_medium).wrap().min_w(0.0).shrink().opacity(0.0).a11y_hidden())
                .child(said);
        }
        let answer = button(format!("{prefix}-{}", c.id), c.label.clone(), c.main, k, mc, move |s: &mut Molly| {
            if !s.too_soon(thread, &request) {
                answer(s, thread, &request, &id)
            }
        })
        .justify_center()
        .tab_always(true);
        if press == Press::Passed { answer.inert().opacity(0.4) } else { answer }
    };
    let arrow = more.filter(|_| !rest.is_empty()).map(|at| {
        let names = rest.iter().map(|c| streamer::plain(&c.label).to_string()).collect::<Vec<_>>().join(", ");
        let arrow = row()
            .key(at.key())
            .role("button")
            .label(format!("More answers: {names}"))
            .help(names)
            .expanded(s.overlay == Some(Overlay::Answers(at)))
            .focusable(true)
            .tab_always(true)
            .w(ARROW)
            .pin(None, Some(0.0), Some(0.0), Some(0.0))
            .center()
            .fill(mc.primary_key)
            .hover(mc.primary_key_hover)
            .press(mc.primary_key_press)
            .child(icon(&icons::CHEVRON_DOWN, theme::ICON_DETAIL).color(mc.primary_key_fg))
            .on_press_tx(move |s: &mut Molly, tx| {
                if !tx.key_repeat() {
                    s.toggle_answers(at, tx.clock());
                }
            });
        if choices.iter().any(|c| c.press != Press::Open) { arrow.inert().opacity(0.6) } else { arrow }
    });
    let r = theme::RADIUS_ROW;
    let mut arrow = arrow;
    let many = answers.len() > 3;
    let wide: f32 = answers
        .iter()
        .map(|c| rune::text::advance(&c.label, k.ty.ui_medium).ceil() + 24.0 + theme::GUTTER)
        .sum::<f32>()
        - theme::GUTTER
        + if arrow.is_some() { ARROW + 1.0 } else { 0.0 };
    let stacked = !many && wide > room;
    let answers = answers
        .into_iter()
        .map(|c| match arrow.take_if(|_| c.main) {
            // Before the button it's on for the keyboard: back from the box, the first thing Return
            // could choose is the smallest permission, and never one that lasts.
            Some(arrow) => {
                let main = key(c).corners([r, 0.0, 0.0, r]).mr(ARROW + 1.0);
                row().min_w(0.0).shrink().items_stretch().child(arrow.corners([0.0, r, r, 0.0])).child(if stacked {
                    main.grow(1.0)
                } else {
                    main
                })
            }
            None => key(c),
        })
        .collect::<Vec<_>>();
    if stacked {
        return col().w_full().gap(theme::GUTTER).children(answers.into_iter().map(El::w_full));
    }
    let answers = row().gap(theme::GUTTER).min_w(0.0).shrink().justify_end().children(answers);
    row().w_full().justify_end().child(if many { answers.flex_wrap() } else { answers })
}

/// How much a request changes, for its title's line: only when that's more than shows at a glance.
pub(crate) fn size(item: &Item, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let Item::Approval { diffs, .. } = item else { return None };
    let [one] = diffs.as_slice() else { return None };
    let (added, removed) = one.stats();
    (one.patch.lines().count() > GLANCE).then(|| stats_label(added, removed, k, mc)).flatten()
}

/// The lines of a change that are taken in without counting them.
const GLANCE: usize = 8;

/// What a request asks for, under its title: the command, the changes or the words. `None` for
/// anything but a request. A large change of several files is a list of them, each opened by a press
/// (`opened`), so what it touches is seen before how.
pub(crate) fn body(
    thread: usize,
    item: &Item,
    opened: &std::collections::HashSet<String>,
    morphs: &Morphs,
    k: &Kit,
    mc: &theme::MollyColors,
) -> Option<El> {
    let Item::Approval { request_id, tool, summary, detail, options, diffs, .. } = item else { return None };
    let place = format!("{thread}/{request_id}");
    let quiet = |words: String| text(words).font(k.ty.small).color(mc.text_muted).wrap_anywhere().selectable(true);
    let mut body = col().w_full().gap(theme::GUTTER);
    if tool == "ExitPlanMode" {
        body = body.child(reply(
            thread,
            None,
            format!("approval-{request_id}"),
            detail,
            false,
            &Links::default(),
            morphs,
            None,
            None,
            k,
            mc,
            None,
        ));
    } else {
        let (headline, _) = asks(tool, summary, diffs);
        let listed = diffs.len() > 1 && diffs.iter().map(|d| d.patch.lines().count()).sum::<usize>() > GLANCE;
        let mut list = col().w_full();
        for (n, d) in diffs.iter().enumerate() {
            if listed {
                let key = format!("ask-file-{place}-{n}");
                let open = opened.contains(&key);
                let (added, removed) = d.stats();
                let name = row()
                    .key(key.clone())
                    .role("button")
                    .label(d.path.clone())
                    .expanded(open)
                    .focusable(true)
                    .h(28.0)
                    .gap(4.0)
                    .center_y()
                    .radius(theme::RADIUS_ROW)
                    .focus_ring(2.0, -2.0, k.c.border_focus)
                    .on_press(move |s: &mut Molly| {
                        super::timeline::toggle_key(s, &key);
                    })
                    .child(text(tilde(&d.path)).font(k.ty.ui).color(mc.text).truncate_head().min_w(0.0).shrink())
                    .child(crate::shell::disclosure(open, k, mc.text_dim))
                    .child(rune::spacer())
                    .children(stats_label(added, removed, k, mc));
                list =
                    list.child(name).children(open.then(|| super::code::written(d, &place, k, mc).pb(theme::GUTTER)));
                continue;
            }
            // The title names a file that's alone.
            let named = diffs.len() == 1 && headline.contains(&tilde(&d.path));
            let name = (!named).then(|| {
                row()
                    .w_full()
                    .gap(theme::GUTTER)
                    .center_y()
                    .child(
                        text(tilde(&d.path))
                            .font(k.ty.small_medium)
                            .color(mc.text)
                            .truncate_head()
                            .min_w(0.0)
                            .grow(1.0),
                    )
                    .children(stats_label(d.stats().0, d.stats().1, k, mc))
            });
            body = body.child(col().w_full().gap(4.0).children(name).child(super::code::written(d, &place, k, mc)));
        }
        // The title names the folder; what it's for shows only when the agent says.
        if listed {
            body = body.child(list);
        }
        let shown = if detail.trim().is_empty() && tool != "Folder" { summary } else { detail };
        // What it asks for shows with the details, unless the title or the details say it.
        let said = summary.trim_end_matches('…');
        let titled = headline.contains(&tilde(said));
        if !said.is_empty() && !titled && !shown.contains(said) && tool != "Molly" {
            body =
                body.child(text(summary.clone()).font(k.ty.ui).color(mc.text_muted).wrap_anywhere().selectable(true));
        }
        if matches!(tool.as_str(), "Board" | "Molly") {
            // Words to read, not a command.
            let words = col().w_full().gap(theme::GUTTER).children(
                detail
                    .split("\n\n")
                    .map(|part| text(part.to_owned()).font(k.ty.ui).color(mc.text).wrap_anywhere().selectable(true)),
            );
            body = body.child(
                col()
                    .w_full()
                    .max_h(240.0)
                    .child(words)
                    .scroll(ScrollSpec::default())
                    .scroll_edge_fade(2.0 * theme::GUTTER),
            );
        } else if (diffs.is_empty() || !detail.trim().is_empty())
            && !shown.is_empty()
            && !(titled && detail.trim().is_empty())
        {
            let command = matches!(tool.as_str(), "Bash" | "Shell" | OUTSIDE_COMMAND).then_some("bash");
            body = body.child(super::code::code(shown, command, mc.text, &place, k).wrap_anywhere());
        }
    }
    // The rest say what they cover where they're picked.
    for c in of(tool, summary, diffs, options).iter().filter(|c| !c.more) {
        let Some(covers) = options.iter().find(|o| o.id == c.id).and_then(covers) else { continue };
        let label = streamer::plain(&c.label);
        // Rules Molly can't put in words are shown as the agent wrote them.
        body = if covers.contains('\n') {
            body.child(quiet(format!("{label} adds these rules:"))).child(output_block(
                covers,
                None,
                &format!("{place}/{}", c.id),
                true,
                k,
                mc,
            ))
        } else {
            body.child(quiet(format!("{label}: {covers}.")))
        };
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(tool: &str, options: &[(&str, &str, OptionKind)]) -> Vec<(String, bool, bool)> {
        let options: Vec<_> = options.iter().map(|(id, label, kind)| ApprovalOption::new(id, label, *kind)).collect();
        of(tool, "", &[], &options).into_iter().map(|c| (c.label, c.main, c.more)).collect()
    }

    #[test]
    fn an_answer_reads_as_what_was_decided() {
        use ApprovalState::{Allowed, Denied, Expired};
        use OptionKind::{AllowAlways, AllowOnce, RejectOnce};
        // OpenCode's three words, and one of Codex's own.
        let options = [
            ("Allow once", AllowOnce),
            ("Always allow", AllowAlways),
            ("Reject", RejectOnce),
            ("Stop the agent", RejectOnce),
        ]
        .map(|(label, kind)| ApprovalOption::new(label, label, kind));
        let said =
            |tool: &str, state, choice: &str| answered(tool, &options, state, Some(choice).filter(|c| !c.is_empty()));
        assert_eq!(said("Edit", Allowed, "Allow once"), "Allowed once");
        assert_eq!(said("Edit", Allowed, "Always allow"), "Always allowed");
        let molly = [ApprovalOption::new("allow", "Allow in this chat", AllowAlways)];
        assert_eq!(answered("Molly", &molly, Allowed, Some("Allow in this chat")), "Allowed");
        assert_eq!(said("Edit", Denied, "Reject"), "Not allowed");
        assert_eq!(said("Edit", Denied, "Stop the agent"), "Not allowed · Stop the agent");
        // Claude Code sends no words, and a plan isn't a permission.
        assert_eq!(
            (said("Edit", Allowed, ""), said("Edit", Denied, "")),
            ("Allowed once".into(), "Not allowed".into())
        );
        assert_eq!(
            (said("ExitPlanMode", Allowed, ""), said("ExitPlanMode", Denied, "")),
            ("Plan approved".into(), "Kept planning".into())
        );
        assert_eq!(said("Edit", Expired, ""), "Not answered");
    }

    #[test]
    fn every_agent_offers_the_same_words_and_keeps_its_own_when_they_say_more() {
        use OptionKind::{AllowAlways, AllowOnce, RejectAlways, RejectOnce};
        let of = |label: &str, main, more| (label.to_owned(), main, more);
        let names =
            |no: &str, once: &str| [of(no, false, false), of("Always allow", false, true), of(once, true, false)];
        // Claude Code sends no words, OpenCode its own for the same three.
        assert_eq!(
            shown("Bash", &[("a", "", AllowOnce), ("b", "", AllowAlways), ("c", "", RejectOnce)]),
            names("Don't run", "Run command")
        );
        assert_eq!(
            shown(
                "Edit",
                &[("a", "Allow once", AllowOnce), ("b", "Always allow", AllowAlways), ("c", "Reject", RejectOnce)]
            ),
            names("Don't apply", "Apply changes")
        );
        assert_eq!(
            shown(
                "Shell",
                &[("a", "Allow", AllowOnce), ("b", "Allow npm for this session", AllowAlways), ("c", "No", RejectOnce)]
            ),
            [
                of("Don't run", false, false),
                of("Allow npm for this session", false, true),
                of("Run command", true, false)
            ]
        );
        // Two that mean the same keep a difference, and the extra no waits behind the arrow.
        assert_eq!(
            shown(
                "Shell",
                &[
                    ("a", "", AllowOnce),
                    ("c", "", RejectOnce),
                    ("d", "Stop the agent", RejectOnce),
                    ("e", "", RejectAlways)
                ]
            ),
            [
                of("Don't run", false, false),
                of("Stop the agent", false, true),
                of("Never allow", false, true),
                of("Run command", true, false)
            ]
        );
        // With no way to allow it once, the lasting one is the main button.
        assert_eq!(
            shown("Molly", &[("a", "Allow in this chat", AllowAlways), ("c", "Don't allow", RejectOnce)]),
            [of("Don't allow", false, false), of("Allow in this chat", true, false)]
        );
        assert_eq!(
            shown("Bash", &[("c", "", RejectOnce)]),
            [of("Don't run", false, false)],
            "no is never the main button"
        );
        assert_eq!(
            shown("ExitPlanMode", &[("a", "", AllowOnce), ("c", "", RejectOnce)]),
            [of("Keep planning", false, false), of("Approve plan", true, false)]
        );
    }

    #[test]
    fn a_new_file_is_created_and_a_changed_one_edited() {
        let asked =
            |patch: &str| asks("Edit", "sale.html", &[FileDiff { path: "sale.html".into(), patch: patch.into() }]).0;
        assert_eq!(asked("+<h1>Bake sale</h1>\n+<p>Saturday</p>"), "Create sale.html?");
        assert_eq!(asked(" <h1>Bake sale</h1>\n+<p>Saturday</p>"), "Edit sale.html?");
        assert_eq!(asked("-<p>Friday</p>\n+<p>Saturday</p>"), "Edit sale.html?");
        assert_eq!(asks("Edit", "sale.html", &[]).0, "Edit sale.html?", "it says so only where it shows");
    }
}
