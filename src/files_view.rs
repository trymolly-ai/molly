//! The rail's Files tab: the folder's tree (with a filter over every file), and the open file
//! beside it. With no file open the tree fills the tab. State lives in `files.rs`.

use crate::streamer::{self, one_line, text};
use rune::{El, Icon, ScrollSpec, Tx, col, icon, row};
use rune_kit::Kit;

use crate::files::PreviewState;
use crate::overlays::dialogs::quiet_labeled;
use crate::pages::empty::empty;
use crate::rail::{BAR_H, BTN_INSET, INSET};
use crate::state::Molly;
use crate::{icons, theme};

const TREE_W: f32 = 196.0;
/// The least a file keeps beside the tree: about 60 columns of code and its line numbers. With
/// less, the file takes the panel and the tree is one press away.
const FILE_MIN_W: f32 = 64.0 * theme::GUTTER;
const ROW_H: f32 = 28.0;
/// Rows sit this far in from the list's edge, and the lead column in from the row's, so a glyph
/// lands on the rail's 16pt line.
const LIST_PAD: f32 = 8.0;
/// The lead column: a folder's chevron (blank for a file), then the folder or file glyph.
const LEAD_W: f32 = 14.0;
const ROW_GAP: f32 = 4.0;
/// One tree level: a child's chevron sits under its parent's glyph.
const INDENT: f32 = LEAD_W + ROW_GAP;
/// Deeper levels stop indenting, so a deep path keeps room for its names.
const MAX_INDENT_LEVELS: usize = 8;
/// Room the picture keeps from the viewer's edges and the summary under it.
const PICTURE_PAD: f32 = 16.0;

fn icon_btn(
    key: &'static str,
    glyph: &'static Icon,
    label: &'static str,
    on: bool,
    k: &Kit,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .a11y_selected(on)
        .focusable(true)
        .size(28.0, 28.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .fill(if on { mc.selected } else { mc.transparent })
        .border(1.0, if on { mc.chosen_edge } else { mc.transparent })
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(on_press)
        .child(icon(glyph, theme::ICON_TOOL).color(if on { k.c.text_base } else { k.c.text_muted }))
}

pub(crate) fn file_icon(name: &str) -> &'static Icon {
    crate::file_kinds::FileKind::of(name).icon(name)
}

/// The list of files, or the one that's open. One goes before the other can be read.
pub fn build(s: &Molly, k: &Kit, mc: &theme::MollyColors, area: (f32, f32), dark: bool) -> El {
    let shows = match &s.rail_preview {
        None => "files-browse",
        Some(_) if s.browsing_compact_tree && compact(area) => "files-browse-again",
        Some(_) => "files-read",
    };
    crate::motion::piece(col().key(shows)).w_full().grow(1.0).min_h(0.0).child(shown(s, k, mc, area, dark))
}

/// Whether there's room for only one of the list and the file.
fn compact(area: (f32, f32)) -> bool {
    area.0 < TREE_W + FILE_MIN_W
}

fn shown(s: &Molly, k: &Kit, mc: &theme::MollyColors, area: (f32, f32), dark: bool) -> El {
    let compact = compact(area);
    let beside = !compact && s.files_tree_open;
    let tree = || tree_panel(s, k, mc, dark, beside);
    let Some(p) = &s.rail_preview else {
        return col().key("files").w_full().grow(1.0).min_h(0.0).child(tree());
    };
    if compact && s.browsing_compact_tree {
        let back = crate::overlays::dialogs::quiet_button(
            "files-back-to-preview",
            format!("Return to {}", p.name),
            mc,
            |_| (),
        )
        .on_press_tx(|s: &mut Molly, tx| {
            s.browsing_compact_tree = false;
            // It goes away with the tree; this brings the tree back.
            tx.focus("files-tree-toggle", false);
        })
        .fill(mc.transparent)
        .help(streamer::plain(&p.path))
        .min_w(0.0)
        .shrink()
        .child(icon(&icons::ARROW_LEFT, theme::ICON_ROW).color(mc.text_muted))
        .child(text(p.name.clone()).font(k.ty.ui).color(mc.text).truncate_middle().shrink().min_w(0.0));
        return col()
            .key("files")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(row().w_full().h(BAR_H).center_y().px(LIST_PAD).child(back))
            .child(tree());
    }
    let alone = s.file_alone().is_some();
    let tree_w = if !compact && s.files_tree_open && !alone { TREE_W.min(area.0 * 0.4) } else { 0.0 };
    let mut split = row()
        .key("files")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(viewer(s, p, k, mc, compact, alone, (area.0 - tree_w, area.1)).grow(1.0).min_w(0.0));
    if tree_w > 0.0 {
        split = split.child(
            col()
                .key("files-tree-pane")
                .w(tree_w)
                .h_full()
                .border_sides([0.0, 0.0, 0.0, 1.0], mc.card_edge)
                .child(tree()),
        );
    }
    split
}

/// The one file the panel shows, named as the chat beside it is: its menu has the rest.
pub(crate) fn alone_title(s: &Molly, p: &crate::files::Preview, k: &Kit, mc: &theme::MollyColors) -> El {
    let open = s.overlay == Some(crate::state::Overlay::FileMenu);
    row()
        .key("file-menu-trigger")
        .role("button")
        .expanded(open)
        .focusable(true)
        .label(streamer::plain(&format!("{}: view and tools", p.name)))
        .help(streamer::file_plain(&p.path, &p.path))
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .shrink()
        .min_w(28.0)
        .radius(theme::RADIUS_TRACK)
        .fill(if open { mc.selected } else { mc.transparent })
        .hover(mc.hover)
        .press(mc.press)
        .on_press(|s: &mut Molly| s.toggle_overlay(crate::state::Overlay::FileMenu))
        .child(
            streamer::file_words(&p.path, &p.name)
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .truncate_middle()
                .shrink()
                .min_w(0.0),
        )
        .child(icon(&icons::CHEVRON_DOWN, theme::ICON_DETAIL).color(mc.text_muted).a11y_hidden())
}

