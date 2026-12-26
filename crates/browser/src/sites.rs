//! What's remembered about each site: how large its pages are, and what it may use. Both are files
//! in Molly's data folder, written whole. One that can't be read counts as empty.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use browser_shared::address;
use browser_shared::message::{Permission, SiteAnswers};
use serde_json::{Map, Value, json};

/// Chromium's own sizes: `kPresetBrowserZoomFactors` in its `page_zoom.cc`.
const SIZES: [f64; 17] =
    [0.25, 1.0 / 3.0, 0.5, 2.0 / 3.0, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0];
const SMALLEST: f64 = SIZES[0];
const LARGEST: f64 = SIZES[SIZES.len() - 1];

/// Whether nobody sees a difference. Saved sizes can have a third as 0.33, which would take a press
/// that does nothing to get to the whole one.
fn same(one: f64, other: f64) -> bool {
    (one - other).abs() < 0.005
}

/// Where a press of a zoom button leads. A size between two goes to its neighbor, and at the ends
/// nothing happens.
pub(crate) fn step(from: f64, larger: bool) -> f64 {
    let smaller_ones = SIZES.partition_point(|size| *size < from && !same(*size, from));
    let next = if larger {
        let is_one = SIZES.get(smaller_ones).is_some_and(|size| same(*size, from));
        Some(smaller_ones + usize::from(is_one))
    } else {
        smaller_ones.checked_sub(1)
    };
    next.and_then(|next| SIZES.get(next)).copied().unwrap_or(from)
}

/// The names in the file. They stay as they are, so every version of Molly reads it.
const NAMES: [(&str, Permission); 4] = [
    ("camera", Permission::Camera),
    ("microphone", Permission::Microphone),
    ("location", Permission::Location),
    ("clipboard-read", Permission::Clipboard),
];
/// Older versions could keep an answer about this. Molly doesn't ask any more, and leaves it there.
const NO_LONGER_ASKED: &str = "notifications";

#[derive(Default)]
pub(crate) struct Sites {
    folder: Option<PathBuf>,
    zoom: BTreeMap<String, f64>,
    answers: SiteAnswers,
    no_longer_asked: Vec<Value>,
}

impl Sites {
    pub fn open(data: &Path) -> Sites {
        let folder = data.join("browser");
        let read = |name: &str| {
            std::fs::read(folder.join(name))
                .ok()
                .and_then(|text| serde_json::from_slice::<Value>(&text).ok())
                .unwrap_or_default()
        };
        let zoom = read("site-zoom.json")
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(site, factor)| {
                Some((site.clone(), factor.as_f64().filter(|f| f.is_finite())?.clamp(SMALLEST, LARGEST)))
            })
            .collect();
        let mut sites = Sites { folder: Some(folder.clone()), zoom, ..Sites::default() };
        for entry in read("site-permissions.json").as_array().into_iter().flatten() {
            let Some((origin, name, allow)) = answer(entry) else { continue };
            if let Some((_, permission)) = NAMES.iter().find(|(known, _)| *known == name) {
                sites.answers.entry(origin.into()).or_default().insert(*permission, allow);
            } else if name == NO_LONGER_ASKED {
                sites.no_longer_asked.push(entry.clone());
            }
        }
        sites
    }

    /// How large the pages of the site at `url` are.
    pub fn zoom(&self, url: &str) -> f64 {
        host(url).and_then(|site| self.zoom.get(&site).copied()).unwrap_or(1.0)
    }

    pub fn set_zoom(&mut self, url: &str, factor: f64) {
        let Some(site) = host(url) else { return };
        if same(factor, 1.0) {
            self.zoom.remove(&site);
        } else {
            self.zoom.insert(site, factor);
        }
        let all: Map<String, Value> = self.zoom.iter().map(|(site, factor)| (site.clone(), json!(factor))).collect();
        self.write("site-zoom.json", &Value::Object(all));
    }

    /// The person let a site use these for good.
    pub fn allow(&mut self, origin: &str, permissions: &[Permission]) {
        if !address::secure(origin) {
            return;
        }
        self.answers.entry(origin.to_owned()).or_default().extend(permissions.iter().map(|p| (*p, true)));
        let mut all = self.no_longer_asked.clone();
        for (origin, answers) in &self.answers {
            for (name, permission) in NAMES {
                let Some(allow) = answers.get(&permission) else { continue };
                all.push(
                    json!({ "origin": origin, "permission": name, "setting": if *allow { "allow" } else { "block" } }),
                );
            }
        }
        self.write("site-permissions.json", &Value::Array(all));
    }

    /// What each site was told for good.
    pub fn answers(&self) -> SiteAnswers {
        self.answers.clone()
    }

    /// A crash or a full disk leaves the file that was there.
    fn write(&self, name: &str, what: &Value) {
        let Some(folder) = &self.folder else { return };
        let (file, new) = (folder.join(name), folder.join(format!("{name}.new")));
        let written = std::fs::create_dir_all(folder)
            .and_then(|()| std::fs::write(&new, what.to_string()))
            .and_then(|()| std::fs::rename(&new, file));
        if written.is_err() {
            let _ = std::fs::remove_file(new);
        }
    }
}

