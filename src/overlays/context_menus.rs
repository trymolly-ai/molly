//! Natively anchored menus for chat and review actions, sidebar sort/filter, profile footer,
//! and help footer using rune_kit::popover::anchored + scrim.

use crate::streamer::{self, one_line, text};
use rune::{El, Icon, ScrollSpec, col, el, icon, row};
use rune_kit::{Kit, Placement, popover, scrim};

use crate::state::{ChatSort, Molly, RailTab, SettingsSection};
use crate::{icons, theme};

/// A menu row: the 28pt of every other control.
pub(super) const MENU_ROW_H: f32 = 28.0;

pub(crate) fn menu_row(
    key: &'static str,
    glyph: impl Into<Option<&'static Icon>>,
    label: impl Into<String>,
    shortcut: Option<&str>,
    selected: bool,
    danger: bool,
    k: &Kit,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    let ic = if danger {
        mc.danger_text
    } else if selected {
        k.c.text_base
    } else {
        k.c.text_muted
    };
    let lead = glyph.into().map(|glyph| icon(glyph, 14.0).color(ic));
    menu_row_led(key, lead, label.into(), shortcut, selected, danger, k, mc, on_press)
}

/// A row that copies something: its icon turns into a check, and then the menu closes.
pub(super) fn copy_row(
    s: &Molly,
    key: &'static str,
    glyph: &'static Icon,
    label: &str,
    k: &Kit,
    mc: &theme::MollyColors,
    what: impl Fn(&Molly) -> Option<String> + 'static,
) -> El {
    let lead = s.morphs.answering(key, glyph, theme::ICON_ROW, [mc.text_muted, mc.text]);
    menu_row_led(key, Some(lead), label.into(), None, false, false, k, mc, move |s| {
        if let Some(text) = what(s) {
            s.copy_text(text, key);
        }
    })
}

fn menu_row_led(
    key: &'static str,
    lead: Option<El>,
    label: String,
    shortcut: Option<&str>,
    selected: bool,
    danger: bool,
    k: &Kit,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly) + 'static,
) -> El {
    let c = &k.c;
    let fg = if danger { mc.danger_text } else { c.text_base };
    let mut r = row()
        .key(key)
        .role("menuitem")
        .label(streamer::plain(&label))
        .focusable(true)
        .w_full()
        .h(MENU_ROW_H)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(on_press)
        .children(lead)
        .child(one_line(label).font(k.ty.ui_compact).color(fg).grow(1.0).shrink().min_w(0.0));
    if let Some(sc) = shortcut {
        r = r.child(text(crate::keys::label(sc)).font(k.ty.text_xsmall).color(c.text_muted));
    }
    // A check marks the chosen row; the row itself stays unfilled.
    if selected {
        r = r.child(icon(&icons::CHECK, 14.0).color(c.text_base));
    }
    r
}

pub(super) fn divider(mc: &theme::MollyColors) -> El {
    el().w_full().h(1.0).my(3.0).fill(mc.card_edge)
}

/// A menu surface: rows 4pt in, so `RADIUS_PANEL` = row 6 + 4 (`RADIUS_OVERLAY` when it holds
/// a segmented track, which is `RADIUS_TRACK` + 4).
pub(crate) fn card(key: &'static str, width: f32, radius: f32, mc: &theme::MollyColors, body: El) -> El {
    col()
        .key(key)
        .role("menu")
        .directional_focus()
        .modal(true, crate::second_press::dismiss)
        .on_any_press(crate::second_press::note_in_menu)
        .modal_secondary_repost(false)
        .w(width)
        .min_h(0.0)
        .shrink()
        .radius(radius)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
        // A menu taller than the room the window leaves it shrinks to fit and scrolls inside,
        // so no row is ever out of reach. The rows' inset is inside what scrolls, where it leaves
        // room for the ring around the one the keyboard is on.
        .child(
            col()
                .key(format!("{key}-scroll"))
                .w_full()
                .min_h(0.0)
                .shrink()
                .scroll_margin(4.0)
                .child(col().w_full().padding(4.0).child(body.gap(theme::ITEM_GAP)))
                .scroll(ScrollSpec::default())
                .clip_rounded(radius - 1.0),
        )
}