fn viewer(
    s: &Molly,
    p: &crate::files::Preview,
    k: &Kit,
    mc: &theme::MollyColors,
    compact: bool,
    alone: bool,
    area: (f32, f32),
) -> El {
    let c = &k.c;
    let mut title = row().help(streamer::file_plain(&p.path, &p.path)).grow(1.0).min_w(0.0).gap(4.0).center_y().child(
        streamer::file_words(&p.path, &p.name)
            .font(k.ty.ui_medium)
            .color(c.text_base)
            .truncate_middle()
            .shrink()
            .min_w(24.0),
    );
    if !p.dir.is_empty() {
        title = title.child(
            streamer::file_words(&p.path, &p.dir).font(k.ty.ui).color(mc.text_dim).truncate_head().shrink().min_w(0.0),
        );
    }
    let picture = p.shows_picture();
    let text_shown = !picture && !p.edit.text.is_empty();
    // An SVG is both a picture and its source: one key flips between them.
    let svg_toggle = (p.image.is_some() && !p.edit.text.is_empty()).then(|| {
        icon_btn(
            "files-code-toggle",
            &icons::CODE_FILE,
            if p.show_code { "Show picture" } else { "Show code" },
            p.show_code,
            k,
            mc,
            |s, _| {
                if let Some(p) = &mut s.rail_preview {
                    p.show_code = !p.show_code;
                }
            },
        )
    });
    let head = || {
        row()
            .key("files-viewer-head")
            .w_full()
            .h(BAR_H)
            .pl(INSET)
            .pr(BTN_INSET)
            .gap(2.0)
            .center_y()
            .child(icon(p.kind.icon(&p.name), theme::ICON_ROW).color(c.text_muted).mr(6.0))
            .child(title)
            .children(svg_toggle)
            .children(crate::board::design::is_page_file(p.path.as_ref()).then(|| {
                let path = p.path.clone();
                icon_btn("files-open-page", &icons::GLOBE, "Open page", false, k, mc, move |s, tx| {
                    s.open_file(&path, tx)
                })
            }))
            .children(
                (text_shown && s.streamer.open_file).then(|| streamer::file_key("files-emails", &p.path)).flatten(),
            )
            .children(text_shown.then(|| {
                icon_btn(
                    "files-wrap-toggle",
                    &icons::WRAP_TEXT,
                    if s.files_diff.wrap() { "Stop wrapping lines" } else { "Wrap long lines" },
                    s.files_diff.wrap(),
                    k,
                    mc,
                    |s, _| {
                        let on = !s.files_diff.wrap();
                        s.files_diff.set_wrap(on);
                    },
                )
            }))
            .child(icon_btn(
                "files-tree-toggle",
                &icons::WORKSPACE_RIGHT,
                if compact {
                    "Browse files"
                } else if s.files_tree_open {
                    "Hide file tree"
                } else {
                    "Show file tree"
                },
                !compact && s.files_tree_open,
                k,
                mc,
                move |s, tx| {
                    if compact {
                        s.browsing_compact_tree = true;
                        tx.focus("files-filter", true);
                    } else {
                        s.files_tree_open = !s.files_tree_open;
                    }
                },
            ))
            .child(icon_btn("files-close", &icons::CLOSE, "Close file", false, k, mc, |s, tx| {
                s.rail_preview_req += 1;
                s.rail_preview = None;
                tx.focus_when_shown("files-filter", true);
            }))
    };

    let mut body = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .children(s.file_note_adrift().then(|| crate::files_note::note_card(s, k, mc).pb(theme::GUTTER)));
    if picture {
        body = body.child(picture_view(s, p, k, mc, (area.0, area.1 - if alone { 0.0 } else { BAR_H })));
    } else if p.state == PreviewState::Visual {
        body = body.child(file_card(p, None, k, mc));
    } else if p.edit.text.is_empty() {
        let again = |label: &'static str| {
            let path = p.path.clone();
            Some(quiet_labeled("files-read-again", label, k, mc, move |s| s.open_rail_file(&path)))
        };
        body = body.child(
            match p.state {
                PreviewState::Loading => {
                    col().w_full().grow(1.0).center().child(text("Opening file").font(k.ty.ui).color(c.text_muted))
                }
                PreviewState::Failed(why) => empty(why, None, again("Try again"), k),
                _ => empty("This file is empty", None, again("Reload file"), k),
            }
            .key("files-message"),
        );
    } else {
        if let Some(note) = p.note() {
            body = body.child(
                row()
                    .key("files-note")
                    .w_full()
                    .h(32.0)
                    .pl(INSET)
                    .pr(BTN_INSET)
                    .gap(theme::GUTTER)
                    .center_y()
                    .help(note.clone())
                    .child(one_line(note).font(k.ty.ui).color(c.text_muted).grow(1.0).min_w(0.0))
                    .children(p.has_earlier().then(|| part_button("files-earlier", "Show earlier lines", true, k, mc))),
            );
        }
        body = body.child(col().w_full().grow(1.0).min_h(0.0).child(crate::files_note::view(s, k, mc)));
        if p.has_later() {
            body = body.child(row().w_full().h(32.0).pr(BTN_INSET).justify_end().center_y().child(part_button(
                "files-later",
                "Show later lines",
                false,
                k,
                mc,
            )));
        }
    }
    col().key("files-viewer").h_full().children((!alone).then(head)).child(body)
}

