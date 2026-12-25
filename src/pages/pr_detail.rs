//! An open pull request, read in full on the Pull requests page (`crate::pr_detail` reads
//! it). It reads as one page: the title, one card that carries it all the way (checks running,
//! something to fix, an agent on it, ready, merged), what it's about, and what was said. Its checks,
//! files, commits and details each open where they're named.

use std::collections::HashMap;
use std::rc::Rc;

use crate::streamer::{self, one_line, text};
use rune::{Color, El, Icon, ScrollSpec, col, icon, memo, row};
use rune_kit::{Kit, Spinner};

use super::code;
use super::pull_requests::{cached, empty, loading_state, then_check_again};
use super::timeline::{markdown, stats_label};
use crate::icons;
use crate::motion;
use crate::overlays::dialogs::action_btn as button;
use crate::pr_detail::{Mergeable, NoDiff, PrAction, PrDetail, PrDiff, PrEvent, PrStatus, Verdict, no_lines};
use crate::pr_fix::PrFix;
use crate::pull_requests::{Checks, INSTALL_URL, PrError, Review, ago, now};
use crate::shell;
use crate::state::{Molly, Overlay};
use crate::theme::{self, MollyColors};
use crate::thread::ThreadStatus;

/// The longest diff drawn in one go. A longer one is built in pieces as they come into view.
const WHOLE_LINES: usize = 400;
/// Most lines in one piece.
const PIECE_LINES: usize = 100;