/// What a pull request is seldom asked for. Search has the rest of it (`command_palette`).
pub fn pr_actions(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    use crate::pr_detail::{PrAction, PrStatus};
    let mc = theme::colors(dark);
    let close = scrim("pr-actions-scrim", |s: &mut Molly| s.overlay = None);
    let Some(Ok(d)) = s.pr_shown() else { return vec![close] };
    let (number, link, github) = (d.number, d.url.clone(), d.url.clone());
    let mut body = col()
        .w_full()
        .child(menu_row("pr-menu-ask", &icons::NEW_CHAT, "Ask in chat", None, false, false, k, &mc, |s| {
            s.overlay = None;
            s.ask_about_pr();
        }))
        .children((matches!(d.status, PrStatus::Open | PrStatus::Draft) && d.mine != Some(true)).then(|| {
            menu_row("pr-menu-approve", &icons::CIRCLE_CHECK, "Approve", None, false, false, k, &mc, |s| {
                s.overlay = None;
                s.pr_action(PrAction::Approve);
            })
        }))
        .child(menu_row("pr-checkout", &icons::WORKTREE, "Check out branch", None, false, false, k, &mc, move |s| {
            s.overlay = None;
            s.check_out_pr(number);
        }))
        .child(divider(&mc))
        .child(menu_row("pr-menu-github", &icons::EXTERNAL, "Open on GitHub", None, false, false, k, &mc, move |s| {
            s.overlay = None;
            s.open_link_later(github.clone());
        }))
        .child(copy_row(s, "pr-copy-link", &icons::COPY, "Copy link", k, &mc, move |_| Some(link.clone())));
    if matches!(d.status, PrStatus::Open | PrStatus::Draft) {
        // Closing asks once more, in its own row.
        let sure = s.pr_detail.armed == Some(PrAction::Close);
        body = body
            .child(divider(&mc))
            .children((d.status == PrStatus::Open).then(|| {
                menu_row("pr-to-draft", &icons::CIRCLE, "Convert to draft", None, false, false, k, &mc, |s| {
                    s.overlay = None;
                    s.pr_action(PrAction::ToDraft);
                })
            }))
            .child(
                menu_row(
                    "pr-close",
                    &icons::CLOSE,
                    if sure { "Close without merging?" } else { "Close pull request" },
                    None,
                    false,
                    sure,
                    k,
                    &mc,
                    |_| {},
                )
                .on_press_tx(move |s: &mut Molly, tx| {
                    if s.press_pr_action(PrAction::Close, tx.clock()) && sure {
                        s.overlay = None;
                    }
                }),
            );
    }
    vec![
        close,
        popover::anchored(
            k,
            card("pr-actions-menu", 216.0, theme::RADIUS_PANEL, &mc, body)
                .label("Pull request actions")
                .focus_return("pr-actions"),
            "pr-actions",
            Placement::BottomEnd,
            6.0,
        ),
    ]
}

/// The chat header's menu: the same actions as a chat's right-click menu.
pub fn thread_menu(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let Some(body) = s.current_thread().and_then(|t| super::row_menus::chat_items(s, t.id, true, k, &mc)) else {
        return Vec::new();
    };
    vec![
        scrim("thread-menu-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(
            k,
            card("thread-menu-card", 216.0, theme::RADIUS_PANEL, &mc, body)
                .label("Chat actions")
                .focus_return("thread-menu-trigger"),
            "thread-menu-trigger",
            Placement::BottomStart,
            6.0,
        ),
    ]
}

