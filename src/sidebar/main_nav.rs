//! Main navigation, projects and chats share one leading mark column on the window ground.

use std::collections::HashMap;
use std::rc::Rc;

use crate::streamer::{self, one_line, text};
use rune::{Current, El, GrowthSpec, Icon, ScrollSpec, Spring, col, el, icon, row};
use rune_kit::{Kit, Spinner, TextInput};

use super::chat_facts::{self, Facts};
use crate::onboarding::arrival::{self, Part};
use crate::panes::ChatDrag;
use crate::row_actions::{PROJECT_RENAME_FIELD, RowTarget};
use crate::state::{Molly, Overlay, Route};
use crate::theme::MollyColors;
use crate::thread::Thread;
use crate::{icons, project_folders, pull_requests, shell, theme, tips};

const NAV_ROW_H: f32 = 28.0;
/// Give project boundaries more air than the chats within them.
const PROJECT_ROW_H: f32 = theme::PICKER_ROW_H;
/// Rows sit 11pt in from the window's edge and 4pt in from the sidebar's (whose 240pt is
/// followed by the 8pt gutter before the chat card), so they hang evenly in the strip the
/// sidebar reads as, and end under the sidebar toggle. Their content sits 8pt in from the row's.
pub(crate) const SIDE_PAD_L: f32 = 11.0;
pub(crate) const SIDE_PAD_R: f32 = 4.0;
const ROW_PAD: f32 = theme::GUTTER;
const MARK_SLOT: f32 = theme::ICON_TOOL;
/// The foot, with Settings and Help.
const FOOTER_H: f32 = 42.0;
/// Between two of the pages listed at its top.
pub(super) const NAV_GAP: f32 = 4.0;
/// How far the badge of a project fades while its drive is away. Its name stays as readable.
const AWAY_BADGE: f32 = 0.45;
/// Where a heading over the rows starts, so its letters stand over their icons.
pub(super) const HEADING_PAD: f32 = ROW_PAD + theme::LETTER_INSET;

/// After a 24pt icon button at a row's end: its glyph, not its box, ends where times do.
const ACTION_PAD: f32 = 2.0;

/// Where you are: the row's neutral fill and bright ink. Never an accent stripe.
pub(super) fn current(button: El, mc: &MollyColors) -> El {
    theme::chosen(button, mc.nav_selected, mc).current(Current::Page)
}

/// A sidebar row: a 16pt glyph and a 13pt label in the ground's secondary ink, bright and
/// filled when selected. Hover and press are translucent layers.
pub(crate) fn nav_row(
    key: impl Into<String>,
    glyph: &'static Icon,
    label: &'static str,
    selected: bool,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    let ink = if selected { mc.text } else { mc.text_muted };
    let mut r = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .w_full()
        .h(NAV_ROW_H)
        .px(ROW_PAD)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover_group_focus()
        .hover(mc.hover)
        .press(mc.press)
        .child(icon(glyph, MARK_SLOT).color(if selected { ink } else { mc.text_quiet }).group_color(mc.text))
        .child(one_line(label).font(k.ty.ui_compact).color(ink).group_color(mc.text).grow(1.0).min_w(0.0));
    if selected {
        r = current(r, mc);
    }
    r
}

/// A row's shortcut, shown while the pointer or the keyboard is on it.
fn hint(s: &Molly, keys: &str, k: &Kit, mc: &MollyColors) -> El {
    text(s.settings.keys.label(keys)).font(k.ty.small).color(mc.text_muted).group_opacity(0.0, 1.0).a11y_hidden()
}

/// A section label ("Projects", "Recent") with optional actions at its end.
fn section_label(title: &'static str, actions: Option<El>, k: &Kit, mc: &MollyColors) -> El {
    row()
        .w_full()
        .h(28.0)
        .mt(12.0)
        .pl(HEADING_PAD)
        .pr(ACTION_PAD)
        .center_y()
        .justify_between()
        .child(text(title).font(k.ty.small_medium).color(mc.text_quiet))
        .children(actions)
}

