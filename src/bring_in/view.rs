//! Settings › Chats › Bring in chats: the chats found on this computer by the folder they worked
//! in, the ones to bring in, and how that went.

use std::collections::HashSet;

use rune::{El, col, icon, row};
use rune_kit::{Kit, Spinner};

use super::{Chat, Place};
use crate::onboarding::view::tick_box;
use crate::overlays::dialogs::{primary_shell, quiet_labeled, quiet_shell};
use crate::pages::empty::empty;
use crate::pages::settings::setting_group;
use crate::state::Molly;
use crate::streamer::{self, one_line, text};
use crate::theme::{self, GUTTER, MollyColors};
use crate::{icons, shell};

/// How many of a folder's chats are listed at first, and with each press after that.
const LISTED: usize = 20;

/// A tick that belongs to a row but is pressed on its own.
const TICK: f32 = 28.0;

/// "3 chats"
pub(crate) fn chats(n: usize) -> String {
    if n == 1 { "1 chat".into() } else { format!("{n} chats") }
}

/// The page's one action, in its header so a long list never hides it. The button pressed says how
/// it goes and how it went, so nothing is said anywhere else.
pub(crate) fn actions(s: &Molly, k: &Kit, mc: &MollyColors) -> Option<El> {
    let b = &s.bring_in;
    let n = b.chosen.len();
    if let Some(run) = &b.running {
        let words = format!("Bringing in {} of {}", (run.done() + 1).min(run.total), chats(run.total));
        let label = if run.stopping { "Stopping" } else { "Stop" };
        let stop = quiet_labeled("bring-in-stop", label, k, mc, Molly::stop_bringing_in).disabled(run.stopping);
        return Some(
            status(
                "bring-in-progress",
                Spinner::new().size(theme::ICON_ROW).color(mc.text_muted).build(k),
                words,
                k,
                mc,
            )
            .child(stop),
        );
    }
    if let Some(end) = b.ended.as_ref().filter(|_| n == 0) {
        let newest = end.newest.filter(|id| s.threads.iter().any(|t| t.id == *id));
        let open = newest
            .map(|id| quiet_labeled("bring-in-open", "Open the newest", k, mc, move |s: &mut Molly| s.open_chat(id)));
        let glyph = if end.brought > 0 { &icons::CHECK } else { &icons::ALERT };
        let words = match end.brought {
            0 => "No chats brought in".into(),
            n => format!("Brought in {}", chats(n)),
        };
        return Some(
            status("bring-in-ended", icon(glyph, theme::ICON_ROW).color(mc.text).a11y_hidden(), words, k, mc)
                .children(open),
        );
    }
    b.found.as_ref().filter(|f| !f.places.is_empty())?;
    // With nothing chosen it waits, in quieter words.
    Some(if n == 0 {
        quiet_shell("bring-in", "Bring in chats", mc)
            .disabled(true)
            .child(text("Bring in chats").font(k.ty.ui_medium).color(mc.text_muted))
    } else {
        primary_shell("bring-in", format!("Bring in {}", chats(n)), false, k, mc).on_press(Molly::bring_in_chats)
    })
}

fn status(key: &'static str, mark: El, words: String, k: &Kit, mc: &MollyColors) -> El {
    row()
        .key(key)
        .role("status")
        .label(words.clone())
        .h(28.0)
        .gap(GUTTER)
        .center_y()
        .child(mark)
        .child(one_line(words).font(k.ty.ui).color(mc.text).min_w(0.0).mr(GUTTER))
}