/// Moves on or back in a file too long to show whole.
fn part_button(key: &'static str, label: &'static str, earlier: bool, k: &Kit, mc: &theme::MollyColors) -> El {
    quiet_labeled(key, label, k, mc, move |s| s.show_file_part(earlier)).fill(mc.transparent)
}

/// What opens a file the viewer can only picture or describe: the Browser tab for video and audio,
/// the computer's own app for the rest, and its file manager for any file.
fn open_actions(p: &crate::files::Preview, k: &Kit, mc: &theme::MollyColors) -> El {
    let path = p.path.clone();
    let (open, reveal) = (path.clone(), path.clone());
    let primary = if p.kind.plays() {
        crate::overlays::dialogs::quiet_shell("files-play", "Play", mc)
            .hover(mc.hover)
            .press(mc.press)
            .on_press_tx(move |s: &mut Molly, tx| s.open_file(&open, tx))
            .child(text("Play").font(k.ty.ui).color(k.c.text_base))
    } else {
        quiet_labeled("files-open-app", "Open with default app", k, mc, move |_| {
            crate::desktop::open_file(open.as_ref())
        })
    };
    row().key("files-open-actions").gap(theme::GUTTER).center_y().child(primary).child(quiet_labeled(
        "files-reveal",
        crate::desktop::REVEAL,
        k,
        mc,
        move |s| s.reveal_in_finder(&reveal),
    ))
}

/// A file with no view of its own, or a picture that won't draw: what it is, its size, and
/// what opens it.
fn file_card(p: &crate::files::Preview, why: Option<&str>, k: &Kit, mc: &theme::MollyColors) -> El {
    col()
        .key("files-card")
        .w_full()
        .grow(1.0)
        .px(INSET)
        .center()
        .gap(theme::GUTTER)
        .child(crate::shell::empty_icon(p.kind.icon(&p.name), k))
        .child(text(p.summary()).font(k.ty.ui_medium).color(mc.text).wrap().align(rune::Align::Center))
        .children(
            why.map(|why| text(why.to_owned()).font(k.ty.ui).color(mc.text_muted).wrap().align(rune::Align::Center)),
        )
        .child(open_actions(p, k, mc).mt(4.0))
}

/// The picture, at its own size or fitted to the viewer (never enlarged past it, except a
/// small vector, which scales cleanly), on a light mat so transparent parts read, with what it
/// is underneath.
fn picture_view(s: &Molly, p: &crate::files::Preview, k: &Kit, mc: &theme::MollyColors, area: (f32, f32)) -> El {
    let Some(source) = &p.image else { return file_card(p, None, k, mc) };
    // Rune draws an SVG's shapes but not its text: say so, rather than show it as if complete.
    let untexted = p.kind == crate::file_kinds::FileKind::Svg && p.edit.text.contains("<text");
    // The padding and two gaps around the picture, and the summary line and actions under it.
    let below = 4.0 * PICTURE_PAD + 16.0 + 28.0 + if untexted { 16.0 + PICTURE_PAD } else { 0.0 };
    let room = ((area.0 - 2.0 * PICTURE_PAD).max(48.0), (area.1 - below).max(48.0));
    // Decode near the room the viewer has, in steps, so a resize doesn't decode on every frame.
    let decode = ((room.0.max(room.1) / 256.0).ceil() * 256.0).max(256.0);
    let image = s.picture_version(source, decode, p.version);
    if let Some(_err) = image.error() {
        return file_card(p, Some("Molly couldn’t draw this picture."), k, mc);
    }
    let Some([w, h]) = image.intrinsic_size().filter(|[w, h]| *w > 0.0 && *h > 0.0) else {
        // Something has to draw the pixels while they decode, or the cache lets the image go.
        return col()
            .key("files-picture")
            .w_full()
            .grow(1.0)
            .center()
            .gap(theme::GUTTER)
            .child(text("Opening picture").font(k.ty.ui).color(mc.text_muted))
            .child(rune::el().w(1.0).h(1.0).a11y_hidden().pixels_fit(image.pixels(), rune::SurfaceFit::Fit));
    };
    let vector = p.kind == crate::file_kinds::FileKind::Svg;
    let grow = if vector { (room.0 / w).min(room.1 / h).min(8.0) } else { 1.0 };
    let fit = (room.0 / w).min(room.1 / h).min(grow).max(f32::EPSILON);
    let (dw, dh) = ((w * fit).round().max(1.0), (h * fit).round().max(1.0));
    let untexted = untexted.then(|| {
        text("The preview leaves out this SVG's text. Its source shows it.")
            .key("files-svg-text-note")
            .font(k.ty.small)
            .color(mc.text_muted)
            .wrap()
            .align(rune::Align::Center)
    });
    col()
        .key("files-picture")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .gap(PICTURE_PAD)
        .padding(PICTURE_PAD)
        .child(
            rune::el()
                .key("files-picture-image")
                .w(dw)
                .h(dh)
                .radius(theme::RADIUS_ROW)
                .fill(mc.picture_mat)
                .label(streamer::plain(&format!("Picture: {}", p.name)))
                .pixels_fit(image.pixels(), rune::SurfaceFit::Fit),
        )
        .child(one_line(p.summary()).font(k.ty.small).color(mc.text_muted).min_w(0.0))
        .children(untexted)
        .child(open_actions(p, k, mc))
}

