//! How a chat starts, how the message box works, what asks first, and the way to the chats and
//! worktrees put away.
use rune::El;
use rune_kit::Kit;

use super::choice::{Choice, choice_row};
use super::{count, link_row, now, press_row, setting_group, switch_row};
use crate::icons;
use crate::keys;
use crate::state::{Molly, Overlay, SendShortcut, SettingsSection};
use crate::theme;

pub fn build(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let st = &s.settings;
    let mc = theme::colors(dark);
    let asks = press_row("when-agents-ask", "When agents ask", "New chats start with this. You can change it in any chat.",
        now(s.permission.label(), &icons::CHEVRON_DOWN, k, &mc), k, &mc)
        .label(format!("When agents ask: {}", s.permission.label()))
        .on_press(|s: &mut Molly| s.toggle_overlay(Overlay::WhenAgentsAskMenu));
    let start = choice_row(s, Choice::NewChats,
        "An own copy is a Git worktree: a folder and a branch for that chat alone, so chats don’t change each other’s files.", k, dark);
    let design = switch_row("chats-design", "Let agents make pages on the board", "When you ask for one with /design.", st.design, k, dark,
        |s| s.settings.design = !s.settings.design);
    let command_enter = keys::command_enter_label();
    let opposite = match st.send_shortcut {
        SendShortcut::EnterSends => command_enter,
        SendShortcut::CmdEnterSends => keys::shift_command_enter_label(),
    };
    let send = choice_row(s, Choice::SendWith, format!("With {command_enter}, Enter starts a new line."), k, dark);
    let followup = choice_row(s, Choice::WhileWorking, format!("Only Codex can take one right away. {opposite} does the opposite once."), k, dark);
    let resume = switch_row("resume-after-limit", "Resume chats when a usage limit resets",
        "A chat stopped by an agent’s usage limit carries on by itself. If Molly is closed or the computer is asleep then, it carries on when you’re back.",
        st.resume_after_limit, k, dark, |s| s.set_resume_after_limit(!s.settings.resume_after_limit));
    let rich = switch_row("rich-text-composer", "Format Markdown as you type", "", st.rich_text_composer, k, dark,
        |s| s.settings.rich_text_composer = !s.settings.rich_text_composer);
    let resize = switch_row("resize-image-attachments", "Shrink pictures before sending",
        "To 2000px on the longest side. Off, they keep their size up to 10 MB, which some agents refuse.",
        st.resize_image_attachments, k, dark, |s| s.settings.resize_image_attachments = !s.settings.resize_image_attachments);
    let delete = switch_row("chats-del", "Ask before deleting a chat", "", st.confirm_delete, k, dark,
        |s| s.settings.confirm_delete = !s.settings.confirm_delete);
    let archive = switch_row("chats-arch", "Ask before archiving a chat", "", st.confirm_archive, k, dark,
        |s| s.settings.confirm_archive = !s.settings.confirm_archive);
    vec![
        setting_group("", vec![asks, start, design, delete, archive], k),
        setting_group("Messages", vec![send, followup, resume, rich, resize], k),
        setting_group("", vec![
            link_row(SettingsSection::BringIn, "Chats from Claude Code and Codex", "", k, dark),
            link_row(SettingsSection::Archived, "Archived chats", count(s.threads.iter().filter(|t| t.archived).count()), k, dark),
            link_row(SettingsSection::Worktrees, "Own copies (worktrees)", count(crate::worktrees::count(s)), k, dark),
            press_row("settings-workflows", "Workflows", "", now("", &icons::CHEVRON_RIGHT, k, &mc), k, &mc)
                .on_press(|s: &mut Molly| s.overlay = Some(Overlay::Workflows)),
        ], k),
    ]
}
