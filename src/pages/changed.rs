//! The files a turn changed, listed under its answer. A row opens the file beside the chat.

use rune::{El, col, row};
use rune_kit::Kit;

use crate::state::Molly;
use crate::streamer::{one_line, text};
use crate::theme::{self, MollyColors};
use crate::thread::{FileDiff, Item, Thread, ToolState, Touched};
use crate::trail::{Call, Kind};

/// A list longer than this shows its first files and a line for the rest.
const FEW: usize = 3;
pub(super) const ROW_H: f32 = 36.0;
/// From the outline to what a row says, the same on both sides.
pub(super) const PAD: f32 = 12.0;
/// Close enough that the eye goes from a name to its count.
pub(super) const LIST_W: f32 = 56.0 * theme::GUTTER;

/// One file, with what the whole turn did to it.
struct Changed {
    path: String,
    /// Lines added and removed, unless an agent wrote it without saying what changed.
    lines: Option<(usize, usize)>,
    /// The turn made it.
    new: bool,
}

/// Every file the turn's finished steps changed, each time one did, with its diff when it came with
/// one. Some agents only name the file they wrote, and a subagent's steps never carry a diff.
fn edits(turn: &[Item]) -> impl Iterator<Item = (&str, Option<&FileDiff>)> {
    turn.iter().enumerate().flat_map(|(at, item)| {
        let mut out = Vec::new();
        let Item::Tool { state, diffs, steps, .. } = item else { return out };
        if *state == ToolState::Done {
            out.extend(diffs.iter().map(|d| (d.path.as_str(), Some(d))));
            if diffs.is_empty() {
                out.extend(Call::of(at, item).into_iter().flat_map(named));
            }
        }
        for step in steps.iter().filter(|s| s.state == ToolState::Done) {
            out.extend(named(Call {
                at,
                id: &step.id,
                name: &step.name,
                summary: &step.summary,
                state: step.state,
                unanswered: false,
                output: "",
                diffs: &[],
                steps: &[],
                refused: false,
            }));
        }
        out
    })
}

/// The files an edit without a diff names. `3 files` names none.
fn named(call: Call<'_>) -> Vec<(&str, Option<&FileDiff>)> {
    if call.kind() != Kind::Edit || call.unnamed() {
        return Vec::new();
    }
    let counts = |p: &str| p.strip_suffix(" files").is_some_and(|n| n.parse::<usize>().is_ok());
    crate::trail::files(&call).into_iter().filter(|p| !counts(p)).map(|p| (p, None)).collect()
}

fn turn(t: &Thread, i: usize) -> &[Item] {
    &t.items[crate::thread::turn_start(&t.items, i)..i]
}

/// What the checkpoint before the turn ending at `i` says changed, once a turn that ran commands is over.
fn touched(t: &Thread, i: usize) -> &[Touched] {
    if t.touched.is_empty() {
        return &[];
    }
    match crate::thread::turn_start(&t.items, i).checked_sub(1).map(|at| &t.items[at]) {
        Some(Item::User { checkpoint: Some(before), .. }) => t.touched.get(&before.commit).map_or(&[], Vec::as_slice),
        _ => &[],
    }
}

/// Whether the last turn ran a command, itself or through a subagent. No agent says what one changed.
pub(crate) fn ran_commands(t: &Thread) -> bool {
    turn(t, t.items.len()).iter().enumerate().any(|(at, item)| {
        Call::of(at, item).is_some_and(|c| {
            c.kind() == Kind::Command
                || c.steps.iter().any(|s| {
                    Call { id: &s.id, name: &s.name, summary: &s.summary, steps: &[], ..c }.kind() == Kind::Command
                })
        })
    })
}

fn all(t: &Thread, i: usize, cwd: Option<&str>) -> Vec<Changed> {
    let mut out: Vec<Changed> = Vec::new();
    for (path, diff) in edits(turn(t, i)) {
        let path = crate::trail::trim_cwd(path, cwd);
        let (lines, new) = (diff.map(FileDiff::stats), diff.is_some_and(FileDiff::is_new));
        match out.iter_mut().find(|c| c.path == path) {
            Some(c) => {
                c.lines = c.lines.zip(lines).map(|(a, b)| (a.0 + b.0, a.1 + b.1));
                c.new |= new;
            }
            None => out.push(Changed { path: path.to_owned(), lines, new }),
        }
    }
    // There's nothing to open of one that's gone.
    for file in touched(t, i).iter().filter(|f| !f.gone) {
        let path = crate::trail::trim_cwd(&file.path, cwd);
        match out.iter_mut().find(|c| c.path == path) {
            Some(c) => c.lines = c.lines.or(file.lines),
            None => out.push(Changed { path: path.to_owned(), lines: file.lines, new: file.new }),
        }
    }
    out
}

