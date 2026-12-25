//! Command palette (⌘K): one search field over quiet rows on a popover card.

use std::rc::Rc;

use crate::streamer::{self, one_line, text};
use rune::{El, Icon, Key, KeyEvent, Tx, col, icon, memo, row};
use rune_kit::{Kit, TextInput};

use crate::fuzzy::{Fit, Query};
use crate::icons;
use crate::state::{ColorMode, Molly, RailTab, Route, SettingsSection};
use crate::theme;

/// What a runnable row does: a click and Enter on the highlighted row run the same closure.
type Run = Rc<dyn Fn(&mut Molly, &mut Tx)>;

/// One runnable palette row.
#[derive(Clone)]
struct Entry {
    key: String,
    glyph: &'static Icon,
    label: String,
    alias: &'static str,
    /// Its keys, as they came.
    shortcut: Option<&'static str>,
    /// The keys it has now, as this system writes them.
    keys: String,
    /// The line above the label: whose message or note it is.
    detail: Option<String>,
    /// Where it is, quiet at the end of the row: a chat's project, a file's folder.
    place: Option<String>,
    run: Run,
}

impl Entry {
    fn new(
        key: impl Into<String>,
        glyph: &'static Icon,
        label: impl Into<String>,
        shortcut: Option<&'static str>,
        run: impl Fn(&mut Molly) + 'static,
    ) -> Self {
        Entry {
            key: key.into(),
            glyph,
            label: label.into(),
            alias: "",
            shortcut,
            keys: String::new(),
            detail: None,
            place: None,
            run: Rc::new(move |s, _| run(s)),
        }
    }

    fn run_tx(mut self, run: impl Fn(&mut Molly, &mut Tx) + 'static) -> Self {
        self.run = Rc::new(run);
        self
    }

    fn place(mut self, place: impl Into<String>) -> Self {
        self.place = Some(place.into()).filter(|p| !p.is_empty());
        self
    }

    fn keys(mut self, keys: String) -> Self {
        self.keys = keys;
        self
    }

    fn alias(mut self, alias: &'static str) -> Self {
        self.alias = alias;
        self
    }

    /// Row keys identify the action, including the chat id or message match index.
    /// Arrow navigation shouldn't reparse excerpts or rebuild the other results.
    fn row(&self, highlighted: bool, k: &Kit, mc: &theme::MollyColors) -> El {
        let version =
            (&self.label, &self.detail, &self.place, self.glyph.name, &self.keys, highlighted, k.dark, theme::stamp());
        memo(self.key.clone(), version, || self.content(highlighted, k, mc))
    }

