//! Signing in to GitHub (`crate::github_sign_in`): a code to take along and the page that asks for it.

use rune::{El, col, row};
use rune_kit::{Kit, Spinner};

use super::dialogs::{action_btn, modal_frame};
use crate::github_sign_in::Step;
use crate::state::Molly;
use crate::streamer::text;
use crate::theme;

const WIDTH: f32 = 400.0;

pub fn build(s: &Molly, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let frame = |body: El, footer: Option<El>| {
        modal_frame("github-sign-in", "Sign in to GitHub".into(), WIDTH, k, &mc, body, footer)
    };
    let words = |words: &str| text(words.to_owned()).font(k.ty.ui).color(k.c.text_muted).wrap().shrink().min_w(0.0);
    let waiting = |what: &str| {
        row()
            .w_full()
            .min_h(24.0)
            .gap(theme::GUTTER)
            .center_y()
            .child(Spinner::new().size(theme::ICON_ROW).color(k.c.text_muted).build(k))
            .child(words(what))
    };
    match &s.github_sign_in.step {
        Step::Idle | Step::Starting => frame(waiting("Getting a code from GitHub"), None),
        Step::Failed(why) => frame(
            words(why),
            Some(action_btn("github-sign-in-again".into(), "Try again".into(), true, k, &mc, |s| {
                s.sign_in_to_github()
            })),
        ),
        Step::Code { code, opened, .. } => {
            let shown = text(code.clone())
                .key("github-sign-in-code")
                .label(format!("Code {code}"))
                .selectable(true)
                .font(theme::code_to_copy(k))
                .color(k.c.text_base);
            let line = if *opened {
                waiting("Waiting for GitHub")
            } else {
                row().min_h(24.0).center_y().child(words("GitHub’s page asks for this code."))
            };
            let label = if *opened { "Open GitHub again" } else { "Copy code and open GitHub" };
            frame(
                col().w_full().gap(theme::GUTTER).child(shown).child(line),
                Some(action_btn("github-sign-in-open".into(), label.into(), !opened, k, &mc, |s| s.take_github_code())),
            )
        }
    }
}