/// The last turn's steps that wrote one file without saying what changed in it, by their place and
/// that file's name. One the turn changed again isn't among them: its steps would count it twice.
pub(crate) fn untold(t: &Thread) -> Vec<(usize, String)> {
    let from = crate::thread::turn_start(&t.items, t.items.len());
    let turn = &t.items[from..];
    let every: Vec<&str> = edits(turn).map(|(path, _)| crate::trail::trim_cwd(path, t.cwd.as_deref())).collect();
    turn.iter()
        .enumerate()
        .filter_map(|(at, item)| {
            let Item::Tool { state: ToolState::Done, diffs, steps, .. } = item else { return None };
            if !diffs.is_empty() || !steps.is_empty() {
                return None;
            }
            let [(path, None)] = named(Call::of(at, item)?)[..] else { return None };
            let short = crate::trail::trim_cwd(path, t.cwd.as_deref());
            (every.iter().filter(|p| **p == short).count() == 1).then(|| (from + at, path.to_owned()))
        })
        .collect()
}

fn open_key(chat: usize, i: usize) -> String {
    format!("changed-{chat}-{i}")
}

/// What the list under the answer at `i` goes by, so it is drawn again when that changes.
pub(super) fn version(s: &Molly, t: &Thread, i: usize) -> (usize, bool) {
    // Asked of every answer in view each frame, so it counts what could be listed and builds nothing.
    let done = turn(t, i)
        .iter()
        .map(|item| match item {
            Item::Tool { state, diffs, steps, .. } => {
                steps.iter().filter(|s| s.state == ToolState::Done).count()
                    + if *state == ToolState::Done { 1 + diffs.len() } else { 0 }
            }
            _ => 0,
        })
        .sum::<usize>()
        + touched(t, i).len();
    (done, s.expanded_tools.contains(&open_key(t.id, i)))
}

/// Whether the answer at `i` in the chat on screen has changes nobody has committed yet.
pub(crate) fn to_review(s: &Molly, t: &Thread, i: usize) -> bool {
    if s.active_thread != Some(t.id) || t.host.is_some() {
        return false;
    }
    let Some(git) = s.git_status().filter(|git| git.dirty > 0) else { return false };
    let root = s.workspace_root();
    // Git names a file from the top of its repository, which can be over the chat's folder.
    edits(turn(t, i))
        .map(|(path, _)| path)
        .chain(touched(t, i).iter().map(|f| f.path.as_str()))
        .map(|path| crate::trail::trim_cwd(path, root.as_deref()))
        .any(|path| {
            git.files
                .iter()
                .any(|f| f.path.strip_suffix(path).is_some_and(|over| over.is_empty() || over.ends_with('/')))
        })
}

/// Whether the last answer of `t` changed files.
pub(crate) fn changed_files(t: &Thread) -> bool {
    let Some(last) = t.items.len().checked_sub(1) else { return false };
    (matches!(t.items[last], Item::Assistant { .. }) || under_notice(t, last))
        && (edits(turn(t, last)).next().is_some() || !touched(t, last).is_empty())
}

/// Whether the turn ended at the notice at `i` with no answer after its work, such as one the person
/// stopped. What it changed is then listed under the notice.
pub(super) fn under_notice(t: &Thread, i: usize) -> bool {
    matches!(t.items.get(i), Some(Item::Notice { .. }))
        && i > 0
        && !matches!(t.items[i - 1], Item::Assistant { .. } | Item::User { .. } | Item::Notice { .. })
        && match t.items.get(i + 1) {
            Some(next) => matches!(next, Item::User { .. }),
            None => t.status == crate::thread::ThreadStatus::Idle,
        }
}