    fn content(&self, highlighted: bool, k: &Kit, mc: &theme::MollyColors) -> El {
        let c = &k.c;
        let run = self.run.clone();
        let title = if self.detail.is_some() && self.label.is_empty() {
            "View matching message".into()
        } else {
            self.label.clone()
        };
        let label = self.detail.as_ref().map_or_else(|| title.clone(), |d| format!("{d} · {title}"));
        let label = self.place.as_ref().map_or_else(|| label.clone(), |p| format!("{label}, {p}"));
        let mut r = crate::tips::when_cut(row(), "words", streamer::plain(&label))
            .role("option")
            .a11y_selected(highlighted)
            .label(streamer::plain(&label))
            .focusable(true)
            .w_full()
            .h(if self.detail.is_some() { theme::PANE_HEADER_H } else { theme::PICKER_ROW_H } - theme::ITEM_GAP)
            .my(theme::ITEM_GAP / 2.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .on_press_tx(move |s: &mut Molly, tx| run(s, tx))
            .child(icon(self.glyph, 14.0).color(if highlighted { mc.text } else { mc.text_muted }).a11y_hidden());
        let title = one_line(title).font(k.ty.ui).color(c.text_base);
        let words = if let Some(detail) = &self.detail {
            col().gap(2.0).child(one_line(detail.clone()).font(k.ty.small).color(c.text_muted)).child(title)
        } else {
            title
        };
        r = r.child(words.key("words").grow(1.0).shrink().min_w(0.0));
        if highlighted {
            r = r.fill(mc.selected);
        }
        if let Some(place) = &self.place {
            r = r.child(
                text(place.clone()).font(k.ty.small).color(c.text_muted).truncate_middle().max_w(PLACE_W).shrink(),
            );
        }
        if !self.keys.is_empty() {
            r = r.child(text(self.keys.clone()).font(k.ty.small).color(c.text_muted));
        }
        r
    }
}

/// The most a row's place takes, so the name keeps most of the row.
const PLACE_W: f32 = 200.0;

/// A group heading in the list (never highlighted or run).
fn section(title: String, k: &Kit) -> El {
    row().h(28.0).px(10.0).center_y().a11y_hidden().child(text(title).font(k.ty.small_medium).color(k.c.text_muted))
}

/// The highlighted row after `key` (Up or Down, wrapping), or `None` for any other key.
pub(crate) fn step_selection(sel: usize, len: usize, key: &Key) -> Option<usize> {
    match key {
        Key::Down | Key::Up => crate::navigation::adjacent(Some(sel), len, *key == Key::Down),
        _ => None,
    }
}

fn commands(s: &Molly, dark: bool) -> Vec<Entry> {
    let label = if dark { "Switch to Light mode" } else { "Switch to Dark mode" };
    let next = if dark { ColorMode::Light } else { ColorMode::Dark };
    let mut commands = vec![
        Entry::new("cmd-new-chat", &icons::NEW_CHAT, "New chat", Some("⌘N"), |s| {
            s.start_new_chat();
        }),
        Entry::new("cmd-prs", &icons::PULL_REQUEST, "Pull requests", None, |s| {
            s.route = Route::PullRequests;
            s.overlay = None;
        }),
        Entry::new("cmd-settings", &icons::SETTINGS, "Open Settings", Some("⌘,"), |s| {
            s.open_settings(SettingsSection::General);
        }),
        Entry::new("cmd-theme", &icons::PALETTE, label, None, move |s| {
            // The new theme opens out of this row, and the palette goes with the old one.
            s.reveal_color_mode(
                next,
                crate::theme_reveal::Origin { key: "cmd-theme", radius: theme::RADIUS_ROW },
                true,
            );
        })
        .alias("appearance theme light dark"),
        Entry::new("cmd-setup", &icons::CHECKLIST, "Go through setup again", None, Molly::replay_onboarding)
            .alias("onboarding welcome first run"),
    ];
    // Second, under New chat, while one does.
    if s.next_needing().is_some() {
        commands.insert(
            1,
            Entry::new(
                "cmd-next-needing",
                &icons::ARROW_RIGHT,
                "Next chat that needs you",
                Some("⌘J"),
                Molly::open_next_needing,
            )
            .alias("waiting unread answer attention"),
        );
    }
    if let Some(project) = s.can_copy_back() {
        commands.insert(
            1,
            Entry::new(
                "cmd-copy-add",
                &icons::WORKTREE,
                format!("Add this chat’s work to {project}"),
                None,
                Molly::add_copy,
            )
            .alias("merge own copy worktree branch"),
        );
    }
    for (tab, name, glyph) in crate::rail::TOOLS {
        let alias = match tab {
            RailTab::Changes => "git diff",
            RailTab::Files => "file tree",
            RailTab::Browser => "web",
            RailTab::Terminal => "shell",
        };
        commands.push(
            Entry::new(format!("cmd-tool-{}", name.to_lowercase()), glyph, format!("Open {name}"), None, move |s| {
                if matches!(s.route, Route::Settings(_)) {
                    s.leave_settings();
                }
                s.route = Route::Chat;
                s.overlay = None;
                if !s.rail.is_open() {
                    s.rail.toggle();
                }
                crate::rail::select_tool(s, tab);
            })
            .alias(alias),
        );
    }
    commands.push(
        Entry::new("cmd-sidebar", &icons::SIDEBAR, "Toggle sidebar", Some("⇧⌘B"), |s| {
            s.toggle_sidebar();
            s.overlay = None;
        })
        .alias("show hide projects"),
    );
    if let Some(t) = s.current_thread().filter(|_| s.route == Route::Chat) {
        let (id, pinned) = (t.id, t.pinned);
        if s.active_turn_running() {
            commands.push(
                Entry::new("cmd-stop", &icons::STOP, "Stop the agent", Some("⌘."), |s| {
                    s.overlay = None;
                    s.stop_active_turn();
                })
                .alias("cancel turn interrupt halt"),
            );
        }
        commands.extend([
            Entry::new("cmd-rename", &icons::PENCIL, "Rename chat", None, move |s| s.begin_rename(id))
                .alias("title name"),
            Entry::new("cmd-title", &icons::SPARKLE, "Regenerate title", None, move |s| s.regenerate_title(id))
                .alias("rename name chat"),
            Entry::new("cmd-pin", &icons::PIN, if pinned { "Unpin chat" } else { "Pin chat" }, None, move |s| {
                s.overlay = None;
                s.pin_chats(&[id], !pinned);
            })
            .alias("keep top favourite favorite star"),
            Entry::new("cmd-archive", &icons::ARCHIVE, "Archive chat", None, move |s| {
                s.overlay = None;
                s.request_archive(vec![id]);
            })
            .alias("close hide remove"),
            Entry::new("cmd-window", &icons::WORKSPACE_RIGHT, "Open chat in a new window", None, |_| {})
                .run_tx(move |s, tx| {
                    s.overlay = None;
                    crate::pages::chat::open_chat_window(s, tx, id);
                })
                .alias("detach pop out separate"),
        ]);
    }
    if s.route == Route::Chat {
        commands.push(
            Entry::new("cmd-draft", &icons::NOTE, "New draft", Some("⌥⌘N"), |s| {
                s.overlay = None;
                s.new_draft();
            })
            .alias("message later"),
        );
    }
    for p in &s.projects {
        let id = p.id;
        commands.push(
            Entry::new(
                format!("cmd-project-{id}"),
                &icons::NEW_CHAT,
                format!("New chat in {}", p.name),
                None,
                move |s| {
                    s.new_chat_in_project(id);
                },
            )
            .alias("project switch open"),
        );
    }
    if crate::window_buttons::AVAILABLE {
        let (glyph, label) = if s.settings.window_buttons {
            (&icons::EYE_OFF, "Hide window buttons")
        } else {
            (&icons::EYE, "Show window buttons")
        };
        commands.push(
            Entry::new("cmd-window-buttons", glyph, label, None, |s| {
                s.toggle_window_buttons();
                s.overlay = None;
            })
            .alias("traffic lights close minimize minimise red yellow green titlebar"),
        );
    }
    if s.route == Route::Chat {
        commands.push(Entry::new(
            "cmd-rail",
            &icons::WORKSPACE_RIGHT,
            "Show or hide Changes, Files, Browser and Terminal",
            Some("⌥⌘I"),
            |s| {
                s.rail.toggle();
                s.overlay = None;
            },
        ));
    }
    if s.has_context_card() {
        commands.push(
            Entry::new("cmd-context", &icons::CIRCLE_HALF, "Show how full this chat is", None, |_| {})
                .run_tx(|s, tx| {
                    s.overlay = None;
                    s.show_context_card(tx);
                })
                .alias("context window tokens used cost usage compact"),
        );
    }
    if s.has_board_tab() {
        let on = s.board_showing();
        let (glyph, label) = if on { (&icons::COMMENT, "Show the chat") } else { (&icons::BOARD, "Show the board") };
        commands.push(
            Entry::new("cmd-board", glyph, label, Some("⌥⌘B"), move |s| {
                s.show_board(!on);
                s.overlay = None;
            })
            .alias("board notes canvas whiteboard page"),
        );
    }
    commands.extend([
        Entry::new("cmd-add-project", &icons::FOLDER_PLUS, "Open folder", None, |s| {
            s.open_add_project();
        })
        .alias("open folder project repository"),
        Entry::new("cmd-clone-github", &icons::GITHUB, "Clone from GitHub", None, |s| {
            s.open_clone_github();
        })
        .alias("clone from github git repository repo add project"),
        Entry::new("cmd-create-pr", &icons::PULL_REQUEST, "Create pull request", None, |s| s.open_pr_create(false))
            .alias("create pull request pr github propose publish share changes push"),
        Entry::new("cmd-create-draft-pr", &icons::PULL_REQUEST, "Create draft pull request", None, |s| {
            s.open_pr_create(true)
        })
        .alias("create draft pull request pr github unfinished work in progress"),
        Entry::new("cmd-customize-background", &icons::PALETTE, "Customize background", None, |s| {
            s.open_backdrop_preview();
        })
        .alias("chat background wallpaper picture image theme appearance effects motion"),
        Entry::new("cmd-workflows", &icons::CHECKLIST, "Workflows", None, |s| {
            s.overlay = Some(crate::state::Overlay::Workflows)
        })
        .alias("workflows scheduled tasks repeat prompts"),
    ]);
    if s.route == crate::state::Route::PullRequests && s.pr_detail.open.is_none() {
        commands.push(
            Entry::new("cmd-refresh-prs", &icons::REFRESH, "Refresh pull requests", None, |s| {
                s.refresh_pull_requests();
                s.overlay = None;
            })
            .alias("reload update github pr list"),
        );
    }
    if s.route == Route::PullRequests
        && let Some(Ok(d)) = s.pr_shown()
    {
        let url = d.url.clone();
        commands.extend([
            Entry::new("cmd-refresh-pr", &icons::REFRESH, "Refresh this pull request", None, |s| {
                s.overlay = None;
                s.refresh_pr();
            })
            .alias("reload update again github pr"),
            Entry::new("cmd-link-pr", &icons::LINK, "Link this pull request to the chat", None, |s| {
                s.overlay = None;
                s.link_open_pr();
            })
            .alias("attach connect github pr"),
            Entry::new("cmd-browse-pr", &icons::GLOBE, "Open this pull request in the Browser tab", None, move |s| {
                s.overlay = None;
                s.open_pr_page(&url);
            })
            .alias("web page github pr"),
        ]);
    }
    for command in &mut commands {
        command.keys = command.shortcut.map(|keys| s.settings.keys.label(keys)).unwrap_or_default();
    }
    commands
}

/// How many recent chats an empty palette offers.
const RECENT_CHATS: usize = 5;
/// The most of each a search lists: past these, another letter finds it sooner than scrolling.
const CHATS: usize = 20;
const SETTINGS: usize = 6;
const FILES: usize = 8;

/// Rows under one heading.
struct Group {
    title: String,
    entries: Vec<Entry>,
}

impl Group {
    /// The first `most` of what matched, the closest first, saying so when there are more.
    fn found(name: &str, mut entries: Vec<(Fit, Entry)>, most: usize) -> (Option<Fit>, Self) {
        // Stable, so equals keep the order they came in: the latest chat, the first command.
        entries.sort_by_key(|(fit, _)| std::cmp::Reverse(*fit));
        let count = entries.len();
        entries.truncate(most);
        let title = if count > most { format!("{name} · first {most} of {count}") } else { name.into() };
        (entries.first().map(|(fit, _)| *fit), Group { title, entries: entries.into_iter().map(|(_, e)| e).collect() })
    }
}

fn chat_entry(s: &Molly, t: &crate::thread::Thread) -> Entry {
    let id = t.id;
    let mark = icons::provider_logo(&t.provider).unwrap_or(&icons::NEW_CHAT);
    // With one project, saying so on every row is noise.
    let project = t.project.filter(|_| s.projects.len() > 1).and_then(|pid| s.projects.iter().find(|p| p.id == pid));
    Entry::new(format!("cmd-thread-{id}"), mark, t.title.clone(), None, move |s| {
        s.open_chat(id);
    })
    .place(project.map_or("", |p| &p.name))
}

/// The settings pages, and each setting that has a row of its own.
fn settings(s: &Molly) -> Vec<Entry> {
    let open = |s: &mut Molly, section| {
        s.settings_search.clear();
        s.open_settings(section);
    };
    let pages = SettingsSection::ALL.iter().map(|&section| {
        let (glyph, terms) = crate::sidebar::settings_nav::section_info(section);
        Entry::new(format!("cmd-settings-{}", section.label().to_lowercase()), glyph, section.label(), None, move |s| {
            open(s, section)
        })
        .alias(terms)
        .place("Settings")
        .keys(if section == SettingsSection::Shortcuts {
            s.settings.keys.label("⌘/")
        } else {
            String::new()
        })
    });
    let rows = crate::pages::settings::rows(s).map(|(section, key, name, terms)| {
        let (glyph, _) = crate::sidebar::settings_nav::section_info(section);
        Entry::new(format!("cmd-setting-{key}"), glyph, name, None, |_| {})
            .run_tx(move |s, tx| {
                open(s, section);
                tx.scroll_into_view(key);
                tx.focus_when_shown(key, true);
            })
            .alias(terms)
            .place(section.label())
    });
    // A setting is closer than the page it's on.
    rows.chain(pages).collect()
}

/// The palette's rows in order, under their headings. Empty, it only offers the latest chats, since
/// everything else is a few letters away. For a search, the kind with the closest match leads,
/// and what boards and messages say comes last.
fn groups(s: &Molly, dark: bool) -> Vec<Group> {
    let q = Query::new(&s.palette_query.text);
    let mut chats: Vec<&crate::thread::Thread> = s.threads.iter().filter(|t| !t.archived).collect();
    chats.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
    if q.is_empty() {
        // The chat on screen is no place to go, so ⌘K then Enter is the way back to the last one.
        let here = s.active_thread.filter(|_| s.route == Route::Chat);
        let recent: Vec<Entry> =
            chats.into_iter().filter(|t| Some(t.id) != here).take(RECENT_CHATS).map(|t| chat_entry(s, t)).collect();
        return vec![Group { title: String::new(), entries: recent }];
    }

    let commands = commands(s, dark);
    let settings = settings(s);
    let project = |t: &crate::thread::Thread| {
        t.project
            .and_then(|pid| s.projects.iter().find(|p| p.id == pid))
            .map(|p| p.name.to_lowercase())
            .unwrap_or_default()
    };
    // As typed first. Slips are forgiven only when nothing has a name like that, and no note says it.
    let find = |fit: &dyn Fn(&str, &str) -> Option<Fit>| {
        let of = |entries: &[Entry]| {
            entries.iter().filter_map(|e| Some((fit(&e.label, e.alias)?, e.clone()))).collect::<Vec<_>>()
        };
        let chats = chats.iter().filter_map(|t| Some((fit(&t.title, &project(t))?, chat_entry(s, t)))).collect();
        vec![
            Group::found("Commands", of(&commands), usize::MAX),
            Group::found("Chats", chats, CHATS),
            Group::found("Settings", of(&settings), SETTINGS),
        ]
    };
    let mut found = find(&|name, also| q.fit(name, also));
    let (files, count) = s.files_index.search(&s.palette_query.text);
    let files: Vec<(Fit, Entry)> = files
        .into_iter()
        .take(FILES)
        .map(|path| {
            let (name, folder) = crate::files::split_path(path);
            let rel = path.to_owned();
            let fit = q.fit(name, "").or_else(|| q.fit(path, "").map(|_| Fit::Loose)).unwrap_or(Fit::Typo);
            (
                fit,
                Entry::new(format!("cmd-file-{path}"), crate::files_view::file_icon(name), name, None, move |s| {
                    s.show_indexed_file(&rel)
                })
                .place(folder),
            )
        })
        .collect();
    let files_nearly = files.first().is_some_and(|(fit, _)| *fit == Fit::Typo);
    let named = |found: &[(Option<Fit>, Group)]| found.iter().any(|(fit, _)| fit.is_some());
    let as_typed =
        named(&found) || !files.is_empty() && !files_nearly || s.search.cards.iter().any(|card| !card.nearly);
    if !as_typed && q.forgives() {
        found = find(&|name, also| q.nearly(name, also).then_some(Fit::Typo));
    }
    if !files_nearly || !as_typed {
        let (fit, mut group) = Group::found("Files", files, FILES);
        if count > FILES {
            group.title = format!("Files · first {FILES} of {count}");
        }
        found.push((fit, group));
    }
    // Starting with the words is no better a reason to lead than having them.
    found.sort_by_key(|(fit, _)| std::cmp::Reverse(fit.map(|fit| if fit == Fit::Start { Fit::Words } else { fit })));
    let mut groups: Vec<Group> = found.into_iter().map(|(_, group)| group).collect();
    // A guess comes after the messages that do say it.
    let guesses = if as_typed { Vec::new() } else { std::mem::take(&mut groups) };

    let cards: Vec<Entry> = s
        .search
        .cards
        .iter()
        .filter(|found| !found.nearly || !as_typed)
        .map(|found| {
            let (board, card) = (found.board, found.card);
            let mut entry = Entry::new(
                format!("cmd-card-{}-{card}", board.map_or_else(|| "new".into(), |id| id.to_string())),
                found.glyph,
                found.excerpt.clone(),
                None,
                move |s| {
                    if s.board(board).is_some_and(|b| b.get(card).is_some()) {
                        crate::board::find::open(s, board, card);
                    } else {
                        s.search_messages();
                    }
                },
            );
            entry.detail = Some(found.place.clone());
            entry
        })
        .collect();
    let (shown, count) = (cards.len(), s.search.cards_found);
    let title = if count > shown { format!("Notes · first {shown} of {count}") } else { "Notes".into() };
    groups.push(Group { title, entries: cards });

    let (shown, count) = (s.search.previews.len(), s.search.hits.len());
    let title = if count > shown {
        format!("Messages · first {shown} of {count} · {} for all", s.settings.keys.label("⌘G"))
    } else {
        "Messages".into()
    };
    let messages = s
        .search
        .previews
        .iter()
        .enumerate()
        .map(|(i, hit)| {
            let mut entry = Entry::new(format!("cmd-hit-{i}"), &icons::SEARCH, hit.excerpt.clone(), None, |_| {})
                .run_tx(move |s, tx| s.jump_match(i, tx));
            entry.detail = Some(hit.title.clone());
            entry
        })
        .collect();
    groups.push(Group { title, entries: messages });
    groups.extend(guesses);
    groups.retain(|g| !g.entries.is_empty());
    groups
}

const CARD_W: f32 = 540.0;

pub fn build(s: &Molly, k: &Kit, dark: bool) -> El {
    let c = &k.c;
    let mc = theme::colors(dark);
    // Each heading, and the row it goes above.
    let (mut entries, mut headings) = (Vec::new(), Vec::new());
    for group in groups(s, dark) {
        if !group.title.is_empty() {
            headings.push((entries.len(), group.title));
        }
        entries.extend(group.entries);
    }
    let n = entries.len();
    let on = s.palette_on.as_ref().and_then(|on| entries.iter().position(|e| e.key == *on));
    let sel = on.unwrap_or(s.palette_sel).min(n.saturating_sub(1));
    let entries = Rc::new(entries);
    let navigation = entries.clone();
    let submit = entries.clone();

    let mut search_builder = TextInput::new(&s.palette_query)
        .plain()
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .width(None)
        .placeholder("Search chats, files, notes, settings and commands")
        .label("Search chats, files, notes, settings and commands")
        .active_descendant(entries.get(sel).map(|e| e.key.clone()))
        .on_edit(|s: &mut Molly| &mut s.palette_query)
        // A new query starts the highlight over at its first match.
        .on_change(|s: &mut Molly, tx| {
            s.search_messages();
            tx.scroll_to_instant("palette-list", 0.0, 0.0);
        })
        .on_key(move |s: &mut Molly, ev: &KeyEvent, tx: &mut Tx| {
            if ev.mods.cmd || ev.mods.alt || ev.mods.ctrl {
                return false;
            }
            let Some(next) = step_selection(sel, n, &ev.key) else { return false };
            s.palette_sel = next;
            s.palette_on = Some(navigation[next].key.clone());
            tx.scroll_into_view(navigation[next].key.clone());
            true
        })
        .on_submit(move |s: &mut Molly, tx| {
            if let Some(entry) = submit.get(sel) {
                (entry.run)(s, tx);
            }
        });
    if !s.palette_query.text.is_empty() {
        search_builder =
            search_builder.trailing(crate::shell::clear_field("palette-search", "Clear search", k, |s, tx| {
                s.palette_query.clear();
                s.search_messages();
                tx.scroll_to_instant("palette-list", 0.0, 0.0);
            }));
    }
    // The way out while there's nothing to clear; then the field's own key takes its place.
    let esc = s.palette_query.text.is_empty().then(|| crate::shortcuts::keycaps(&["Esc"], k, &mc));
    let search = search_builder
        .build(k)
        .key("palette-search")
        .radius(theme::RADIUS_ROW)
        .focus_visible_within_ring(1.0, -1.0, c.border_focus)
        .focus_within_ring_except("palette-search-clear-button");

    // Before the first chat, there's only the field.
    let bare = n == 0 && s.palette_query.text.is_empty();
    let header = row()
        .w_full()
        .h(theme::PANE_HEADER_H)
        // The search glyph lines up with the row icons below (4 + 10 in).
        .pl(6.0)
        .pr(14.0)
        .gap(8.0)
        .center_y()
        .child(search.grow(1.0))
        .children(esc);
    let header = if bare { header } else { header.border_sides([0.0, 0.0, 1.0, 0.0], mc.card_edge) };

    let mut items: Vec<El> = entries.iter().enumerate().map(|(i, e)| e.row(i == sel, k, &mc)).collect();

    for (at, title) in headings.into_iter().rev() {
        items.insert(at, section(title, k));
    }

    let list = if items.is_empty() {
        col().w_full().py(28.0).px(theme::SETTINGS_PAD).center().role("status").child(
            text(format!("No results for “{}”", s.palette_query.text.trim()))
                .font(k.ty.ui_medium)
                .color(mc.text)
                .truncate_middle()
                .min_w(0.0),
        )
    } else {
        col()
            .w_full()
            .padding(4.0)
            .role("listbox")
            .label("Commands, chats, files, notes, settings and messages")
            .children(items)
    };

    let [left, width] = super::dialogs::over_page(CARD_W, theme::SETTINGS_PAD);
    let dialog = col()
        .key("command-palette")
        .role("dialog")
        .label("Search chats")
        // Focus stays inside (the search field takes it) and Esc or a click outside closes it.
        .modal(true, crate::second_press::dismiss)
        .on_any_press(crate::second_press::note)
        .w(width)
        .min_h(0.0)
        .shrink()
        .radius(theme::RADIUS_PANEL)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
        .child(header)
        .children((!bare).then(|| {
            col()
                .key("palette-list")
                .w_full()
                .max_h(12.0 * theme::PICKER_ROW_H + 4.0)
                .min_h(0.0)
                .shrink()
                .child(list)
                .scroll(rune::ScrollSpec::default())
                .scroll_margin(4.0)
        }));

    let place = col()
        .key("palette-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .items_start()
        .pl(left)
        .pb(theme::SETTINGS_PAD)
        .pt(96.0)
        .on_press(|s: &mut Molly| s.overlay = None);
    crate::motion::dialog(place, mc.scrim, dialog)
}

#[cfg(test)]
mod tests {
    use super::{Entry, commands, groups, step_selection};
    use crate::state::Route;
    use crate::thread::{Item, Thread};
    use rune::Key;

    fn rows(s: &crate::state::Molly, dark: bool) -> Vec<Entry> {
        groups(s, dark).into_iter().flat_map(|g| g.entries).collect()
    }

    #[test]
    fn every_palette_command_matches_its_displayed_label_and_alias_in_both_themes() {
        let mut s = crate::tests::hermetic();
        let mut chat = Thread::new(42, "Release audit notes".into(), None);
        chat.push(Item::Assistant { text: "A sample transcript match.".into() });
        s.threads.push(chat);
        for dark in [false, true] {
            for route in [Route::Chat, Route::PullRequests] {
                s.route = route;
                s.palette_query.clear();
                assert!(
                    rows(&s, dark).iter().all(|row| row.key == "cmd-thread-42"),
                    "only chats before anything is typed"
                );
                for command in commands(&s, dark) {
                    // The first letters of its words are enough.
                    let start: String = command
                        .label
                        .split(' ')
                        .map(|word| word.chars().take(3).collect::<String>())
                        .collect::<Vec<_>>()
                        .join(" ");
                    for query in [command.label.as_str(), &start, command.alias].into_iter().filter(|q| !q.is_empty()) {
                        s.palette_query = rune::TextEdit::new(query);
                        let rows = rows(&s, dark);
                        assert!(
                            rows.iter().any(|row| row.key == command.key),
                            "{query:?} should find {} (dark={dark})",
                            command.key
                        );
                    }
                }
            }
            s.palette_query = rune::TextEdit::new("Release audit notes");
            assert!(rows(&s, dark).iter().any(|row| row.key == "cmd-thread-42"));
            s.palette_query = rune::TextEdit::new("A sample transcript match.");
            s.search_messages();
            assert!(
                rows(&s, dark).iter().any(|row| row.key == "cmd-hit-0" && row.label == "A sample transcript match.")
            );
            s.palette_query.clear();
            s.search_messages();
        }
    }

    fn searched(query: &str) -> crate::state::Molly {
        let mut s = crate::tests::hermetic();
        crate::chat_org::sidebar_scene(&mut s);
        s.active_project = Some(1);
        s.threads[3].title = "Tune the terminal".into();
        s.files_index = ["src/terminal.rs", "src/overlays/composer_menus.rs", "docs/login.md"]
            .map(String::from)
            .into_iter()
            .collect();
        s.palette_query = rune::TextEdit::new(query);
        s.search_messages();
        s
    }

    /// The first row for `query`, and the headings in order.
    fn leads(query: &str) -> (String, Vec<String>) {
        let found = groups(&searched(query), true);
        let first = found.first().map(|g| g.entries[0].key.clone()).unwrap_or_default();
        (first, found.into_iter().map(|g| g.title).collect())
    }

    #[test]
    fn the_closest_match_leads_whatever_kind_it_is() {
        for (query, key) in [
            ("terminal", "cmd-tool-terminal"),
            ("tune term", "cmd-thread-4"),
            ("login redirect", "cmd-thread-1"),
            ("redirect fix", "cmd-thread-1"),
            ("appearance", "cmd-settings-appearance"),
            ("interface size", "cmd-setting-interface-scale"),
            ("zoom", "cmd-setting-interface-scale"),
            ("composer menus", "cmd-file-src/overlays/composer_menus.rs"),
            ("terminal.rs", "cmd-file-src/terminal.rs"),
            ("rename", "cmd-rename"),
            ("new chat molly", "cmd-project-1"),
            // Slips of the keyboard.
            ("termnial", "cmd-tool-terminal"),
            ("setings", "cmd-settings"),
            ("lgoin redirct", "cmd-thread-1"),
            ("composr_menus", "cmd-file-src/overlays/composer_menus.rs"),
        ] {
            assert_eq!(leads(query).0, key, "{query}");
        }
        assert_eq!(leads("login").1, ["Chats", "Settings", "Files", "Messages"]);
        assert!(leads("no-such-thing-xyz").1.is_empty());
    }

    #[test]
    fn slips_are_forgiven_only_when_nothing_is_named_like_that() {
        let mut s = searched("test");
        s.threads[0].title = "Text on the page".into();
        assert!(rows(&s, true).iter().any(|row| row.key == "cmd-thread-3"));
        assert!(rows(&s, true).iter().all(|row| row.key != "cmd-thread-1"));
    }

    #[test]
    fn a_guess_comes_after_messages_that_say_it() {
        let mut s = searched("");
        s.threads[0].push(Item::Assistant { text: "Is there more?".into() });
        s.threads[1].title = "Theme colours".into();
        s.palette_query = rune::TextEdit::new("there");
        s.search_messages();
        let titles: Vec<_> = groups(&s, true).into_iter().map(|g| g.title).collect();
        assert_eq!(titles[0], "Messages");
        assert!(titles.iter().any(|t| t == "Chats"), "{titles:?}");
    }

    /// What Enter opens is what was highlighted, however the list changes in between.
    #[test]
    fn a_highlighted_chat_stays_so_as_others_move() {
        let mut s = crate::tests::hermetic();
        for id in 1..=5 {
            let mut chat = Thread::new(id, format!("Chat {id}"), None);
            chat.updated_at = id as u64;
            s.threads.push(chat);
        }
        s.open_palette();
        s.palette_query = rune::TextEdit::new("chat ");
        s.search_messages();
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1100.0, 700.0), rune::Env::new(false, 1.0));
        rt.set_system_reduced_motion(true);
        rt.frame(0.016);
        let lit = |rt: &rune::Runtime<crate::state::Molly>| {
            let rows = rows(&rt.state, false);
            rows[rt.state.palette_sel].key.clone()
        };
        rt.update(|_, tx| tx.focus_when_shown("palette-search", false));
        rt.frame(0.016);
        while lit(&rt) != "cmd-thread-3" {
            crate::tests::press(&mut rt, Key::Down, rune::Mods::default());
        }
        // An answer comes in another chat, which goes to the top of the list.
        rt.update(|s, _| s.threads[0].updated_at = 99);
        rt.frame(0.016);
        crate::tests::press(&mut rt, Key::Enter, rune::Mods::default());
        assert_eq!(rt.state.active_thread, Some(3), "Enter opens the chat that was highlighted");
    }