pub(crate) fn build(s: &Molly, k: &Kit, dark: bool, width: f32) -> Vec<El> {
    let mc = theme::colors(dark);
    let b = &s.bring_in;
    let mut out = Vec::new();
    let Some(found) = &b.found else {
        out.push(
            col().key("bring-in-looking").w_full().grow(1.0).min_h(192.0).center().child(
                row()
                    .key("settings-empty")
                    .role("status")
                    .label("Looking for your chats")
                    .gap(GUTTER)
                    .center_y()
                    .child(Spinner::new().size(theme::ICON_ROW).color(mc.text_muted).build(k))
                    .child(text("Looking for your chats").font(k.ty.ui).color(mc.text_muted)),
            ),
        );
        return out;
    };
    if found.places.is_empty() {
        let again = quiet_labeled("bring-in-again", "Look again", k, &mc, Molly::look_for_chats);
        let none = if found.had > 0 {
            empty("Every Claude Code and Codex chat on this computer is in Molly", None, Some(again), k)
        } else {
            empty("No Claude Code or Codex chats found on this computer", None, Some(again), k)
        };
        out.push(none.key("bring-in-nothing"));
    } else {
        // The line keeps its place while the chats come in, so the list under it never moves.
        let every = b.chosen.len() == found.places.iter().map(|p| p.chats.len()).sum::<usize>();
        let choose = (found.places.len() > 1 && b.running.is_none()).then(|| {
            quiet_labeled(
                "bring-in-every",
                if every { "Choose none" } else { "Choose all" },
                k,
                &mc,
                Molly::choose_every_chat,
            )
            .fill(mc.transparent)
            .px(GUTTER)
            .mr(-GUTTER)
        });
        out.push(
            row()
                .key("bring-in-about")
                .w_full()
                .min_h(28.0)
                .gap(3.0 * GUTTER)
                .center_y()
                .px(theme::SETTINGS_PAD)
                .child(
                    text("Molly copies your chats, and nothing leaves this computer.")
                        .font(k.ty.ui)
                        .color(mc.text_muted)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .children(choose),
        );
        // Folders that share a name each say where they are.
        let (mut once, mut twice) = (HashSet::new(), HashSet::new());
        for p in &found.places {
            if !once.insert(name_of(p)) {
                twice.insert(name_of(p));
            }
        }
        let rows = found.places.iter().map(|p| place(s, p, twice.contains(&name_of(p)), width, k, &mc)).collect();
        out.push(setting_group("", rows, k).key("bring-in-places"));
    }
    // Once some came in, the header says how many, and what's left to say is what didn't.
    let notes: Vec<String> = match &b.ended {
        Some(end) => (!end.failed.is_empty())
            .then(|| {
                let names = end.failed.iter().take(3).map(|t| format!("“{t}”")).collect::<Vec<_>>().join(", ");
                let more = end.failed.len().saturating_sub(3);
                format!("Couldn’t read {names}{}.", if more == 0 { String::new() } else { format!(" and {more} more") })
            })
            .into_iter()
            .collect(),
        None => {
            let had = (found.had > 0 && !found.places.is_empty()).then(|| {
                format!("{} {} already in Molly.", chats(found.had), if found.had == 1 { "is" } else { "are" })
            });
            let unreadable = (found.unreadable > 0).then(|| {
                format!(
                    "{} couldn’t be read.",
                    if found.unreadable == 1 { "1 file".into() } else { format!("{} files", found.unreadable) }
                )
            });
            had.into_iter().chain(unreadable).collect()
        }
    };
    if !notes.is_empty() {
        out.push(
            text(notes.join(" "))
                .key("bring-in-notes")
                .font(k.ty.ui)
                .color(mc.text_muted)
                .wrap()
                .px(theme::SETTINGS_PAD),
        );
    }
    out
}

/// A folder's name, and the "No project" of the chats that belong to none.
fn name_of(p: &Place) -> String {
    if p.path.is_empty() {
        return "No project".into();
    }
    std::path::Path::new(&p.path).file_name().map_or_else(|| p.path.clone(), |n| n.to_string_lossy().into_owned())
}

/// A folder: a tick for all its chats, and a press anywhere else lists them. At rest it says only
/// what choosing takes. Where the folder is waits for the pointer, unless two share a name.
fn place(s: &Molly, p: &Place, twin: bool, width: f32, k: &Kit, mc: &MollyColors) -> El {
    let b = &s.bring_in;
    let busy = b.running.is_some();
    let chosen = p.chats.iter().filter(|c| b.chosen.contains(&c.origin())).count();
    let name = name_of(p);
    let parent =
        std::path::Path::new(&p.path).parent().map(|p| crate::agent::tilde(&p.to_string_lossy())).unwrap_or_default();
    let place = streamer::plain(&crate::agent::tilde(&p.path)).into_owned();
    // Two of one name each say where they are, found or not: it's all that tells them apart.
    let aside = if p.path.is_empty() {
        String::new()
    } else {
        [twin.then_some(parent), (!p.there).then(|| "Folder not found".to_owned())]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ")
    };
    let listed = b.open.get(&p.path).copied();
    let some = chosen > 0 && chosen < p.chats.len();
    let mark = if some {
        row()
            .size(theme::ICON_TOOL, theme::ICON_TOOL)
            .center()
            .radius(theme::RADIUS_MARK)
            .a11y_hidden()
            .fill(mc.primary_key)
            .child(icon(&icons::MINUS, theme::ICON_DETAIL).color(mc.primary_key_fg))
    } else {
        tick_box(chosen > 0, k, mc)
    };
    let path = p.path.clone();
    let tick = row()
        .key(format!("bring-in-place-{}", p.path))
        .role("checkbox")
        .label(streamer::plain(&format!("{name}, {}", chats(p.chats.len()))))
        .checked(chosen == p.chats.len())
        .description(if some { format!("{chosen} chosen") } else { String::new() })
        .size(TICK, TICK)
        .center()
        .radius(theme::RADIUS_ROW)
        .child(mark);
    let tick = if busy {
        tick.disabled(true)
    } else {
        tick.focusable(true).hover(mc.hover).press(mc.press).on_press(move |s: &mut Molly| s.choose_place(&path))
    };
    let count = if chosen == 0 || chosen == p.chats.len() {
        chats(p.chats.len())
    } else {
        format!("{chosen} of {}", chats(p.chats.len()))
    };
    let wide = width > 60.0 * GUTTER;
    let path = p.path.clone();
    let open = row()
        .key(format!("bring-in-open-{}", p.path))
        .role("button")
        .expanded(listed.is_some())
        .label(streamer::plain(&format!("{name}: {count}")))
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .h(theme::PICKER_ROW_H)
        .px(GUTTER)
        .gap(GUTTER)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| {
            if s.bring_in.open.remove(&path).is_none() {
                s.bring_in.open.insert(path.clone(), LISTED);
            }
        })
        .child(one_line(name).font(k.ty.ui_medium).color(mc.text).shrink_by(if wide { 0.0 } else { 1.0 }).min_w(0.0))
        .child(text(aside).font(k.ty.ui).color(mc.text_muted).truncate_middle().grow(1.0).min_w(0.0))
        .child(text(count).font(k.ty.ui).color(mc.text_muted))
        .child(shell::disclosure(listed.is_some(), k, mc.text_muted));
    let open = if place.is_empty() { open } else { open.help(place) };
    let out = col()
        .w_full()
        .py(6.0)
        .child(row().gap(theme::ITEM_GAP).center_y().ml(-6.0).mr(-GUTTER).child(tick).child(open));
    let Some(listed) = listed else { return out };
    // Which agent a chat is from says something only where there are both.
    let both = p.chats.iter().any(|c| c.agent != p.chats[0].agent);
    let mut list = col().w_full().pl(TICK - 6.0);
    for c in p.chats.iter().take(listed) {
        list = list.child(chat(s, c, both, busy, k, mc));
    }
    let more = p.chats.len().saturating_sub(listed);
    if more > 0 {
        let path = p.path.clone();
        let label = format!("Show {} more", more.min(5 * LISTED));
        list = list.child(
            row().h(theme::PICKER_ROW_H).center_y().pl(TICK).child(
                quiet_labeled(format!("bring-in-more-{}", p.path), label, k, mc, move |s: &mut Molly| {
                    if let Some(n) = s.bring_in.open.get_mut(&path) {
                        *n += 5 * LISTED;
                    }
                })
                .fill(mc.transparent)
                .px(GUTTER),
            ),
        );
    }
    out.child(list)
}