/// `beside`: the list stays on screen next to a file that opens.
fn tree_panel(s: &Molly, k: &Kit, mc: &theme::MollyColors, dark: bool, beside: bool) -> El {
    let c = &k.c;
    if s.current_project().is_none() && s.workspace_root().is_none() {
        return empty(
            "No folder open",
            None,
            Some(quiet_labeled("files-open-folder", "Open folder", k, mc, |s| s.open_add_project())),
            k,
        );
    }

    // Align the search glyph with the tree’s first column.
    let mut filter = crate::rail::search_input(&s.files_filter)
        .placeholder("Find a file")
        .label("Find a file")
        .on_change(|_: &mut Molly, tx| tx.scroll_to_instant("files-list", 0.0, 0.0))
        .on_edit(|s: &mut Molly| &mut s.files_filter);
    if !s.files_filter.text.is_empty() {
        filter = filter.trailing(crate::shell::clear_field("files-filter", "Clear search", k, |s, tx| {
            s.files_filter.clear();
            tx.scroll_to_instant("files-list", 0.0, 0.0);
        }));
    }
    let field = crate::rail::quiet_field(
        "files-filter-field",
        filter.build(k).key("files-filter"),
        s.files_filter.focused,
        k,
        mc,
    );
    let field = field.help("Type a filename. Return opens the first match. Down selects a result.");
    let head = row().key("files-filter-bar").w_full().h(BAR_H).px(LIST_PAD).center_y().child(field);

    let query = s.files_filter.text.trim();
    let open = s.rail_preview.as_ref().map(|p| p.path.as_str());
    let list =
        if query.is_empty() { tree_rows(s, k, mc, dark, beside) } else { match_rows(s, query, open, k, mc, beside) };
    let hint = if query.is_empty() && !s.rail_tree.is_empty() && s.tree_issue.is_some() {
        s.tree_issue
    } else if !query.is_empty() && s.files_indexing && !s.files_index.is_empty() {
        Some("Updating file list")
    } else if !query.is_empty() && !s.files_index.is_empty() && s.files_index_issue.is_some() {
        s.files_index_issue
    } else if query.is_empty() && s.rail_tree.len() >= crate::state::TREE_LIMIT {
        Some("There are more files than fit here. Search to find the rest.")
    } else if !query.is_empty() && s.files_index.len() >= crate::files::INDEX_LIMIT {
        Some("Search limited to the first 50,000 files.")
    } else {
        None
    };
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .on_key_preview(move |s: &mut Molly, ev, tx| file_search_key(s, ev, tx, beside))
        .child(head)
        .children(hint.map(|msg| text(msg).font(k.ty.small).color(c.text_muted).px(LIST_PAD).wrap()))
        .child(col().key("files-list").w_full().grow(1.0).min_h(0.0).child(list).scroll(ScrollSpec::default()))
}

/// The first file opens from the keyboard: the list the keys were in moves beside it, or gives way
/// to it. Focus stays on `key` there, or goes to the button that brings the list back.
fn keep_focus(key: String, beside: bool, tx: &mut Tx) {
    tx.focus_when_shown(if beside { key } else { "files-tree-toggle".into() }, true);
}

fn file_search_key(s: &mut Molly, ev: &rune::KeyEvent, tx: &mut Tx, beside: bool) -> bool {
    use rune::Key;
    if ev.mods != rune::Mods::default() || !matches!(ev.key, Key::Up | Key::Down | Key::Enter) {
        return false;
    }
    let at = match tx.focused() {
        _ if tx.text_focused() && tx.focus_within("files-filter") => None,
        Some(key) => match key.strip_prefix("files-match-").and_then(|n| n.parse::<usize>().ok()) {
            Some(i) => Some(i),
            None => return false,
        },
        None => return false,
    };
    if at.is_none() && ev.key == Key::Down && s.files_filter.text.trim().is_empty() && !s.rail_tree.is_empty() {
        tx.focus("tree-node-0", true);
        tx.scroll_to_instant("files-list", 0.0, 0.0);
        return true;
    }
    let (matches, _) = s.files_index.search(&s.files_filter.text);
    if matches.is_empty() {
        return false;
    }
    let next = match (&ev.key, at) {
        (Key::Enter, _) => {
            let Some(path) = matches.get(at.unwrap_or(0)) else { return false };
            let path = (*path).to_owned();
            if s.rail_preview.is_none() {
                keep_focus(at.map_or("files-filter".into(), |i| format!("files-match-{i}")), beside, tx);
            }
            s.open_indexed_file(&path);
            return true;
        }
        (Key::Up, None) => return false,
        (Key::Up, Some(0)) => {
            tx.focus("files-filter", true);
            return true;
        }
        (Key::Up, Some(i)) => i - 1,
        (Key::Down, Some(i)) => (i + 1).min(matches.len() - 1),
        (Key::Down, None) => 0,
        _ => return false,
    };
    let key = format!("files-match-{next}");
    tx.focus(key.clone(), true);
    tx.scroll_into_view_in("files-list", key);
    true
}