/// A 24pt icon action on a section label.
fn label_action(
    key: &'static str,
    glyph: &'static Icon,
    label: &'static str,
    active: bool,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    let b = row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .size(24.0, 24.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .hover(mc.hover)
        .press(mc.press)
        .child(icon(glyph, theme::ICON_ROW).color(if active { k.c.text_base } else { mc.text_quiet }));
    if active { b.fill(mc.selected) } else { b }
}

/// A chat's status mark on its title line: working, waiting on you, or unread.
pub(crate) fn status_mark(t: &Thread, k: &Kit, mc: &MollyColors) -> Option<El> {
    use crate::activity::Attention;
    match t.attention() {
        Some(Attention::Running) => Some(Spinner::new().size(12.0).color(mc.text_muted).build(k).key("status-working")),
        Some(Attention::Input) => Some(
            el().key("status-waiting")
                .size(6.0, 6.0)
                .radius(theme::RADIUS_FULL)
                .fill(mc.attention)
                .label("Waiting on you"),
        ),
        Some(Attention::Unread) => {
            Some(el().key("status-unread").size(6.0, 6.0).radius(theme::RADIUS_FULL).fill(mc.text).label("Unread"))
        }
        None => None,
    }
}

/// A chat's mark. While its agents' rows are shut it stands for them too: that one waits on the
/// person, else that one is at work.
fn row_mark(t: &Thread, kids: &[&Thread], open: bool, k: &Kit, mc: &MollyColors) -> Option<El> {
    use crate::activity::Attention;
    let theirs = |what: Attention| kids.iter().find(|c| !open && c.attention() == Some(what));
    let says = match t.attention() {
        Some(Attention::Input) => None,
        _ => theirs(Attention::Input).or_else(|| theirs(Attention::Running)),
    };
    status_mark(says.map_or(t, |c| c), k, mc)
}

/// On a chat that started agents in chats of their own: how many. Pressing it shows or hides them
/// under the row. How they are doing is in the row's one mark; only news to read brightens this.
fn subagent_chip(id: usize, kids: &[&Thread], open: bool, ink: rune::Color, k: &Kit, mc: &MollyColors) -> Option<El> {
    use crate::activity::Attention;
    if kids.is_empty() {
        return None;
    }
    let state = [Attention::Input, Attention::Running, Attention::Unread]
        .into_iter()
        .find(|a| kids.iter().any(|c| c.attention() == Some(*a)));
    let what = match state {
        Some(Attention::Running) => ", working",
        Some(Attention::Input) => ", waiting on you",
        Some(Attention::Unread) => ", unread",
        None => "",
    };
    // Chats, not agents: the chat box counts the agents at work, and some of those have no chat.
    let count = format!("{} chat{}", kids.len(), if kids.len() == 1 { "" } else { "s" });
    let label = format!("{count} it started{what}");
    // The rows that open under it say it is open.
    Some(
        row()
            .key(format!("subagents-{id}"))
            .role("button")
            .label(streamer::plain(&label))
            .help(if open { "Hide the chats it started" } else { "Show the chats it started" })
            .expanded(open)
            .focusable(true)
            .h(24.0)
            .px(6.0)
            // Its box hangs outside the line, which keeps its height and its words in place.
            .mx(-6.0)
            .my(-6.0)
            .shrink_by(0.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .on_press(move |s: &mut Molly| {
                if !s.expanded_chats.remove(&id) {
                    s.expanded_chats.insert(id);
                }
            })
            .child(text(count).font(k.ty.small).color(if state == Some(Attention::Unread) { mc.text } else { ink })),
    )
}

/// Share the child list between the tooltip, count, and expanded rows. Most chats
/// have no children and shouldn't scan the whole workspace to discover that.
struct ChatRows<'a> {
    now: i64,
    children: HashMap<usize, Vec<&'a Thread>>,
    drag_count: usize,
    /// How many chats there are that aren't archived.
    total: usize,
    /// Each chat's ⌘ number, while ⌘ is held.
    numbers: HashMap<usize, usize>,
}

impl<'a> ChatRows<'a> {
    fn new(s: &'a Molly) -> Self {
        let mut children = HashMap::<_, Vec<_>>::new();
        let mut total = 0;
        for t in s.threads.iter().filter(|t| !t.archived) {
            total += 1;
            if let Some(parent) = t.delegated_from {
                children.entry(parent).or_default().push(t);
            }
        }
        for kids in children.values_mut() {
            kids.sort_by_key(|t| (!t.pinned, t.id));
        }
        // The same drag preview applies to every selected row. Resolve the visible
        // selection once, not once per selected chat while typing or streaming.
        let drag_count = if s.selected_chats.len() > 1 {
            s.selected_chats.iter().next().map_or(0, |&id| s.dragged_chats(id).len())
        } else {
            0
        };
        Self { now: pull_requests::now(), children, drag_count, total, numbers: crate::chat_numbers::shown(s) }
    }

    /// What the one row of `t` needs, for a long list that builds its rows by themselves.
    fn of(s: &'a Molly, t: &Thread, now: i64, drag_count: usize, numbers: &HashMap<usize, usize>) -> Self {
        let mut kids: Vec<_> = s.threads.iter().filter(|c| c.delegated_from == Some(t.id) && !c.archived).collect();
        kids.sort_by_key(|t| (!t.pinned, t.id));
        let children = if kids.is_empty() { HashMap::new() } else { HashMap::from([(t.id, kids)]) };
        Self { now, children, drag_count, total: 0, numbers: numbers.clone() }
    }
}

fn chat_tree(s: &Molly, t: &Thread, rows: &ChatRows, k: &Kit, mc: &MollyColors, nested: bool) -> El {
    let children =
        rows.children.get(&t.id).filter(|_| t.delegated_from.is_none()).map(Vec::as_slice).unwrap_or_default();
    let open = !children.is_empty() && s.subagents_open(t.id);
    let head = chat_row(s, t, rows, k, mc, nested, false, children, open);
    if children.is_empty() {
        return head;
    }
    let kids = open.then(|| {
        let kids = children.iter().map(|c| chat_row(s, c, rows, k, mc, false, true, &[], false));
        row()
            .key(format!("subagents-of-{}", t.id))
            .w_full()
            .pt(1.0)
            .pl(ROW_PAD)
            .child(el().w(1.0).fill(mc.card_edge))
            .child(col().grow(1.0).min_w(0.0).gap(1.0).children(kids))
    });
    col()
        .key(format!("chat-tree-{}", t.id))
        .w_full()
        .child(head)
        .child(crate::motion::fold(format!("subagents-under-{}", t.id)).children(kids))
}

/// A chat: its agent's logo and title, over one quiet line of facts (`chat_facts.rs`). A
/// subagent chat inside its parent's tree stays one line: the parent above it already says
/// where it runs, and five of them shouldn't push the rest of the list off the screen.
fn chat_row(
    s: &Molly,
    t: &Thread,
    rows: &ChatRows,
    k: &Kit,
    mc: &MollyColors,
    nested: bool,
    in_tree: bool,
    kids: &[&Thread],
    open: bool,
) -> El {
    let id = t.id;
    let selected = s.route == Route::Chat && s.active_thread == Some(id);
    let project = t.project.and_then(|pid| s.projects.iter().find(|p| p.id == pid)).map(|p| p.name.as_str());
    let attention = t.attention();
    let mut name = t.title.clone();
    for part in [project, attention.map(|a| a.label())].into_iter().flatten() {
        name.push_str(" · ");
        name.push_str(part);
    }
    let facts = Facts::of(s, t, nested && t.project.is_some(), rows.now);
    let more = chat_facts::more(s, t);
    // The agent alone is its logo's to say. A tooltip on every chat would only be in the way.
    // A chat in a tree has no line for its time, so the tooltip has it.
    let time = facts.timed().filter(|_| in_tree);
    let adds = if more.len() > 1 || time.is_some() {
        more.iter().cloned().chain(time).collect::<Vec<_>>().join("\n")
    } else {
        String::new()
    };
    let more = more.join("\n");
    let marked = selected || s.selected_chats.contains(&id);
    let secondary = if marked { mc.text_muted } else { mc.text_quiet };
    // Which agent the chat talks to: its logo, small and quiet, on the title's own line.
    let logo = match icons::provider_logo(&t.provider) {
        Some(logo) => icon(logo, theme::ICON_ROW),
        None => icon(&icons::NEW_CHAT, MARK_SLOT),
    };
    // Weight and a step of ink lift a title off its facts.
    let title = if in_tree { k.ty.ui_compact } else { k.ty.ui_medium.lh(k.ty.ui_compact.line_px()) };
    let mut title_line = row()
        .key("line")
        .w_full()
        .h(title.line_px())
        .gap(theme::GUTTER)
        .center_y()
        .child(
            row().size(MARK_SLOT, MARK_SLOT).center().child(match rows.numbers.get(&id) {
                Some(n) => text(n.to_string())
                    .key(format!("chat-number-{id}"))
                    .font(k.ty.small_medium)
                    .color(mc.text)
                    .a11y_hidden(),
                None => logo.key(format!("chat-agent-{id}")).color(secondary).a11y_hidden(),
            }),
        )
        .child(
            streamer::fade(
                text(t.title.clone())
                    .font(title)
                    .color(if marked || attention.is_some() { mc.text } else { mc.text_muted })
                    .group_color(mc.text)
                    .self_baseline(),
                &t.title,
            )
            .key("title")
            .grow(1.0)
            .min_w(0.0),
        );
    if t.pinned {
        title_line = title_line.child(icon(&icons::PIN, theme::ICON_DETAIL).color(mc.text_quiet).label("Pinned"));
    }
    if t.delegated_from.is_some() && !in_tree {
        title_line = title_line.child(
            icon(&icons::FORK, theme::ICON_DETAIL)
                .key(format!("subagent-mark-{id}"))
                .color(mc.text_quiet)
                .label("Subagent chat"),
        );
    }
    title_line = title_line.children(row_mark(t, kids, open, k, mc));
    let body = if in_tree {
        // The mark says it works and the tooltip says for how long, so the name has the line.
        title_line
    } else {
        col()
            .key("words")
            .w_full()
            .gap(theme::ITEM_GAP)
            .child(title_line)
            // News has the line to itself until it's read. By then the agents have mostly done their part.
            .child(row().w_full().pl(MARK_SLOT + theme::GUTTER).child(facts.line(
                subagent_chip(id, kids, open, secondary, k, mc).filter(|_| open || !facts.news),
                secondary,
                k,
                mc,
            )))
    };
    // One just begun pushes the row that was there down ahead of it, so their words never cross.
    // Others come with what they're in, such as a project that opens.
    let r = if s.just_listed(id) {
        crate::motion::pushes(row(), if in_tree { NAV_ROW_H } else { theme::CHAT_ROW_H })
    } else {
        row()
    };
    let r = r.key(format!("thread-{id}")).role("button").label(streamer::plain(&name));
    // Beside the list, so it never covers the chat the pointer goes to next.
    let mut r = tips::cut_and(
        r,
        if in_tree { "line/title" } else { "words/line/title" },
        streamer::plain(&t.title),
        &streamer::plain(&adds),
    )
    .help_side(rune::Side::Right)
    .description(streamer::plain(&format!("{}\n{more}", facts.spoken())))
    .focusable(true)
    .w_full()
    .px(ROW_PAD)
    // Larger interface text makes the row taller, never tighter.
    .min_h(if in_tree { NAV_ROW_H } else { theme::CHAT_ROW_H })
    .py(if in_tree { 0.0 } else { theme::GUTTER / 2.0 })
    .center_y()
    .radius(theme::RADIUS_ROW)
    .hover_group_focus()
    .hover(mc.hover)
    .press(mc.press)
    .on_visible(move |s: &mut Molly, on, tx| {
        // The first row to be read says that the rest can't be.
        let first = s.chat_rows_seen.is_empty();
        if on {
            s.chat_rows_seen.insert(id);
        } else {
            s.chat_rows_seen.remove(&id);
        }
        // A notice about this chat goes once its row can be read.
        if on && s.toast.as_ref().is_some_and(|t| t.open_chat == Some(id)) {
            return;
        }
        // Only New chat shows anything else of it, and only for a chat that waits.
        let waits =
            s.threads.iter().any(|t| (first || t.id == id) && t.attention() == Some(crate::activity::Attention::Input));
        if !waits || s.route != Route::Chat || s.active_thread.is_some() {
            tx.live_only();
        }
    })
    .on_key(move |s: &mut Molly, ev, tx| {
        tx.focused().is_some_and(|key| key.strip_prefix("thread-").and_then(|id| id.parse().ok()) == Some(id))
            && s.select_chat_key(id, ev, tx)
    })
    .on_press_tx(move |s: &mut Molly, tx| s.click_chat(id, tx.mods()))
    .on_double_press(move |s: &mut Molly| s.begin_rename(id))
    .on_secondary_press(move |s: &mut Molly, p, _| s.open_row_menu(RowTarget::Chat(id), p.x, p.y))
    .on_drag_payload(move |s: &Molly| Some(rune::DragPayload::new(ChatDrag(s.dragged_chats(id)))))
    .drag_preview_label(if rows.drag_count > 1 && s.selected_chats.contains(&id) {
        format!("{} chats", rows.drag_count)
    } else {
        streamer::plain(&t.title).into_owned()
    })
    .on_payload_drag_start(move |s: &mut Molly, drag, _| {
        s.panes.drag = drag.downcast_ref::<ChatDrag>().map(|d| d.0.clone());
        s.panes.hover = None;
    })
    .on_payload_drag_end(|s: &mut Molly, _, _| {
        s.panes.drag = None;
        s.panes.hover = None;
    })
    .child(body);
    if selected {
        r = current(r, mc);
    } else if s.selected_chats.contains(&id) {
        r = theme::chosen(r, mc.selected, mc);
    }
    if s.selected_chats.contains(&id) {
        r = r.a11y_selected(true);
    }
    r
}

/// With more chats than this altogether, only the ones in sight are built. Every key press and
/// every word of an answer draws the sidebar again, which has to cost the same with a thousand
/// chats as with ten.
const WHOLE_LIST: usize = 64;

/// The key a chat's row has in the list: its tree's, when there are chats under it.
pub(crate) fn list_key(id: usize, tree: bool) -> String {
    if tree { format!("chat-tree-{id}") } else { format!("thread-{id}") }
}

/// The rows of `chats`, `gap` apart: every one of them, or in a long list the ones near what
/// shows, built once it's known which those are.
fn chat_rows(
    s: &Molly,
    key: String,
    chats: &[&Thread],
    rows: &ChatRows,
    k: &Kit,
    dark: bool,
    nested: bool,
    gap: f32,
) -> Vec<El> {
    // At the end of setup the rows come in one by one, so they are all there.
    if rows.total <= WHOLE_LIST || s.arrival_under_way() {
        let mc = theme::ground(dark);
        return chats.iter().map(|t| arrival::come(s, Part::Row, chat_tree(s, t, rows, k, &mc, nested))).collect();
    }
    if chats.is_empty() {
        return Vec::new();
    }
    let ids: Rc<[(usize, bool)]> =
        chats.iter().map(|t| (t.id, rows.children.contains_key(&t.id) && t.delegated_from.is_none())).collect();
    let version = {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        ids.hash(&mut h);
        h.finish()
    };
    // While chats are being selected, a hundred or so either way stay, so that the next key goes on
    // from the last one after a look further along the list.
    let near = if s.selected_chats.is_empty() { 0.5 } else { 8.0 };
    let (keys, kit, appearance, now, drag_count, numbers) =
        (ids.clone(), k.clone(), theme::capture(), rows.now, rows.drag_count, rows.numbers.clone());
    vec![
        col()
            .key(key)
            .w_full()
            .gap(gap)
            .growth(GrowthSpec { spring: Spring::NONE, ..GrowthSpec::default() })
            .virtual_rows(
                ids.len(),
                theme::CHAT_ROW_H,
                move |_: &Molly, i| {
                    let (id, tree) = keys[i];
                    list_key(id, tree).into()
                },
                move |s: &Molly, i| {
                    theme::in_frame(appearance.clone(), || {
                        let id = ids[i].0;
                        let Some(t) = s.threads.iter().find(|t| t.id == id) else { return col() };
                        chat_tree(
                            s,
                            t,
                            &ChatRows::of(s, t, now, drag_count, &numbers),
                            &kit,
                            &theme::ground(dark),
                            nested,
                        )
                    })
                },
            )
            .virtual_rows_version(version)
            .virtual_overscan(near, 0.25),
    ]
}

/// Whether a chat's row is on the sidebar, but where it can't be read: scrolled past, in a folded
/// project, or left out by the filter. Before the rows were ever drawn, none is.
pub(crate) fn out_of_sight(s: &Molly, id: usize) -> bool {
    !s.chat_rows_seen.is_empty() && !(s.chat_rows_seen.contains(&id) && s.sidebar_order().contains(&id))
}

/// Whether a chat's row can be read in the sidebar right now.
pub(crate) fn in_sight(s: &Molly, id: usize) -> bool {
    s.sidebar_visible()
        && !matches!(s.route, Route::Settings(_))
        && s.backdrop_preview.is_none()
        && s.chat_rows_seen.contains(&id)
        && s.sidebar_order().contains(&id)
}

/// A collapsible group under Recent ("Snoozed 2 ▸"), and its rows while open.
fn chat_group(
    s: &Molly,
    key: &'static str,
    title: &'static str,
    chats: &[&Thread],
    open: bool,
    rows: &ChatRows,
    k: &Kit,
    dark: bool,
    mc: &MollyColors,
    toggle: fn(&mut Molly),
) -> Option<El> {
    if chats.is_empty() {
        return None;
    }
    let head = row()
        .key(key)
        .role("button")
        .label(streamer::plain(&format!("{title} ({})", chats.len())))
        .expanded(open)
        .focusable(true)
        .h(28.0)
        .mt(10.0)
        .pl(HEADING_PAD)
        .pr(ROW_PAD - theme::CHEVRON_INSET)
        .gap(4.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(toggle)
        .child(text(title).font(k.ty.small_medium).color(mc.text_quiet))
        .child(row().grow(1.0))
        .child(text(chats.len().to_string()).font(k.ty.small).color(mc.text_quiet))
        .child(shell::disclosure(open, k, mc.text_quiet));
    let mut group = col().w_full().gap(2.0).child(head);
    if open {
        group = group.children(chat_rows(s, format!("{key}-chats"), chats, rows, k, dark, false, 2.0));
    }
    Some(group)
}

/// The name's field goes: the keyboard is back on the project's row.
fn back_to_project(s: &Molly, tx: &mut rune::Tx) {
    if let Some(id) = s.renaming_project {
        tx.focus_when_shown(format!("project-{id}"), s.pressed.by_keys());
    }
}

/// A project row while it's being renamed: its badge, then the name in a field. Return or
/// clicking away keeps the name (as the chat title does); Escape leaves it as it was.
fn project_rename_row(s: &Molly, name: &str, k: &Kit) -> El {
    let field = TextInput::new(&s.project_rename)
        .height(26.0)
        .placeholder("Project name")
        .label("Project name")
        .select_all_on_focus(true)
        .on_edit(|s: &mut Molly| &mut s.project_rename)
        .on_submit(|s: &mut Molly, tx| {
            back_to_project(s, tx);
            s.commit_project_rename();
        })
        .build(k)
        .key(PROJECT_RENAME_FIELD)
        .grow(1.0)
        .min_w(0.0)
        // Before the field gives up the keyboard, which would keep the name.
        .on_escape(|s: &mut Molly, tx| {
            back_to_project(s, tx);
            s.cancel_project_rename();
        })
        .chain_on_focus_change(|s: &mut Molly, focused, _| {
            if !focused && s.renaming_project.is_some() {
                s.commit_project_rename();
            }
        });
    row()
        // A click anywhere else (even on empty space, which takes no focus) closes it.
        .on_any_press(|s: &mut Molly, _, p: rune::PointerEvent, _| {
            if s.renaming_project.is_some() && shell::outside(&p) {
                s.commit_project_rename();
            }
        })
        .key("project-rename-row")
        .w_full()
        .h(NAV_ROW_H)
        .pl(ROW_PAD)
        .pr(ACTION_PAD)
        .gap(theme::GUTTER)
        .center_y()
        .child(row().size(MARK_SLOT, MARK_SLOT).center().child(crate::avatar::project(name)))
        .child(field)
}

pub fn footer(s: &Molly, k: &Kit, dark: bool) -> El {
    let mc = theme::ground(dark);

    let avatar = crate::avatar::build(s, MARK_SLOT);

    // One key there and back, in the same place.
    let what = if matches!(s.route, Route::Settings(_)) { "Close Settings" } else { "Settings" };
    let settings = row()
        .key("sidebar-settings")
        .role("button")
        .label(what)
        .description(s.settings.keys.label("⌘,"))
        .focusable(true)
        .h(30.0)
        // A picture fills its room, so it starts where the glyphs in the rows above are drawn, and
        // the word after it where theirs do.
        .px(ROW_PAD + theme::MARK_INSET)
        .gap(theme::GUTTER - theme::MARK_INSET)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .grow(1.0)
        .min_w(0.0)
        .hover_group_focus()
        .hover(mc.hover)
        .press(mc.press)
        .on_press(|s: &mut Molly| {
            s.toggle_settings();
            // The page brings a foot of its own, and the keyboard stays on this key in it.
            s.next_focus = Some("sidebar-settings".into());
        })
        .child(avatar)
        .child(one_line(what).font(k.ty.ui).color(mc.text_muted).group_color(mc.text).grow(1.0).min_w(0.0))
        .child(hint(s, "⌘,", k, &mc));

    let help_open = s.overlay == Some(Overlay::HelpMenu);
    let mut help_btn = row()
        .key("sidebar-help")
        .role("button")
        .label("Open help menu")
        .help("Help")
        .focusable(true)
        .size(28.0, 28.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .hover(mc.hover)
        .press(mc.press)
        .on_press(|s: &mut Molly| s.toggle_overlay(Overlay::HelpMenu))
        .child(icon(&icons::HELP_CIRCLE, theme::ICON_ROW).color(if help_open { mc.text } else { mc.text_quiet }));
    if help_open {
        help_btn = help_btn.fill(mc.nav_selected);
    }

    arrival::come(
        s,
        Part::Name,
        col().key("sidebar-footer").w_full().pl(SIDE_PAD_L).pr(SIDE_PAD_R).pt(4.0).pb(8.0).child(
            row()
                .w_full()
                .gap(2.0)
                .center_y()
                .child(settings.mr(2.0))
                .children(
                    s.update
                        .as_ref()
                        .filter(|_| !s.store.as_ref().is_some_and(crate::store::Store::needs_update))
                        .map(|u| update_key(s, u, k, &mc)),
                )
                .child(help_btn),
        ),
    )
}

/// A newer Molly, as a key beside Help: a dot once there's something to do (download or
/// install), a ring while it downloads. It opens the update window.
fn update_key(s: &Molly, u: &crate::updates::Update, k: &Kit, mc: &MollyColors) -> El {
    use crate::update_install::Download;
    let total = u.installer.as_ref().map_or(0, |i| i.bytes());
    let label = match &s.update_download {
        d @ Download::Fetching(_) => {
            format!("Downloading Molly {} · {:.0}%", u.version, d.fraction(total).unwrap_or(0.0) * 100.0)
        }
        Download::Ready(_) => format!("Molly {} is ready to install", u.version),
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        Download::Installing => format!("Installing Molly {}", u.version),
        _ => format!("Molly {} is available", u.version),
    };
    let open = s.overlay == Some(Overlay::Update);
    let fetching = matches!(s.update_download, Download::Fetching(_));
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    let fetching = fetching || matches!(s.update_download, Download::Installing);
    let glyph = if fetching {
        Spinner::new().size(14.0).color(mc.text_muted).build(k)
    } else {
        icon(&icons::UPDATE, theme::ICON_ROW).color(if open { mc.text } else { mc.text_muted })
    };
    let mut key = row()
        .key("sidebar-update")
        .role("button")
        .label(label.clone())
        .help(label)
        .focusable(true)
        .size(28.0, 28.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .hover(mc.hover)
        .press(mc.press)
        .on_press(Molly::open_update)
        .child(glyph);
    if !fetching {
        // The orange cue says there's a step waiting for you, nothing more.
        key = key.child(
            el().key("sidebar-update-dot")
                .absolute(18.0, 6.0)
                .size(6.0, 6.0)
                .radius(theme::RADIUS_FULL)
                .fill(mc.attention)
                .a11y_hidden(),
        );
    }
    if open {
        key = key.fill(mc.nav_selected);
    }
    key
}

pub fn build(s: &Molly, k: &Kit, dark: bool) -> El {
    let mc = theme::ground(dark);

    // The sidebar is the session switcher. Commands and chats share the same
    // leading column, with shortcut hints only on hover or keyboard focus.
    let new_chat = s.route == Route::Chat && s.active_thread.is_none();
    let new = nav_row("nav-new-chat", &icons::NEW_CHAT, "New chat", new_chat, k, &mc)
        .description(s.settings.keys.label("⌘N"))
        .on_press(Molly::start_new_chat)
        .child(hint(s, "⌘N", k, &mc));
    let search = nav_row("nav-search", &icons::SEARCH, "Search chats", false, k, &mc)
        .description(s.settings.keys.label("⌘K"))
        .on_press(Molly::open_palette)
        .child(hint(s, "⌘K", k, &mc));
    let prs =
        nav_row("nav-pull-requests", &icons::PULL_REQUEST, "Pull requests", s.route == Route::PullRequests, k, &mc)
            .on_press(|s: &mut Molly| {
                s.route = Route::PullRequests;
                s.overlay = None;
            });
    let empty = s.projects.is_empty() && s.threads.is_empty();
    // At the end of setup the rows come in one after another, in this order.
    let row_in = |el: El| arrival::come(s, Part::Row, el);
    let nav = col()
        .key("sidebar-nav")
        .w_full()
        .pl(SIDE_PAD_L)
        .pr(SIDE_PAD_R)
        .pt(2.0)
        .gap(NAV_GAP)
        .child(row_in(new))
        .child(row_in(search))
        .child(row_in(prs))
        .children(
            empty
                .then(|| {
                    nav_row("sidebar-open-folder", &icons::FOLDER, "Open folder", false, k, &mc)
                        .on_press(Molly::open_add_project)
                })
                .map(row_in),
        )
        .children(
            empty
                .then(|| {
                    nav_row("sidebar-clone-github", &icons::GITHUB, "Clone from GitHub", false, k, &mc)
                        .on_press(Molly::open_clone_github)
                })
                .map(row_in),
        );

    let mut body = col().key("sidebar-lists").w_full().pl(SIDE_PAD_L).pr(SIDE_PAD_R).pb(12.0);

    // ── Projects: each folder with its chats under it; choosing one starts new chats there ──
    let lists = s.chat_lists();
    let groups = lists.by_project();
    let rows = ChatRows::new(s);
    let sort_active = s.overlay == Some(Overlay::SidebarSortMenu) || s.chat_pinned_only;
    let sort = label_action("sidebar-chats-sort", &icons::SORT_FILTER, "Sort and filter chats", sort_active, k, &mc)
        .on_press(|s: &mut Molly| s.toggle_overlay(Overlay::SidebarSortMenu));
    let actions = row().gap(2.0).center_y().child(sort).child(
        label_action(
            "sidebar-add-project",
            &icons::FOLDER_PLUS,
            "Add project",
            s.overlay == Some(Overlay::AddProjectMenu("sidebar-add-project")),
            k,
            &mc,
        )
        .on_press(|s: &mut Molly| s.toggle_overlay(Overlay::AddProjectMenu("sidebar-add-project"))),
    );
    let mut projects = col().key("sidebar-projects").w_full().gap(theme::ITEM_GAP);
    if !empty {
        let title = if s.projects.is_empty() { "Chats" } else { "Projects" };
        projects = projects.child(row_in(section_label(title, Some(actions), k, &mc)));
    }
    for p in &s.projects {
        let pid = p.id;
        if s.renaming_project == Some(pid) {
            projects = projects.child(project_rename_row(s, &p.name, k));
            continue;
        }
        let chats = groups.get(&Some(pid)).map(Vec::as_slice).unwrap_or_default();
        let folded = s.collapsed_projects.contains(&pid);
        let active = s.active_project == Some(pid);
        // Its drive is away: the row steps back, and says why where it says the folder.
        let away = s.project_away(pid);
        let ink = if active && away.is_none() {
            mc.text
        } else if away.is_none() {
            mc.text_muted
        } else {
            mc.text_quiet
        };
        let folder = project_folders::help(s, p);
        let spoken = away.map_or_else(|| p.name.clone(), |away| format!("{}. {}", p.name, away.why()));
        let mut r = row()
            .key(format!("project-{pid}"))
            .role("button")
            .label(streamer::plain(&spoken))
            .help(streamer::plain(&folder))
            .help_side(rune::Side::Right)
            .focusable(true)
            .w_full()
            .h(PROJECT_ROW_H)
            .pl(ROW_PAD)
            .pr(ACTION_PAD)
            .gap(8.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .hover_group_focus()
            .hover(mc.hover)
            .press(mc.press)
            // One press opens the project and shows or hides its chats; two rename it.
            .on_press(move |s: &mut Molly| {
                s.select_project(Some(pid));
                let has_chats = s.threads.iter().any(|t| t.project == Some(pid) && !t.archived);
                if s.collapsed_projects.contains(&pid) {
                    s.collapsed_projects.remove(&pid);
                } else if has_chats {
                    s.collapsed_projects.insert(pid);
                }
            })
            .on_double_press(move |s: &mut Molly| s.begin_project_rename(pid))
            .on_secondary_press(move |s: &mut Molly, p, _| s.open_row_menu(RowTarget::Project(pid), p.x, p.y))
            .child(
                row()
                    .size(MARK_SLOT, MARK_SLOT)
                    .center()
                    .opacity(if away.is_some() { AWAY_BADGE } else { 1.0 })
                    .child(shell::project_badge(s, p, &mc)),
            )
            .child(one_line(p.name.clone()).font(k.ty.ui_medium).color(ink).shrink().min_w(0.0));
        if !chats.is_empty() {
            r = r.expanded(!folded).child(shell::disclosure(!folded, k, mc.text_quiet));
        }
        r = r.child(row().grow(1.0));
        let mut mark = None;
        if folded {
            // A folded project must not hide a question, even from a nested agent.
            let mut unread = 0;
            let pending = chats
                .iter()
                .flat_map(|t| std::iter::once(*t).chain(rows.children.get(&t.id).into_iter().flatten().copied()))
                .filter_map(|t| t.attention().map(|a| (a, t)))
                .inspect(|(a, _)| unread += usize::from(*a == crate::activity::Attention::Unread))
                .min_by_key(|(a, _)| *a);
            if let Some((attention, t)) = pending {
                if attention == crate::activity::Attention::Unread {
                    let label = format!("{unread} unread");
                    r = r
                        .label(streamer::plain(&format!("{spoken}: {label}")))
                        .help(streamer::plain(&format!("{folder}\n{label}")));
                    mark = Some(text(label).key(format!("project-unread-{pid}")).font(k.ty.small).color(mc.text_muted));
                } else {
                    r = r
                        .label(streamer::plain(&format!("{spoken}: {} · {}", attention.label(), t.title)))
                        .help(streamer::plain(&format!("{folder}\n{}: {}", attention.label(), t.title)));
                    mark = status_mark(t, k, &mc);
                }
            }
        }
        // The mark ends where the chats' marks do, and gives way to the button that shows there.
        let under = if mark.is_some() { ROW_PAD - ACTION_PAD - 24.0 - theme::GUTTER } else { 0.0 };
        r = r.children(mark.map(|m| m.group_opacity(1.0, 0.0))).child(
            row()
                .key(format!("project-new-chat-{pid}"))
                .ml(under)
                .role("button")
                .label(streamer::plain(&format!("New chat in {}", p.name)))
                .focusable(true)
                .size(24.0, 24.0)
                .center()
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .group_opacity(0.0, 1.0)
                .on_press(move |s: &mut Molly| {
                    s.select_project(Some(pid));
                    s.start_new_chat();
                })
                .child(icon(&icons::PLUS, theme::ICON_DETAIL).color(mc.text_quiet)),
        );
        if active && s.active_thread.is_none() {
            // New chat already owns the page highlight; the folder is its destination.
            r = r.a11y_selected(true);
        }
        projects = projects.child(row_in(r));
        if !chats.is_empty() {
            // Its own room makes up the list's gap, so nothing is left of it once it's shut.
            let open = (!folded).then(|| {
                col().key(format!("project-open-{pid}")).w_full().pt(theme::ITEM_GAP).gap(theme::ITEM_GAP).children(
                    chat_rows(s, format!("project-chats-{pid}"), chats, &rows, k, dark, true, theme::ITEM_GAP),
                )
            });
            projects =
                projects.child(crate::motion::fold(format!("project-under-{pid}")).mt(-theme::ITEM_GAP).children(open));
        }
    }
    // Chats that belong to no project, under their own head.
    let loose = groups.get(&None).map(Vec::as_slice).unwrap_or_default();
    if !loose.is_empty() && !s.projects.is_empty() {
        projects = projects.child(row_in(
            row()
                .key("sidebar-no-project")
                .h(28.0)
                .mt(8.0)
                .px(HEADING_PAD)
                .center_y()
                .child(text("No project").font(k.ty.ui).color(mc.text_muted)),
        ));
    }
    projects = projects.children(chat_rows(
        s,
        "loose-chats".into(),
        loose,
        &rows,
        k,
        dark,
        !s.projects.is_empty(),
        theme::ITEM_GAP,
    ));
    body = body.child(projects);

    // Pinned-only with nothing pinned: say so and offer the way back.
    if lists.recent.is_empty() && s.chat_pinned_only {
        body = body.child(
            col()
                .w_full()
                .px(ROW_PAD)
                .py(8.0)
                .gap(8.0)
                .child(text("No pinned chats").font(k.ty.ui).color(mc.text_quiet))
                .child(
                    row()
                        .key("sidebar-reset-pinned")
                        .role("button")
                        .label("Show all chats")
                        .focusable(true)
                        .h(28.0)
                        .px(10.0)
                        .center_y()
                        .radius(theme::RADIUS_ROW)
                        .fill(mc.nav_selected)
                        .hover(mc.hover)
                        .press(mc.press)
                        .on_press(|s: &mut Molly| s.chat_pinned_only = false)
                        .child(text("Show all chats").font(k.ty.ui_medium).color(mc.text)),
                ),
        );
    }
    body = body
        .children(
            chat_group(s, "sidebar-snoozed", "Snoozed", &lists.snoozed, s.show_snoozed, &rows, k, dark, &mc, |s| {
                s.show_snoozed = !s.show_snoozed
            })
            .map(row_in),
        )
        .children(
            chat_group(s, "sidebar-settled", "Settled", &lists.settled, s.show_settled, &rows, k, dark, &mc, |s| {
                s.show_settled = !s.show_settled
            })
            .map(row_in),
        );

    // In a low window, as with the largest text in a small one, the pages scroll with the list. Kept
    // above it they would leave it no room, and push Settings and Help out of the window.
    let pages = if empty { 5.0 } else { 3.0 };
    let taken = theme::GUTTER + theme::PANE_HEADER_H + pages * (NAV_ROW_H + NAV_GAP) + FOOTER_H;
    let low = s.viewport.get().1 - taken < 2.0 * theme::CHAT_ROW_H;
    let (above, first) = if low { (None, Some(nav)) } else { (Some(nav), None) };

    col()
        .key("sidebar-main-nav")
        .w_full()
        .h_full()
        .children(above)
        .child(
            // Both are named, so the list stays where it was scrolled to as the pages join it or leave.
            col()
                .key("sidebar-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .children(first)
                .child(body)
                .scroll(ScrollSpec::default()),
        )
        .child(footer(s, k, dark))
}
