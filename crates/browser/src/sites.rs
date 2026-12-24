//! What's remembered about each site: how large its pages are, and what it may use. Both are files
//! in Molly's data folder, written whole. One that can't be read counts as empty.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use browser_shared::address;
use browser_shared::message::{Permission, SiteRule};
use serde_json::{Map, Value, json};

/// The sizes that zooming goes through.
const STEPS: [f64; 17] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0];

/// The next size up or down.
pub(crate) fn step(from: f64, larger: bool) -> f64 {
    let next = if larger {
        STEPS.iter().find(|&&size| size > from + 0.001)
    } else {
        STEPS.iter().rfind(|&&size| size < from - 0.001)
    };
    next.copied().unwrap_or(from)
}

#[derive(Default)]
pub(crate) struct Sites {
    folder: Option<PathBuf>,
    zoom: BTreeMap<String, f64>,
    allowed: BTreeMap<(String, Permission), bool>,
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
                Some((site.clone(), factor.as_f64().filter(|f| f.is_finite())?.clamp(STEPS[0], STEPS[16])))
            })
            .collect();
        let allowed = read("site-permissions.json").as_array().into_iter().flatten().filter_map(rule).collect();
        Sites { folder: Some(folder), zoom, allowed }
    }

    /// How large the pages of the site at `url` are.
    pub fn zoom(&self, url: &str) -> f64 {
        host(url).and_then(|site| self.zoom.get(&site).copied()).unwrap_or(1.0)
    }

    pub fn set_zoom(&mut self, url: &str, factor: f64) {
        let Some(site) = host(url) else { return };
        if (factor - 1.0).abs() < 0.001 {
            self.zoom.remove(&site);
        } else {
            self.zoom.insert(site, factor);
        }
        let all: Map<String, Value> = self.zoom.iter().map(|(site, factor)| (site.clone(), json!(factor))).collect();
        self.write("site-zoom.json", &Value::Object(all));
    }

    pub fn allow(&mut self, origin: &str, permissions: &[Permission]) {
        if !address::secure(origin) {
            return;
        }
        for permission in permissions {
            self.allowed.insert((origin.to_owned(), *permission), true);
        }
        let all = self.allowed.iter().map(|((origin, permission), allow)| {
            json!({ "origin": origin, "permission": permission, "setting": if *allow { "allow" } else { "block" } })
        }).collect();
        self.write("site-permissions.json", &Value::Array(all));
    }

    pub fn rules(&self) -> Vec<SiteRule> {
        self.allowed
            .iter()
            .map(|((origin, permission), allow)| SiteRule {
                origin: origin.clone(),
                permission: *permission,
                allow: *allow,
            })
            .collect()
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

fn rule(entry: &Value) -> Option<((String, Permission), bool)> {
    let origin = entry["origin"].as_str().filter(|origin| address::secure(origin))?;
    let permission = serde_json::from_value(entry["permission"].clone()).ok()?;
    let allow = match entry["setting"].as_str()? {
        "allow" => true,
        "block" => false,
        _ => return None,
    };
    Some(((origin.to_owned(), permission), allow))
}

#[cfg(test)]
mod tests {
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
            7,
        ]);
        std::fs::write(data.join("browser/site-permissions.json"), old.to_string()).unwrap();
        let mut sites = Sites::open(&data);
        assert_eq!(sites.rules().len(), 2);
        sites.allow("https://meet.example", &[Permission::Microphone]);
        sites.allow("http://meet.example", &[Permission::Microphone]);
        let written: Value =
            serde_json::from_slice(&std::fs::read(data.join("browser/site-permissions.json")).unwrap()).unwrap();
        assert_eq!(
            written,
            json!([
                { "origin": "https://example.com", "permission": "camera", "setting": "allow" },
                { "origin": "https://example.com", "permission": "notifications", "setting": "block" },
                { "origin": "https://meet.example", "permission": "microphone", "setting": "allow" },
            ])
        );
        assert_eq!(Sites::open(&data).rules(), sites.rules());
        std::fs::write(data.join("browser/site-permissions.json"), "[{").unwrap();
        assert!(Sites::open(&data).rules().is_empty());
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn zooming_goes_a_step_at_a_time_and_stops_at_the_ends() {
        assert_eq!((step(1.0, true), step(1.0, false)), (1.1, 0.9));
        assert_eq!((step(1.2, true), step(1.2, false)), (1.25, 1.1), "a size that's no step finds its place");
        assert_eq!((step(5.0, true), step(0.25, false)), (5.0, 0.25));
    }
}