    #[test]
    fn an_empty_palette_leads_back_to_the_last_chat() {
        let mut s = searched("");
        assert_eq!(rows(&s, true)[0].key, "cmd-thread-3");
        s.open_chat(3);
        assert!(rows(&s, true).iter().all(|row| row.key != "cmd-thread-3"), "the chat on screen is no place to go");
        s.route = Route::PullRequests;
        assert!(rows(&s, true).iter().any(|row| row.key == "cmd-thread-3"));
    }

    #[test]
    fn a_long_list_of_chats_says_there_are_more() {
        let mut s = searched("");
        for id in 100..150 {
            s.threads.push(Thread::new(id, format!("Draft {id}"), None));
        }
        s.palette_query = rune::TextEdit::new("draft");
        let found = groups(&s, true);
        let chats = found.iter().find(|g| g.title.starts_with("Chats")).unwrap();
        assert_eq!((chats.title.as_str(), chats.entries.len()), ("Chats · first 20 of 50", 20));
    }

    /// Letters without their accents find names that have them, also where something else matches
    /// as typed.
    #[test]
    fn a_name_is_found_without_its_accents() {
        for (title, query) in [
            ("Réglages du thème", "theme"),
            ("École du soir", "ecole"),
            ("Straße sperren", "strasse"),
            ("Łódź trip", "lodz"),
            ("Cafe\u{301} menu", "café"),
        ] {
            let mut s = searched("");
            s.threads[0].title = title.into();
            s.palette_query = rune::TextEdit::new(query);
            s.search_messages();
            assert!(rows(&s, true).iter().any(|row| row.key == "cmd-thread-1"), "{query} finds {title:?}");
        }
    }

