//! Open VSX theme data. Packages are never unpacked to disk or loaded as extensions.
use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rune::TextEdit;
use rune_kit::syntax::Syntax;
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use crate::state::Molly;

const REGISTRY: &str = "https://open-vsx.org";
const SEARCH_LIMIT: usize = 8;
const MAX_PACKAGE: u64 = 24 << 20;
const MAX_ENTRIES: usize = 1_024;
const MAX_DOCUMENT: u64 = 1 << 20;
const MAX_THEME_DATA: u64 = 4 << 20;
const MAX_PACKAGE_THEMES: usize = 24;
const MAX_LIBRARY: usize = 64;
const MAX_DEPTH: usize = 8;

const UI_COLORS: &[&str] = &[
    "editor.background",
    "editor.foreground",
    "sideBar.background",
    "sideBar.foreground",
    "descriptionForeground",
    "textLink.foreground",
    "focusBorder",
    "button.background",
    "button.foreground",
    "panel.border",
    "terminal.background",
    "terminal.foreground",
    "terminal.selectionBackground",
    "terminalCursor.foreground",
    "terminal.ansiBlack",
    "terminal.ansiRed",
    "terminal.ansiGreen",
    "terminal.ansiYellow",
    "terminal.ansiBlue",
    "terminal.ansiMagenta",
    "terminal.ansiCyan",
    "terminal.ansiWhite",
    "terminal.ansiBrightBlack",
    "terminal.ansiBrightRed",
    "terminal.ansiBrightGreen",
    "terminal.ansiBrightYellow",
    "terminal.ansiBrightBlue",
    "terminal.ansiBrightMagenta",
    "terminal.ansiBrightCyan",
    "terminal.ansiBrightWhite",
];

/// Each kind of code Molly colors, its name in a saved theme, and the TextMate scopes a theme
/// colors it by, best first.
pub(crate) const CODE: &[(Syntax, &str, &[&str])] = &[
    (Syntax::Keyword, "keyword", &["keyword.control", "storage.type", "storage"]),
    (Syntax::String, "string", &["string.quoted.double"]),
    (Syntax::Number, "number", &["constant.numeric.decimal"]),
    (Syntax::Comment, "comment", &["comment.line.double-slash", "comment.block"]),
    (Syntax::Type, "type", &["entity.name.type.class", "support.type", "support.class"]),
    (Syntax::Function, "function", &["entity.name.function", "support.function"]),
    (
        Syntax::Property,
        "property",
        &["variable.other.property", "support.type.property-name", "meta.object-literal.key"],
    ),
    (Syntax::Punctuation, "punctuation", &["punctuation.separator", "punctuation.definition.block"]),
    (Syntax::Parameter, "parameter", &["variable.parameter.function"]),
    (Syntax::Heading, "heading", &["markup.heading.markdown", "entity.name.section"]),
    (Syntax::Link, "link", &["markup.underline.link", "string.other.link"]),
    (Syntax::Operator, "operator", &["keyword.operator.assignment"]),
    (Syntax::Regex, "regex", &["string.regexp"]),
    (Syntax::Attribute, "attribute", &["entity.other.attribute-name"]),
    (Syntax::Variable, "variable", &["variable.other.readwrite"]),
];

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct InstalledTheme {
    pub id: String,
    pub package: String,
    pub label: String,
    pub dark: bool,
    pub colors: BTreeMap<String, String>,
    /// The colors of code, by their names in [`CODE`]. Themes installed before Molly read them
    /// have none, and keep Molly's.
    #[serde(default)]
    pub code: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Extension {
    pub namespace: String,
    pub name: String,
    version: String,
    display_name: Option<String>,
}

impl Extension {
    fn valid(&self) -> bool {
        let valid = |s: &str, version: bool| {
            !s.is_empty()
                && s.len() <= 96
                && s.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || version && matches!(b, b'.' | b'+'))
        };
        valid(&self.namespace, false) && valid(&self.name, false) && valid(&self.version, true)
    }

    pub(crate) fn title(&self) -> &str {
        self.display_name.as_deref().filter(|s| valid_label(s)).unwrap_or(&self.name)
    }

    pub(crate) fn package(&self) -> String {
        format!("{}.{}", self.namespace, self.name)
    }

    fn download_url(&self) -> Option<String> {
        self.valid().then(|| {
            format!(
                "{REGISTRY}/api/{}/{}/{}/file/{}-{}.vsix",
                self.namespace,
                self.name,
                self.version,
                self.package(),
                self.version
            )
        })
    }
}

