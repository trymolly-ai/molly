//! The update check: asks GitHub for Molly's latest public release at launch and every six
//! hours, and offers it in the sidebar when it's newer than this build. The request carries a
//! generic `User-Agent` and nothing about the user; any failure is silent and tried again within
//! the hour. Check for updates (Settings › General, search) asks at once and always answers with
//! a toast. Tests and headless runs never reach the network.

use std::cmp::Ordering;
use std::time::Duration;

use crate::state::Molly;
use crate::update_install::Installer;

/// The button in Settings that checks for updates.
pub const CHECK_KEY: &str = "advanced-check-updates";

const LATEST: &str = "https://api.github.com/repos/trymolly-ai/molly/releases/latest";
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How soon it asks again when GitHub didn't answer: a computer that starts Molly before its network
/// is up shouldn't wait six hours, and GitHub's allowance for a network is back within one.
const AGAIN: Duration = Duration::from_secs(30 * 60);
const TIMEOUT: Duration = Duration::from_secs(20);

/// A release newer than this build.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String,
    /// The release's page on GitHub.
    pub url: String,
    pub installer: Option<Installer>,
}

/// A semantic version: `major.minor.patch`, with an optional pre-release.
#[derive(Debug, PartialEq, Eq)]
struct Version {
    core: [u64; 3],
    pre: Vec<String>,
}

impl Version {
    fn parse(s: &str) -> Option<Version> {
        let s = s.trim();
        let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
        let s = s.split('+').next()?;
        let (core, pre) = match s.split_once('-') {
            Some((core, pre)) => (core, pre.split('.').map(str::to_owned).collect()),
            None => (s, Vec::new()),
        };
        let mut parts = core.split('.');
        let mut nums = [0u64; 3];
        for n in &mut nums {
            *n = parts.next()?.parse().ok()?;
        }
        if parts.next().is_some() {
            return None;
        }
        Some(Version { core: nums, pre })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core.cmp(&other.core).then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            // A release outranks its own pre-releases.
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (a, b) in self.pre.iter().zip(&other.pre) {
                    let o = match (a.parse::<u64>(), b.parse::<u64>()) {
                        (Ok(x), Ok(y)) => x.cmp(&y),
                        (Ok(_), Err(_)) => Ordering::Less,
                        (Err(_), Ok(_)) => Ordering::Greater,
                        (Err(_), Err(_)) => a.cmp(b),
                    };
                    if o != Ordering::Equal {
                        return o;
                    }
                }
                self.pre.len().cmp(&other.pre.len())
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Whether `candidate` is a newer version than `current`.
fn is_newer(candidate: &str, current: &str) -> bool {
    match (Version::parse(candidate), Version::parse(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Reads GitHub's latest-release answer: the release it names when it's published, not a
/// pre-release, links to GitHub, and is newer than `current`. `Ok(None)` means up to date.
fn read_latest(json: &str, current: &str) -> Result<Option<Update>, ()> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| ())?;
    let flag = |k: &str| v.get(k).and_then(|b| b.as_bool()).unwrap_or(false);
    if flag("draft") || flag("prerelease") {
        return Ok(None);
    }
    let tag = v.get("tag_name").and_then(|t| t.as_str()).ok_or(())?;
    let url = v.get("html_url").and_then(|t| t.as_str()).ok_or(())?;
    if url != format!("{RELEASES}/tag/{tag}") {
        return Err(());
    }
    let version = tag.trim().trim_start_matches(['v', 'V']).to_owned();
    if Version::parse(&version).is_none() {
        return Err(());
    }
    let installer = crate::update_install::native_installer(&v, tag, &version);
    Ok(is_newer(&version, current).then(|| Update { version, url: url.to_owned(), installer }))
}

/// Why a check got no answer, so a check the person asked for can say so.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CheckFailed {
    /// No reply at all: offline, a blocked or failed connection, or a timeout.
    Unreachable,
    /// GitHub's hourly allowance for this network is used up (shared cloud addresses hit it).
    RateLimited,
    /// A reply Molly can't read as a release.
    Unreadable,
}

/// Asks for the latest release: `Ok(None)` when this build is the newest.
pub type Fetch = fn() -> Result<Option<Update>, CheckFailed>;

/// Tests and headless runs never reach the network: their checks fail unless a test stubs the
/// answer.
pub fn default_fetch() -> Fetch {
    if cfg!(test) || rune::is_headless() { || Err(CheckFailed::Unreachable) } else { fetch }
}

/// This build's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Every release, with its notes.
pub const RELEASES: &str = "https://github.com/trymolly-ai/molly/releases";
const NEW_ISSUE: &str = "https://github.com/trymolly-ai/molly/issues/new";

/// The system Molly runs on and its processor (`macOS 15.5 (aarch64)`, `Fedora Linux 43 (x86_64)`),
/// for problem reports.
pub fn os_version() -> String {
    static OS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    OS.get_or_init(|| {
        let name = match std::env::consts::OS {
            "macos" => "macOS",
            "windows" => "Windows",
            "linux" => "Linux",
            other => other,
        };
        let version = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist")
            .ok()
            .and_then(|plist| plist_string(&plist, "ProductVersion"))
            .map(|v| format!("{name} {v}"));
        // Where a Linux system says which one it is; the second is for one without the first.
        let system = version.or_else(|| {
            ["/etc/os-release", "/usr/lib/os-release"]
                .iter()
                .find_map(|file| distribution(&std::fs::read_to_string(file).ok()?))
        });
        format!("{} ({})", system.as_deref().unwrap_or(name), std::env::consts::ARCH)
    })
    .clone()
}

/// The name and version in a Linux system's `os-release`: `Ubuntu 24.04`.
fn distribution(os_release: &str) -> Option<String> {
    let value = |key: &str| {
        let line = os_release.lines().find_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))?;
        Some(line.trim_matches(['"', '\'']).to_owned()).filter(|v| !v.is_empty())
    };
    let name = value("NAME")?;
    let name = name.trim_end_matches(" GNU/Linux");
    // One that's always being updated, such as Arch, has no version.
    Some(value("VERSION_ID").map_or(name.to_owned(), |version| format!("{name} {version}")))
}