/// One row of the tree or the matches; `open` lights the file in the viewer.
fn file_row(
    key: String,
    label: String,
    indent: f32,
    lead: El,
    name: String,
    dir: Option<String>,
    open: bool,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let c = &k.c;
    let dir = dir.filter(|d| !d.is_empty());
    let whole = dir.as_ref().map_or_else(|| name.clone(), |dir| format!("{dir}/{name}"));
    let mut r =
        crate::tips::when_cut(row().key(key), if dir.is_some() { "folder" } else { "name" }, streamer::plain(&whole))
            .role("button")
            .label(streamer::plain(&label))
            .a11y_selected(open)
            .focusable(true)
            .w_full()
            .h(ROW_H)
            .pl(indent)
            .pr(8.0)
            .gap(ROW_GAP)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .focus_ring(2.0, -2.0, c.border_focus)
            .fill(if open { mc.selected } else { mc.transparent })
            .hover(mc.hover)
            .press(mc.press)
            .child(lead)
            .child(text(name).key("name").font(k.ty.ui).color(c.text_base).truncate_middle().shrink().min_w(24.0));
    if let Some(dir) = dir {
        r = r.child(
            text(dir).key("folder").font(k.ty.ui).color(c.text_muted).truncate_head().shrink_by(1000.0).min_w(0.0),
        );
    }
    r
}

/// Opens the file on row `i` of the tree.
fn open_tree_file(s: &mut Molly, i: usize, path: &str, beside: bool, tx: &mut Tx) {
    if s.rail_preview.is_none() && tx.by_keys() {
        tx.scroll_center_unless_visible_in_instant("files-list", path);
        keep_focus(format!("tree-node-{i}"), beside, tx);
    }
    s.open_rail_file(path);
}

fn navigate_tree(s: &mut Molly, ev: &rune::KeyEvent, tx: &mut Tx, beside: bool) -> bool {
    use rune::Key;
    if ev.mods != rune::Mods::default() {
        return false;
    }
    let Some(i) = tx.focused().and_then(|key| key.strip_prefix("tree-node-")).and_then(|n| n.parse::<usize>().ok())
    else {
        return false;
    };
    let rows = &s.rail_tree;
    let Some(node) = rows.get(i) else { return false };
    if node.is_dir && ((ev.key == Key::Left && node.expanded) || (ev.key == Key::Right && !node.expanded)) {
        let path = node.path.clone();
        s.toggle_tree_dir(&path);
        return true;
    }
    let next = match ev.key {
        Key::Home => 0,
        Key::End => rows.len() - 1,
        Key::Up => i.saturating_sub(1),
        Key::Down => (i + 1).min(rows.len() - 1),
        Key::Left => rows[..i].iter().rposition(|p| p.depth < node.depth).unwrap_or(i),
        Key::Right if rows.get(i + 1).is_some_and(|n| n.depth > node.depth) => i + 1,
        Key::Enter if node.note.is_some() => return true,
        Key::Enter => {
            let path = node.path.clone();
            if node.is_dir {
                s.toggle_tree_dir(&path);
            } else {
                open_tree_file(s, i, &path, beside, tx);
            }
            return true;
        }
        _ => return false,
    };
    if next != i {
        tx.scroll_center_unless_visible_in_instant("files-list", rows[next].path.clone());
        tx.focus_when_shown(format!("tree-node-{next}"), true);
    }
    true
}

fn tree_rows(s: &Molly, k: &Kit, mc: &theme::MollyColors, dark: bool, beside: bool) -> El {
    let c = &k.c;
    let list = col().w_full().px(LIST_PAD).pb(10.0).gap(1.0);
    if s.rail_tree.is_empty() && s.tree_read.is_some() && !s.tree_known {
        return list.grow(1.0).center().child(text("Reading folder").font(k.ty.ui).color(c.text_muted));
    }
    if s.rail_tree.is_empty() {
        let again = quiet_labeled("files-reload", "Refresh files", k, mc, |s| {
            s.rebuild_rail_tree();
            s.refresh_files_index();
        });
        return list.grow(1.0).child(empty(s.tree_issue.unwrap_or("No files in this folder"), None, Some(again), k));
    }
    let k = k.clone();
    let mc = theme::colors(dark);
    list.key("files-tree-rows")
        .role("tree")
        .label("Project files")
        .on_key_preview(move |s: &mut Molly, ev, tx| navigate_tree(s, ev, tx, beside))
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            s.rail_tree.len(),
            ROW_H,
            |s: &Molly, i| s.rail_tree[i].path.as_str().into(),
            // The list keys each row's outer element itself; the row keeps its own key inside.
            move |s: &Molly, i| row().w_full().child(tree_row(s, i, &k, &mc, beside)),
        )
}

