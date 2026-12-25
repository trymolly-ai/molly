//! A setting with a few fixed values. Two stand side by side in its row. With more, the row says the
//! one in use, and a press opens the rest in a menu under it.
use rune::El;
use rune_kit::{Kit, Placement, popover, scrim};

use super::{menu_anchor, picks, press_row, setting_row};
use crate::keys;
use crate::overlays::context_menus::{card, menu_row};
use crate::segmented::{self, SegOption};
use crate::state::{ChangedLines, Contrast, EnvMode, FollowupBehavior, GlassOpacity, Molly, Overlay, SendShortcut};
use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    InterfaceSize,
    Contrast,
    GlassOpacity,
    ChangedLines,
    NewChats,
    SendWith,
    WhileWorking,
    CodexSummary,
    CodexVerbosity,
    CodexSearch,
}

/// One value: its key in the menu, its name, whether it's the one in use, and what picking it does.
type Value = (&'static str, &'static str, bool, Box<dyn Fn(&mut Molly)>);

/// Codex's own words for a value, ours, and its key.
type Codex<const N: usize> = [(&'static str, &'static str, &'static str); N];

const CODEX_SUMMARY: Codex<4> = [
    ("auto", "Auto", "codex-summary-auto"),
    ("concise", "Concise", "codex-summary-concise"),
    ("detailed", "Detailed", "codex-summary-detailed"),
    ("none", "Off", "codex-summary-none"),
];
const CODEX_VERBOSITY: Codex<4> = [
    ("", "Default", "codex-verbosity-default"),
    ("low", "Short", "codex-verbosity-low"),
    ("medium", "Medium", "codex-verbosity-medium"),
    ("high", "Long", "codex-verbosity-high"),
];
const CODEX_SEARCH: Codex<5> = [
    ("", "Default", "codex-search-default"),
    ("disabled", "Off", "codex-search-off"),
    ("cached", "Cached", "codex-search-cached"),
    ("indexed", "Indexed", "codex-search-indexed"),
    ("live", "Live", "codex-search-live"),
];

/// A Codex option's values. A value Molly doesn't know, from an older or a newer one, reads as the first.
fn codex<const N: usize>(values: &Codex<N>, current: &str, set: fn(&mut Molly, String)) -> Vec<Value> {
    let picked = values.iter().position(|(value, _, _)| *value == current).unwrap_or(0);
    values
        .iter()
        .enumerate()
        .map(|(i, &(value, name, key))| -> Value {
            (key, name, i == picked, Box::new(move |s: &mut Molly| set(s, value.to_owned())))
        })
        .collect()
}

impl Choice {
    /// Its row's key. The menu opens from it and gives it the keyboard back.
    pub fn key(self) -> &'static str {
        match self {
            Choice::InterfaceSize => "interface-scale",
            Choice::Contrast => "appearance-contrast",
            Choice::GlassOpacity => "appearance-glass-opacity",
            Choice::ChangedLines => "changed-lines",
            Choice::NewChats => "new-chats-in",
            Choice::SendWith => "send-shortcut",
            Choice::WhileWorking => "followup-behavior",
            Choice::CodexSummary => "codex-summary",
            Choice::CodexVerbosity => "codex-verbosity",
            Choice::CodexSearch => "codex-search",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Choice::InterfaceSize => "Interface size",
            Choice::Contrast => "Contrast",
            Choice::GlassOpacity => "Glass opacity",
            Choice::ChangedLines => "Changed lines",
            Choice::NewChats => "New chats work in",
            Choice::SendWith => "Send messages with",
            Choice::WhileWorking => "Messages while an agent works",
            Choice::CodexSummary => "Reasoning summaries",
            Choice::CodexVerbosity => "Answer length",
            Choice::CodexSearch => "Web search",
        }
    }

    fn values(self, s: &Molly) -> Vec<Value> {
        let st = &s.settings;
        match self {
            Choice::InterfaceSize => [
                ("scale-system", "Auto", None),
                ("scale-100", "100%", Some(100)),
                ("scale-125", "125%", Some(125)),
                ("scale-150", "150%", Some(150)),
                ("scale-200", "200%", Some(200)),
            ]
            .map(|(key, name, to)| -> Value {
                (key, name, st.interface_scale == to, Box::new(move |s| s.settings.interface_scale = to))
            })
            .into(),
            Choice::Contrast => Contrast::OPTIONS
                .into_iter()
                .map(|to| -> Value {
                    (to.label(), to.label(), st.contrast == to, Box::new(move |s| s.settings.contrast = to))
                })
                .collect(),
            Choice::GlassOpacity => GlassOpacity::OPTIONS
                .into_iter()
                .map(|to| -> Value {
                    (to.label(), to.label(), st.glass_opacity == to, Box::new(move |s| s.settings.glass_opacity = to))
                })
                .collect(),
            Choice::ChangedLines => [
                ("changed-green-red", "Green and red", ChangedLines::GreenRed),
                ("changed-blue-orange", "Blue and orange", ChangedLines::BlueOrange),
            ]
            .map(|(key, name, to)| -> Value {
                (key, name, st.changed_lines == to, Box::new(move |s| s.settings.changed_lines = to))
            })
            .into(),
            Choice::NewChats => [("gen-env-local", EnvMode::Local), ("gen-env-worktree", EnvMode::Worktree)]
                .map(|(key, to)| -> Value {
                    (
                        key,
                        to.label(),
                        st.default_env == to,
                        Box::new(move |s| {
                            s.settings.default_env = to;
                            s.env_mode = to;
                        }),
                    )
                })
                .into(),
            Choice::SendWith => [
                ("send-shortcut-enter", "Enter", SendShortcut::EnterSends),
                ("send-shortcut-command", keys::command_enter_label(), SendShortcut::CmdEnterSends),
            ]
            .map(|(key, name, to)| -> Value {
                (key, name, st.send_shortcut == to, Box::new(move |s| s.settings.send_shortcut = to))
            })
            .into(),
            Choice::WhileWorking => {
                [("followup-queue", FollowupBehavior::Queue), ("followup-steer", FollowupBehavior::Steer)]
                    .map(|(key, to)| -> Value {
                        (
                            key,
                            to.label(),
                            st.followup_behavior == to,
                            Box::new(move |s| s.settings.followup_behavior = to),
                        )
                    })
                    .into()
            }
            Choice::CodexSummary => codex(&CODEX_SUMMARY, &st.codex_summary, |s, to| s.settings.codex_summary = to),
            Choice::CodexVerbosity => {
                codex(&CODEX_VERBOSITY, &st.codex_verbosity, |s, to| s.settings.codex_verbosity = to)
            }
            Choice::CodexSearch => codex(&CODEX_SEARCH, &st.codex_web_search, |s, to| s.settings.codex_web_search = to),
        }
    }

    /// What its row says is in use.
    fn in_use(self, s: &Molly) -> &'static str {
        // Standard draws as High while the computer asks for more, and the row says so.
        if self == Choice::Contrast && s.contrast() != s.settings.contrast {
            return "High (system)";
        }
        self.values(s).into_iter().find(|(_, _, chosen, _)| *chosen).map_or("", |(_, name, _, _)| name)
    }
}