/// The `<string>` after `<key>{key}</key>` in a property list.
fn plist_string(plist: &str, key: &str) -> Option<String> {
    let rest = &plist[plist.find(&format!("<key>{key}</key>"))?..];
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")? + start;
    Some(rest[start..end].trim().to_owned()).filter(|v| !v.is_empty())
}

/// A new GitHub issue on Molly's repository, its body naming this build and system.
/// The person writes and sends it themselves; Molly sends nothing.
pub fn report_url() -> String {
    let body = format!(
        "**What happened?**\n\n\n**What did you expect to happen?**\n\n\n---\nMolly {VERSION}\n{}\n",
        os_version()
    );
    format!("{NEW_ISSUE}?body={}", crate::percent::encode(&body, ""))
}

/// One request to GitHub.
fn fetch() -> Result<Option<Update>, CheckFailed> {
    let agent = safe_download::client(LATEST).timeout_global(Some(TIMEOUT)).user_agent("Molly").build().new_agent();
    let mut res = agent
        .get(LATEST)
        .config()
        .http_status_as_error(false)
        .build()
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|_| CheckFailed::Unreachable)?;
    let status = res.status().as_u16();
    if matches!(status, 403 | 429)
        && res.headers().get("x-ratelimit-remaining").is_some_and(|left| left.as_bytes() == b"0")
    {
        return Err(CheckFailed::RateLimited);
    }
    if !res.status().is_success() {
        return Err(CheckFailed::Unreadable);
    }
    let body = res.body_mut().with_config().limit(1 << 20).read_to_string().map_err(|_| CheckFailed::Unreachable)?;
    let update = read_latest(&body, VERSION).map_err(|()| CheckFailed::Unreadable)?;
    if update.is_none() {
        crate::update_install::clear_downloads();
    }
    Ok(update)
}

