//! What Chromium is told to do and leave alone, in every context, and what's cleaned out of an older
//! profile before it's read.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{fs, io};

use cef::*;
use serde_json::Value as Json;

use crate::text::cef;

/// Most are named after a policy that companies set for Chrome, and explained with it at
/// <https://chromeenterprise.google/policies/>.
const SETTINGS: &[(&str, &str)] = &[
    // Google would be asked about addresses, downloads, passwords, failed pages, foreign words and
    // spelling.
    ("safebrowsing.enabled", "false"),
    ("profile.password_manager_leak_detection", "false"),
    ("alternate_error_pages.enabled", "false"),
    ("translate.enabled", "false"),
    ("spellcheck.use_spelling_service", "false"),
    // It connects to the search engine ahead of a search.
    ("search.suggest_enabled", "false"),
    // Nothing is loaded before the person goes there.
    ("net.network_prediction_options", "2"),
    // Pages are told there are no models, whichever way they ask. One would be downloaded otherwise.
    ("policy.built_in_ai_apis_enabled", "false"),
    ("on_device_translation.translator_api_allowed", "false"),
    // Molly has no place to show or change what Chromium would keep.
    ("credentials_enable_service", "false"),
    ("autofill.profile_enabled", "false"),
    ("autofill.credit_card_enabled", "false"),
    // No program on this computer is started or spoken to.
    ("native_messaging.blocklist", r#"["*"]"#),
    // Calls between pages would show them this computer's address in its network.
    ("webrtc.ip_handling_policy", r#""disable_non_proxied_udp""#),
    // Profiles from older versions hold `true`, which made each PDF a download.
    ("plugins.always_open_pdf_externally", "false"),
];

/// A preview never opens the print window.
const IN_PREVIEWS: &[(&str, &str)] = &[("printing.enabled", "false")];

/// Where Chromium keeps what sites may do when nothing else is said, by kind.
const PERMISSIONS: &str = "default_content_setting_values";

/// The values there. Kinds that are no permission have 0 or no number.
const NO_PERMISSION: i32 = 0;
const BLOCK: i32 = 2;
const ASK: i32 = 3;

/// Every kind that Chromium would ask about is blocked, since a question that nobody shows can hang
/// the page. That holds for the ones a later Chromium brings too. Only web pages keep the kinds here:
/// Molly has a question for the first four. Chromium settles the others by itself most of the time,
/// and when it does ask, the engine says no.
const STILL_ASKED: &[&str] = &[
    "clipboard",
    "geolocation",
    "media_stream_camera",
    "media_stream_mic",
    "automatic_downloads",
    "durable_storage",
    "storage_access",
    "top_level_storage_access",
];

/// What Chromium allows without asking, and Molly doesn't: going on after the page is closed, taking
/// payments, reading how the computer moves, signing in with a window of its own, and connections
/// that aren't the web's.
const NEVER: &[&str] = &["background_sync", "payment_handler", "sensors", "webid_api", "direct_sockets"];

/// Sets a context's preferences and reads each back. The context can't be used when one doesn't hold
/// or isn't Chromium's: a name that an update took away would protect nobody, without a word.
pub fn set(context: &RequestContext, preview: bool) -> Result<(), String> {
    let fixed = SETTINGS.iter().chain(if preview { IN_PREVIEWS } else { &[] });
    for (name, json) in fixed {
        hold(context, name, json)?;
    }
    for (kind, value) in permissions(&defaults(context)?, preview)? {
        hold(context, &format!("profile.{PERMISSIONS}.{kind}"), &value.to_string())?;
    }
    Ok(())
}

fn hold(context: &RequestContext, name: &str, json: &str) -> Result<(), String> {
    let name_there = cef(name);
    if context.has_preference(Some(&name_there)) == 0 {
        return Err(format!("Chromium has no setting {name}"));
    }
    let mut value =
        parse_json(Some(&cef(json)), JsonParserOptions::default()).ok_or_else(|| format!("{name} is no JSON"))?;
    // CEF refuses the call without a place for its words, and an empty one counts as none.
    let mut why = cef("-");
    context.set_preference(Some(&name_there), Some(&mut value), Some(&mut why));
    let holds = context.preference(Some(&name_there)).is_some_and(|now| now.is_equal(Some(&mut value)) != 0);
    if holds { Ok(()) } else { Err(format!("{name}: {why}")) }
}

/// Every kind this Chromium has, with its value.
fn defaults(context: &RequestContext) -> Result<BTreeMap<String, i32>, String> {
    // Each lives only as long as the one it's in.
    let all = context.all_preferences(1);
    let profile = all.as_ref().and_then(|all| all.dictionary(Some(&cef("profile"))));
    let kinds = profile.as_ref().and_then(|profile| profile.dictionary(Some(&cef(PERMISSIONS))));
    let kinds = kinds.ok_or("Chromium has no permissions")?;
    let mut names = CefStringList::new();
    kinds.keys(Some(&mut names));
    Ok(names.into_iter().map(|name| (name.clone(), kinds.int(Some(&cef(&name))))).collect())
}

/// What each kind has to be, for those that Molly has a say in.
fn permissions(defaults: &BTreeMap<String, i32>, preview: bool) -> Result<BTreeMap<String, i32>, String> {
    // One that was given up keeps its name for a while, and means nothing.
    if let Some(kind) =
        STILL_ASKED.iter().chain(NEVER).find(|kind| defaults.get(**kind).is_none_or(|value| *value == NO_PERMISSION))
    {
        return Err(format!("Chromium has no permission {kind}"));
    }
    let blocked = defaults.iter().filter(|(_, value)| **value == ASK).map(|(kind, _)| (kind.clone(), BLOCK));
    let never = NEVER.iter().map(|kind| (kind.to_string(), BLOCK));
    // Last, so it counts over the first.
    let asked = STILL_ASKED.iter().map(|kind| (kind.to_string(), if preview { BLOCK } else { ASK }));
    Ok(blocked.chain(never).chain(asked).collect())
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

/// Before Chromium reads the profile. An error means that it could still find there what Molly doesn't
/// allow, so it may not start.
pub fn clean(profile: &Path) -> io::Result<()> {
    clean_file(&profile.join("Default/Preferences"), forget_sites, PATIENCE)?;
    clean_file(&profile.join("Local State"), forget_experiments, PATIENCE)
}

/// How long a file may be held by another program, such as a virus scanner that looks into it. The
/// person waits for the browser meanwhile.
const PATIENCE: Duration = Duration::from_secs(1);

/// Takes out of a file what `forget` does, which says whether there was any. A file that can't be read
/// or saved now stays as it is, for the next start: on Windows `Local State` has the key to all cookies.
fn clean_file(file: &Path, forget: fn(&mut Json) -> bool, patience: Duration) -> io::Result<()> {
    let bytes = match insist(patience, || fs::read(file)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        bytes => bytes?,
    };
    let Ok(mut all) = serde_json::from_slice(&bytes) else {
        // Chromium's reader takes more than this one, such as comments, so it doesn't get this file. It
        // makes a new one. The last file put aside stays, for whoever looks into it.
        eprintln!("{} isn't JSON, so it's put aside", file.display());
        return insist(patience, || fs::rename(file, file.with_extension("unread")));
    };
    if forget(&mut all) { insist(patience, || replace(file, &all)) } else { Ok(()) }
}

/// Tries again until it works, `patience` is over, or the file isn't there.
fn insist<T>(patience: Duration, mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let until = Instant::now() + patience;
    loop {
        match attempt() {
            Err(e) if e.kind() != io::ErrorKind::NotFound && Instant::now() < until => {
                // Whatever holds it, such as a virus scanner, is done in moments.
                std::thread::sleep(Duration::from_millis(20));
            }
            done => return done,
        }
    }
}

fn replace(file: &Path, all: &Json) -> io::Result<()> {
    let beside = file.with_extension("molly");
    fs::write(&beside, serde_json::to_vec(all)?)?;
    fs::rename(beside, file)
}

/// Molly allows no kind for every site, so what says that goes too: `permissions` takes the kinds as
/// Chromium has them.
fn forget_sites(all: &mut Json) -> bool {
    let sites = keep(all, "/profile/content_settings/exceptions", |name, sites| {
        !REMEMBERED.contains(&name) || sites.as_object().is_some_and(|s| s.is_empty())
    });
    let everywhere = keep(all, &format!("/profile/{PERMISSIONS}"), |_, value| {
        value.is_boolean() || *value == BLOCK || *value == ASK
    });
    // Anything but a group there keeps the engine from ever knowing the kinds.
    let group = keep(all, "/profile", |name, value| name != PERMISSIONS || value.is_object());
    sites || everywhere || group
}

/// What was turned on at `chrome://flags`. `no-experiments` stops those that are switches, and not
/// those with a choice.
fn forget_experiments(all: &mut Json) -> bool {
    keep(all, "/browser", |name, _| name != "enabled_labs_experiments")
}

/// Whether anything there had to go.
fn keep(all: &mut Json, path: &str, stays: impl Fn(&str, &Json) -> bool) -> bool {
    let Some(there) = all.pointer_mut(path).and_then(Json::as_object_mut) else { return false };
    let had = there.len();
    there.retain(|name, value| stays(name, value));
    there.len() < had
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `forget` leaves of a file, or `None` when it has nothing to take.
    fn left(text: &str, forget: fn(&mut Json) -> bool) -> Option<Json> {
        let mut all = serde_json::from_str(text).unwrap();
        forget(&mut all).then_some(all)
    }

    #[test]
    fn only_what_chromium_remembers_of_sites_is_cleaned() {
        let before = r#"{"a":1,"profile":{"content_settings":{"exceptions":{
            "media_stream_mic":{"https://a.com:443,*":{"setting":1}},"clipboard":{},"cookies":{"x":{"setting":1}}}}}}"#;
        let after = left(before, forget_sites).unwrap();
        let expected = serde_json::json!({"a": 1, "profile": {"content_settings": {"exceptions": {"clipboard": {}, "cookies": {"x": {"setting": 1}}}}}});
        assert_eq!(after, expected);
        assert_eq!(left(&after.to_string(), forget_sites), None);
    }

    #[test]
    fn a_profile_that_allows_something_everywhere_is_cleaned() {
        let before = r#"{"profile":{"default_content_setting_values":{"notifications":1,"geolocation_with_options":{"precise":1},"sensors":2,"clipboard":3,"has_migrated":true}}}"#;
        let after = left(before, forget_sites).unwrap();
        let expected = serde_json::json!({ "sensors": 2, "clipboard": 3, "has_migrated": true });
        assert_eq!(after["profile"][PERMISSIONS], expected);
        assert_eq!(left(&after.to_string(), forget_sites), None);
    }

    #[test]
    fn chosen_experiments_are_forgotten_and_nothing_beside_them() {
        let before = r#"{"browser":{"enabled_labs_experiments":["a","b@2"],"b":1},"os_crypt":{"encrypted_key":"k"}}"#;
        let after = left(before, forget_experiments).unwrap();
        assert_eq!(after, serde_json::json!({ "browser": { "b": 1 }, "os_crypt": { "encrypted_key": "k" } }));
        assert_eq!(left(&after.to_string(), forget_experiments), None);
    }

    #[test]
    fn a_page_is_asked_about_nothing_that_molly_has_no_question_for() {
        let mut chromium: BTreeMap<String, i32> = STILL_ASKED
            .iter()
            .map(|kind| (kind.to_string(), ASK))
            .chain(NEVER.iter().map(|k| (k.to_string(), 1)))
            .collect();
        chromium.extend([
            ("cookies".into(), 1),
            ("mixed_script".into(), BLOCK),
            ("site_engagement".into(), 0),
            ("newer".into(), ASK),
        ]);
        let web = permissions(&chromium, false).unwrap();
        assert_eq!((web["newer"], web["sensors"], web["clipboard"]), (BLOCK, BLOCK, ASK));
        assert!(
            !web.contains_key("cookies") && !web.contains_key("mixed_script") && !web.contains_key("site_engagement")
        );
        let preview = permissions(&chromium, true).unwrap();
        assert!(preview.values().all(|value| *value == BLOCK) && preview.contains_key("clipboard"));
    }

    #[test]
    fn a_permission_that_chromium_gave_up_is_no_answer() {
        let there: BTreeMap<String, i32> =
            STILL_ASKED.iter().chain(NEVER).map(|kind| (kind.to_string(), ASK)).collect();
        assert!(permissions(&there, false).is_ok());
        for kind in STILL_ASKED.iter().chain(NEVER) {
            let mut without = there.clone();
            without.insert(kind.to_string(), NO_PERMISSION);
            assert!(permissions(&without, false).unwrap_err().contains(kind));
            without.remove(*kind);
            assert!(permissions(&without, true).unwrap_err().contains(kind));
        }
    }

    #[test]
    fn a_group_that_is_none_goes() {
        let after = left(r#"{"profile":{"default_content_setting_values":3,"name":"a"}}"#, forget_sites).unwrap();
        assert_eq!(after, serde_json::json!({ "profile": { "name": "a" } }));
        assert_eq!(left(r#"{"profile":3}"#, forget_sites), None);
    }

    fn profile(named: &str) -> std::path::PathBuf {
        let profile = std::env::temp_dir().join(format!("molly-clean-{named}-{}", std::process::id()));
        fs::create_dir_all(profile.join("Default")).unwrap();
        profile
    }

    /// Chromium reads the first three all the same.
    #[test]
    fn a_file_that_isnt_json_is_put_aside_and_only_the_last_is_kept() {
        let profile = profile("aside");
        clean(&profile).unwrap();
        let deep = format!("{{\"a\":{}{}}}", "[".repeat(150), "]".repeat(150));
        for name in ["Default/Preferences", "Local State"] {
            let file = profile.join(name);
            for text in ["/* a */ {}", "\u{feff}{}", &deep, "{", ""] {
                fs::write(&file, text).unwrap();
                clean(&profile).unwrap();
                assert!(!file.exists(), "{name}: {text}");
                assert_eq!(fs::read_to_string(file.with_extension("unread")).unwrap(), text);
            }
            let good = r#"{"profile":3,"browser":[]}"#;
            fs::write(&file, good).unwrap();
            clean(&profile).unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), good);
            fs::remove_file(&file).unwrap();
        }
        let mut there: Vec<_> = [&profile, &profile.join("Default")]
            .iter()
            .flat_map(|folder| fs::read_dir(folder).unwrap())
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        there.sort();
        assert_eq!(there, ["Default", "Local State.unread", "Preferences.unread"]);
        fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn a_file_that_cant_be_read_saved_or_put_aside_now_stays_and_nothing_starts() {
        let profile = profile("held");
        let file = profile.join("Local State");
        let clean = |patience| clean_file(&file, forget_experiments, Duration::from_millis(patience));
        // A folder in its place can't be read, one beside it can't be replaced.
        fs::create_dir(&file).unwrap();
        assert!(clean(50).is_err() && file.is_dir());
        fs::remove_dir(&file).unwrap();
        let mine = r#"{"browser":{"enabled_labs_experiments":["a"]},"os_crypt":{"encrypted_key":"k"}}"#;
        for (text, in_the_way) in [(mine, "molly"), ("/* a */ {}", "unread")] {
            fs::write(&file, text).unwrap();
            let in_the_way = file.with_extension(in_the_way);
            fs::create_dir_all(in_the_way.join("something")).unwrap();
            assert!(clean(50).is_err());
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
            // It works once whatever held it lets go.
            let (held, gone) = (in_the_way.clone(), Duration::from_millis(100));
            let letting_go = std::thread::spawn(move || {
                std::thread::sleep(gone);
                fs::remove_dir_all(held).unwrap();
            });
            clean(20_000).unwrap();
            letting_go.join().unwrap();
        }
        assert_eq!(fs::read_to_string(file.with_extension("unread")).unwrap(), "/* a */ {}");
        fs::remove_dir_all(profile).unwrap();
    }
}