fn valid_label(label: &str) -> bool {
    !label.trim().is_empty() && label.len() <= 200 && !label.chars().any(char::is_control)
}

#[derive(Default)]
pub(crate) struct Themes {
    pub installed: Vec<InstalledTheme>,
    pub query: TextEdit,
    pub submitted: Option<String>,
    pub results: Vec<Extension>,
    pub searching: bool,
    pub changing: bool,
    pub search_error: Option<String>,
    pub library_error: Option<String>,
}

impl Themes {
    pub fn active(&self, id: Option<&str>) -> Option<&InstalledTheme> {
        id.and_then(|id| self.installed.iter().find(|theme| theme.id == id))
    }
}

fn agent() -> ureq::Agent {
    safe_download::client(REGISTRY)
        .https_only(true)
        .max_redirects(3)
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("Molly")
        .build()
        .new_agent()
}

fn search(query: &str) -> Result<Vec<Extension>, String> {
    #[derive(Deserialize)]
    struct Results {
        extensions: Vec<Extension>,
    }
    let mut response = agent()
        .get(format!("{REGISTRY}/api/-/search"))
        .query("category", "Themes")
        .query("query", query)
        .query("size", SEARCH_LIMIT.to_string())
        .header("Accept", "application/json")
        .call()
        .map_err(|_| "Couldn't reach Open VSX. Try searching again.".to_owned())?;
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_DOCUMENT)
        .read_to_vec()
        .map_err(|_| "Couldn't read the Open VSX response.".to_owned())?;
    let result: Results =
        serde_json::from_slice(&body).map_err(|_| "Open VSX returned an unreadable search result.".to_owned())?;
    let mut seen = HashSet::new();
    Ok(result
        .extensions
        .into_iter()
        .filter(|ext| ext.valid() && seen.insert(ext.package()))
        .take(SEARCH_LIMIT)
        .collect())
}

fn download(ext: &Extension) -> Result<Vec<InstalledTheme>, String> {
    let url = ext.download_url().ok_or("This theme can’t be downloaded from Open VSX. Try another one.")?;
    let mut response =
        agent().get(url).call().map_err(|_| "Couldn't download the theme from Open VSX. Try installing it again.")?;
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_PACKAGE)
        .read_to_vec()
        .map_err(|_| "Couldn't read the theme package (24 MiB maximum).")?;
    parse_package(&bytes, &ext.package())
}

/// Strip comments and trailing commas outside quoted strings, then use the normal JSON parser.
fn jsonc<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, String> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut out = Vec::with_capacity(bytes.len());
    let (mut i, mut quoted, mut comma) = (0, false, None);
    while i < bytes.len() {
        let ch = bytes[i];
        if quoted {
            out.push(ch);
            if ch == b'\\' && i + 1 < bytes.len() {
                i += 1;
                out.push(bytes[i]);
            } else if ch == b'"' {
                quoted = false;
            }
        } else if bytes[i..].starts_with(b"//") {
            i += 2;
            while i < bytes.len() && !matches!(bytes[i], b'\n' | b'\r') {
                i += 1;
            }
            out.push(b' ');
            continue;
        } else if bytes[i..].starts_with(b"/*") {
            i += 2;
            while i + 1 < bytes.len() && !bytes[i..].starts_with(b"*/") {
                i += 1;
            }
            if i + 1 >= bytes.len() {
                return Err("The theme has an unfinished JSON comment.".into());
            }
            i += 2;
            out.push(b' ');
            continue;
        } else {
            if matches!(ch, b'}' | b']')
                && let Some(at) = comma
            {
                out[at] = b' ';
            }
            if !ch.is_ascii_whitespace() {
                comma = (ch == b',').then_some(out.len());
            }
            if ch == b'"' {
                quoted = true;
            }
            out.push(ch);
        }
        i += 1;
    }
    serde_json::from_slice(&out).map_err(|_| "The package contains unreadable theme JSON.".to_owned())
}

/// Resolve a relative reference inside the extension's archive root, never the filesystem.
fn reference(from: &str, to: &str) -> Option<String> {
    if to.is_empty() || to.len() > 512 || to.starts_with('/') || to.contains(['\\', ':', '\0']) {
        return None;
    }
    let mut parts: Vec<_> = from.rsplit_once('/')?.0.split('/').collect();
    for part in to.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.len() > 1 => {
                parts.pop();
            }
            ".." => return None,
            name => parts.push(name),
        }
    }
    let path = parts.join("/");
    path.to_ascii_lowercase()
        .ends_with(".json")
        .then_some(path.clone())
        .or_else(|| path.to_ascii_lowercase().ends_with(".jsonc").then_some(path))
}

