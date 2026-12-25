//! The update window, opened from the sidebar's update key or a toast: what's new, the
//! download's progress, and Install and restart, which waits for the person and names the
//! chats it would stop.

use rune::{El, col, el, row, text};
use rune_kit::Kit;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use rune_kit::Spinner;

use super::dialogs::{modal_frame, primary_btn, question, quiet_labeled};
use crate::file_kinds::size_label;
use crate::state::Molly;
use crate::update_install::Download;
use crate::{theme, updates};

const WIDTH: f32 = 400.0;
const BAR_H: f32 = 4.0;

pub fn build(s: &Molly, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let Some(update) = &s.update else {
        let body = text(format!("Molly {} is up to date.", updates::VERSION)).font(k.ty.ui).color(mc.text_muted);
        return modal_frame("update-dialog", "Molly is up to date".into(), WIDTH, k, &mc, body, None);
    };
    let total = update.installer.as_ref().map_or(0, |i| i.bytes());
    let line = |t: String| text(t).font(k.ty.ui).color(mc.text_muted).wrap();
    let notes = {
        let url = update.url.clone();
        quiet_labeled("update-notes", "Release notes", k, &mc, |_| {}).on_press_tx(move |_: &mut Molly, tx| {
            let _ = tx.open_url(&url);
        })
    };
    let mut body = col().w_full().min_h(72.0).gap(12.0).child(line(format!("You have Molly {}.", updates::VERSION)));
    let mut footer = row().gap(theme::GUTTER).center_y().child(notes);
    let title = format!("Molly {} is available", update.version);
    match &s.update_download {
        // Nothing for this computer in the release: its page has the download.
        _ if update.installer.is_none() => {
            body = body.child(line("Download it from the release page.".into()));
            let url = update.url.clone();
            footer = footer.child(
                primary_btn("update-release-page", "Open release page", false, k, &mc, |_| {}).on_press_tx(
                    move |s: &mut Molly, tx| {
                        s.overlay = None;
                        let _ = tx.open_url(&url);
                    },
                ),
            );
        }
        Download::Idle => {
            body = body.child(line(format!("The update is {}.", size_label(total))));
            footer = footer.child(primary_btn(
                "update-download",
                "Download",
                false,
                k,
                &mc,
                crate::state::Molly::download_update,
            ));
        }
        d @ Download::Fetching(_) => {
            let frac = d.fraction(total).unwrap_or(0.0);
            let caption = format!("{} of {}", size_label(d.done_bytes()), size_label(total));
            // The body sits 16pt in from each side of the window.
            let fill = el()
                .key("update-bar-fill")
                .motion(k.motion.control)
                .w(frac * (WIDTH - 32.0))
                .h(BAR_H)
                .radius(BAR_H / 2.0)
                .fill(mc.primary_key);
            body = body
                .child(
                    row()
                        .key("update-bar")
                        .role("progressbar")
                        .label(format!("Downloading, {caption}"))
                        .w_full()
                        .h(BAR_H)
                        .radius(BAR_H / 2.0)
                        .fill(mc.card_edge)
                        .child(fill),
                )
                .child(
                    row()
                        .w_full()
                        .gap(theme::GUTTER)
                        .center_y()
                        .child(text(caption).font(k.ty.small.features("'tnum' 1")).color(mc.text_muted).grow(1.0))
                        .child(text("Continues in the background").font(k.ty.small).color(mc.text_muted)),
                );
        }
        Download::Ready(_) => {
            let ready = if cfg!(target_os = "macos") {
                "Download verified. Molly will reopen your chats after restart. macOS may ask for approval."
            } else {
                "Download verified. Molly will reopen your chats after restart."
            };
            body = body.child(line(ready.into()));
            let working = s.chats_working();
            if s.update_confirm && working > 0 {
                let warning = if working == 1 {
                    "1 chat is still working. Restarting now stops it; you can send its last message again afterwards."
                        .to_owned()
                } else {
                    format!(
                        "{working} chats are still working. Restarting now stops them; you can send their last messages again afterwards."
                    )
                };
                body = body.child(
                    row()
                        .key("update-warning")
                        .w_full()
                        .gap(theme::GUTTER)
                        .padding(12.0)
                        .radius(theme::RADIUS_ROW)
                        .fill(mc.hover)
                        .child(text(warning).font(k.ty.ui).color(mc.text).wrap().grow(1.0).min_w(0.0)),
                );
                let answers = row()
                    .gap(theme::GUTTER)
                    .child(quiet_labeled("update-wait", "Wait", k, &mc, |s| {
                        s.update_confirm = false;
                        s.overlay = None;
                    }))
                    .child(primary_btn("update-install-anyway", "Restart anyway", false, k, &mc, |s| {
                        s.install_update(true)
                    }));
                return question("update-dialog", title, WIDTH, k, &mc, body, answers);
            } else {
                footer = footer.child(primary_btn("update-install", "Install and restart", false, k, &mc, |s| {
                    s.install_update(false)
                }));
            }
        }
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        Download::Installing => {
            body = body.child(
                row()
                    .key("update-installing")
                    .gap(theme::GUTTER)
                    .center_y()
                    .busy(true)
                    .child(Spinner::new().size(14.0).color(mc.text_muted).build(k))
                    .child(text("Installing").font(k.ty.ui).color(mc.text)),
            );
        }
        Download::Failed { why, image, again } => {
            body = body.child(text(*why).key("update-failed").font(k.ty.ui).color(mc.text).wrap());
            let (show, reveal) = ("update-reveal", crate::state::Molly::reveal_update);
            if *again {
                if image.is_some() {
                    // In place of the release notes: three don't fit side by side.
                    footer = row().gap(theme::GUTTER).center_y().child(quiet_labeled(
                        show,
                        crate::desktop::REVEAL,
                        k,
                        &mc,
                        reveal,
                    ));
                }
                let retry = crate::state::Molly::retry_update;
                footer = footer.child(primary_btn("update-retry", "Try again", false, k, &mc, retry));
            } else {
                footer = footer.child(primary_btn(show, crate::desktop::REVEAL, false, k, &mc, reveal));
            }
        }
    }
    modal_frame("update-dialog", title, WIDTH, k, &mc, body, footer)
}