/// Draw only the branches with siblings below the current row.
fn tree_row(s: &Molly, i: usize, k: &Kit, mc: &theme::MollyColors, beside: bool) -> El {
    let node = &s.rail_tree[i];
    let c = &k.c;
    let levels = node.depth.min(MAX_INDENT_LEVELS);
    let guides = (levels > 0).then(|| {
        // The last visible column represents the immediate parent even at the indent cap.
        let continues = |depth| node.following & (1u16 << depth) != 0;
        let ancestors = (1..levels).filter(|&d| continues(d)).map(|d| {
            rune::el()
                .absolute((d - 1) as f32 * INDENT + LEAD_W / 2.0 - 0.5, 0.0)
                .w(1.0)
                .h(ROW_H + 1.0)
                .fill(mc.divider)
                .a11y_hidden()
        });
        // Files have no disclosure arrow. Carry the elbow across its empty slot.
        let reach = if node.is_dir || node.note.is_some() { 0.0 } else { INDENT };
        let elbow = crate::shell::branch_gutter(None, !continues(node.depth), reach, mc)
            .absolute((levels - 1) as f32 * INDENT + 1.0, 0.0)
            .h(ROW_H + 1.0);
        row().w(levels as f32 * INDENT - ROW_GAP).h(ROW_H).shrink_by(0.0).children(ancestors).child(elbow)
    });
    if let Some(why) = node.note {
        // Under an open folder that shows nothing: why, in the place a first child would be.
        return row()
            .key(format!("tree-node-{i}"))
            .role("treeitem")
            .label(why)
            .focusable(true)
            .w_full()
            .h(ROW_H)
            .pl(LIST_PAD)
            .pr(8.0)
            .gap(ROW_GAP)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .focus_ring(2.0, -2.0, c.border_focus)
            .children(guides)
            .child(row().w(LEAD_W).shrink_by(0.0))
            .child(one_line(why).font(k.ty.ui).color(mc.text_muted).shrink().min_w(0.0));
    }
    let open = s.rail_preview.as_ref().is_some_and(|p| p.path == node.path);
    let path = node.path.clone();
    let is_dir = node.is_dir;
    let chevron = row().w(LEAD_W).shrink_by(0.0).center().children(is_dir.then(|| {
        icon(if node.expanded { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, theme::ICON_DETAIL)
            .color(c.text_muted)
    }));
    let glyph =
        if is_dir { if node.expanded { &icons::FOLDER_OPEN } else { &icons::FOLDER } } else { file_icon(&node.name) };
    let lead = row()
        .gap(ROW_GAP)
        .shrink_by(0.0)
        .center_y()
        .children(guides)
        .child(chevron)
        .child(row().w(LEAD_W).center().child(icon(glyph, theme::ICON_ROW).color(c.text_muted)));
    let label = if is_dir {
        format!("{} folder, {}", node.name, if node.expanded { "expanded" } else { "collapsed" })
    } else {
        node.path.clone()
    };
    let entry = file_row(format!("tree-node-{i}"), label, LIST_PAD, lead, node.name.clone(), None, open, k, mc)
        .role("treeitem");
    let entry = if is_dir { entry.expanded(node.expanded) } else { entry };
    entry.on_press_tx(
        move |s: &mut Molly, tx| {
            if is_dir { s.toggle_tree_dir(&path) } else { open_tree_file(s, i, &path, beside, tx) }
        },
    )
}

fn match_rows(s: &Molly, query: &str, open: Option<&str>, k: &Kit, mc: &theme::MollyColors, beside: bool) -> El {
    let c = &k.c;
    let mut list = col().w_full().px(LIST_PAD).pb(10.0).gap(1.0);
    if s.files_indexing && s.files_index.is_empty() {
        return list.grow(1.0).center().child(text("Looking through the folder").font(k.ty.ui).color(c.text_muted));
    }
    let (found, total) = s.files_index.search(query);
    if found.is_empty() && s.files_indexing {
        return list.grow(1.0).center().child(text("Updating file list").font(k.ty.ui).color(c.text_muted).wrap());
    }
    if let Some(why) = s.files_index_issue.filter(|_| s.files_index.is_empty()) {
        let again = quiet_labeled("files-retry-search", "Try again", k, mc, Molly::refresh_files_index);
        return list.grow(1.0).child(empty(why, None, Some(again), k));
    }
    if found.is_empty() {
        let all = quiet_labeled("files-clear", "Show all files", k, mc, |s| {
            s.files_filter.clear();
            s.pending_focus = Some("files-filter");
        });
        return list.grow(1.0).child(empty("No matching files", None, Some(all), k));
    }
    let root = s.workspace_root().unwrap_or_default();
    for (i, rel) in found.into_iter().enumerate() {
        let (name, dir) = crate::files::split_path(rel);
        let full = std::path::Path::new(&root).join(rel);
        let is_open = open.is_some_and(|o| std::path::Path::new(o) == full);
        let lead = row().w(LEAD_W).center().child(icon(file_icon(name), theme::ICON_ROW).color(c.text_muted));
        let rel_owned = rel.to_owned();
        list = list.child(
            file_row(
                format!("files-match-{i}"),
                rel.to_owned(),
                LIST_PAD,
                lead,
                name.to_owned(),
                Some(dir.to_owned()),
                is_open,
                k,
                mc,
            )
            .on_press_tx(move |s: &mut Molly, tx| {
                if s.rail_preview.is_none() && tx.by_keys() {
                    keep_focus(format!("files-match-{i}"), beside, tx);
                }
                s.open_indexed_file(&rel_owned)
            }),
        );
    }
    if total > crate::files::MATCH_LIMIT {
        list = list.child(
            text(format!("Showing {} of {total} matches", crate::files::MATCH_LIMIT))
                .font(k.ty.ui)
                .color(c.text_muted)
                .px(8.0)
                .py(6.0),
        );
    }
    list
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime};

    use crate::files::PreviewState;
    use crate::state::{Molly, RailTab};

    fn workspace(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("molly-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["assets", "empty", "only-hidden"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("only-hidden/.DS_Store"), "x").unwrap();
        std::fs::write(root.join("assets/dot.png"), crate::file_kinds::tests::PNG_1X1).unwrap();
        std::fs::write(root.join("assets/icon.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="12"><rect width="24" height="12" fill="red"/></svg>"#).unwrap();
        std::fs::write(root.join("assets/label.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20"/><text x="2" y="14">Molly</text></svg>"#).unwrap();
        std::fs::write(root.join("data.xml"), "<?xml version=\"1.0\"?>\n<plist><dict/></plist>\n").unwrap();
        std::fs::write(root.join("bundle.zip"), b"PK\x03\x04\x00\x00").unwrap();
        std::fs::write(root.join("song.mp3"), b"ID3\x00\x00").unwrap();
        std::fs::write(root.join("page.html"), "<h1>Bake sale</h1>").unwrap();
        root
    }

    fn files_runtime(root: &std::path::Path, dark: bool) -> Runtime<Molly> {
        let mut s = crate::tests::hermetic();
        s.projects.push(crate::state::Project {
            id: 1,
            name: "Files".into(),
            path: root.to_string_lossy().into_owned(),
        });
        s.select_project(Some(1));
        s.rail_tab = RailTab::Files;
        if !s.rail.is_open() {
            s.rail.toggle();
        }
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(dark, 1.0));
        rt.set_system_reduced_motion(true);
        rt.frame(0.016);
        rt
    }

    fn node(rt: &Runtime<Molly>, name: &str) -> String {
        let i = rt.state.rail_tree.iter().position(|n| n.name == name).unwrap_or_else(|| panic!("{name} in the tree"));
        format!("tree-node-{i}")
    }

    fn click(rt: &mut Runtime<Molly>, key: &str) {
        rt.update(|_, tx| tx.scroll_into_view(key));
        rt.frame(0.016);
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} should be on screen"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
    }

    fn open(rt: &mut Runtime<Molly>, root: &std::path::Path, rel: &str) {
        let path = root.join(rel).to_string_lossy().into_owned();
        rt.update(move |s, _| s.open_rail_file(&path));
        rt.frame(0.016);
    }

    /// Image decodes run on Rune's own threads and the test cache has no waker: rebuild until
    /// the picture lands.
    fn wait_for(rt: &mut Runtime<Molly>, key: &str) {
        for _ in 0..200 {
            if rt.find(key).is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            rt.update(|_, _| {});
            rt.frame(0.016);
        }
        let shown: Vec<_> =
            rt.elements().into_iter().filter_map(|e| e.key.clone()).filter(|k| k.starts_with("files-")).collect();
        panic!("{key} never showed: {shown:?}");
    }

    /// A file pressed in an answer has the panel to itself: its name, its menu and a way out.
    #[test]
    fn a_file_from_an_answer_has_the_panel_to_itself_until_a_tool_is_picked() {
        use crate::state::Overlay;
        let root = workspace("alone");
        let shown = root.join("data.xml").to_string_lossy().into_owned();
        let shows = |rt: &Runtime<Molly>, key: &str| rt.find(key).is_some();
        for (menu, tab) in [
            ("file-menu-changes", RailTab::Changes),
            ("file-menu-files", RailTab::Files),
            ("file-menu-browser", RailTab::Browser),
            ("file-menu-terminal", RailTab::Terminal),
        ] {
            for size in [(1240.0, 780.0), (840.0, 600.0)] {
                let mut rt = files_runtime(&root, false);
                rt.set_viewport(size, 1.0);
                rt.update(|s, tx| {
                    s.rail.toggle();
                    s.show_changed_file(&shown, tx);
                });
                wait_for(&mut rt, "files-code");
                for key in ["rail-tabs", "files-viewer-head", "files-tree-pane"] {
                    assert!(!shows(&rt, key), "{key} beside one file");
                }
                assert!(shows(&rt, "file-menu-trigger") && shows(&rt, "rail-close"));
                click(&mut rt, "file-menu-trigger");
                let card = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("file-menu-card")).unwrap().rect;
                assert!(
                    card[0] >= 0.0 && card[0] + card[2] <= size.0 && card[1] + card[3] <= size.1,
                    "{card:?} in {size:?}"
                );
                click(&mut rt, "file-menu-wrap");
                assert!(rt.state.files_diff.wrap() && rt.state.overlay.is_none());
                click(&mut rt, "file-menu-trigger");
                click(&mut rt, menu);
                assert!(
                    rt.state.overlay != Some(Overlay::FileMenu) && rt.state.rail_tab == tab && shows(&rt, "rail-tabs")
                );
                if tab == RailTab::Files {
                    wait_for(&mut rt, "files-tree-rows");
                }
            }
        }
        // A link to a web page shows its source, and the page itself is in the menu.
        let page = root.join("page.html");
        let mut rt = files_runtime(&root, false);
        rt.update(|s, tx| {
            s.rail.toggle();
            s.open_reply_link(1, &page.to_string_lossy(), tx);
        });
        wait_for(&mut rt, "files-code");
        click(&mut rt, "file-menu-trigger");
        assert!(shows(&rt, "file-menu-page"));
        // Closed, the panel's own key brings the tools back rather than the file alone.
        let mut rt = files_runtime(&root, false);
        rt.update(|s, tx| {
            s.rail.toggle();
            s.show_changed_file(&shown, tx);
        });
        rt.frame(0.016);
        click(&mut rt, "rail-close");
        assert!(!rt.state.rail.is_open());
        rt.settle_all();
        rt.frame(0.016);
        click(&mut rt, "rail-toggle");
        assert!(shows(&rt, "rail-tabs"));
        // Whoever has the tools open keeps them.
        rt.update(|s, tx| s.show_changed_file(&shown, tx));
        rt.frame(0.016);
        assert!(shows(&rt, "rail-tabs") && shows(&rt, "files-viewer-head"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nested_tree_branches_stop_at_the_last_sibling() {
        let root = workspace("branches");
        std::fs::create_dir(root.join("assets/nested")).unwrap();
        let mut rt = files_runtime(&root, false);
        for name in ["assets", "nested"] {
            let key = node(&rt, name);
            click(&mut rt, &key);
        }
        let rows = &rt.state.rail_tree;
        let row = |name| rows.iter().find(|n| n.name == name).unwrap();
        let note = row("Empty folder");
        assert_ne!(note.following & (1 << 1), 0, "nested has a sibling below its children");
        assert_eq!(note.following & (1 << 2), 0, "the empty-folder note ends its branch");
        assert_eq!(row("label.svg").following & (1 << 1), 0, "the final file ends the outer branch");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn open_folders_say_when_they_are_empty_or_closed_to_molly() {
        let root = workspace("tree");
        let locked = root.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        let mut rt = files_runtime(&root, false);
        for folder in ["empty", "only-hidden", "assets"] {
            let key = node(&rt, folder);
            click(&mut rt, &key);
        }
        let notes: Vec<_> = rt.state.rail_tree.iter().filter_map(|n| n.note).collect();
        assert_eq!(notes, ["Empty folder", "Empty folder"], "a folder showing nothing says so");
        let empty = rt.state.rail_tree.iter().position(|n| n.name == "empty").unwrap();
        assert_eq!(rt.state.rail_tree[empty + 1].note, Some("Empty folder"));
        assert_eq!(rt.state.rail_tree[empty + 1].depth, 1, "under the folder it belongs to");
        crate::tests::snap_window(&mut rt, "files-tree");
        // Nothing to open on a note, from the keyboard or the pointer.
        let note = format!("tree-node-{}", empty + 1);
        click(&mut rt, &note);
        assert!(rt.state.rail_preview.is_none());
        rt.update(|_, tx| tx.focus(note.clone(), true));
        rt.frame(0.016);
        crate::tests::press(&mut rt, rune::Key::Enter, rune::Mods::default());
        assert!(rt.state.rail_preview.is_none());
        // Collapsing takes the note with it.
        let key = node(&rt, "empty");
        click(&mut rt, &key);
        assert_eq!(rt.state.rail_tree.iter().filter(|n| n.note.is_some()).count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            let key = node(&rt, "locked");
            click(&mut rt, &key);
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(rt.state.rail_tree.iter().any(|n| n.note == Some("Can’t open this folder")));
            assert!(rt.state.tree_issue.is_none(), "one closed folder isn't a problem with the whole tree");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pictures_svgs_documents_and_media_each_open_their_own_way() {
        let root = workspace("kinds");
        for dark in [false, true] {
            let mut rt = files_runtime(&root, dark);
            // A picture draws, with what it is under it, and no text controls.
            open(&mut rt, &root, "assets/dot.png");
            wait_for(&mut rt, "files-picture-image");
            assert!(rt.find("files-wrap-toggle").is_none() && rt.find("files-code").is_none());
            assert_eq!(rt.state.rail_preview.as_ref().unwrap().state, PreviewState::Visual);
            // An SVG is a picture first, scaled up to fill the room, and its source one press away.
            open(&mut rt, &root, "assets/icon.svg");
            wait_for(&mut rt, "files-picture-image");
            let [_, _, w, h] =
                rt.elements().into_iter().find(|e| e.key.as_deref() == Some("files-picture-image")).unwrap().rect;
            assert!(w > 24.0 && (w / h - 2.0).abs() < 0.05, "kept in proportion, larger than its 24×12: {w}×{h}");
            assert!(rt.find("files-svg-text-note").is_none(), "no text in it, so no note");
            open(&mut rt, &root, "assets/label.svg");
            wait_for(&mut rt, "files-picture-image");
            assert!(rt.find("files-svg-text-note").is_some(), "an SVG with text says the preview leaves it out");
            open(&mut rt, &root, "assets/icon.svg");
            wait_for(&mut rt, "files-picture-image");
            crate::tests::snap_window(&mut rt, &format!("files-svg-{dark}"));
            click(&mut rt, "files-code-toggle");
            assert!(rt.find("files-code").is_some() && rt.find("files-picture-image").is_none());
            assert!(rt.find("files-wrap-toggle").is_some(), "the source wraps like any text");
            click(&mut rt, "files-code-toggle");
            assert!(rt.find("files-picture-image").is_some());
            // XML is text with its own highlighting.
            open(&mut rt, &root, "data.xml");
            assert!(rt.find("files-code").is_some());
            assert!(rt.state.rail_preview.as_ref().unwrap().edit.text.starts_with("<?xml"));
            // An archive says what it is and what opens it.
            open(&mut rt, &root, "bundle.zip");
            assert!(
                rt.find("files-card").is_some()
                    && rt.find("files-open-app").is_some()
                    && rt.find("files-reveal").is_some()
            );
            assert!(rt.state.rail_preview.as_ref().unwrap().summary().starts_with("Archive · 6 bytes"));
            crate::tests::snap_window(&mut rt, &format!("files-archive-{dark}"));
            // Audio plays, and a page opens. With no browser set up that's in the computer's own app.
            for (file, key) in [("song.mp3", "files-play"), ("page.html", "files-open-page")] {
                open(&mut rt, &root, file);
                click(&mut rt, key);
                let asked: Vec<_> = rt.take_path_requests().into_iter().map(|r| r.path).collect();
                assert_eq!(asked, [root.join(file)]);
            }
            open(&mut rt, &root, "data.xml");
            assert!(rt.find("files-open-page").is_none(), "only a page opens as one");
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