type Archive<'a> = ZipArchive<Cursor<&'a [u8]>>;

fn document<T: for<'de> Deserialize<'de>>(
    archive: &mut Archive<'_>,
    path: &str,
    remaining: &mut u64,
) -> Result<T, String> {
    let file = archive.by_name(path).map_err(|_| "A declared theme file is missing from the package.")?;
    let limit = MAX_DOCUMENT.min(*remaining);
    if !file.is_file() || file.size() > limit {
        return Err("The theme data exceeds the import limit.".into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(|_| "Couldn't read a theme file.")?;
    if bytes.len() as u64 > limit {
        return Err("The theme data exceeds the import limit.".into());
    }
    *remaining -= bytes.len() as u64;
    jsonc(&bytes)
}

/// A theme file's UI colors, and its code rules as (scope, color), later ones over earlier.
type FileColors = (BTreeMap<String, String>, Vec<(String, String)>);

/// The scopes and color of each of a theme's code rules.
fn code_rules(rules: &serde_json::Value) -> impl Iterator<Item = (String, String)> + '_ {
    rules
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|rule| {
            let color = rule["settings"]["foreground"].as_str().filter(|c| crate::theme::parse_color(c).is_some())?;
            let scopes: Vec<&str> = match &rule["scope"] {
                serde_json::Value::String(scope) => vec![scope],
                serde_json::Value::Array(scopes) => scopes.iter().filter_map(|s| s.as_str()).collect(),
                _ => return None,
            };
            // A rule for one place inside another ("meta.jsx string") says nothing about the kind as a whole.
            let plain = scopes
                .into_iter()
                .flat_map(|s| s.split(','))
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.contains(' '));
            Some(plain.map(|scope| (scope.to_owned(), color.to_owned())).collect::<Vec<_>>())
        })
        .flatten()
}