/// The answers behind the main one's arrow: each with what it would go on allowing.
pub fn answers(s: &Molly, at: crate::pages::choices::At, k: &Kit, dark: bool) -> Vec<El> {
    use crate::pages::choices;
    let mc = theme::colors(dark);
    let Some(crate::thread::Item::Approval { request_id, tool, summary, diffs, options, .. }) = at.asked(s) else {
        return Vec::new();
    };
    let rows = choices::of(tool, summary, diffs, options).into_iter().filter(|c| c.more).map(|c| {
        let covers = options.iter().find(|o| o.id == c.id).and_then(choices::covers).map(|rule| {
            text(crate::alerts::capitalised(rule))
                .font(if rule.contains('\n') { k.ty.mono } else { k.ty.small })
                .color(mc.text_muted)
                .wrap_anywhere()
        });
        let (request, id) = (request_id.clone(), c.id.clone());
        col()
            .key(format!("answer-{}", c.id))
            .role("menuitem")
            .label(streamer::plain(&c.label))
            .w_full()
            .px(10.0)
            .py(theme::GUTTER)
            .gap(2.0)
            .radius(theme::RADIUS_ROW)
            .focusable(true)
            .hover(mc.hover)
            .press(mc.press)
            .on_press_tx(move |s: &mut Molly, tx| {
                // A hurried second Return, or one held down, was meant for the arrow.
                if tx.key_repeat() || s.answers_just_opened(at, tx.clock()) {
                    return;
                }
                s.overlay = None;
                at.answer(s, &request, &id);
            })
            .child(text(c.label).font(k.ty.ui).color(mc.text).wrap())
            .children(covers)
    });
    let tallest = (s.viewport.get().1 * 0.5).max(120.0);
    // Down over the box, so what's asked stays in view.
    vec![
        scrim("answers-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(
            k,
            card("answers-menu", 288.0, theme::RADIUS_PANEL, &mc, col().w_full().children(rows))
                .label("Other answers")
                .max_h(tallest)
                .focus_return(at.key()),
            at.key(),
            Placement::BottomEnd,
            6.0,
        ),
    ]
}

/// The one file the panel shows: other ways to see it, then the panel's tools.
pub fn file_menu(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let Some(p) = s.file_alone() else { return Vec::new() };
    let mut body = col().w_full();
    if p.image.is_some() && !p.edit.text.is_empty() {
        let (glyph, label) =
            if p.show_code { (&icons::IMAGE, "Show picture") } else { (&icons::CODE_FILE, "Show code") };
        body = body.child(menu_row("file-menu-code", glyph, label, None, false, false, k, &mc, |s| {
            s.overlay = None;
            if let Some(p) = &mut s.rail_preview {
                p.show_code = !p.show_code;
            }
        }));
    }
    if crate::board::design::is_page_file(p.path.as_ref()) {
        let path = p.path.clone();
        body = body.child(
            menu_row("file-menu-page", &icons::GLOBE, "Open page", None, false, false, k, &mc, |_| {}).on_press_tx(
                move |s: &mut Molly, tx| {
                    s.overlay = None;
                    s.open_file(&path, tx);
                },
            ),
        );
    }
    if !p.shows_picture() && !p.edit.text.is_empty() {
        let wrap = s.files_diff.wrap();
        body = body.child(
            menu_row("file-menu-wrap", &icons::WRAP_TEXT, "Wrap long lines", None, wrap, false, k, &mc, move |s| {
                s.overlay = None;
                s.files_diff.set_wrap(!wrap);
            })
            .role("menuitemcheckbox")
            .checked(wrap),
        );
    }
    let path = p.path.clone();
    body = body
        .child(menu_row(
            "file-menu-reveal",
            &icons::FOLDER,
            crate::desktop::REVEAL,
            None,
            false,
            false,
            k,
            &mc,
            move |s| {
                s.overlay = None;
                s.reveal_in_finder(&path);
            },
        ))
        .child(divider(&mc))
        .children(crate::rail::TOOLS.map(|(tab, label, glyph)| {
            let (key, label) = match tab {
                RailTab::Changes => ("file-menu-changes", label),
                RailTab::Files => ("file-menu-files", "Browse files"),
                RailTab::Browser => ("file-menu-browser", label),
                RailTab::Terminal => ("file-menu-terminal", label),
            };
            menu_row(key, glyph, label, None, false, false, k, &mc, move |s| {
                s.overlay = None;
                crate::rail::select_tool(s, tab);
                if tab == RailTab::Files {
                    s.show_file_tree();
                }
            })
        }));
    vec![
        scrim("file-menu-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(
            k,
            card("file-menu-card", 208.0, theme::RADIUS_PANEL, &mc, body)
                .label("File actions")
                .focus_return("file-menu-trigger"),
            "file-menu-trigger",
            Placement::BottomStart,
            6.0,
        ),
    ]
}

