//! Your name, how Molly behaves whatever you're working on, and Molly itself: its version, its
//! licences and where it keeps things.
use rune::{El, col, row, text};
use rune_kit::{Kit, TextInput};

use super::{list_row, setting_group, switch_row};
use crate::state::Molly;
use crate::theme;

/// The key that opens the first run again. It takes the focus back when that closes.
pub const SETUP_KEY: &str = "settings-setup";

pub fn build(s: &Molly, k: &Kit, dark: bool, width: f32) -> Vec<El> {
    let st = &s.settings;
    let compact = width < 48.0 * theme::GUTTER;
    let name = TextInput::new(&s.profile_name).label("Display name").height(theme::PICKER_ROW_H)
        .width(None).placeholder("Molly")
        .on_edit(|s: &mut Molly| &mut s.profile_name).build(k).key("settings-name");
    let picture = crate::overlays::profile_picture::key(s, crate::profile_picture::SETTINGS_KEY);
    let label = text("Display name").font(k.ty.ui).color(k.c.text_base);
    let profile = list_row().py(12.0).child(picture);
    let profile = if compact {
        profile.child(col().grow(1.0).min_w(0.0).gap(4.0).child(label).child(name.w_full()))
    } else {
        profile.child(row().grow(1.0).min_w(0.0).child(label)).child(name.w(208.0))
    };
    let links = switch_row("open-links", "Open links in Molly", "In the Browser tab instead of your default browser.", st.open_links_in_molly, k, dark, |s| {
        s.settings.open_links_in_molly = !s.settings.open_links_in_molly;
    });
    let alerts = switch_row("notif-toasts", "Show notifications", "When another chat finishes or needs you, here or while you use another app. Errors always show.",
        st.activity_toasts, k, dark, |s| s.settings.activity_toasts = !s.settings.activity_toasts);
    let clock = switch_row("time-24h", "24-hour time", "", st.use_24h_time, k, dark, |s| s.settings.use_24h_time = !s.settings.use_24h_time);
    let streamer = switch_row("streamer-mode", "Blur email addresses", "Until you click one.", st.streamer_mode, k, dark, Molly::toggle_streamer_mode);
    vec![
        setting_group("", vec![profile], k),
        setting_group("", vec![links, alerts, streamer, clock], k),
        setting_group("", super::sections::about(s, k, dark), k),
    ]
}