/// The color of each kind of code: the closest rule wins, and of two as close the later one.
fn code_colors(rules: &[(String, String)]) -> BTreeMap<String, String> {
    let of = |scope: &str| {
        rules
            .iter()
            .filter(|(rule, _)| {
                scope.strip_prefix(rule.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
            })
            .max_by_key(|(rule, _)| rule.len())
            .map(|(_, color)| color.clone())
    };
    CODE.iter()
        .filter_map(|(_, name, scopes)| Some(((*name).to_owned(), scopes.iter().find_map(|scope| of(scope))?)))
        .collect()
}

fn theme_colors(
    archive: &mut Archive<'_>,
    path: &str,
    stack: &mut Vec<String>,
    remaining: &mut u64,
) -> Result<FileColors, String> {
    #[derive(Deserialize)]
    struct ThemeFile {
        include: Option<String>,
        #[serde(default)]
        colors: BTreeMap<String, serde_json::Value>,
        #[serde(default, rename = "tokenColors")]
        code: serde_json::Value,
    }
    if stack.len() >= MAX_DEPTH || stack.iter().any(|entry| entry == path) {
        return Err("This theme's include chain is too deep or contains a cycle.".into());
    }
    stack.push(path.to_owned());
    let file: ThemeFile = document(archive, path, remaining)?;
    let (mut colors, mut rules) = if let Some(include) = file.include {
        let included = reference(path, &include).ok_or("The theme references a file outside its package.")?;
        theme_colors(archive, &included, stack, remaining)?
    } else {
        FileColors::default()
    };
    rules.extend(code_rules(&file.code));
    for (key, value) in file.colors {
        if UI_COLORS.contains(&key.as_str())
            && let Some(value) = value.as_str()
            && crate::theme::parse_color(value).is_some()
        {
            colors.insert(key, value.to_owned());
        }
    }
    stack.pop();
    Ok((colors, rules))
}

fn parse_package(data: &[u8], package: &str) -> Result<Vec<InstalledTheme>, String> {
    #[derive(Deserialize)]
    struct Manifest {
        contributes: Contributions,
    }
    #[derive(Deserialize)]
    struct Contributions {
        themes: Vec<Contribution>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Contribution {
        id: Option<String>,
        label: String,
        ui_theme: String,
        path: String,
    }

    if data.len() as u64 > MAX_PACKAGE {
        return Err("The theme package exceeds 24 MiB.".into());
    }
    let mut archive = ZipArchive::new(Cursor::new(data)).map_err(|_| "Couldn't open the Open VSX theme package.")?;
    if archive.len() > MAX_ENTRIES {
        return Err("The theme package contains too many entries.".into());
    }
    let mut remaining = MAX_THEME_DATA;
    let manifest: Manifest = document(&mut archive, "extension/package.json", &mut remaining)?;
    let themes = manifest.contributes.themes;
    if themes.len() > MAX_PACKAGE_THEMES {
        return Err("This package declares too many themes.".into());
    }
    // A manifest may have only the key of a name (`%key%`), and the words in a file of their own.
    let key = |label: &str| Some(label.strip_prefix('%')?.strip_suffix('%')?.to_owned());
    let words: BTreeMap<String, serde_json::Value> = if themes.iter().any(|entry| key(&entry.label).is_some()) {
        document(&mut archive, "extension/package.nls.json", &mut remaining).unwrap_or_default()
    } else {
        BTreeMap::new()
    };
    let named = |label: &str| {
        let Some(key) = key(label) else { return label.to_owned() };
        let own = words.get(&key).and_then(|word| word.as_str().or_else(|| word["message"].as_str()));
        own.filter(|name| valid_label(name)).unwrap_or(package.rsplit('.').next().unwrap_or(package)).to_owned()
    };
    let mut ids = HashSet::new();
    let mut result = Vec::new();
    for entry in themes {
        let dark = match entry.ui_theme.as_str() {
            "vs-dark" | "hc-black" => true,
            "vs" | "hc-light" => false,
            _ => continue,
        };
        if !valid_label(&entry.label) {
            continue;
        }
        let id = format!("{package}/{}", entry.id.as_deref().filter(|id| valid_label(id)).unwrap_or(&entry.label));
        if !ids.insert(id.clone()) {
            continue;
        }
        let path = reference("extension/package.json", &entry.path)
            .ok_or("The theme references a file outside its package.")?;
        let (colors, rules) = theme_colors(&mut archive, &path, &mut Vec::new(), &mut remaining)?;
        if !colors.is_empty() {
            result.push(InstalledTheme {
                id,
                package: package.to_owned(),
                label: named(&entry.label),
                dark,
                colors,
                code: code_colors(&rules),
            });
        }
    }
    if result.is_empty() {
        return Err("This package doesn't contain supported color theme data.".into());
    }
    Ok(result)
}

/// A light and a dark theme for scenes, each with colors of its own for the window and for code.
pub(crate) fn scene_themes() -> Vec<InstalledTheme> {
    let theme = |label: &str, dark, colors: &[(&str, &str)], code: [&str; 6]| {
        let of = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        let kinds = ["keyword", "function", "string", "type", "number", "comment"];
        InstalledTheme {
            id: format!("sample.colors/{label}"),
            package: "sample.colors".into(),
            label: label.into(),
            dark,
            colors: of(colors),
            code: of(&kinds.into_iter().zip(code).collect::<Vec<_>>()),
        }
    };
    vec![
        theme(
            "Harbour",
            true,
            &[
                ("editor.background", "#1A2233"),
                ("editor.foreground", "#D5DEF0"),
                ("sideBar.background", "#131927"),
                ("button.background", "#7FB2F0"),
                ("button.foreground", "#10182A"),
                ("textLink.foreground", "#8FC0FF"),
            ],
            ["#C7A0F5", "#7FB2F0", "#9ED9A5", "#F0C987", "#F2A67E", "#7787A6"],
        ),
        theme(
            "Paper",
            false,
            &[
                ("editor.background", "#FBF6EA"),
                ("editor.foreground", "#3B3428"),
                ("sideBar.background", "#F1EADA"),
                ("button.background", "#8A4B12"),
                ("button.foreground", "#FFF9EC"),
                ("textLink.foreground", "#1F6F8B"),
            ],
            ["#A03B63", "#1F6F8B", "#5D7A1E", "#8A5A00", "#B0491A", "#9A8F78"],
        ),
    ]
}

fn path() -> Option<PathBuf> {
    rune::dirs::AppDirs::new(crate::store::APP_ID).map(|dirs| library_path(dirs.data()))
}

pub(crate) fn library_path(root: &Path) -> PathBuf {
    root.join("themes").join("installed.json")
}

pub(crate) fn load(path: &Path) -> Result<Vec<InstalledTheme>, String> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("Couldn't read installed themes.".into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_DOCUMENT + 1).read_to_end(&mut bytes).map_err(|_| "Couldn't read installed themes.")?;
    if bytes.len() as u64 > MAX_DOCUMENT {
        return Err("The installed theme library is too large.".into());
    }
    let items: Vec<InstalledTheme> =
        serde_json::from_slice(&bytes).map_err(|_| "The installed theme library is unreadable.")?;
    if items.len() > MAX_LIBRARY {
        return Err("The installed theme library is too large.".into());
    }
    Ok(items)
}

/// The library as a change goes on from it: a damaged one is kept beside itself, and every theme that
/// can still be read stays. One the disk won't give is no damage, and stops the change.
fn load_to_change(path: &Path) -> Result<Vec<InstalledTheme>, String> {
    load(path).or_else(|why| {
        let Ok(bytes) = std::fs::read(path) else { return Err(why) };
        crate::store::preserve(path, &bytes).map_err(|_| why)?;
        let items = serde_json::from_slice::<Vec<serde_json::Value>>(&bytes).unwrap_or_default();
        Ok(items.into_iter().filter_map(|item| serde_json::from_value(item).ok()).take(MAX_LIBRARY).collect())
    })
}

fn save(path: &Path, items: &[InstalledTheme]) -> Result<(), String> {
    if items.len() > MAX_LIBRARY {
        return Err("Remove an installed theme before adding more (64 themes maximum).".into());
    }
    let data = serde_json::to_vec(items).map_err(|_| "Couldn't encode installed themes.")?;
    if data.len() as u64 > MAX_DOCUMENT {
        return Err("The installed theme library is too large.".into());
    }
    crate::store::write_atomic(path, &data).map_err(|_| "Couldn't save installed themes.".to_owned())
}

fn install(
    path: &Path,
    mut items: Vec<InstalledTheme>,
    mut imported: Vec<InstalledTheme>,
) -> Result<Vec<InstalledTheme>, String> {
    items.retain(|item| !imported.iter().any(|theme| theme.package == item.package));
    items.append(&mut imported);
    items.sort_by(|a, b| (&a.label, &a.id).cmp(&(&b.label, &b.id)));
    save(path, &items)?;
    Ok(items)
}

fn remove(path: &Path, mut items: Vec<InstalledTheme>, id: &str) -> Result<Vec<InstalledTheme>, String> {
    items.retain(|item| item.id != id);
    save(path, &items)?;
    Ok(items)
}

impl Molly {
    pub(crate) fn search_vsx_themes(&mut self) {
        if self.vsx_themes.searching {
            return;
        }
        let query = self.vsx_themes.query.text.trim().to_owned();
        self.vsx_themes.results.clear();
        self.vsx_themes.search_error = None;
        self.vsx_themes.submitted = Some(query.clone());
        if query.len() > 120 {
            self.vsx_themes.search_error = Some("Use a search under 120 bytes.".into());
            return;
        }
        self.vsx_themes.searching = true;
        if !self.try_spawn_job(move || {
            let result = search(&query);
            Box::new(move |s| {
                s.vsx_themes.searching = false;
                match result {
                    Ok(results) => s.vsx_themes.results = results,
                    Err(error) => s.vsx_themes.search_error = Some(error),
                }
            })
        }) {
            self.vsx_themes.searching = false;
            self.vsx_themes.search_error = Some("Couldn't start the theme search.".into());
        }
    }

    /// Light and dark each keep a theme of their own, or Molly's where there's none.
    pub(crate) fn themes_in_use(&self) -> [Option<&InstalledTheme>; 2] {
        [false, true].map(|dark| {
            self.vsx_themes.active(self.settings.themes[usize::from(dark)].as_deref()).filter(|t| t.dark == dark)
        })
    }

    /// Draws the light or the dark mode in a theme, or in Molly's own colors, and shows it unless
    /// the computer decides which mode is on.
    pub(crate) fn use_theme(&mut self, dark: bool, id: Option<String>) {
        use crate::state::ColorMode;
        if id.is_some() && self.vsx_themes.active(id.as_deref()).is_none_or(|theme| theme.dark != dark) {
            return;
        }
        self.settings.themes[usize::from(dark)] = id;
        if self.settings.color_mode != ColorMode::System {
            self.settings.color_mode = if dark { ColorMode::Dark } else { ColorMode::Light };
        }
    }

    /// A theme from when there was one for both modes, which System followed: it keeps its mode,
    /// and what was on screen stays there.
    pub(crate) fn adopt_single_theme(&mut self) {
        use crate::state::ColorMode;
        // An unreadable library may be back next time.
        if self.vsx_themes.library_error.is_some() {
            return;
        }
        let Some(id) = self.settings.active_theme.take() else { return };
        let Some(dark) = self.vsx_themes.active(Some(&id)).map(|theme| theme.dark) else { return };
        self.settings.themes[usize::from(dark)] = Some(id);
        if self.settings.color_mode == ColorMode::System {
            self.settings.color_mode = if dark { ColorMode::Dark } else { ColorMode::Light };
        }
    }

    pub(crate) fn install_vsx_theme(&mut self, extension: Extension) {
        self.change_vsx_themes(move |path, items| install(path, items, download(&extension)?));
    }

    pub(crate) fn remove_vsx_theme(&mut self, id: String) {
        self.change_vsx_themes(move |path, items| remove(path, items, &id));
    }

    fn change_vsx_themes(
        &mut self,
        change: impl FnOnce(&Path, Vec<InstalledTheme>) -> Result<Vec<InstalledTheme>, String> + Send + 'static,
    ) {
        if self.vsx_themes.changing {
            return;
        }
        self.vsx_themes.library_error = None;
        self.vsx_themes.changing = true;
        if !self.try_spawn_job(move || {
            let result = path()
                .ok_or("Couldn't locate the theme library.".into())
                .and_then(|path| change(&path, load_to_change(&path)?));
            Box::new(move |s| {
                s.vsx_themes.changing = false;
                match result {
                    Ok(installed) => {
                        s.vsx_themes.installed = installed;
                        // A theme from when there was one for both modes waits for a library that can be read.
                        s.adopt_single_theme();
                        for slot in &mut s.settings.themes {
                            if s.vsx_themes.active(slot.as_deref()).is_none() {
                                *slot = None;
                            }
                        }
                    }
                    Err(error) => s.vsx_themes.library_error = Some(error),
                }
            })
        }) {
            self.vsx_themes.changing = false;
            self.vsx_themes.library_error = Some("Couldn't start the theme update.".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const MANIFEST: &str = r#"{
        "main": "./never-run.js",
        "contributes": {"themes": [
            {"id": "test", "label": "Quiet // Night", "uiTheme": "vs-dark", "path": "./themes/dark.jsonc"},
        ]},
    }"#;

    fn archive(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn sample() -> Vec<InstalledTheme> {
        let zip = archive(&[
            ("extension/package.json", MANIFEST),
            (
                "extension/themes/dark.jsonc",
                r##"{
                  /* base */ "include": "../base.json",
                  "colors": {
                    "editor.foreground": "#EEE", // overrides base
                    "terminal.ansiBlue": "#8CA5FC",
                    "button.foreground": "not a color",
                    "not.a.molly.token": "#fc0",
                  },
                }"##,
            ),
            ("extension/base.json", r##"{"colors":{"editor.background":"#18171D","editor.foreground":"#AAA"}}"##),
            ("extension/never-run.js", "not read at all"),
        ]);
        parse_package(&zip, "quiet.night").unwrap()
    }

    #[test]
    fn vsix_imports_only_declared_theme_data_with_jsonc_and_includes() {
        let themes = sample();
        assert_eq!(themes.len(), 1);
        let theme = &themes[0];
        assert_eq!(theme.id, "quiet.night/test");
        assert_eq!(theme.label, "Quiet // Night");
        assert!(theme.dark);
        assert_eq!(theme.colors.len(), 3);
        assert_eq!(theme.colors["editor.background"], "#18171D");
        assert_eq!(theme.colors["editor.foreground"], "#EEE");
        assert_eq!(theme.colors["terminal.ansiBlue"], "#8CA5FC");
    }

    #[test]
    fn code_takes_the_closest_rule_and_an_including_file_wins() {
        let zip = archive(&[
            ("extension/package.json", MANIFEST),
            (
                "extension/themes/dark.jsonc",
                r##"{"include": "../base.json", "colors": {"editor.background": "#18171D"}, "tokenColors": [
                {"settings": {"foreground": "#FFFFFF"}},
                {"scope": ["comment", "string"], "settings": {"foreground": "#111111"}},
                {"scope": "keyword, keyword.operator", "settings": {"foreground": "#222222"}},
                {"scope": "keyword.control", "settings": {"foreground": "#333333"}},
                {"scope": "meta.tag entity.name.function", "settings": {"foreground": "#444444"}},
                {"scope": "variable", "settings": {"foreground": "red"}},
                {"scope": "constant.numeric", "settings": {"fontStyle": "bold"}},
                "nonsense"]}"##,
            ),
            (
                "extension/base.json",
                r##"{"tokenColors": [{"scope": "comment", "settings": {"foreground": "#999999"}},
                {"scope": "entity.name", "settings": {"foreground": "#555555"}}]}"##,
            ),
        ]);
        let theme = parse_package(&zip, "quiet.night").unwrap().remove(0);
        let code = |name: &str| theme.code.get(name).map(String::as_str);
        assert_eq!(code("comment"), Some("#111111"));
        assert_eq!(code("keyword"), Some("#333333"));
        assert_eq!(code("operator"), Some("#222222"));
        assert_eq!((code("function"), code("type")), (Some("#555555"), Some("#555555")));
        assert_eq!((code("variable"), code("number")), (None, None));
    }

    /// VS Code's own themes, and others, keep their names in a file of words and write only its key
    /// in the manifest. The name is what's shown, never the key.
    #[test]
    fn a_theme_named_by_a_key_shows_its_name() {
        let manifest = r#"{"displayName": "Solar", "contributes": {"themes": [
            {"id": "dark", "label": "%darkLabel%", "uiTheme": "vs-dark", "path": "./dark.json"},
            {"id": "light", "label": "%missing%", "uiTheme": "vs", "path": "./dark.json"},
            {"id": "own", "label": "100% Night", "uiTheme": "vs-dark", "path": "./dark.json"}]}}"#;
        let zip = archive(&[
            ("extension/package.json", manifest),
            ("extension/package.nls.json", r#"{"darkLabel": "Solar Dark"}"#),
            ("extension/dark.json", r##"{"colors": {"editor.background": "#18171D"}}"##),
        ]);
        let themes = parse_package(&zip, "solar.colors").unwrap();
        let named: Vec<&str> = themes.iter().map(|t| t.label.as_str()).collect();
        assert_eq!((named[0], named[2]), ("Solar Dark", "100% Night"));
        assert!(!named[1].contains('%'), "a key without words is shown as {}", named[1]);
    }

    #[test]
    fn each_mode_keeps_its_own_theme_and_an_older_one_moves_to_its_mode() {
        use crate::state::ColorMode;
        let mut s = Molly::default();
        s.vsx_themes.installed = scene_themes();
        let id = |label: &str| Some(format!("sample.colors/{label}"));
        s.settings.color_mode = ColorMode::System;
        s.use_theme(true, id("Harbour"));
        s.use_theme(false, id("Paper"));
        assert_eq!(s.themes_in_use().map(|t| t.unwrap().label.clone()), ["Paper", "Harbour"]);
        // The computer still decides which one shows.
        assert!(s.is_dark(true) && !s.is_dark(false));
        // A theme only goes to its own mode, and choosing one shows it.
        s.use_theme(false, id("Harbour"));
        assert_eq!(s.settings.themes[0], id("Paper"));
        s.settings.color_mode = ColorMode::Light;
        s.use_theme(true, None);
        assert!(s.is_dark(false) && s.themes_in_use()[1].is_none());

        s.settings.themes = [None, None];
        s.settings.color_mode = ColorMode::System;
        s.settings.active_theme = id("Harbour");
        s.adopt_single_theme();
        assert_eq!(s.settings.themes, [None, id("Harbour")]);
        assert!(s.settings.active_theme.is_none() && s.is_dark(false), "what was on screen stays there");
    }

    #[test]
    fn ignores_unsupported_data_and_rejects_unsafe_or_oversized_archives() {
        let broken = |contents| {
            parse_package(
                &archive(&[("extension/package.json", MANIFEST), ("extension/themes/dark.jsonc", contents)]),
                "quiet.night",
            )
        };
        assert!(broken(r##"{"include":"../../outside.json"}"##).unwrap_err().contains("outside"));
        assert!(broken(r##"{"include":"./dark.jsonc"}"##).unwrap_err().contains("cycle"));
        assert!(broken(r##"{"colors":{"button.background":"invalid"}}"##).unwrap_err().contains("supported"));
        assert!(broken("{/* unfinished").is_err());
        assert!(broken(&" ".repeat(MAX_DOCUMENT as usize + 1)).unwrap_err().contains("import limit"));
        let names: Vec<_> = (0..=MAX_ENTRIES).map(|i| format!("unrelated/{i}")).collect();
        let entries: Vec<_> = names.iter().map(|name| (name.as_str(), "")).collect();
        assert!(parse_package(&archive(&entries), "quiet.night").unwrap_err().contains("too many entries"));
        assert!(parse_package(b"not a zip", "quiet.night").is_err());
    }

    #[test]
    fn theme_library_persists_install_and_removal_and_reports_storage_failure() {
        let root = std::env::temp_dir().join(format!("molly-vsx-{}", uuid::Uuid::now_v7()));
        let path = library_path(&root);
        let themes = sample();
        let id = themes[0].id.clone();
        assert!(load(&path).unwrap().is_empty());
        assert_eq!(install(&path, Vec::new(), themes.clone()).unwrap(), themes);
        let (_, loaded) = crate::store::Store::open_at(root.clone());
        assert_eq!(loaded.themes.unwrap(), themes);
        assert!(remove(&path, load(&path).unwrap(), &id).unwrap().is_empty());
        assert!(load(&path).unwrap().is_empty());
        assert!(install(&path.join("not-a-directory"), Vec::new(), themes).unwrap_err().contains("save"));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A damaged library is kept beside itself, and what Install themes adds goes in a new one with
    /// every theme that can still be read. It used to fail each time, for good.
    #[test]
    fn a_damaged_library_is_kept_aside_and_takes_the_next_theme() {
        const ROOT: &str = "RUNE_DIRS_ROOT";
        const NAME: &str = "vsx_themes::tests::a_damaged_library_is_kept_aside_and_takes_the_next_theme";
        // The data folder is the whole process's, so this runs again in one with its own.
        if std::env::var_os("MOLLY_TEST_LIBRARY").is_none() {
            let root = std::env::temp_dir().join(format!("molly-vsx-{}", uuid::Uuid::now_v7()));
            let run = std::process::Command::new(std::env::current_exe().unwrap())
                .args([NAME, "--exact", "--nocapture"])
                .env(ROOT, &root)
                .env("MOLLY_TEST_LIBRARY", "1")
                .output()
                .unwrap();
            let _ = std::fs::remove_dir_all(&root);
            assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
            return;
        }
        let path = path().unwrap();
        assert!(path.starts_with(std::env::var_os(ROOT).unwrap()), "never the real library");
        let folder = path.parent().unwrap();
        let had = scene_themes();
        let whole = serde_json::to_vec(&had).unwrap();
        let mut mixed: Vec<serde_json::Value> = serde_json::from_slice(&whole).unwrap();
        mixed.push(serde_json::json!({"id": "a/b", "label": "B"}));
        let mut wrong = Vec::new();
        for (what, bytes, readable) in [
            ("cut short", whole[..whole.len() / 2].to_vec(), 0),
            ("empty", Vec::new(), 0),
            ("one theme off", serde_json::to_vec(&mixed).unwrap(), had.len()),
        ] {
            let _ = std::fs::remove_dir_all(folder);
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(&path, &bytes).unwrap();
            let mut s = Molly::default();
            s.settings.active_theme = Some(had[0].id.clone());
            s.change_vsx_themes(|path, items| install(path, items, sample()));
            let until = std::time::Instant::now() + Duration::from_secs(10);
            while s.vsx_themes.changing && std::time::Instant::now() < until {
                s.drain_jobs();
                std::thread::sleep(Duration::from_millis(5));
            }
            if let Some(why) = &s.vsx_themes.library_error {
                wrong.push(format!("{what}: {why}"));
                continue;
            }
            let saved = load(&path).map_or(0, |themes| themes.len());
            if (s.vsx_themes.installed.len(), saved) != (readable + 1, readable + 1) {
                wrong.push(format!("{what}: {} themes, {saved} saved", s.vsx_themes.installed.len()));
            }
            // The theme an older Molly was using is on again, if it came back.
            let using = (readable > 0).then(|| had[0].id.clone());
            if s.settings.active_theme.is_some() || s.settings.themes != [None, using] {
                wrong.push(format!("{what}: draws in {:?}", s.settings.themes));
            }
            let kept = std::fs::read_dir(folder)
                .unwrap()
                .flatten()
                .any(|e| e.path() != path && std::fs::read(e.path()).is_ok_and(|b| b == bytes));
            if !kept {
                wrong.push(format!("{what}: the damaged file is gone"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
