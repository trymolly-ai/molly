//! Fixed search with section navigation that scrolls independently.
use rune::{El, Icon, ScrollSpec, col, icon, row, text};
use rune_kit::{Kit, TextInput};

use crate::sidebar::main_nav::{self, nav_row};
use crate::state::{Molly, SettingsSection};
use crate::{icons, theme};

pub(crate) fn section_info(sec: SettingsSection) -> (&'static Icon, &'static str) {
    use SettingsSection::*;
    match sec {
        General => (
            &icons::SETTINGS,
            "profile picture photo avatar display name links browser show notifications time 24-hour clock setup onboarding first run streamer mode privacy hide blur email addresses about storage finder data logs crash reports licenses licences version check for updates advanced",
        ),
        Appearance => (
            &icons::PALETTE,
            "theme system light dark color mode glass transparency blur opacity contrast zoom interface size text scale open vsx chat background picture diff line wrapping wrap long lines changes",
        ),
        Chats => (
            &icons::SLIDERS,
            "when agents ask first for commands never asks permissions approvals approve allow access start new chats work in local project folder own copy git worktree workspace design skill board live pages composer messages rich text format markdown send shortcut enter while an agent works follow-up queue steer wait right away shrink resize large image picture attachments ask before delete archive confirmation workflows scheduled tasks repeat prompts",
        ),
        Worktrees => (&icons::WORKTREE, "own copies git branches checkout remove"),
        Archived => (&icons::ARCHIVE, "restore delete"),
        BringIn => (&icons::DOWNLOAD, "import claude code codex history sessions past old conversations move switch"),
        Providers => (
            &icons::PLUG,
            "providers install sign in accounts subscription api key login profile executable binary path environment variables machines pairing socket reasoning summaries answer length verbosity web search compact",
        ),
        Models => (&icons::LAYERS, "default model for new chats titles"),
        Mcp => (&icons::SERVER, "extra import add server command url tools"),
        Shortcuts => (&icons::KEYBOARD, "keyboard keys commands change customize customise rebind remap hotkeys"),
    }
}

fn matches(s: &Molly, sec: SettingsSection, query: &str) -> bool {
    let (_, terms) = section_info(sec);
    let label = sec.label().to_ascii_lowercase();
    query.split_whitespace().all(|word| {
        label.contains(word)
            || terms.contains(word)
            || sec == SettingsSection::Providers
                && s.providers.iter().any(|p| p.name.to_ascii_lowercase().contains(word))
    })
}

fn open(s: &mut Molly, section: SettingsSection) {
    let q = s.settings_search.text.trim().to_ascii_lowercase();
    if section == SettingsSection::Providers && !q.is_empty() {
        if ["machine", "pair", "socket"].iter().any(|term| q.contains(term)) {
            s.show_pairing = true;
            s.pending_focus = Some("host-address");
        }
        let codex = ["reasoning", "summaries", "answer length", "verbosity", "web search", "compact"];
        if codex.iter().any(|term| q.contains(term)) {
            s.provider_focus = Some("codex");
        } else if let Some(p) = s.providers.iter().find(|p| {
            let name = p.name.to_ascii_lowercase();
            name.contains(&q) || q.split_whitespace().any(|word| word.len() >= 3 && name.contains(word))
        }) {
            s.provider_focus = Some(p.id);
        }
    }
    s.open_settings(section);
    if section == SettingsSection::General {
        // What sits further down the page than its first screen, or is a field to write in.
        const PLACES: [(&[&str], &str); 5] = [
            (&["profile", "display name", "name"], "settings-name"),
            (&["update", "version"], crate::updates::CHECK_KEY),
            (&["license", "licence"], "advanced-open-licences"),
            (&["storage", "data", "finder"], "advanced-reveal-storage"),
            (&["log", "crash"], "advanced-show-logs"),
        ];
        if let Some((_, key)) = PLACES
            .iter()
            .find(|(words, key)| words.iter().any(|w| if *key == "settings-name" { q == *w } else { q.contains(w) }))
        {
            s.pending_focus = Some(key);
        }
    }
    s.settings_search.clear();
}

pub fn build(s: &Molly, active: SettingsSection, k: &Kit, dark: bool) -> El {
    let mc = theme::ground(dark);
    let query = s.settings_search.text.trim().to_ascii_lowercase();
    // A search looks through every page, the ones that open from another too.
    let pages = if query.is_empty() { SettingsSection::PAGES } else { SettingsSection::ALL };
    let results = pages.iter().copied().filter(|&sec| matches(s, sec, &query));
    let first = results.clone().find(|sec| sec.label().eq_ignore_ascii_case(&query)).or_else(|| results.clone().next());
    let mut search = TextInput::new(&s.settings_search)
        .leading(
            row()
                .size(theme::ICON_TOOL + 2.0, theme::ICON_TOOL)
                .child(icon(&icons::SEARCH, theme::ICON_TOOL).color(mc.text_quiet))
                .a11y_hidden(),
        )
        .label("Search settings")
        .height(32.0)
        .width(None)
        .placeholder("Search settings")
        .on_edit(|s: &mut Molly| &mut s.settings_search)
        .on_submit(move |s: &mut Molly, _| {
            if !s.settings_search.text.trim().is_empty()
                && let Some(sec) = first
            {
                open(s, sec);
            }
        });
    if !s.settings_search.text.is_empty() {
        search = search.trailing(crate::shell::clear_field("settings-search", "Clear search", k, |s, _| {
            s.settings_search.clear()
        }));
    } else {
        search = search
            .trailing(crate::shortcuts::keycaps(s.settings.keys.now("⌘F").as_slice(), k, &mc).group_opacity(0.0, 1.0));
    }

    let mut sections =
        col().key("settings-sections").w_full().gap(main_nav::NAV_GAP).role("navigation").label("Settings");
    if query.is_empty() {
        sections = sections.pt(theme::GUTTER);
    }
    for sec in results {
        let (mark, _) = section_info(sec);
        let here = sec == active || query.is_empty() && sec == active.home();
        let entry = nav_row(
            format!("settings-nav-{}", sec.label().to_ascii_lowercase().replace(' ', "-")),
            mark,
            sec.label(),
            here,
            k,
            &mc,
        );
        sections = sections.child(entry.on_press(move |s: &mut Molly| open(s, sec)));
    }
    if first.is_none() {
        sections = sections
            .gap(theme::GUTTER)
            .pt(theme::SETTINGS_PAD)
            .items_center()
            .child(text("No matching settings").font(k.ty.ui).color(mc.text_muted))
            .child(crate::overlays::dialogs::quiet_labeled("settings-reset", "Show all settings", k, &mc, |s| {
                s.settings_search.clear();
                s.pending_focus = Some("settings-search");
            }));
    }
    col()
        .key("sidebar-settings-nav")
        .w_full()
        .h_full()
        .child(
            col().w_full().pl(main_nav::SIDE_PAD_L).pr(main_nav::SIDE_PAD_R).pt(theme::GUTTER).child(
                col()
                    .w_full()
                    .hover_group()
                    .child(crate::pages::settings::esc_clears(search.build(k).key("settings-search"), |s| {
                        &mut s.settings_search
                    })),
            ),
        )
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(sections.pl(main_nav::SIDE_PAD_L).pr(main_nav::SIDE_PAD_R).pb(theme::SETTINGS_PAD))
                .scroll(ScrollSpec::default()),
        )
        .child(main_nav::footer(s, k, dark))
}