/// `example.com` or `localhost:3000`: what a size is kept for.
fn host(url: &str) -> Option<String> {
    address::origin(url)?.split_once("://").map(|(_, host)| host.to_owned())
}

/// A site, the name of what it asked for, and whether it was a yes.
fn answer(entry: &Value) -> Option<(&str, &str, bool)> {
    let origin = entry["origin"].as_str().filter(|origin| address::secure(origin))?;
    let allow = match entry["setting"].as_str()? {
        "allow" => true,
        "block" => false,
        _ => return None,
    };
    Some((origin, entry["permission"].as_str()?, allow))
}

#[cfg(test)]
mod tests {
    use browser_shared::message::Answers;

    use super::*;

    fn data(named: &str) -> PathBuf {
        let data = std::env::temp_dir().join(format!("molly-sites-{named}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(data.join("browser")).unwrap();
        data
    }

    #[test]
    fn a_site_keeps_its_size() {
        let data = data("zoom");
        std::fs::write(
            data.join("browser/site-zoom.json"),
            r#"{"example.com":1.25,"localhost:3000":0.9,"huge.example":70,"odd.example":"x"}"#,
        )
        .unwrap();
        let mut sites = Sites::open(&data);
        assert_eq!(sites.zoom("https://example.com/a?b"), 1.25);
        assert_eq!(sites.zoom("http://localhost:3000/"), 0.9);
        assert_eq!(
            (sites.zoom("https://huge.example/"), sites.zoom("https://odd.example/"), sites.zoom("about:blank")),
            (5.0, 1.0, 1.0)
        );
        sites.set_zoom("https://example.com/", 1.0);
        sites.set_zoom("https://Rust-Lang.org/learn", 1.5);
        sites.set_zoom("about:blank", 2.0);
        let written: Value =
            serde_json::from_slice(&std::fs::read(data.join("browser/site-zoom.json")).unwrap()).unwrap();
        assert_eq!(written, json!({ "huge.example": 5.0, "localhost:3000": 0.9, "rust-lang.org": 1.5 }));
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn what_a_site_may_use_is_read_and_written_as_before() {
        let data = data("rules");
        let old = json!([
            { "origin": "https://example.com", "permission": "camera", "setting": "allow" },
            { "origin": "https://example.com", "permission": "notifications", "setting": "block" },
            { "origin": "http://example.com", "permission": "camera", "setting": "allow" },
            { "origin": "https://example.com", "permission": "midi", "setting": "allow" },
            { "origin": "https://example.com", "permission": "location", "setting": "perhaps" },
            { "origin": "https://example.com", "permission": "clipboard-read", "setting": "block" },
            7,
        ]);
        std::fs::write(data.join("browser/site-permissions.json"), old.to_string()).unwrap();
        let mut sites = Sites::open(&data);
        let here = Answers::from([(Permission::Camera, true), (Permission::Clipboard, false)]);
        assert_eq!(sites.answers(), SiteAnswers::from([("https://example.com".into(), here)]));
        sites.allow("https://meet.example", &[Permission::Microphone]);
        sites.allow("http://meet.example", &[Permission::Microphone]);
        let written: Value =
            serde_json::from_slice(&std::fs::read(data.join("browser/site-permissions.json")).unwrap()).unwrap();
        assert_eq!(
            written,
            json!([
                { "origin": "https://example.com", "permission": "notifications", "setting": "block" },
                { "origin": "https://example.com", "permission": "camera", "setting": "allow" },
                { "origin": "https://example.com", "permission": "clipboard-read", "setting": "block" },
                { "origin": "https://meet.example", "permission": "microphone", "setting": "allow" },
            ])
        );
        assert_eq!(Sites::open(&data).answers(), sites.answers());
        // The answers to what isn't asked any more outlast that too.
        Sites::open(&data).allow("https://meet.example", &[Permission::Microphone]);
        let again: Value =
            serde_json::from_slice(&std::fs::read(data.join("browser/site-permissions.json")).unwrap()).unwrap();
        assert_eq!(again, written);
        std::fs::write(data.join("browser/site-permissions.json"), "[{").unwrap();
        assert!(Sites::open(&data).answers().is_empty());
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn zooming_goes_through_every_size_and_stops_at_the_ends() {
        let mut size = SMALLEST;
        for next in &SIZES[1..] {
            assert_eq!((step(size, true), step(*next, false)), (*next, size));
            size = *next;
        }
        assert_eq!((step(LARGEST, true), step(SMALLEST, false)), (LARGEST, SMALLEST));
    }

    #[test]
    fn a_size_that_was_saved_finds_its_place() {
        assert_eq!((step(1.2, true), step(1.2, false)), (1.25, 1.1));
        // Older versions had these for a third and two.
        assert_eq!((step(0.33, true), step(0.33, false)), (0.5, 0.25));
        assert_eq!((step(0.67, true), step(0.67, false)), (0.75, 0.5));
    }
}