    /// Every setting ⌘K lists opens its page with that control in sight and holding the keyboard.
    #[test]
    fn a_setting_opens_on_its_own_control() {
        let mut s = crate::tests::hermetic();
        s.open_palette();
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1100.0, 480.0), rune::Env::new(false, 1.0));
        rt.set_system_reduced_motion(true);
        let listed: Vec<_> = crate::pages::settings::rows(&rt.state).collect();
        for (section, key, name, _) in listed {
            rt.update(|s, _| {
                s.open_palette();
                s.palette_query = rune::TextEdit::new(name);
            });
            rt.frame(0.016);
            let run = rows(&rt.state, false)
                .into_iter()
                .find(|row| row.key == format!("cmd-setting-{key}"))
                .unwrap_or_else(|| panic!("{name} is found"))
                .run;
            rt.update(|s, tx| run(s, tx));
            for _ in 0..4 {
                rt.frame(0.016);
            }
            assert_eq!(rt.state.route, Route::Settings(section), "{name}");
            assert!(rt.state.overlay.is_none());
            assert!(
                rt.elements().iter().any(|e| [&e.text, &e.label].into_iter().flatten().any(|said| said.contains(name))),
                "the page calls {name} something else"
            );
            let (_, y) = rt.find(key).unwrap_or_else(|| panic!("{name}: no {key} on that page"));
            assert!((0.0..480.0).contains(&y), "{name} is out of sight at {y}");
            let held = std::rc::Rc::new(std::cell::Cell::new(false));
            let seen = held.clone();
            rt.update(move |_, tx| seen.set(tx.focus_within(key)));
            assert!(held.get(), "{name} doesn't have the keyboard");
        }
    }

    /// A switch or menu added to a settings page has to be added to [`crate::pages::settings::rows`] too.
    #[test]
    fn every_switch_and_menu_in_settings_can_be_searched_for() {
        use crate::state::SettingsSection::{Appearance, Chats, General};
        let mut rt = rune::Runtime::new(
            crate::tests::hermetic(),
            crate::shell::view,
            (1240.0, 3000.0),
            rune::Env::new(false, 1.0),
        );
        rt.set_system_reduced_motion(true);
        let listed: Vec<_> = crate::pages::settings::rows(&rt.state).map(|(_, key, _, _)| key).collect();
        let mut seen = 0;
        for section in [General, Appearance, Chats] {
            rt.update(|s, _| s.open_settings(section));
            rt.frame(0.016);
            for e in rt.elements() {
                let Some(key) = e.key.as_deref().filter(|_| e.path.contains("/main-sheet/")) else { continue };
                let menu = e.role == "button" && e.label.as_deref().is_some_and(|said| said.contains(": "));
                // ⌘K has a command of its own for the window buttons.
                if (e.role == "switch" || menu) && key != "window-buttons" {
                    seen += 1;
                    assert!(listed.contains(&key), "{key} on {} isn't in settings::ROWS", section.label());
                }
            }
        }
        assert!(seen >= 12, "only {seen} controls were found");
    }

    /// When agents ask is what keeps someone safe, so any word for it leads to it.
    #[test]
    fn when_agents_ask_is_found_and_changed_in_settings() {
        let mut rt = rune::Runtime::new(
            crate::tests::hermetic(),
            crate::shell::view,
            (1100.0, 800.0),
            rune::Env::new(false, 1.0),
        );
        rt.set_system_reduced_motion(true);
        for word in ["ask", "permission", "permissions", "approval", "approvals", "allow", "Asks first"] {
            rt.update(|s, _| {
                s.open_palette();
                s.palette_query = rune::TextEdit::new(word);
            });
            let found: Vec<_> = rows(&rt.state, false).into_iter().map(|row| row.key).collect();
            assert!(
                found.iter().any(|key| key == "cmd-setting-when-agents-ask"),
                "⌘K finds it by {word}, not {found:?}"
            );
            rt.update(|s, _| {
                s.overlay = None;
                s.open_settings(crate::state::SettingsSection::General);
                s.settings_search = rune::TextEdit::new(word);
            });
            rt.frame(0.016);
            assert!(rt.find("settings-nav-chats").is_some(), "Settings finds it by {word}");
        }
        rt.update(|s, _| s.open_settings(crate::state::SettingsSection::Chats));
        rt.frame(0.016);
        crate::tests::click(&mut rt, "when-agents-ask");
        rt.frame(0.016);
        let answers: Vec<_> =
            rt.elements().iter().filter(|e| e.role == "menuitemradio").filter_map(|e| e.label.clone()).collect();
        assert_eq!(answers.len(), 3, "{answers:?}");
        crate::tests::click(&mut rt, "ask-AcceptEdits");
        rt.frame(0.016);
        assert_eq!((rt.state.permission, rt.state.overlay), (crate::state::Permission::AcceptEdits, None));
        let row = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("when-agents-ask")).unwrap();
        assert_eq!(row.label.as_deref(), Some("When agents ask: Asks for commands"));

        // A double press opens it and closes it again, and chooses nothing for them.
        rt.poll = Some(|s, _, tx| crate::second_press::tick(s, tx));
        let pass = |rt: &mut rune::Runtime<crate::state::Molly>, time: f64| {
            for _ in 0..(time * 60.0) as usize {
                rt.frame(1.0 / 60.0);
            }
        };
        let press = |rt: &mut rune::Runtime<crate::state::Molly>, (x, y): (f32, f32), wait: f64| {
            rt.pointer_down(x, y);
            pass(rt, 0.08);
            rt.pointer_up(x, y);
            pass(rt, wait);
        };
        let at = rt.find("when-agents-ask").unwrap();
        press(&mut rt, at, 0.1);
        press(&mut rt, at, 0.5);
        assert_eq!((rt.state.permission, rt.state.overlay), (crate::state::Permission::AcceptEdits, None));
        press(&mut rt, at, 0.5);
        assert_eq!(rt.state.overlay, Some(crate::state::Overlay::WhenAgentsAskMenu));
        press(&mut rt, (at.0, 780.0), 0.5);
        assert_eq!((rt.state.permission, rt.state.overlay), (crate::state::Permission::AcceptEdits, None));
    }

    #[test]
    fn a_file_found_opens_in_the_files_tab() {
        let mut s = searched("login");
        let run = rows(&s, true).into_iter().find(|row| row.key == "cmd-file-docs/login.md").unwrap().run;
        s.open_settings(crate::state::SettingsSection::General);
        run(&mut s, &mut rune::Tx::default());
        assert!(s.files_shown() && s.overlay.is_none());
        assert_eq!(s.rail_preview.as_ref().map(|p| p.name.as_str()), Some("login.md"));
    }

    #[test]
    fn arrows_wrap_and_other_keys_pass() {
        assert_eq!(step_selection(0, 3, &Key::Down), Some(1));
        assert_eq!(step_selection(2, 3, &Key::Down), Some(0));
        assert_eq!(step_selection(0, 3, &Key::Up), Some(2));
        assert_eq!(step_selection(9, 3, &Key::Up), Some(1), "a stale highlight clamps first");
        assert_eq!(step_selection(0, 0, &Key::Down), None);
        assert_eq!(step_selection(0, 3, &Key::Enter), None);
    }
}