/// How long until the next check by itself, after one that `found` this.
fn next_check(found: &Result<Option<Update>, CheckFailed>) -> Duration {
    if found.is_ok() { EVERY } else { AGAIN }
}

impl Molly {
    /// Starts checking for updates: now, then every six hours. Never in tests or headless runs.
    pub fn start_update_checks(&mut self) {
        if cfg!(test) || rune::is_headless() {
            return;
        }
        self.check_update_after(Duration::ZERO);
    }

    fn check_update_after(&mut self, delay: Duration) {
        let fetch = self.update_fetch;
        self.spawn_job(move || {
            std::thread::sleep(delay);
            let found = fetch();
            Box::new(move |s: &mut Molly| {
                let next = next_check(&found);
                if let Ok(update) = found {
                    s.offer_update(update);
                }
                s.check_update_after(next);
            })
        });
    }

    /// Check for updates, asked for with the button in Settings, which answers in its place.
    pub fn check_for_updates_here(&mut self) {
        self.ask_for_updates(true);
    }

    /// Check for updates, asked for from a menu: a toast answers.
    pub fn check_for_updates(&mut self) {
        self.ask_for_updates(false);
    }

    /// Try again, on the toast: the answer comes where the first one would have.
    pub fn retry_update_check(&mut self) {
        self.ask_for_updates(self.update_asked_here);
    }

    fn ask_for_updates(&mut self, here: bool) {
        self.update_asked_here = here;
        self.overlay = None;
        if self.toast.as_ref().is_some_and(|t| t.offer == Some(crate::state::ToastOffer::RetryUpdate)) {
            self.toast = None;
        }
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        let fetch = self.update_fetch;
        self.spawn_job(move || {
            let found = fetch();
            Box::new(move |s: &mut Molly| {
                s.update_checking = false;
                s.land_update_check(found);
            })
        });
    }

    /// Whether the row that checks was asked and still shows, so its button can answer.
    fn check_row_shows(&self) -> bool {
        self.update_asked_here
            && self.route == crate::state::Route::Settings(crate::state::SettingsSection::General)
            && self.overlay.is_none()
    }

    fn land_update_check(&mut self, found: Result<Option<Update>, CheckFailed>) {
        use crate::state::{Toast, ToastOffer};
        let (message, offer) = match found {
            Ok(Some(update)) => {
                let message = format!("Molly {} is available", update.version);
                self.offer_update(Some(update));
                // The row turns into View update.
                if self.check_row_shows() {
                    return self.say(message);
                }
                (message, Some(ToastOffer::ViewUpdate))
            }
            Ok(None) => {
                self.offer_update(None);
                let message = format!("Molly {VERSION} is up to date");
                if self.check_row_shows() {
                    self.morphs.answer(CHECK_KEY);
                    self.say(message);
                    return;
                }
                (message, None)
            }
            Err(CheckFailed::Unreachable) => {
                ("Couldn't reach GitHub to check for updates".to_owned(), Some(ToastOffer::RetryUpdate))
            }
            // Asking again at once only spends another request; the allowance resets within the hour.
            Err(CheckFailed::RateLimited) => {
                ("GitHub is limiting update checks. Try again in an hour.".to_owned(), None)
            }
            Err(CheckFailed::Unreadable) => ("Couldn't check for updates".to_owned(), Some(ToastOffer::RetryUpdate)),
        };
        let offer = offer.filter(|_| !self.store.as_ref().is_some_and(crate::store::Store::needs_update));
        self.toast = Some(Toast { message, undo: false, open_chat: None, offer });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_semver() {
        assert!(is_newer("0.2.1", "0.2.0"));
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("v0.1.2", "0.2.0"));
        assert!(is_newer("0.3.0-rc.1", "0.2.0"));
        assert!(!is_newer("0.2.0-rc.1", "0.2.0"));
        assert!(is_newer("0.2.0", "0.2.0-rc.1"));
        assert!(is_newer("0.2.0-rc.10", "0.2.0-rc.9"));
        assert!(is_newer("0.2.0-beta", "0.2.0-alpha"));
        assert!(!is_newer("0.2.0+build.7", "0.2.0"));
        assert!(!is_newer("0.2", "0.1.0"));
        assert!(!is_newer("latest", "0.1.0"));
        assert!(!is_newer("0.2.0.1", "0.1.0"));
    }