/// The list under the answer at `i`, or nothing when its turn changed no file.
pub(super) fn list(s: &Molly, t: &Thread, i: usize, cwd: Option<&str>, k: &Kit, mc: &MollyColors) -> Option<El> {
    // A folder that is gone, or on another computer, still says which paths are the same file.
    let cwd = cwd.or(t.cwd.as_deref());
    let files = all(t, i, cwd);
    if files.is_empty() {
        return None;
    }
    let (chat, n) = (t.id, files.len());
    let whole = n <= FEW + 1 || s.expanded_tools.contains(&open_key(chat, i));
    let shown = if whole { n } else { FEW };
    let line = |last: bool, el: El| if last { el } else { el.border_sides([0.0, 0.0, 1.0, 0.0], mc.divider) };
    // Names alone don't tell two files called the same apart.
    let names: Vec<String> = files.iter().map(|f| crate::trail::file_name(&f.path).to_owned()).collect();
    let mut rows = col().w_full();
    for (at, file) in files.into_iter().enumerate().take(shown) {
        rows = rows.child(line(
            at + 1 == n,
            one(t, i, at, file, names.iter().filter(|n| **n == names[at]).count() > 1, cwd, k, mc),
        ));
    }
    if n > FEW + 1 {
        let label = if whole { "Show fewer files".to_owned() } else { format!("{} more files", n - FEW) };
        let key = format!("msg-{i}-files-more");
        let held = key.clone();
        let more = whole_ring(row(), k)
            .key(key)
            .role("button")
            .label(label.clone())
            .expanded(whole)
            .focusable(true)
            .w_full()
            .h(ROW_H)
            .px(PAD)
            .center_y()
            .hover(mc.hover)
            .press(mc.press)
            .on_press_tx(move |s: &mut Molly, tx| {
                let key = open_key(chat, i);
                if !s.expanded_tools.remove(&key) {
                    s.expanded_tools.insert(key);
                }
                tx.release_stick_bottom(super::chat::timeline_key(chat));
                tx.keep_on_screen(held.clone());
            })
            .child(text(label).font(k.ty.small).color(mc.text_muted));
        rows = rows.child(more);
    }
    Some(
        col()
            .key(format!("msg-{i}-files"))
            .role("list")
            .label(if n == 1 { "1 file changed".to_owned() } else { format!("{n} files changed") })
            .w_full()
            .max_w(LIST_W)
            .mt(2.0 * theme::GUTTER)
            .radius(theme::RADIUS_PANEL)
            .border(1.0, mc.card_edge)
            .clip_rounded(theme::RADIUS_PANEL)
            .child(rows),
    )
}

/// The ring round a row that has the keyboard, inside the row: the list's box cuts off what goes past
/// it, at its round corners too.
fn whole_ring(row: El, k: &Kit) -> El {
    row.focus_ring(theme::RING, -theme::RING, k.c.border_focus).focus_ring_radius(theme::RADIUS_PANEL)
}

fn one(
    t: &Thread,
    i: usize,
    at: usize,
    file: Changed,
    shared: bool,
    cwd: Option<&str>,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    let short = crate::trail::trim_cwd(&file.path, cwd).to_owned();
    let name = crate::trail::file_name(&short);
    let folder = short.strip_suffix(name).unwrap_or_default().trim_end_matches(['/', '\\']);
    let page = file.new && crate::board::design::is_page_file(short.as_ref());
    let place = one_line(folder.to_owned())
        .key(format!("msg-{i}-file-{at}-folder"))
        .font(k.ty.small)
        .color(mc.text_dim)
        .grow(1.0)
        .shrink_by(4.0)
        .min_w(0.0);
    let line = whole_ring(row(), k)
        .key(format!("msg-{i}-file-{at}"))
        .label(format!("Open {short}"))
        .w_full()
        .h(ROW_H)
        .px(PAD)
        .gap(theme::GUTTER)
        .center_y()
        .child(one_line(name.to_owned()).font(k.ty.ui_medium).color(mc.text).shrink().min_w(0.0))
        .child(if shared { place } else { place.group_opacity(0.0, 1.0) })
        .hover_group_focus();
    // How long a new page is says nothing about it. Pressed, it shows.
    let count = if page && t.host.is_none() {
        Some(text("Open page").font(k.ty.small_medium).color(mc.text).shrink_by(0.0))
    } else {
        file.lines.and_then(|(added, removed)| super::timeline::stats_label(added, removed, k, mc))
    };
    // Its files are on that machine, not this one.
    if t.host.is_some() {
        return line.label(short).children(count);
    }
    let (chat, path) = (t.id, crate::shown::resolve(&file.path, cwd).to_string_lossy().into_owned());
    let (shown, opens) = (path.clone(), path.clone());
    let line =
        line.role("button").focusable(true).on_press_tx(move |s: &mut Molly, tx| s.show_changed_file(&shown, tx));
    if !page {
        return line.children(count).hover(mc.hover).press(mc.press);
    }
    let board = row()
        .key(format!("msg-{i}-file-{at}-board"))
        .role("button")
        .label("Add to board")
        .focusable(true)
        .h(28.0)
        .px(theme::GUTTER)
        .shrink_by(0.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .group_opacity(0.0, 1.0)
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(move |s: &mut Molly, tx| {
            if let Err(why) = s.add_design_file(chat, &path, tx) {
                s.notify(why);
            }
        })
        .child(text("Add to board").font(k.ty.small_medium).color(mc.text));
    // The words that say what a press does take it too. The keyboard has it on the name.
    let open = count.map(|words| {
        row()
            .h(ROW_H)
            .pl(theme::GUTTER)
            .pr(PAD)
            .shrink_by(0.0)
            .center_y()
            .press(mc.press)
            .a11y_hidden()
            .on_press_tx(move |s: &mut Molly, tx| s.show_changed_file(&opens, tx))
            .child(words)
    });
    row()
        .w_full()
        .center_y()
        .hover_group_focus()
        .hover(mc.hover)
        .child(line.grow(1.0).min_w(0.0).shrink())
        .child(board)
        .children(open)
}