/// The header while a pull request is open: the way back, and everything else in one menu.
pub fn header(s: &Molly, k: &Kit, mc: &MollyColors) -> El {
    let c = &k.c;
    let leading = row()
        .key("pr-back")
        .role("button")
        .label("Back to pull requests")
        .focusable(true)
        .h(28.0)
        .shrink()
        .min_w(28.0)
        // The arrow and the word stand where they do on a page of Settings.
        .pl(6.0)
        .pr(8.0)
        .gap(14.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(|s: &mut Molly, tx| {
            let keyboard = tx.focus_visible();
            let row = s.back_to_list();
            tx.scroll_center_unless_visible_in_instant("pr-results", row.clone());
            tx.focus_when_shown(row, keyboard);
        })
        .child(icon(&icons::ARROW_LEFT, 16.0).color(c.text_muted).shrink_by(0.0))
        .child(one_line("Pull requests").font(k.ty.ui).color(c.text_muted).shrink().min_w(0.0));
    // A read shows here, so nothing on the page moves for it.
    let trailing = row()
        .gap(theme::GUTTER)
        .center_y()
        .children(
            s.pr_detail_loading()
                .then(|| motion::piece(Spinner::new().size(14.0).color(c.text_muted).build(k).key("pr-reading"))),
        )
        .children(matches!(s.pr_shown(), Some(Ok(_))).then(|| {
            shell::header_icon_btn(
                "pr-actions",
                &icons::MORE_HORIZONTAL,
                "Pull request actions",
                s.overlay == Some(Overlay::PrActions),
                k,
                mc,
                |s| {
                    s.pr_detail.armed = None;
                    s.toggle_overlay(Overlay::PrActions);
                },
            )
        }));
    shell::pane_header("page-header", shell::header_inset(s), k, leading, trailing)
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// The title, and which one it is.
fn hero(s: &Molly, d: &PrDetail, k: &Kit, mc: &MollyColors) -> El {
    let mut facts = vec![format!("#{}", d.number), d.author.clone()];
    facts.extend(d.created.map(|t| ago(t, now())));
    col()
        .key("pr-hero")
        .w_full()
        .gap(4.0)
        .child(text(d.title.clone()).font(theme::title_type(k)).color(k.c.text_base).wrap().selectable(true))
        .child(opens("pr-about", facts.join(" · "), s.pr_detail.details, k, mc, |s| {
            s.pr_detail.details = !s.pr_detail.details
        }))
}

/// A quiet line that opens what it names, right under it.
fn opens(
    key: &'static str,
    label: String,
    open: bool,
    k: &Kit,
    mc: &MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(streamer::plain(&label))
        .expanded(open)
        .focusable(true)
        .self_start()
        .min_w(0.0)
        .h(24.0)
        .ml(-6.0)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(on_press)
        .child(one_line(label).font(k.ty.ui).color(k.c.text_muted).min_w(0.0).shrink())
        .child(shell::turned(&icons::CHEVRON_DOWN, if open { std::f32::consts::PI } else { 0.0 }, k, mc.text_dim))
}

/// Names as a person says them: "a", "a and b", "a and 2 more".
fn named(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        [first, rest @ ..] => format!("{first} and {} more", rest.len()),
    }
}

/// Where a pull request stands: one line, what it means, and the mark beside them.
struct Standing {
    key: &'static str,
    glyph: &'static Icon,
    ink: Color,
    label: String,
    /// For someone who has never merged one.
    means: Option<String>,
    /// Those words speak of the checks, so they open them.
    checks: bool,
}

/// The merge being asked about or under way: the card stays as it was asked while it runs.
fn merging(s: &Molly) -> Option<PrAction> {
    let running =
        s.pr_detail.busy.as_ref().filter(|(key, _)| s.detail_key().as_ref() == Some(key)).map(|(_, action)| *action);
    running.or(s.pr_detail.armed).filter(|action| action.merges())
}

/// Where it stands. Only GitHub's own word that it can merge now offers an immediate merge.
fn standing(s: &Molly, d: &PrDetail, k: &Kit, mc: &MollyColors) -> Standing {
    let muted = k.c.text_muted;
    let at = |key, glyph, ink, label: String, means: Option<String>| Standing {
        key,
        glyph,
        ink,
        label,
        means,
        checks: false,
    };
    // What isn't about the checks says how they went after it.
    let how = match checks_word(d) {
        Some(word) => format!(", {word}"),
        None => String::new(),
    };
    let over = |key, glyph, ink, label: String, means: String| Standing {
        key,
        glyph,
        ink,
        label,
        means: Some(means),
        checks: !d.checks.is_empty(),
    };
    match merging(s) {
        Some(PrAction::Merge(_)) => {
            return at("merge?", &icons::CIRCLE_CHECK, mc.success_text, format!("Merge into {}?", d.base), None);
        }
        Some(PrAction::AutoMerge(_)) => {
            return at("auto?", &icons::CIRCLE_HALF, muted, format!("Merge into {} by itself?", d.base), None);
        }
        _ => {}
    }
    let checks = d.checks_rollup();
    let count = |state| d.checks.iter().filter(|c| c.state == state).count();
    let who = |verdict| {
        named(&d.reviewers.iter().filter(|r| r.verdict == Some(verdict)).map(|r| r.name.clone()).collect::<Vec<_>>())
    };
    let failed =
        || named(&d.checks.iter().filter(|c| c.state == Checks::Failing).map(|c| c.name.clone()).collect::<Vec<_>>());
    if matches!(d.status, PrStatus::Merged | PrStatus::Closed) {
        let by = d.merged_by.as_ref().map(|by| format!("By {by}")).unwrap_or_default();
        let when = d.ended.map(ago_said).unwrap_or_default();
        let words = capital(&[by, when].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "));
        let means = (!words.is_empty()).then_some(words);
        return if d.status == PrStatus::Merged {
            at("merged", &icons::CIRCLE_CHECK, mc.merged_text, format!("Merged into {}", d.base), means)
        } else {
            at("closed", &icons::CLOSE, muted, "Closed without merging".into(), means)
        };
    }
    if let Some(fix) = PrFix::first(d)
        && let Some(chat) = s.chat_fixing(d)
    {
        let on = match fix {
            PrFix::Conflicts => format!("Conflicts with {}{how}", d.base),
            PrFix::Checks => format!("{} failed", failed()),
            PrFix::Review => format!("Changes requested{how}"),
        };
        return if chat.status == ThreadStatus::Waiting {
            over("asking", &icons::CIRCLE_HALF, mc.attention, "An agent needs your answer".into(), on)
        } else {
            over("fixing", &icons::CIRCLE_HALF, muted, "An agent is working on it".into(), on)
        };
    }
    if d.mergeable == Mergeable::Conflicts {
        return over(
            "conflicts",
            &icons::ALERT,
            mc.danger_text,
            format!("Conflicts with {}", d.base),
            format!("Both changed the same lines{how}"),
        );
    }
    if checks == Some(Checks::Failing) {
        // One is named, and opens its log. Several are counted, then named.
        let one = (count(Checks::Failing) == 1).then(failed);
        // The checks that would stop a merge are already in GitHub's answer.
        let means = if d.mergeable == Mergeable::Unstable {
            "Not required to merge".into()
        } else if one.is_some() {
            format!(
                "{} of {} passed",
                d.checks.len() - 1 - count(Checks::Pending) - count(Checks::Skipped),
                d.checks.len()
            )
        } else {
            failed()
        };
        let label = one.unwrap_or_else(|| plural(count(Checks::Failing), "check")) + " failed";
        return over("failing", &icons::ALERT, mc.danger_text, label, means);
    }
    if d.review == Some(Review::ChangesRequested) {
        let who = who(Verdict::ChangesRequested);
        return over(
            "changes",
            &icons::ALERT,
            mc.danger_text,
            "Changes requested".into(),
            format!("By {}{how}", if who.is_empty() { "a reviewer" } else { &who }),
        );
    }
    if d.wants_my_review() {
        return over(
            "yours",
            &icons::CIRCLE_HALF,
            mc.attention,
            "Waiting for your review".into(),
            checks_word(d).map(capital).unwrap_or_else(|| format!("{} asked for it", d.author)),
        );
    }
    if checks == Some(Checks::Pending) {
        let done = format!("{} of {} done", d.checks.len() - count(Checks::Pending), d.checks.len());
        let then = match (d.auto_merge, d.mergeable) {
            (true, _) => format!("{done}, then GitHub merges it"),
            (_, Mergeable::Unstable) => format!("{done}, not required to merge"),
            _ => done,
        };
        return over("running", &icons::CIRCLE_HALF, muted, "Checks running".into(), then);
    }
    let (key, label, means) = match d.mergeable {
        _ if d.status == PrStatus::Draft => ("draft", "Draft".to_owned(), format!("Not open for review yet{how}")),
        Mergeable::Behind => ("behind", format!("Behind {}", d.base), format!("{} has newer commits{how}", d.base)),
        _ if d.review == Some(Review::Required) => {
            ("review", "Waiting for a review".into(), format!("Someone has to approve it{how}"))
        }
        Mergeable::Blocked => {
            ("blocked", "GitHub blocked merging".into(), format!("One of the repository’s rules isn’t met{how}"))
        }
        Mergeable::Clean => {
            let by = who(Verdict::Approved);
            let means = match (checks == Some(Checks::Passing), by.is_empty()) {
                (true, false) => format!("Checks passed, approved by {by}"),
                (true, true) => "Checks passed".into(),
                (false, false) => format!("Approved by {by}"),
                (false, true) => format!("Nothing stands between it and {}", d.base),
            };
            return over("ready", &icons::CIRCLE_CHECK, mc.success_text, "Ready to merge".into(), means);
        }
        Mergeable::Unstable => {
            ("unstable", "Some checks haven’t passed".into(), "They aren’t required to merge".into())
        }
        _ => ("unknown", "Checking whether it can merge".into(), "GitHub is still working it out".into()),
    };
    let means = if d.auto_merge { "GitHub merges it when it’s ready".to_owned() } else { means };
    over(key, if d.status == PrStatus::Draft { &icons::CIRCLE } else { &icons::CIRCLE_HALF }, muted, label, means)
}

/// How the checks went, for the end of a sentence.
fn checks_word(d: &PrDetail) -> Option<&'static str> {
    Some(match d.checks_rollup()? {
        Checks::Failing => "checks failed",
        Checks::Pending => "checks running",
        Checks::Passing => "checks passed",
        Checks::Skipped => "checks skipped",
    })
}

fn capital(words: &str) -> String {
    let mut chars = words.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// The one place that carries a pull request from its first check to its merge. What it says
/// changes; where it is and where its button is don't.
fn journey(s: &Molly, d: &PrDetail, k: &Kit, mc: &MollyColors) -> El {
    let at = standing(s, d, k, mc);
    let listed = if at.checks { s.pr_detail.all_checks } else { s.pr_detail.details && !d.checks.is_empty() };
    let label = text(at.label.clone())
        .key("pr-status")
        .font(rune::TextStyle { weight: 500.0, ..k.ty.body })
        .color(k.c.text_base)
        .wrap();
    // One failed check is named, and its name opens its log.
    let mut failing = d.checks.iter().filter(|c| c.state == Checks::Failing && at.key == "failing");
    let log = failing
        .next()
        .filter(|c| failing.next().is_none() && crate::links::run_id(&c.url).is_some())
        .map(|c| c.url.clone());
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(match log {
            Some(url) => row()
                .key("pr-failed")
                .role("button")
                .label(streamer::plain(&format!("{}. Read the log", at.label)))
                .help("Read the log")
                .focusable(true)
                .self_start()
                .ml(-6.0)
                .px(6.0)
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(move |s: &mut Molly| s.show_check_log(&url))
                .child(label.min_w(0.0).shrink()),
            None => label,
        })
        .children(at.means.map(|m| {
            if !at.checks {
                row()
                    .min_h(22.0)
                    .center_y()
                    .child(text(m).font(k.ty.ui).color(k.c.text_muted).wrap().min_w(0.0).shrink())
            } else {
                // The checks open from the words about them.
                opens("pr-checks-all", m, s.pr_detail.all_checks, k, mc, |s| {
                    s.pr_detail.all_checks = !s.pr_detail.all_checks
                })
                .my(-1.0)
            }
        }))
        .children(merging(s).map(|_| merge_way(s, k, mc)));
    // The words keep a readable width, and the buttons go under them when that leaves no room.
    let line = row()
        .key("pr-merge-status")
        .w_full()
        .flex_wrap()
        .justify_between()
        .gap(12.0)
        .child(motion::piece(
            row()
                .key(at.key)
                .w(240.0)
                .grow(1.0)
                .gap(theme::GUTTER)
                .child(row().h(22.0).center_y().child(icon(at.glyph, theme::ICON_TOOL).color(at.ink)))
                .child(words),
        ))
        .children(actions(s, d, k, mc));
    col()
        .key("pr-journey")
        .w_full()
        .px(CARD_PAD)
        .py(CARD_PAD)
        .gap(12.0)
        .radius(theme::RADIUS_PANEL)
        .border(1.0, mc.card_edge)
        .child(line)
        .children(listed.then(|| checks(d, k, mc)))
}

/// The card's own inset.
const CARD_PAD: f32 = 2.0 * theme::GUTTER;

/// How it merges, said where the merge is confirmed. Pressing it offers the other ways.
fn merge_way(s: &Molly, k: &Kit, mc: &MollyColors) -> El {
    let method = s.pr_detail.merge_method;
    let open = s.overlay == Some(Overlay::MergeMethod);
    let way =
        opens("pr-merge-method", method.meaning().into(), open, k, mc, |s| s.toggle_overlay(Overlay::MergeMethod))
            .label(format!("How it merges: {}", method.meaning()))
            .my(-1.0);
    if s.pr_detail.busy.is_some() { way.disabled(true).opacity(0.5) } else { way }
}

/// The card's buttons: one filled, which names what happens, and at most one beside it. The filled
/// one is last, so it stays under the pointer as its words change.
fn actions(s: &Molly, d: &PrDetail, k: &Kit, mc: &MollyColors) -> Option<El> {
    let act = |key: &str, action: PrAction, label: String, primary| {
        button(key.into(), label, primary, k, mc, |_: &mut Molly| {}).on_press_tx(move |s: &mut Molly, tx| {
            s.press_pr_action(action, tx.clock());
        })
    };
    let method = s.pr_detail.merge_method;
    let busy =
        s.pr_detail.busy.as_ref().filter(|(key, _)| s.detail_key().as_ref() == Some(key)).map(|(_, action)| *action);
    let fix = PrFix::first(d);
    let now = matches!(d.mergeable, Mergeable::Clean | Mergeable::Unstable);
    let merge = if now { PrAction::Merge(method) } else { PrAction::AutoMerge(method) };
    let into = format!("Merge into {}", if d.base.chars().count() > 24 { "its base" } else { &d.base });
    // Whether the filled button names what is running now.
    let mut names = false;
    let (beside, main) = if let Some(action) = busy.filter(|a| a.doing().is_some()) {
        names = true;
        let was = action.confirms().then(|| not_now(k, mc));
        (was, act("pr-busy", action, action.doing().unwrap_or_default().into(), true).busy(true))
    } else if s.pr_detail.armed.is_some_and(PrAction::merges) {
        (
            Some(not_now(k, mc)),
            act("pr-merge", merge, if now { "Confirm merge" } else { "Merge when ready" }.into(), true),
        )
    } else if fix.is_some()
        && let Some(chat) = s.chat_fixing(d)
    {
        // It stops until it's answered, so then the way there is the main button.
        let (id, main) = (chat.id, chat.status == ThreadStatus::Waiting);
        (None, button("pr-fix-open".into(), "Open chat".into(), main, k, mc, move |s: &mut Molly| s.open_chat(id)))
    } else if let Some(fix) = fix {
        let anyway = (d.status == PrStatus::Open && now).then(|| act("pr-merge", merge, "Merge anyway".into(), false));
        names = s.pr_fixing() == Some(fix);
        (anyway, fix_button("pr-fix", s, fix, true, k, mc))
    } else {
        match d.status {
            PrStatus::Merged => return None,
            PrStatus::Closed => (None, act("pr-reopen", PrAction::Reopen, "Reopen pull request".into(), true)),
            PrStatus::Draft => (None, act("pr-ready", PrAction::Ready, "Mark ready for review".into(), true)),
            // Filled only once it's ready: before that, nothing here should invite a merge.
            PrStatus::Open if now && d.mergeable == Mergeable::Clean => (None, act("pr-merge", merge, into, true)),
            // Theirs to approve, so that comes first.
            PrStatus::Open if d.wants_my_review() && s.pr_reply_is_empty() => {
                names = busy == Some(PrAction::Approve);
                let label = action_label(s, PrAction::Approve, "Approve", "Approving");
                (None, act("pr-approve", PrAction::Approve, label, true))
            }
            // GitHub has nothing to wait for when the checks aren't required, so it can't merge this by itself.
            PrStatus::Open if now => (None, act("pr-merge", merge, "Merge anyway".into(), false)),
            // GitHub has it from here.
            PrStatus::Open if d.auto_merge => return None,
            PrStatus::Open => (None, act("pr-merge", merge, "Merge when ready".into(), false)),
        }
    };
    let waits = busy.is_some() || s.pr_fixing().is_some();
    let dimmed = |b: El| if waits { b.disabled(true).opacity(0.5) } else { b };
    Some(
        row()
            .key("pr-buttons")
            .flex_wrap()
            .gap(theme::GUTTER)
            .center_y()
            .shrink_by(0.0)
            .children(beside.map(dimmed))
            // What is running is said here alone, so it stays easy to read.
            .child(if names { main.disabled(true) } else { dimmed(main) }),
    )
}

fn not_now(k: &Kit, mc: &MollyColors) -> El {
    button("pr-not-now".into(), "Not now".into(), false, k, mc, |s: &mut Molly| s.pr_detail.armed = None)
}

/// A review button's label at rest, while it runs, and when it has just worked.
fn action_label(s: &Molly, action: PrAction, rest: &str, busy: &str) -> String {
    if s.pr_detail.busy.as_ref().is_some_and(|(key, a)| *a == action && s.detail_key().as_ref() == Some(key)) {
        busy.to_owned()
    } else if s.pr_did(action) {
        action.did().to_owned()
    } else {
        rest.to_owned()
    }
}

/// Hands what's wrong to an agent.
fn fix_button(key: &'static str, s: &Molly, fix: PrFix, primary: bool, k: &Kit, mc: &MollyColors) -> El {
    let busy = s.pr_fixing() == Some(fix);
    let label = if busy { fix.busy() } else { fix.label() };
    button(key.into(), label.into(), primary, k, mc, move |s: &mut Molly| s.fix_pr(fix)).busy(busy)
}

/// The review box: a comment for everyone, or a review that approves or asks for changes.
fn review_box(s: &Molly, d: &PrDetail, k: &Kit, mc: &MollyColors) -> El {
    let open = matches!(d.status, PrStatus::Open | PrStatus::Draft);
    let Some(key) = s.detail_key() else { return col() };
    let (empty, key_now) = (rune::TextEdit::default(), key.clone());
    let field = rune_kit::TextArea::new(s.pr_detail.replies.get(&key).unwrap_or(&empty))
        .auto_grow(1, 10)
        .width(None)
        .placeholder("Add a comment")
        .on_edit(move |s: &mut Molly| s.pr_detail.replies.entry(key.clone()).or_default())
        .build(k)
        .key("pr-reply");
    // The buttons for what's written come with the words.
    let written = s.pr_detail.replies.get(&key_now).is_some_and(|r| !r.text.trim().is_empty());
    let act = |key: &str, action: PrAction, rest: &str, busy: &str| {
        button(key.into(), action_label(s, action, rest, busy), false, k, mc, move |s: &mut Molly| s.pr_action(action))
    };
    let mut buttons = Vec::new();
    if written || s.pr_did(PrAction::Comment) {
        buttons.push(act("pr-comment", PrAction::Comment, "Comment", "Posting"));
    }
    // GitHub takes no review of your own pull request.
    if open && d.mine != Some(true) {
        if written || s.pr_did(PrAction::RequestChanges) {
            buttons.push(act("pr-request-changes", PrAction::RequestChanges, "Request changes", "Sending"));
        }
        if written || s.pr_did(PrAction::Approve) {
            buttons.push(act("pr-approve", PrAction::Approve, "Approve", "Approving"));
        }
    }
    let buttons = (!buttons.is_empty())
        .then(|| row().w_full().flex_wrap().justify_end().gap(theme::GUTTER).center_y().children(buttons));
    col().key("pr-review").w_full().gap(8.0).child(field).children(buttons)
}

/// How long ago, inside a sentence.
fn ago_said(then: i64) -> String {
    let when = ago(then, now());
    match when.as_str() {
        "now" => "just now".into(),
        w if w.starts_with(|c: char| c.is_ascii_digit()) => format!("{w} ago"),
        _ => format!("on {when}"),
    }
}

fn check_glyph(state: Checks, k: &Kit, mc: &MollyColors) -> El {
    let (glyph, ink) = match state {
        Checks::Passing => (&icons::CIRCLE_CHECK, mc.success_text),
        Checks::Failing => (&icons::ALERT, mc.danger_text),
        Checks::Pending => (&icons::CIRCLE_HALF, k.c.text_muted),
        Checks::Skipped => (&icons::CIRCLE, k.c.text_muted),
    };
    // From the slot's start, on the line of the heading and the merge status above.
    row().size(16.0, 16.0).center_y().child(icon(glyph, 14.0).color(ink))
}

/// Every check, what still needs something first.
fn checks(d: &PrDetail, k: &Kit, mc: &MollyColors) -> El {
    // Each row's highlight hangs outside the column, so its content keeps the card's line.
    let mut list = col().key("pr-checks").role("group").label("Checks").w_full().gap(1.0);
    let mut sorted: Vec<_> = d.checks.iter().enumerate().collect();
    sorted.sort_by_key(|(_, c)| match c.state {
        Checks::Failing => 0,
        Checks::Pending => 1,
        Checks::Passing => 2,
        Checks::Skipped => 3,
    });
    for (i, ch) in sorted {
        let name = ch.full_name();
        let mut r = row()
            .key(format!("pr-check-{i}"))
            .h(32.0)
            .mx(-theme::GUTTER)
            .px(theme::GUTTER)
            .gap(8.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .child(check_glyph(ch.state, k, mc))
            .child(one_line(name.clone()).font(k.ty.ui).color(k.c.text_base).grow(1.0).min_w(0.0))
            // The mark has said how it went, unless there is more to it.
            .children(
                (!matches!(ch.state, Checks::Passing | Checks::Pending) && ch.outcome != "Failure")
                    .then(|| text(ch.outcome.clone()).font(k.ty.small).color(mc.text_dim)),
            );
        if !ch.url.is_empty() {
            // One that has ended has a log to read here. Anything else is on its own page.
            let (url, log) = (ch.url.clone(), ch.state != Checks::Pending && crate::links::run_id(&ch.url).is_some());
            r = r
                .role(if log { "button" } else { "link" })
                .label(streamer::plain(&format!(
                    "{name}, {}. {}",
                    ch.outcome,
                    if log { "Read the log" } else { "Open on the web" }
                )))
                .focusable(true)
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(move |s: &mut Molly, tx| if log { s.show_check_log(&url) } else { s.open_link(&url, tx) })
                .child(icon(&icons::CHEVRON_RIGHT, 12.0).color(mc.text_dim));
        }
        list = list.child(r);
    }
    list
}

/// Who looks at it and how it's filed, as label and value lines.
fn people(d: &PrDetail, k: &Kit, mc: &MollyColors) -> El {
    let c = &k.c;
    let fact = |label: &'static str, value: El| {
        row()
            .w_full()
            .gap(theme::GUTTER)
            .child(row().h(28.0).w(88.0).center_y().shrink_by(0.0).child(text(label).font(k.ty.ui).color(c.text_muted)))
            .child(value.min_h(28.0).center_y().grow(1.0).min_w(0.0))
    };
    let person = |name: &str| {
        row()
            .gap(theme::GUTTER)
            .center_y()
            .min_w(0.0)
            .shrink()
            .child(super::pull_requests::avatar(name))
            .child(one_line(name).font(k.ty.ui).color(c.text_base).min_w(0.0).shrink())
    };
    let quiet = |words: String| text(words).font(k.ty.ui).color(mc.text_dim);
    let branch =
        |name: &str| text(name.to_owned()).font(k.ty.ui).color(c.text_base).truncate_middle().shrink().min_w(24.0);
    let mut facts = col().key("pr-facts").role("group").label("Details").w_full().child(fact(
        "Branch",
        row()
            .key("pr-branches")
            .gap(6.0)
            .min_w(0.0)
            .child(branch(&d.head))
            .child(quiet("into".into()).shrink_by(0.0))
            .child(branch(&d.base)),
    ));
    // An author who looks after their own pull request is no news.
    let assigned = d.assignees.iter().any(|name| *name != d.author);
    if !d.reviewers.is_empty() {
        let mut who = col();
        for r in &d.reviewers {
            let (glyph, ink, state): (&'static Icon, _, &str) = match r.verdict {
                Some(Verdict::Approved) => (&icons::CIRCLE_CHECK, mc.success_text, "approved"),
                Some(Verdict::ChangesRequested) => (&icons::ALERT, mc.danger_text, "requested changes"),
                Some(Verdict::Commented) => (&icons::COMMENT, c.text_muted, "commented"),
                Some(Verdict::Dismissed) => (&icons::CIRCLE, c.text_muted, "review dismissed"),
                None => (&icons::CIRCLE_HALF, c.text_muted, "hasn’t reviewed yet"),
            };
            who = who.child(
                row()
                    .h(28.0)
                    .w_full()
                    .gap(theme::GUTTER)
                    .center_y()
                    .role("img")
                    .label(streamer::plain(&format!("{}: {state}", r.name)))
                    .child(person(&r.name))
                    .child(
                        row()
                            .gap(6.0)
                            .center_y()
                            .shrink_by(0.0)
                            .child(icon(glyph, theme::ICON_ROW).color(ink))
                            .child(quiet(state.into())),
                    ),
            );
        }
        facts = facts.child(fact("Reviewers", who));
    }
    if assigned {
        facts = facts.child(fact(
            "Assignees",
            row().flex_wrap().gap(12.0).children(d.assignees.iter().map(|name| person(name))),
        ));
    }
    if !d.labels.is_empty() {
        facts = facts.child(fact(
            "Labels",
            row().child(text(d.labels.join(", ")).font(k.ty.ui).color(c.text_base).wrap().min_w(0.0).shrink()),
        ));
    }
    if let Some(m) = &d.milestone {
        facts = facts.child(fact("Milestone", row().child(text(m.clone()).font(k.ty.ui).color(c.text_base))));
    }
    facts
}

/// What was said about lines of the code and still waits for an answer.
fn code_comments(s: &Molly, d: &PrDetail, k: &Kit, mc: &MollyColors) -> Option<El> {
    if d.threads.is_none() {
        let url = format!("{}/files", d.url);
        return Some(
            row()
                .key("pr-threads")
                .w_full()
                .gap(theme::GUTTER)
                .center_y()
                .child(
                    text("GitHub didn’t return the comments on the code.")
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(button("pr-threads-web".into(), "View on GitHub".into(), false, k, mc, move |s| {
                    s.open_link_later(url.clone())
                })),
        );
    }
    let open = d.open_threads().count();
    if open == 0 {
        return None;
    }
    let now = now();
    let mut list = col().w_full().gap(16.0);
    for (i, t) in d.open_threads().enumerate() {
        let name = t.path.rsplit_once('/').map_or(t.path.as_str(), |(_, name)| name);
        let name = t.line.map_or_else(|| name.to_owned(), |line| format!("{name}:{line}"));
        let mut thread = col()
            .key(format!("pr-thread-{i}"))
            .w_full()
            .gap(theme::GUTTER)
            .child(file_line(i, d, t, &name, k, mc))
            .children((!t.code.is_empty()).then(|| {
                memo(format!("pr-thread-{i}-code"), (&t.path, &t.code, theme::stamp()), || {
                    col()
                        .w_full()
                        .py(4.0)
                        .radius(theme::RADIUS_ROW)
                        .fill(mc.code_well)
                        .clip_rounded(theme::RADIUS_ROW)
                        .child(code::changes(&t.path, &t.code, k, mc))
                })
            }));
        for (n, c) in t.comments.iter().enumerate() {
            thread = thread.child(said(c, format!("pr-thread/{i}/{n}"), now, k, mc));
        }
        list = list.child(thread);
    }
    let live = matches!(d.status, PrStatus::Open | PrStatus::Draft);
    let answer = (live && PrFix::first(d) != Some(PrFix::Review) && s.chat_fixing(d).is_none())
        .then(|| fix_button("pr-answer", s, PrFix::Review, false, k, mc).self_start());
    Some(
        col()
            .key("pr-threads")
            .role("group")
            .label("Comments on the code")
            .w_full()
            .gap(16.0)
            .child(list)
            .children(answer),
    )
}

/// The file and line a comment is on. Pressing it shows the file's changes.
fn file_line(i: usize, d: &PrDetail, t: &crate::pr_detail::PrThread, name: &str, k: &Kit, mc: &MollyColors) -> El {
    let line = row()
        .key(format!("pr-thread-{i}-file"))
        .h(28.0)
        .mx(-theme::GUTTER)
        .px(theme::GUTTER)
        .gap(theme::GUTTER)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .help(streamer::plain(&t.place()))
        .child(text(name.to_owned()).font(k.ty.ui).color(k.c.text_muted).truncate_middle().shrink().min_w(24.0));
    if !d.files.iter().any(|f| f.path == t.path) {
        return line;
    }
    let path = t.path.clone();
    line.role("button")
        .label(streamer::plain(&format!("Show the changes to {}", t.path)))
        .focusable(true)
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(move |s: &mut Molly, tx| {
            let keyboard = tx.focus_visible();
            if let Some(at) = s.show_pr_file(&path) {
                tx.focus_when_shown(format!("pr-file-{at}"), keyboard);
            }
        })
}

/// One comment or review: who, what, when and the words.
fn said(e: &PrEvent, key: String, now: i64, k: &Kit, mc: &MollyColors) -> El {
    // Words alone are a comment. A review says what it decided.
    let what = e.verdict.filter(|v| *v != Verdict::Commented).map(Verdict::label);
    let head = row()
        .gap(8.0)
        .center_y()
        .child(text(e.author.clone()).font(k.ty.ui_medium).color(k.c.text_base))
        .children(what.map(|what| text(what).font(k.ty.ui).color(mc.text_dim)))
        .children(e.when.map(|t| text(ago(t, now)).font(k.ty.ui).color(mc.text_dim)));
    let mut body = col().grow(1.0).min_w(0.0).gap(4.0).child(head);
    if !e.body.trim().is_empty() {
        body = body.child(markdown(&e.body, &key, false, k, mc));
    }
    row().key(key).w_full().gap(8.0).child(super::pull_requests::avatar(&e.author)).child(body)
}

/// What was said, and the box to answer in. A review without words is on the card already.
fn conversation(s: &Molly, d: &PrDetail, k: &Kit, mc: &MollyColors) -> El {
    let now = now();
    let list = d
        .events
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.body.trim().is_empty())
        .map(|(i, e)| said(e, format!("pr-event-{i}"), now, k, mc));
    let said = (list.clone().count() > 0).then(|| col().w_full().gap(16.0).children(list));
    // The box is further from the last comment than the comments are from each other.
    col()
        .key("pr-conversation")
        .role("group")
        .label("Conversation")
        .w_full()
        .gap(3.0 * theme::GUTTER)
        .children(said)
        .child(review_box(s, d, k, mc))
}

/// What it changes: one line, which opens to the files, and past them to the commits.
fn changes(s: &Molly, d: &PrDetail, k: &Kit, mc: &MollyColors, dark: bool) -> El {
    let at = &s.pr_detail;
    let n = d.changed_files.max(d.files.len() as u64) as usize;
    let line = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(opens("pr-files-open", format!("{} changed", plural(n, "file")), at.files, k, mc, |s| {
            s.pr_detail.files = !s.pr_detail.files
        }))
        .child(
            row()
                .key("pr-stats")
                .role("img")
                .gap(6.0)
                .center_y()
                .shrink_by(0.0)
                .label(counts(d.additions, d.deletions))
                .children(stats_label(d.additions as usize, d.deletions as usize, k, mc)),
        );
    let inside = at.files.then(|| {
        col()
            .w_full()
            .gap(theme::GUTTER)
            .child(files(s, d, k, mc, dark))
            .child(opens("pr-commits-open", plural(d.commits.len(), "commit"), at.commits, k, mc, |s| {
                s.pr_detail.commits = !s.pr_detail.commits
            }))
            .children(at.commits.then(|| commits(d, k, mc)))
    });
    col().key("pr-changes").w_full().gap(theme::GUTTER).child(line).children(inside)
}

/// The space between two parts: more than twice what's inside one.
const PART_GAP: f32 = 4.0 * theme::GUTTER;

/// Lines added and removed, in words.
fn counts(added: u64, removed: u64) -> String {
    format!("{} added, {removed} removed", plural(added as usize, "line"))
}

/// A long diff's lines, of which only the pieces near the view are laid out.
fn long_lines(diff: &PrDiff, k: &Kit, mc: &MollyColors) -> El {
    let line_height = k.ty.mono.line_height;
    let rows = Rc::new(code::pieces(&diff.lines.path, &diff.lines.patch, PIECE_LINES));
    let heights = rows.clone();
    let (path, kit, colors, appearance) = (diff.lines.path.clone(), k.clone(), *mc, theme::capture());
    col()
        .key("pr-diff-lines")
        .w_full()
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            rows.len(),
            PIECE_LINES as f32 * line_height,
            |_: &Molly, at| format!("lines-{at}").into(),
            move |_: &Molly, at| theme::in_frame(appearance.clone(), || code::change(&rows[at], &path, &kit, &colors)),
        )
        // Lines don't wrap, so the page knows its full length before it draws them.
        .virtual_row_heights(move |_: &Molly, at| heights[at].lines as f32 * line_height)
        .virtual_row_heights_version(diff.id)
        .virtual_rows_version(diff.id)
}

/// An open file's diff. The page is built again on every change in the window, and copying each
/// open patch every time was what made it slow, so this is built once for each version of a file.
fn file_diff(i: usize, diff: &PrDiff, k: &Kit, mc: &MollyColors, dark: bool) -> El {
    memo(format!("pr-diff-{i}"), (diff.id, &diff.lines.path, dark, theme::stamp()), || {
        let long = diff.lines.patch.lines().count() > WHOLE_LINES;
        // The row above names the file and its counts, so the diff opens straight to its lines,
        // at full length: the page scrolls, not the diff.
        col()
            .w_full()
            .mb(8.0)
            .py(8.0)
            .radius(theme::RADIUS_ROW)
            .fill(mc.code_well)
            .clip_rounded(theme::RADIUS_ROW)
            .child(if long {
                long_lines(diff, k, mc)
            } else {
                code::changes(&diff.lines.path, &diff.lines.patch, k, mc)
            })
    })
}

fn files(s: &Molly, d: &PrDetail, k: &Kit, mc: &MollyColors, dark: bool) -> El {
    let c = &k.c;
    let mut list = col().key("pr-files").role("group").label("Changed files").w_full().gap(4.0);
    let shown = d.files.len();
    let mut notes = Vec::new();
    if d.changed_files == 0 && shown == 0 {
        notes.push("No changed files in this pull request.".to_owned());
    } else if d.changed_files > shown as u64 {
        notes.push(format!("GitHub returned {shown} of {} files.", d.changed_files));
    }
    match &d.diffs {
        Err(NoDiff::TooLarge) => notes.push("This diff is too large to show here.".to_owned()),
        Err(NoDiff::Failed(why)) => notes.push(format!("The file list loaded, but the diff didn’t. {why}")),
        Ok(_) => {}
    }
    if !notes.is_empty() {
        let url = format!("{}/files", d.url);
        list = list.child(
            row()
                .key("pr-files-note")
                .w_full()
                .gap(theme::GUTTER)
                .center_y()
                .child(text(notes.join(" ")).font(k.ty.ui).color(c.text_muted).wrap().grow(1.0).min_w(0.0))
                .child(button("pr-files-web".into(), "View on GitHub".into(), false, k, mc, move |s| {
                    s.open_link_later(url.clone())
                })),
        );
    }
    let diffs: HashMap<&str, &PrDiff> = d.diffs.iter().flatten().map(|diff| (diff.lines.path.as_str(), diff)).collect();
    for (i, f) in d.files.iter().enumerate() {
        let open = s.pr_detail.expanded.contains(&f.path);
        let diff = diffs.get(f.path.as_str()).copied();
        let has_diff = diff.is_some_and(|x| !x.lines.patch.is_empty());
        let path = f.path.clone();
        let (dir, name) = f.path.rsplit_once('/').map_or(("", f.path.as_str()), |(a, b)| (a, b));
        // A renamed file says what it was called.
        let from = diff.and_then(|x| x.from.as_deref());
        let change = match from {
            Some(from) if f.change == "copied" => format!("copied from {from}"),
            Some(from) => format!("renamed from {from}"),
            None => f.change.clone(),
        };
        let about = [f.path.as_str(), change.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        // Without any diff the note on top has said why, once.
        let (tag, why) = d.diffs.is_ok().then(|| no_lines(f, diff)).flatten().unwrap_or_default();
        let about = format!("{about}, {}", counts(f.additions, f.deletions));
        let about = if why.is_empty() { about } else { format!("{about}. {why}") };
        let mut r = crate::tips::cut_and(
            row().key(format!("pr-file-{i}")),
            if dir.is_empty() { "name" } else { "folder" },
            streamer::plain(&f.path),
            why,
        )
        .h(32.0)
        .mx(-theme::GUTTER)
        .px(theme::GUTTER)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .child(
            row().size(12.0, 12.0).center().children(has_diff.then(|| crate::shell::disclosure(open, k, mc.text_dim))),
        )
        .child(
            text(name.to_owned())
                .key("name")
                .font(k.ty.ui_medium)
                .color(c.text_base)
                .truncate_middle()
                .shrink()
                .min_w(24.0),
        )
        .child(text(dir.to_owned()).key("folder").font(k.ty.ui).color(mc.text_dim).truncate_head().grow(1.0).min_w(0.0))
        .children((!change.is_empty() && change != "modified").then(|| {
            let label = text(change.clone()).font(k.ty.text_xsmall).color(mc.text_dim);
            if from.is_some() { label.truncate_middle().max_w(240.0).shrink().min_w(0.0) } else { label }
        }))
        .children((!tag.is_empty()).then(|| text(tag).font(k.ty.text_xsmall).color(mc.text_dim)))
        .children(stats_label(f.additions as usize, f.deletions as usize, k, mc));
        r = if has_diff {
            r.role("button")
                .label(streamer::plain(&format!("{} {about}", if open { "Hide" } else { "Show" })))
                .expanded(open)
                .focusable(true)
                .hover(mc.hover)
                .press(mc.press)
                .on_press(move |s: &mut Molly| s.toggle_pr_file(&path))
        } else {
            r.role("group").label(streamer::plain(&about))
        };
        list = list.child(r);
        if let Some(diff) = diff.filter(|_| has_diff) {
            // Its own room makes up the list's gap, so nothing is left of it once it's shut.
            let lines = open.then(|| col().key("lines").w_full().pt(4.0).child(file_diff(i, diff, k, mc, dark)));
            list = list.child(crate::motion::fold(format!("pr-under-{i}")).mt(-4.0).children(lines));
        }
    }
    list
}

fn commits(d: &PrDetail, k: &Kit, mc: &MollyColors) -> El {
    let c = &k.c;
    let now = now();
    let mut list = col().key("pr-commits").w_full().gap(1.0);
    if d.commits.is_empty() {
        let url = format!("{}/commits", d.url);
        return list
            .gap(theme::GUTTER)
            .items_center()
            .child(text("GitHub returned no commits for this pull request.").font(k.ty.ui).color(c.text_muted).wrap())
            .child(button("pr-commits-web".into(), "View on GitHub".into(), false, k, mc, move |s| {
                s.open_link_later(url.clone())
            }));
    }
    for (i, cm) in d.commits.iter().enumerate() {
        let meta = match cm.when {
            Some(t) => format!("{} · {}", cm.author, ago(t, now)),
            None => cm.author.clone(),
        };
        list = list.child(
            row()
                .key(format!("pr-commit-{i}"))
                .w_full()
                .py(6.0)
                .gap(12.0)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .child(
                    row()
                        .h(22.0)
                        .px(6.0)
                        .center_y()
                        .radius(theme::RADIUS_MARK)
                        .fill(mc.code_chip)
                        .child(text(cm.oid.clone()).font(k.ty.mono).color(c.text_base)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(one_line(cm.headline.clone()).font(k.ty.ui).color(c.text_base).min_w(0.0))
                        .child(one_line(meta).font(k.ty.text_xsmall).color(mc.text_dim).min_w(0.0)),
                ),
        );
    }
    list
}

pub fn build(s: &Molly, k: &Kit, dark: bool) -> El {
    let c = &k.c;
    let mc = theme::colors(dark);
    let page = col().key("page-pr-detail").w_full().h_full().fill(c.bg_base);
    let refresh = || button("pr-detail-retry".into(), "Try again".into(), true, k, &mc, |s: &mut Molly| s.refresh_pr());
    let page = if s.pr_detail_loading() {
        if !matches!(s.pr_shown(), Some(Ok(_))) {
            return page.child(loading_state("Reading pull request from GitHub", k));
        }
        page
    } else if let Some(why) = s.detail_key().and_then(|key| s.pr_detail.stale.get(&key)) {
        page.child(cached(format!("Showing the previous version. {why}"), k))
    } else {
        page
    };
    let d = match s.pr_shown() {
        None => return page.child(loading_state("Reading pull request from GitHub", k)),
        Some(Err(PrError::GhMissing)) => {
            let install = button("pr-install-gh".into(), "Install GitHub CLI".into(), true, k, &mc, |s: &mut Molly| {
                s.open_pr_page(INSTALL_URL)
            });
            let install = then_check_again(install, k, &mc, |s| s.refresh_pr());
            return page.child(empty(
                "GitHub CLI isn't installed",
                Some("Molly reads pull requests with gh, GitHub's own CLI.".into()),
                Some(install),
                k,
            ));
        }
        Some(Err(PrError::SignedOut)) => {
            let sign_in = button("pr-sign-in".into(), "Sign in to GitHub".into(), true, k, &mc, |s: &mut Molly| {
                s.sign_in_to_github()
            });
            return page.child(empty(
                "Not signed in to GitHub",
                Some("It takes a minute in your browser.\nMolly never sees your password.".into()),
                Some(sign_in),
                k,
            ));
        }
        Some(Err(PrError::NotGitHub)) => return page.child(empty("Not a GitHub repository", None, Some(refresh()), k)),
        Some(Err(PrError::Failed(why))) => {
            return page.child(empty("Couldn't load this pull request", Some(why.clone()), Some(refresh()), k));
        }
        Some(Ok(d)) => d,
    };

    let description = (!d.body.trim().is_empty()).then(|| {
        col()
            .key("pr-description")
            .role("group")
            .label("Description")
            .w_full()
            .child(markdown(&d.body, "pr", false, k, &mc))
    });
    let column = col()
        .w_full()
        .max_w(theme::READING_W)
        .px(24.0)
        .pt(12.0)
        .pb(40.0)
        .gap(PART_GAP)
        .child(
            col()
                .w_full()
                .gap(3.0 * theme::GUTTER)
                .child(hero(s, d, k, &mc))
                .children(s.pr_detail.details.then(|| people(d, k, &mc)))
                .child(journey(s, d, k, &mc)),
        )
        .child(col().w_full().gap(CARD_PAD).children(description).child(changes(s, d, k, &mc, dark)))
        .children(code_comments(s, d, k, &mc))
        .child(conversation(s, d, k, &mc));
    page.child(col().w_full().grow(1.0).min_h(0.0).items_center().child(column).scroll(ScrollSpec::default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_and_stats_say_their_changes_in_words() {
        let mut s = crate::tests::hermetic();
        crate::pr_detail::scene(&mut s);
        s.pr_detail.files = true;
        let d = s.pr_detail.cache.values_mut().next().unwrap().as_mut().unwrap();
        d.files[1].change = "renamed".into();
        d.files[1].additions = 0;
        d.diffs = Ok(crate::pr_detail::split_diff(
            "diff --git a/src/net/fetch.rs b/src/net/fetch.rs\n--- a/src/net/fetch.rs\n+++ b/src/net/fetch.rs\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/old.rs b/src/net/tests.rs\nsimilarity index 100%\nrename from old.rs\nrename to src/net/tests.rs\n",
        ));
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1100.0, 760.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        let label = |key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .and_then(|e| e.label.clone())
                .unwrap_or_default()
        };
        assert_eq!(label("pr-stats"), "48 lines added, 6 removed");
        assert_eq!(label("pr-file-0"), "Show src/net/fetch.rs, modified, 40 lines added, 6 removed");
        assert_eq!(
            label("pr-file-1"),
            "src/net/tests.rs, renamed from old.rs, 0 lines added, 0 removed. Renamed without changes to its contents."
        );
        crate::tests::snap_window(&mut rt, "pr-files-reasons");
    }

    /// The window at `size` with one of the trouble scenes in it.
    fn shown(size: (f32, f32), fix: PrFix, change: impl FnOnce(&mut PrDetail)) -> rune::Runtime<Molly> {
        let mut s = crate::tests::hermetic();
        crate::pr_detail::trouble_scene(&mut s, fix);
        change(s.pr_detail.cache.values_mut().next().unwrap().as_mut().unwrap());
        let mut rt = rune::Runtime::new(s, crate::shell::view, size, rune::Env::new(false, 1.0));
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(1.0);
        rt
    }

    fn press(rt: &mut rune::Runtime<Molly>, key: &str) {
        crate::tests::click(rt, key);
        rt.settle_all();
        rt.frame(1.0);
    }

    #[test]
    fn the_checks_open_from_the_words_about_them() {
        let mut rt = shown((1100.0, 760.0), PrFix::Checks, |d| {
            let passed = d.checks[1].clone();
            d.checks.extend(std::iter::repeat_n(passed, 10));
        });
        assert!(rt.find("pr-check-0").is_none(), "the card names the failing one, the rest wait");
        press(&mut rt, "pr-checks-all");
        assert!(rt.find("pr-check-0").is_some() && rt.find("pr-check-11").is_some());
        crate::tests::snap_window(&mut rt, "pr-many-checks");
        press(&mut rt, "pr-checks-all");
        assert!(rt.find("pr-check-11").is_none());
    }

    #[test]
    fn a_comment_leads_to_the_changes_it_is_about() {
        let mut rt = shown((1100.0, 2000.0), PrFix::Review, |d| {
            d.files.pop();
        });
        crate::tests::snap_window(&mut rt, "pr-whole-page");
        let line = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("pr-thread-1-file")).unwrap();
        assert_ne!(line.role, "button", "a file no longer in it leads nowhere");
        press(&mut rt, "pr-thread-0-file");
        assert!(
            rt.state.pr_detail.files
                && rt.state.pr_detail.expanded.contains("src/net/fetch.rs")
                && rt.find("pr-file-0").is_some()
        );
    }

    #[test]
    fn the_smallest_window_holds_the_title_line_and_the_way_forward() {
        for fix in [PrFix::Checks, PrFix::Review, PrFix::Conflicts] {
            let mut rt = shown((560.0, 480.0), fix, |d| d.head = "a-branch-with-a-very-long-name-from-an-agent".into());
            let rect = |key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect);
            let [x, _, w, _] = rect("pr-hero").unwrap();
            let (x, w) = (x - 6.0, w + 12.0);
            for key in ["pr-status", "pr-checks-all", "pr-about", "pr-files-open", "pr-stats", "pr-fix"] {
                let [bx, _, bw, _] = rect(key).unwrap_or_else(|| panic!("{key} shows"));
                assert!(bx >= x - 0.1 && bx + bw <= x + w + 0.1, "{key} {bx} {bw} in {x} {w}");
            }
            crate::tests::snap_window(&mut rt, &format!("pr-small-{}", fix.label().len() + fix as usize));
        }
    }

    #[test]
    fn its_standing_is_said_in_plain_words() {
        let mut s = crate::tests::hermetic();
        crate::pr_detail::scene(&mut s);
        let (k, mc) = (theme::kit(true, true), theme::colors(true));
        let mut said = |change: &dyn Fn(&mut PrDetail)| {
            change(s.pr_detail.cache.values_mut().next().unwrap().as_mut().unwrap());
            let Some(Ok(d)) = s.pr_shown() else { panic!() };
            let at = standing(&s, d, &k, &mc);
            format!("{}: {}", at.label, at.means.unwrap_or_default())
        };
        assert_eq!(said(&|_| {}), "Ready to merge: Checks passed, approved by sam");
        assert_eq!(said(&|d| d.reviewers.clear()), "Ready to merge: Checks passed");
        assert_eq!(said(&|d| d.checks[0].state = Checks::Pending), "Checks running: 1 of 2 done");
        assert_eq!(said(&|d| d.auto_merge = true), "Checks running: 1 of 2 done, then GitHub merges it");
        assert_eq!(said(&|d| d.checks[0].state = Checks::Failing), "test (macos) failed: 1 of 2 passed");
        assert_eq!(
            said(&|d| (d.review, d.checks[0].state) = (Some(Review::ChangesRequested), Checks::Passing)),
            "Changes requested: By a reviewer, checks passed"
        );
        assert_eq!(
            said(&|d| d.mergeable = Mergeable::Conflicts),
            "Conflicts with main: Both changed the same lines, checks passed"
        );
        assert_eq!(
            said(&|d| (d.status, d.ended, d.merged_by) = (PrStatus::Merged, Some(now()), Some("ana".into()))),
            "Merged into main: By ana just now"
        );
        assert_eq!(named(&["a".into(), "b".into(), "c".into()]), "a and 2 more");
    }

    /// Where the card and its main button are, and what they say.
    fn card(rt: &rune::Runtime<Molly>) -> (f32, f32, String) {
        let all = rt.elements();
        let of = |key: &str| all.iter().find(|e| e.key.as_deref() == Some(key));
        let button = ["pr-busy", "pr-fix-open", "pr-fix", "pr-merge"].into_iter().find_map(of);
        (
            of("pr-journey").unwrap().rect[1],
            button.map_or(0.0, |b| b.rect[0] + b.rect[2]),
            button.and_then(|b| b.label.clone()).unwrap_or_default(),
        )
    }

    #[test]
    fn one_card_carries_it_from_a_failed_check_to_merged() {
        let mut rt = shown((1100.0, 760.0), PrFix::Checks, |_| {});
        let (top, right, label) = card(&rt);
        assert_eq!(label, "Fix in chat");
        let at = |rt: &mut rune::Runtime<Molly>, says: &str| {
            rt.frame(2.0);
            rt.settle_all();
            rt.frame(3.0);
            let (y, x, label) = card(rt);
            assert_eq!(label, says);
            assert!(
                (y - top).abs() < 0.6 && (x == 0.0 || (x - right).abs() < 0.6),
                "{says}: the card and its button stay put"
            );
        };
        rt.update(|s, _| crate::pr_detail::journey_scene(s, "fixing"));
        at(&mut rt, "Open chat");
        rt.update(|s, _| s.threads[0].status = ThreadStatus::Waiting);
        at(&mut rt, "Open chat");
        assert!(
            rt.elements().iter().any(|e| e.text.as_deref() == Some("An agent needs your answer")),
            "it stopped to ask"
        );
        rt.update(|s, _| {
            s.threads.clear();
            crate::pr_detail::journey_scene(s, "running");
        });
        at(&mut rt, "Merge when ready");
        rt.update(|s, _| crate::pr_detail::scene(s));
        at(&mut rt, "Merge into main");
        press(&mut rt, "pr-merge");
        at(&mut rt, "Confirm merge");
        press(&mut rt, "pr-not-now");
        at(&mut rt, "Merge into main");
        press(&mut rt, "pr-merge");
        // Choosing another way keeps the question open, about that way.
        press(&mut rt, "pr-merge-method");
        press(&mut rt, "pr-method-rebase");
        at(&mut rt, "Confirm merge");
        assert_eq!(rt.state.pr_detail.armed, Some(PrAction::Merge(crate::pr_detail::MergeMethod::Rebase)));
        rt.update(|s, _| {
            s.pr_detail.armed = None;
            crate::pr_detail::journey_scene(s, "merging");
        });
        at(&mut rt, "Merging");
        rt.update(|s, _| {
            s.pr_detail.busy = None;
            crate::pr_detail::journey_scene(s, "merged");
        });
        at(&mut rt, "");
        assert!(rt.find("pr-buttons").is_none(), "nothing left to do");
    }

    /// A key that says what is happening is the one place that does, so it isn't dimmed as the keys
    /// that have to wait are.
    #[test]
    fn what_is_under_way_is_said_at_full_strength() {
        let mut wrong = Vec::new();
        for (word, whole, scene) in [
            ("Merging", true, (|s| crate::pr_detail::journey_scene(s, "merging")) as fn(&mut Molly)),
            // Posting a comment holds the merge up, and the merge isn't what's running.
            ("Merge into main", false, |s| {
                crate::pr_detail::scene(s);
                s.pr_detail.busy = s.detail_key().map(|key| (key, PrAction::Comment));
            }),
            ("Approving", true, |s| {
                crate::pr_detail::scene(s);
                s.pr_detail.busy = s.detail_key().map(|key| (key, PrAction::Approve));
                let d = s.pr_detail.cache.values_mut().next().unwrap().as_mut().unwrap();
                (d.mine, d.review, d.mergeable) =
                    (Some(false), Some(crate::pull_requests::Review::Required), Mergeable::Blocked);
            }),
            ("Reading the logs", true, |s| {
                crate::pr_detail::trouble_scene(s, PrFix::Checks);
                s.pr_detail.fixing = s.detail_key().map(|key| (key, PrFix::Checks));
            }),
            ("Creating", true, |s| {
                crate::pr_create::scene(s, None);
                s.pr_create.busy = true;
            }),
            ("Sending", true, |s| {
                crate::put_on_github::scene(s);
                s.put_on_github.busy = true;
            }),
        ] {
            let mut s = crate::tests::hermetic();
            scene(&mut s);
            let mut rt = rune::Runtime::new(s, crate::shell::view, (1100.0, 760.0), rune::Env::new(false, 1.0));
            rt.set_system_reduced_motion(true);
            for _ in 0..30 {
                rt.frame(1.0 / 60.0);
            }
            let said = rt.elements().into_iter().find(|e| e.text.as_deref() == Some(word));
            let said = said.unwrap_or_else(|| panic!("{word} isn't on screen"));
            if (said.opacity == 1.0) != whole {
                wrong.push(format!("{word} at {}%", (said.opacity * 100.0).round()));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join(", "));
    }

    #[test]
    fn a_review_offers_what_it_can_send() {
        let mut rt = shown((1100.0, 2000.0), PrFix::Review, |_| {});
        let shows = |rt: &rune::Runtime<Molly>| {
            ["pr-comment", "pr-request-changes", "pr-approve"].map(|key| rt.find(key).is_some())
        };
        assert_eq!(shows(&rt), [false; 3], "nothing to send yet");
        press(&mut rt, "pr-actions");
        assert!(rt.find("pr-menu-approve").is_some());
        rt.update(|s, _| s.overlay = None);
        let key = rt.state.detail_key().unwrap();
        rt.update(|s, _| {
            s.pr_detail.replies.insert(key.clone(), rune::TextEdit::new("Please rename it"));
        });
        rt.frame(2.0);
        assert_eq!(shows(&rt), [true, true, true]);
        rt.update(|s, _| s.pr_detail.cache.get_mut(&key).unwrap().as_mut().unwrap().mine = Some(true));
        rt.frame(3.0);
        assert_eq!(shows(&rt), [true, false, false], "nobody reviews their own");
    }

    #[test]
    fn someone_asked_to_approve_it_can_do_that_first() {
        let mut rt = shown((1100.0, 760.0), PrFix::Review, |d| {
            // The repository doesn't insist, but ana was asked, and ana is looking.
            (d.review, d.me) = (None, Some("ana".into()));
            d.threads = Some(Vec::new());
        });
        assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("Waiting for your review")));
        crate::tests::snap_window(&mut rt, "pr-yours");
        rt.update(|s, _| {
            s.pr_detail.cache.values_mut().next().unwrap().as_mut().unwrap().review = Some(Review::Required)
        });
        rt.frame(2.0);
        assert!(rt.find("pr-approve").is_some() && rt.find("pr-merge").is_none());
        rt.update(|s, _| s.pr_detail.cache.values_mut().next().unwrap().as_mut().unwrap().mine = Some(true));
        rt.frame(2.0);
        assert!(rt.find("pr-approve").is_none() && rt.find("pr-merge").is_some(), "not on your own");
    }
}