/// How a pull request merges: what each way does, with GitHub's word for it beside.
pub fn merge_method(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    use crate::pr_detail::{MergeMethod, PrAction};
    let mc = theme::colors(dark);
    let body = col().w_full().children(MergeMethod::ALL.map(|method| {
        let key = match method {
            MergeMethod::Squash => "pr-method-squash",
            MergeMethod::Merge => "pr-method-merge",
            MergeMethod::Rebase => "pr-method-rebase",
        };
        let selected = s.pr_detail.merge_method == method;
        menu_row(key, None, method.meaning(), Some(method.label()), selected, false, k, &mc, move |s| {
            s.overlay = None;
            s.pr_detail.merge_method = method;
            // A merge that's being asked about is now asked about this way.
            s.pr_detail.armed = match s.pr_detail.armed {
                Some(PrAction::Merge(_)) => Some(PrAction::Merge(method)),
                Some(PrAction::AutoMerge(_)) => Some(PrAction::AutoMerge(method)),
                other => other,
            };
        })
        .role("menuitemradio")
        .checked(selected)
    }));
    vec![
        scrim("pr-method-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(
            k,
            card("pr-method-menu", 288.0, theme::RADIUS_PANEL, &mc, body)
                .label("How to merge")
                .focus_return("pr-merge-method"),
            "pr-merge-method",
            Placement::BottomStart,
            4.0,
        ),
    ]
}

pub fn changes_scope(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let turn = s.checkpoints.turn_scope;
    let mut body = col().w_full();
    if !s.rail_branch.is_empty() {
        let branch = if s.rail_branch == "HEAD" { "No branch" } else { &s.rail_branch };
        body = body.child(text(branch.to_owned()).font(k.ty.small).color(mc.text_muted).px(10.0).py(6.0).wrap());
    }
    for (key, label, glyph, last) in [
        ("changes-scope-all", "All changes", &icons::WORKTREE, false),
        ("changes-scope-turn", "Last message", &icons::CLOCK, true),
    ] {
        if last && s.latest_checkpoint().is_none() {
            continue;
        }
        let selected = last == turn;
        body = body.child(
            menu_row(key, glyph, label, None, selected, false, k, &mc, move |s| {
                s.overlay = None;
                if !selected {
                    s.set_turn_scope(last);
                }
            })
            .role("menuitemradio")
            .checked(selected),
        );
    }
    vec![
        scrim("changes-scope-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(
            k,
            card("changes-scope-menu", 208.0, theme::RADIUS_PANEL, &mc, body)
                .label("Changes to show")
                .focus_return("changes-scope"),
            "changes-scope",
            Placement::BottomStart,
            4.0,
        ),
    ]
}

pub(super) fn backdrop_choice(s: &Molly, choice: crate::backdrop::Choice, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let anchor = choice.key();
    let body =
        col().w_full().children(choice.options(&s.settings.backdrop).into_iter().map(|(label, checked, next)| {
            menu_row(label, None::<&'static Icon>, label, None, checked, false, k, &mc, move |s| {
                s.overlay = None;
                s.settings.backdrop = next.clone();
            })
            .role("menuitemradio")
            .checked(checked)
        }));
    vec![
        scrim("backdrop-choice-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(
            k,
            card("backdrop-choice-menu", 176.0, theme::RADIUS_PANEL, &mc, body)
                .label(choice.title())
                .focus_return(anchor),
            anchor,
            Placement::BottomEnd,
            4.0,
        ),
    ]
}

