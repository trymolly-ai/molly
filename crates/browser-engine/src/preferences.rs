//! What Chromium is told to do and leave alone, in every context, and what's cleaned out of an older
//! profile before it's read.

use std::path::Path;

use cef::*;
use serde_json::Value as Json;

use crate::text::cef;

/// Nothing here calls home, saves passwords, shows ads or opens windows of its own.
const EVERYWHERE: &[(&str, &str)] = &[
    ("alternate_error_pages.enabled", "false"),
    ("autofill.credit_card_enabled", "false"),
    ("autofill.enabled", "false"),
    ("autofill.profile_enabled", "false"),
    ("credentials_enable_autosignin", "false"),
    ("credentials_enable_service", "false"),
    ("dns_prefetching.enabled", "false"),
    ("domain_reliability.allowed_by_policy", "false"),
    ("native_messaging.allowlist", "[]"),
    ("native_messaging.blocklist", r#"["*"]"#),
    ("native_messaging.user_level_hosts", "false"),
    ("net.network_prediction_options", "2"),
    ("payments.can_make_payment_enabled", "false"),
    // Profiles from older versions hold `true`, which made each PDF a download.
    ("plugins.always_open_pdf_externally", "false"),
    ("privacy_sandbox.apis_enabled", "false"),
    ("privacy_sandbox.m1.ad_measurement_enabled", "false"),
    ("privacy_sandbox.m1.fledge_enabled", "false"),
    ("privacy_sandbox.m1.topics_enabled", "false"),
    ("profile.password_manager_leak_detection", "false"),
    ("safebrowsing.enabled", "false"),
    ("safebrowsing.enhanced", "false"),
    ("safebrowsing.scout_reporting_enabled", "false"),
    ("search.suggest_enabled", "false"),
    ("signin.allowed", "false"),
    ("signin.allowed_on_next_startup", "false"),
    ("spellcheck.use_spelling_service", "false"),
    ("translate.enabled", "false"),
    ("url_keyed_anonymized_data_collection.enabled", "false"),
    // Calls between pages would show them this computer's address in its network.
    ("webrtc.ip_handling_policy", r#""disable_non_proxied_udp""#),
    ("webrtc.multiple_routes_enabled", "false"),
    ("webrtc.nonproxied_udp_enabled", "false"),
];

const IN_PREVIEWS: &[(&str, &str)] =
    &[("dns_over_https.mode", r#""off""#), ("net.quic_allowed", "false"), ("printing.enabled", "false")];

/// What no page may ask for: Molly has no question to show for it, and one that nobody answers can
/// hang the page. Two that belong here can't be blocked: `protocol_handlers` keeps previews from
/// loading, and `background_fetch` stops Chromium at its start.
const NEVER: &[&str] = &[
    "anti_abuse",
    "automatic_fullscreen",
    "background_sync",
    "bluetooth_guard",
    "bluetooth_scanning",
    "direct_sockets",
    "file_system_access_extended_permission",
    "file_system_read_guard",
    "file_system_write_guard",
    "hid_guard",
    "idle_detection",
    "keyboard_lock",
    "local_fonts",
    "mouselock",
    "notifications",
    "payment_handler",
    "sensors",
    "serial_guard",
    "speaker_selection",
    "usb_guard",
    "webid_api",
    "webid_auto_reauthn",
    "window_placement",
];

const NEVER_IN_PREVIEWS: &[&str] =
    &["automatic_downloads", "clipboard", "geolocation", "media_stream_camera", "media_stream_mic", "popups"];

/// Sets a context's preferences and reads each back. One that this Chromium doesn't know is passed
/// over. One that doesn't hold makes the context unusable.
pub fn set(context: &RequestContext, preview: bool) -> Result<(), String> {
    let fixed =
        EVERYWHERE.iter().chain(if preview { IN_PREVIEWS } else { &[] }).map(|(name, json)| (name.to_string(), *json));
    let never = NEVER.iter().chain(if preview { NEVER_IN_PREVIEWS } else { &[] });
    let blocked = never.map(|name| (format!("profile.default_content_setting_values.{name}"), "2"));
    for (name, json) in fixed.chain(blocked) {
        let name_there = cef(&name);
        if context.has_preference(Some(&name_there)) == 0 {
            continue;
        }
        let Some(mut value) = parse_json(Some(&cef(json)), JsonParserOptions::default()) else { return Err(name) };
        // CEF refuses the call without a place for its words, and an empty one counts as none.
        let mut why = cef("-");
        context.set_preference(Some(&name_there), Some(&mut value), Some(&mut why));
        let holds = context.preference(Some(&name_there)).is_some_and(|now| now.is_equal(Some(&mut value)) != 0);
        if !holds {
            return Err(format!("{name}: {why}"));
        }
    }
    Ok(())
}

/// Chromium's own memory of what sites may do. Molly keeps that, so it's emptied at each start: a
/// site stays allowed otherwise after Molly forgot it, or after a crash during one visit.
const REMEMBERED: &[&str] = &[
    "clipboard",
    "geolocation",
    "geolocation_with_options",
    "media_stream_camera",
    "media_stream_mic",
    "notifications",
    // How often its question was closed, after which Chromium stops asking for a week.
    "permission_autoblocking_data",
];

/// Before Chromium reads the profile.
pub fn clean(profile: &Path) {
    let file = profile.join("Default/Preferences");
    let Ok(bytes) = std::fs::read(&file) else { return };
    let Some(cleaned) = cleaned(&bytes) else { return };
    let beside = profile.join("Default/Preferences.molly");
    if let Err(e) = std::fs::write(&beside, cleaned).and_then(|()| std::fs::rename(&beside, &file)) {
        eprintln!("the profile's site permissions couldn't be cleaned: {e}");
    }
}

/// The file without them, or `None` when nothing has to go.
fn cleaned(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut all: Json = serde_json::from_slice(bytes).ok()?;
    let exceptions = all.pointer_mut("/profile/content_settings/exceptions")?.as_object_mut()?;
    let had = exceptions.len();
    exceptions
        .retain(|name, sites| !REMEMBERED.contains(&name.as_str()) || sites.as_object().is_some_and(|s| s.is_empty()));
    (exceptions.len() < had).then(|| serde_json::to_vec(&all).ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_chromium_remembers_of_sites_is_cleaned() {
        let before = br#"{"a":1,"profile":{"content_settings":{"exceptions":{
            "media_stream_mic":{"https://a.com:443,*":{"setting":1}},"clipboard":{},"cookies":{"x":{"setting":1}}}}}}"#;
        let after: Json = serde_json::from_slice(&cleaned(before).unwrap()).unwrap();
        let expected = serde_json::json!({"a": 1, "profile": {"content_settings": {"exceptions": {"clipboard": {}, "cookies": {"x": {"setting": 1}}}}}});
        assert_eq!(after, expected);
        assert_eq!(cleaned(&serde_json::to_vec(&after).unwrap()), None);
    }

    #[test]
    fn a_broken_file_is_left_to_chromium() {
        for bytes in [&b"{"[..], b"[]", b"{\"profile\":3}"] {
            assert_eq!(cleaned(bytes), None);
        }
    }
}