    #[test]
    fn a_report_names_the_linux_it_came_from() {
        let named = |os_release: &str| distribution(os_release).unwrap_or_default();
        assert_eq!(
            named("PRETTY_NAME=\"Ubuntu 22.04.5 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"22.04\"\nID_LIKE=debian\n"),
            "Ubuntu 22.04"
        );
        assert_eq!(named("NAME=\"Fedora Linux\"\nVERSION=\"43\"\nVERSION_ID=43\n"), "Fedora Linux 43");
        assert_eq!(named("NAME=\"Debian GNU/Linux\"\nVERSION_ID=\"12\"\n"), "Debian 12");
        assert_eq!(named("NAME='Arch Linux'\nPRETTY_NAME='Arch Linux'\n"), "Arch Linux");
        assert_eq!(distribution("ID=x\nNAME=\n"), None);
        if cfg!(target_os = "linux") && std::path::Path::new("/etc/os-release").exists() {
            assert!(!os_version().starts_with("Linux ("), "{}", os_version());
        }
    }

    #[test]
    fn reads_the_latest_release() {
        let json = r#"{"tag_name":"v0.2.1","html_url":"https://github.com/trymolly-ai/molly/releases/tag/v0.2.1","draft":false,"prerelease":false,"assets":[]}"#;
        assert_eq!(
            read_latest(json, "0.2.0"),
            Ok(Some(Update {
                version: "0.2.1".into(),
                url: "https://github.com/trymolly-ai/molly/releases/tag/v0.2.1".into(),
                installer: None
            }))
        );
        assert_eq!(read_latest(json, "0.2.1"), Ok(None));
        assert_eq!(read_latest(json, "0.3.0"), Ok(None));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_release_offers_the_verified_package_for_this_architecture() {
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
        let name = format!("Molly-1.2.3-linux-{arch}.tar.gz");
        let mut release = serde_json::json!({
            "tag_name": "v1.2.3", "html_url": format!("{RELEASES}/tag/v1.2.3"),
            "assets": [{"name": name, "browser_download_url": format!("{RELEASES}/download/v1.2.3/{name}"),
                "size": 3, "digest": format!("sha256:{}", "a".repeat(64))}],
        });
        let read = |v: &serde_json::Value| read_latest(&v.to_string(), "1.2.2").unwrap().unwrap().installer;
        assert_eq!(read(&release).expect("Linux package installer").bytes(), 3);
        release["assets"][0]["digest"] = serde_json::Value::Null;
        assert!(read(&release).is_none());
    }

    #[test]
    fn skips_drafts_prereleases_and_odd_answers() {
        let pre = r#"{"tag_name":"v9.0.0","html_url":"https://github.com/x/y","prerelease":true}"#;
        let draft = r#"{"tag_name":"v9.0.0","html_url":"https://github.com/x/y","draft":true}"#;
        assert_eq!(read_latest(pre, "0.2.0"), Ok(None));
        assert_eq!(read_latest(draft, "0.2.0"), Ok(None));
        assert!(read_latest(r#"{"message":"API rate limit exceeded"}"#, "0.2.0").is_err());
        assert!(read_latest("not json", "0.2.0").is_err());
        assert!(read_latest(r#"{"tag_name":"v9.0.0","html_url":"https://evil.example/"}"#, "0.2.0").is_err());
        assert!(read_latest(r#"{"tag_name":"nightly","html_url":"https://github.com/x/y"}"#, "0.2.0").is_err());
    }

    #[test]
    fn the_sidebar_offers_a_newer_release() {
        use rune::{Env, Runtime};
        let mut rt = Runtime::new(crate::tests::hermetic(), crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(rt.find("sidebar-update").is_none(), "no key while up to date");
        let url = "https://github.com/trymolly-ai/molly/releases/tag/v0.2.1";
        rt.update(|s, _| s.update = Some(Update { version: "0.2.1".into(), url: url.into(), installer: None }));
        rt.frame(0.0);
        let rect =
            |key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect).unwrap();
        let (update, help) = (rect("sidebar-update"), rect("sidebar-help"));
        assert!(
            (update[1] - help[1]).abs() < 0.5 && update[0] + update[2] <= help[0],
            "on the footer line, before Help: {update:?} vs {help:?}"
        );
        let (x, y) = rt.find("sidebar-update").expect("the update key shows beside Help");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert_eq!(rt.state.overlay, Some(crate::state::Overlay::Update), "it opens the update window");
    }

    fn settings_runtime() -> rune::Runtime<Molly> {
        let mut rt = rune::Runtime::new(
            crate::tests::hermetic(),
            crate::shell::view,
            (1240.0, 780.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        rt.update(|s, _| s.open_settings(crate::state::SettingsSection::General));
        rt.frame(0.0);
        rt
    }

    fn click(rt: &mut rune::Runtime<Molly>, key: &str) {
        // Rows near the bottom of a long page sit below the fold: reveal first, then click.
        rt.update(|_, tx| tx.scroll_into_view(key));
        for _ in 0..120 {
            let Some((x, y)) = rt.find(key) else { break };
            if !rt.elements_at(x, y).is_empty() {
                break;
            }
            rt.frame(1.0 / 60.0);
        }
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} should be on screen"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
    }

    fn toast(rt: &rune::Runtime<Molly>) -> Option<(String, Option<crate::state::ToastOffer>)> {
        rt.state.toast.as_ref().map(|t| (t.message.clone(), t.offer.clone()))
    }

    #[test]
    fn check_for_updates_answers_each_way() {
        use crate::state::ToastOffer;
        let mut rt = settings_runtime();
        let text = rt.elements().iter().filter_map(|e| e.text.clone()).collect::<Vec<_>>().join("\n");
        assert!(text.contains(&format!("Molly {VERSION}")), "General shows the version");

        // Up to date.
        rt.state.update_fetch = || Ok(None);
        click(&mut rt, "advanced-check-updates");
        assert_eq!(
            (rt.state.said.take(), toast(&rt)),
            (Some(format!("Molly {VERSION} is up to date")), None),
            "the button answers"
        );
        assert!(rt.state.morphs.answered(CHECK_KEY));
        rt.state.morphs.take_back();
        rt.invalidate();
        rt.frame(0.0);

        // Offline: Try again asks again.
        rt.state.update_fetch = || Err(CheckFailed::Unreachable);
        click(&mut rt, "advanced-check-updates");
        assert_eq!(
            toast(&rt),
            Some(("Couldn't reach GitHub to check for updates".into(), Some(ToastOffer::RetryUpdate)))
        );
        // GitHub's allowance used up: asking again at once wouldn't help.
        rt.state.update_fetch = || Err(CheckFailed::RateLimited);
        click(&mut rt, "advanced-check-updates");
        assert_eq!(toast(&rt), Some(("GitHub is limiting update checks. Try again in an hour.".into(), None)));
        rt.state.update_fetch = || Err(CheckFailed::Unreachable);
        click(&mut rt, "advanced-check-updates");
        rt.state.update_fetch = || Ok(None);
        click(&mut rt, "toast-retry-update");
        assert_eq!(
            (rt.state.said.take(), toast(&rt)),
            (Some(format!("Molly {VERSION} is up to date")), None),
            "its answer takes the toast's place"
        );
        rt.state.morphs.take_back();
        rt.invalidate();
        rt.frame(0.0);

        // A newer release: the row turns into View update, which opens its window.
        rt.state.update_fetch = || {
            Ok(Some(Update {
                version: "9.0.0".into(),
                url: "https://github.com/trymolly-ai/molly/releases/tag/v9.0.0".into(),
                installer: None,
            }))
        };
        click(&mut rt, "advanced-check-updates");
        assert_eq!((rt.state.said.take().as_deref(), toast(&rt)), (Some("Molly 9.0.0 is available"), None));
        assert_eq!(rt.state.update.as_ref().map(|u| u.version.as_str()), Some("9.0.0"), "the sidebar offers it too");
        click(&mut rt, "advanced-view-update");
        assert_eq!(rt.state.overlay, Some(crate::state::Overlay::Update));
        assert!(rt.state.toast.is_none());
        click(&mut rt, "update-release-page");
        assert_eq!(rt.take_url_requests(), ["https://github.com/trymolly-ai/molly/releases/tag/v9.0.0"]);
        click(&mut rt, "advanced-view-update");
        assert_eq!(rt.state.overlay, Some(crate::state::Overlay::Update));
        rt.update(|s, _| s.overlay = None);
        rt.frame(0.0);

        click(&mut rt, "about-molly");
        click(&mut rt, "advanced-release-notes");
        assert_eq!(rt.take_url_requests(), [RELEASES]);
    }

    #[test]
    fn a_check_from_elsewhere_answers_in_a_toast_and_the_help_menu_reports_a_problem() {
        let mut rt = settings_runtime();
        rt.state.update_fetch = || Ok(None);
        // The row in Settings may be out of sight, so an answer asked for in search is a toast.
        rt.update(|s, _| s.check_for_updates());
        assert_eq!(toast(&rt).map(|t| t.0), Some(format!("Molly {VERSION} is up to date")));
        rt.update(|s, _| {
            s.toast = None;
            s.route = crate::state::Route::Chat;
        });
        rt.frame(0.0);
        rt.update(|s, _| s.check_for_updates());
        assert_eq!(toast(&rt).map(|t| t.0), Some(format!("Molly {VERSION} is up to date")));
        rt.update(|s, _| s.toast = None);
        rt.frame(0.0);

        click(&mut rt, "sidebar-help");
        click(&mut rt, "help-report");
        assert_eq!(rt.state.overlay, None);
        let urls = rt.take_url_requests();
        assert_eq!(urls.len(), 1);
        assert!(urls[0].starts_with("https://github.com/trymolly-ai/molly/issues/new?body="), "{}", urls[0]);
        assert!(urls[0].contains(&format!("Molly%20{VERSION}")), "names the version: {}", urls[0]);
        assert!(urls[0].contains(&crate::percent::encode(&os_version(), "")), "names the system: {}", urls[0]);
    }

    #[test]
    fn reads_the_system_version_and_encodes_queries() {
        let plist = "<dict>\n\t<key>ProductName</key>\n\t<string>macOS</string>\n\t<key>ProductVersion</key>\n\t<string>15.5</string>\n</dict>";
        assert_eq!(plist_string(plist, "ProductVersion").as_deref(), Some("15.5"));
        assert_eq!(plist_string(plist, "BuildVersion"), None);
        assert!(os_version().contains(std::env::consts::ARCH));
    }

    #[test]
    fn this_build_has_a_version() {
        assert!(Version::parse(env!("CARGO_PKG_VERSION")).is_some());
    }

    #[test]
    fn a_check_that_got_no_answer_is_tried_again_soon() {
        assert_eq!(next_check(&Ok(None)), EVERY);
        for why in [CheckFailed::Unreachable, CheckFailed::RateLimited, CheckFailed::Unreadable] {
            let wait = next_check(&Err(why));
            assert!(wait <= Duration::from_secs(60 * 60), "{why:?} waits {wait:?}");
            assert!(wait >= Duration::from_secs(10 * 60), "{why:?} doesn't press a GitHub that's limiting it");
        }
    }
}