pub fn sidebar_sort_menu(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let body = col()
        .w_full()
        .gap(0.0)
        .child(
            menu_row(
                "sort-recent",
                &icons::CLOCK,
                ChatSort::RecentlyActive.label(),
                None,
                s.chat_sort == ChatSort::RecentlyActive,
                false,
                k,
                &mc,
                |s| {
                    s.chat_sort = ChatSort::RecentlyActive;
                    s.overlay = None;
                },
            )
            .role("menuitemradio")
            .checked(s.chat_sort == ChatSort::RecentlyActive),
        )
        .child(
            menu_row(
                "sort-newest",
                &icons::SORT_FILTER,
                ChatSort::NewestFirst.label(),
                None,
                s.chat_sort == ChatSort::NewestFirst,
                false,
                k,
                &mc,
                |s| {
                    s.chat_sort = ChatSort::NewestFirst;
                    s.overlay = None;
                },
            )
            .role("menuitemradio")
            .checked(s.chat_sort == ChatSort::NewestFirst),
        )
        .child(divider(&mc))
        .child(
            menu_row("filter-pinned", &icons::PIN, "Pinned only", None, s.chat_pinned_only, false, k, &mc, |s| {
                s.chat_pinned_only = !s.chat_pinned_only;
                s.overlay = None;
            })
            .role("menuitemcheckbox")
            .checked(s.chat_pinned_only),
        )
        .child(menu_row("filter-archived", &icons::ARCHIVE, "Archived chats", None, false, false, k, &mc, |s| {
            s.open_settings(SettingsSection::Archived)
        }));

    vec![
        scrim("sort-menu-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(
            k,
            card("sort-menu-card", 196.0, theme::RADIUS_PANEL, &mc, body)
                .label("Sort and filter chats")
                .focus_return("sidebar-chats-sort"),
            "sidebar-chats-sort",
            Placement::BottomStart,
            6.0,
        ),
    ]
}

/// Add project: the two ways in, under whichever control opened it.
pub fn add_project_menu(anchor: &'static str, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let body = col()
        .w_full()
        .child(menu_row("add-project-open-folder", &icons::FOLDER, "Open folder", None, false, false, k, &mc, |s| {
            s.open_add_project()
        }))
        .child(menu_row(
            "add-project-clone-github",
            &icons::GITHUB,
            "Clone from GitHub",
            None,
            false,
            false,
            k,
            &mc,
            |s| s.open_clone_github(),
        ));
    vec![
        scrim("add-project-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(
            k,
            card("add-project-menu", 196.0, theme::RADIUS_PANEL, &mc, body).label("Add project").focus_return(anchor),
            anchor,
            Placement::BottomStart,
            6.0,
        ),
    ]
}

/// What the window doesn't offer elsewhere. Search is in the sidebar above it, and updates and setup
/// are in Settings › General.
pub fn help_menu(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let body = col()
        .w_full()
        .gap(0.0)
        .child(menu_row(
            "help-shortcuts",
            &icons::KEYBOARD,
            "Keyboard shortcuts",
            s.settings.keys.now("⌘/"),
            false,
            false,
            k,
            &mc,
            |s| s.open_shortcuts(),
        ))
        // Opens a new GitHub issue in the browser; nothing is sent from Molly.
        .child(
            menu_row("help-report", &icons::ALERT, "Report a problem", None, false, false, k, &mc, |_| {})
                .on_press_tx(|s: &mut Molly, tx| s.report_problem(tx)),
        );

    vec![
        scrim("help-menu-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(
            k,
            card("help-menu-card", 232.0, theme::RADIUS_PANEL, &mc, body).label("Help").focus_return("sidebar-help"),
            "sidebar-help",
            Placement::TopEnd,
            6.0,
        ),
    ]
}