/// The setting's row. Two values stand side by side, both in sight. More of them open from the one
/// in use.
pub(super) fn choice_row(s: &Molly, choice: Choice, about: impl Into<String>, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let title = choice.title();
    let values = choice.values(s);
    if values.len() == 2 {
        let options = [&values[0], &values[1]].map(|&(key, label, _, _)| SegOption { key, label });
        let chosen = usize::from(values[1].2);
        let width = segmented::least_width(&options, k).ceil();
        let both = segmented::build(
            choice.key(),
            title,
            &options,
            chosen,
            28.0,
            Some(width),
            k,
            dark,
            move |s: &mut Molly, i| {
                if let Some((_, _, _, choose)) = choice.values(s).into_iter().nth(i) {
                    choose(s);
                }
            },
        );
        return setting_row(title, about, both.shrink_by(0.0), k);
    }
    let value = choice.in_use(s);
    press_row(choice.key(), title, about, picks(choice.key(), value, k, &mc), k, &mc)
        .label(format!("{title}: {value}"))
        .expanded(s.overlay == Some(Overlay::SettingMenu(choice)))
        .on_press(move |s: &mut Molly| s.toggle_overlay(Overlay::SettingMenu(choice)))
}

pub fn menu(s: &Molly, choice: Choice, k: &Kit, dark: bool) -> Vec<El> {
    let mc = theme::colors(dark);
    let body = rune::col().w_full().children(choice.values(s).into_iter().map(|(key, name, chosen, choose)| {
        menu_row(key, None, name, None, chosen, false, k, &mc, move |s| {
            s.overlay = None;
            choose(s);
        })
        .role("menuitemradio")
        .checked(chosen)
    }));
    vec![
        scrim("setting-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(
            k,
            card("setting-menu", 192.0, theme::RADIUS_PANEL, &mc, body)
                .label(choice.title())
                .focus_return(choice.key()),
            &menu_anchor(choice.key()),
            Placement::BottomEnd,
            4.0,
        ),
    ]
}