fn when(at: i64, now: i64, k: &Kit, mc: &MollyColors) -> El {
    row()
        .w(9.0 * GUTTER)
        .justify_end()
        .child(text(crate::pull_requests::ago(at, now)).font(k.ty.ui).color(mc.text_muted))
}

fn chat(s: &Molly, c: &Chat, both: bool, busy: bool, k: &Kit, mc: &MollyColors) -> El {
    let origin = c.origin();
    let on = s.bring_in.chosen.contains(&origin);
    let line = row()
        .key(format!("bring-in-chat-{}", c.id))
        .role("checkbox")
        .checked(on)
        .label(streamer::plain(&format!("{}, {}", c.title, crate::agent::provider_name(c.agent))))
        .w_full()
        .h(theme::PICKER_ROW_H)
        .px(GUTTER)
        .gap(GUTTER)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .child(tick_box(on, k, mc))
        .child(one_line(c.title.clone()).font(k.ty.ui).color(mc.text).grow(1.0).min_w(0.0))
        .children(both.then(|| shell::provider_mark(c.agent, theme::ICON_ROW, mc.text_muted, k, mc)))
        .child(when(c.at, crate::clock::now(), k, mc))
        // Under the folder's own time, which has its arrow after it.
        .child(row().w(theme::ICON_DETAIL + 6.0));
    if busy {
        return line.disabled(true);
    }
    line.focusable(true).hover(mc.hover).press(mc.press).on_press(move |s: &mut Molly| s.choose_chat(&origin))
}
