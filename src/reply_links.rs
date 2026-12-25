//! What an answer refers to: the web pages behind it, and the project's files it names. A page
//! the agent opened or found is a source, with its title when the agent reported one, and a file
//! in inline code opens beside the chat. Nothing is fetched and nothing is read from the disk.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};
use rune_kit::{Markdown, markdown::Highlight};

use crate::activity::{PLAIN_MARKDOWN_OPTIONS, plain, plain_line};
use crate::files::FileIndex;
use crate::streamer;
use crate::theme::MollyColors;
use crate::thread::{Item, ToolState};
use crate::trail::{self, Call, Kind};

/// About what a tooltip's two lines hold of what a page said.
const SAID_CHARS: usize = 160;

/// A web page behind an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub url: String,
    pub host: String,
    /// The page's title, or the words the answer links it with.
    pub title: String,
    /// The start of what the agent took from the page.
    pub said: String,
}

impl Source {
    fn new(url: &str, title: &str) -> Option<Self> {
        let host = trail::host(url)?.to_owned();
        let title = unsigned(&plain_line(title), &host).to_owned();
        Some(Source { url: url.to_owned(), host, title, said: String::new() })
    }

    /// Everything known about it, a line each.
    pub fn help(&self) -> String {
        [&self.title, &self.host, &self.said]
            .into_iter()
            .filter(|line| !line.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// A page's title without its site's name at the end ("Retry - docs.rs"), which is said beside it.
fn unsigned<'a>(title: &'a str, host: &str) -> &'a str {
    let bare = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let Some((at, mark)) =
        [" - ", " | ", " · ", " – ", " — "].iter().filter_map(|m| title.rfind(m).map(|at| (at, m))).max()
    else {
        return title;
    };
    let site = bare(&title[at + mark.len()..]);
    // `stackoverflow` out of `stackoverflow.com`, and `docs.rs` as it is.
    let name = host.rsplit('.').nth(1).unwrap_or(host);
    if !site.is_empty() && (site == bare(host) || site == bare(name)) { title[..at].trim_end() } else { title }
}

/// The same page, however its address is written.
fn same(url: &str) -> &str {
    let url = url.split('#').next().unwrap_or(url);
    let url = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
    url.strip_prefix("www.").unwrap_or(url).trim_end_matches('/')
}

/// The web pages an agent opened or found in one turn.
#[derive(Debug, Default)]
pub struct Pages {
    /// Whether it used the web at all: an agent can report that and nothing more.
    web: bool,
    opened: Vec<Source>,
    found: Vec<Source>,
}

impl Pages {
    pub fn of(turn: &[Item]) -> Self {
        let mut out = Pages::default();
        for c in turn
            .iter()
            .enumerate()
            .filter_map(|(at, item)| Call::of(at, item))
            .filter(|c| c.kind() == Kind::Web && c.state == ToolState::Done)
        {
            out.web = true;
            if let Some(page) = Source::new(c.summary.trim(), "") {
                if !out.opened.iter().any(|p| same(&p.url) == same(&page.url)) {
                    out.opened.push(Source { said: opening(c.output), ..page });
                }
            } else {
                out.found.extend(trail::links(c.output).iter().filter_map(|(title, url)| Source::new(url, title)));
            }
        }
        for page in &mut out.opened {
            if let Some(hit) = out.found.iter().find(|p| same(&p.url) == same(&page.url)) {
                page.title.clone_from(&hit.title);
            }
        }
        out
    }

    /// What is known about `url`.
    fn known(&self, url: &str) -> Option<&Source> {
        self.opened.iter().chain(&self.found).find(|p| same(&p.url) == same(url))
    }

    /// The pages behind `answer`: the ones it links, in its order, then any others the agent opened.
    /// None when its own links lead to all of them: a list would only say them again.
    pub fn sources(&self, answer: &str) -> Vec<Source> {
        let mut out: Vec<Source> = Vec::new();
        if !self.web {
            return out;
        }
        for link in links(answer) {
            if out.iter().any(|p| same(&p.url) == same(&link.url)) {
                continue;
            }
            let named = link.named().unwrap_or_default();
            out.extend(match self.known(&link.url) {
                Some(page) => Some(Source {
                    title: if page.title.is_empty() { plain_line(named) } else { page.title.clone() },
                    ..page.clone()
                }),
                None => Source::new(&link.url, named),
            });
        }
        let linked = out.len();
        for page in &self.opened {
            if !out.iter().any(|p| same(&p.url) == same(&page.url)) {
                out.push(page.clone());
            }
        }
        if out.len() == linked { Vec::new() } else { out }
    }
}

/// The start of what a page said, in plain words.
fn opening(output: &str) -> String {
    let head: String = output.chars().take(4 * SAID_CHARS).collect();
    let words = plain(&head);
    if words.chars().count() <= SAID_CHARS {
        return words;
    }
    let cut: String = words.chars().take(SAID_CHARS).collect();
    format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |(start, _)| start).trim_end_matches([',', '.', ':', ';']))
}

#[derive(Clone, Debug, PartialEq)]
struct Linked {
    url: String,
    label: String,
}

impl Linked {
    /// Its words, unless they are only the address again.
    fn named(&self) -> Option<&str> {
        let label = self.label.trim();
        (!label.is_empty() && same(label) != same(&self.url)).then_some(label)
    }
}

/// The web links written in `src`, with the words they're on.
fn links(src: &str) -> Vec<Linked> {
    if !may_link(src) {
        return Vec::new();
    }
    reading(src, |r| r.links.clone())
}

/// Where the pictures in `drawn`, an answer as it is drawn, are. `vec![` in some code isn't one.
pub(crate) fn images(drawn: &str) -> Vec<String> {
    if drawn.contains("![") { reading(drawn, |r| r.images.clone()) } else { Vec::new() }
}

fn may_link(src: &str) -> bool {
    ["](http", "<http", "]: http", "](<http"].iter().any(|t| src.contains(t))
}

/// The inline code and the web links in an answer.
#[derive(Default)]
struct Reading {
    src: String,
    /// Each piece of code, and where it's written without its backticks.
    code: Vec<(String, Option<Range<usize>>)>,
    links: Vec<Linked>,
    /// Where its pictures are.
    images: Vec<String>,
    /// How much of the four stays as it is however the answer goes on.
    settled: (usize, usize, usize, usize),
}

impl Reading {
    /// Reads `more`, which follows what was read before.
    fn read(&mut self, more: &str) {
        let from = self.src.len();
        self.src.push_str(more);
        let mut open: Option<Linked> = None;
        for (event, r) in streamer::parsed(more) {
            if let Event::Code(words) = &event {
                let at = more[r.clone()].find(words.as_ref()).map(|n| from + r.start + n);
                self.code.push((words.to_string(), at.map(|at| at..at + words.len())));
            }
            match event {
                Event::Start(Tag::Image { dest_url, .. }) => self.images.push(dest_url.into_string()),
                Event::Start(Tag::Link { dest_url, link_type, .. })
                    if !matches!(link_type, LinkType::Email) && trail::host(&dest_url).is_some() =>
                {
                    open = Some(Linked { url: dest_url.into_string(), label: String::new() });
                }
                Event::Text(t) | Event::Code(t) => {
                    if let Some(link) = &mut open {
                        link.label.push_str(&t)
                    }
                }
                Event::End(TagEnd::Link) => self.links.extend(open.take()),
                _ => {}
            }
        }
    }
}

/// How many answers are kept as they were last read.
const RECENTLY: usize = 16;

thread_local! {
    static RECENT: RefCell<Vec<Reading>> = const { RefCell::new(Vec::new()) };
}

/// `look` at what's in `src`. An answer still arriving is read on from where it can still change.
fn reading<T>(src: &str, look: impl FnOnce(&Reading) -> T) -> T {
    RECENT.with_borrow_mut(|recent| {
        if let Some(hit) = recent.iter().find(|r| r.src == src) {
            return look(hit);
        }
        // An address given at the end can make a link of words anywhere.
        let defines = |src: &str| {
            let read = || Parser::new_ext(src, PLAIN_MARKDOWN_OPTIONS);
            src.contains("]:") && read().reference_definitions().iter().next().is_some()
        };
        let from = recent
            .iter()
            .enumerate()
            .filter(|(_, r)| r.settled.0 > 0 && src.starts_with(&r.src[..r.settled.0]))
            .max_by_key(|(_, r)| r.settled.0)
            .map(|(n, _)| n);
        let mut next = from.map_or_else(Reading::default, |n| recent.remove(n));
        if defines(&src[next.settled.0..]) {
            next = Reading::default();
        }
        let (at, code, links, images) = next.settled;
        next.src.truncate(at);
        next.code.truncate(code);
        next.links.truncate(links);
        next.images.truncate(images);
        let tail = &src[at..];
        let whole = if defines(tail) { 0 } else { crate::md_prep::settled(tail, PLAIN_MARKDOWN_OPTIONS) };
        next.read(&tail[..whole]);
        next.settled = (at + whole, next.code.len(), next.links.len(), next.images.len());
        next.read(&tail[whole..]);
        let seen = look(&next);
        recent.insert(0, next);
        recent.truncate(RECENTLY);
        seen
    })
}

/// The files an agent opened or changed in a chat, by name.
#[derive(Debug, Default)]
pub struct Files(HashMap<String, Vec<String>>);

impl Files {
    pub fn of(items: &[Item], cwd: Option<&str>) -> Self {
        let cwd = cwd.map(slashes);
        let mut out = Files::default();
        for c in items
            .iter()
            .enumerate()
            .filter_map(|(at, item)| Call::of(at, item))
            .filter(|c| c.state == ToolState::Done && !c.name.eq_ignore_ascii_case("delete"))
        {
            let paths = if c.kind() == Kind::Edit { trail::files(&c) } else { c.reads().into_iter().collect() };
            for path in paths {
                let path = slashes(path);
                let path = trail::trim_cwd(&path, cwd.as_deref());
                let name = trail::file_name(path);
                if name.is_empty() || path.contains('\n') {
                    continue;
                }
                let all = out.0.entry(name.to_owned()).or_default();
                if !all.iter().any(|p| p == path) {
                    all.push(path.to_owned());
                }
            }
        }
        out
    }

    /// The one file `path` can mean, or none when several fit it.
    fn find(&self, path: &str) -> Option<&str> {
        only(self.0.get(trail::file_name(path))?.iter().map(String::as_str), path)
    }
}

fn slashes(path: &str) -> String {
    path.replace('\\', "/")
}

/// The one of `all` that is `path` or ends in it.
pub fn only<'a>(all: impl Iterator<Item = &'a str>, path: &str) -> Option<&'a str> {
    let mut hit = None;
    for full in all {
        if full == path {
            return Some(full);
        }
        if full.strip_suffix(path).is_some_and(|head| head.ends_with('/')) && hit.replace(full).is_some() {
            return None;
        }
    }
    hit
}

/// The file inline code names, as a link to it. `fetch.rs:42` keeps its line.
fn file_link(code: &str, files: &Files, index: Option<&FileIndex>) -> Option<String> {
    let code = code.trim();
    if !(3..=240).contains(&code.len())
        || code.contains(char::is_whitespace)
        || !code.contains(['.', '/', '\\'])
        || code.contains("://")
    {
        return None;
    }
    let (path, line, col) = crate::files::split_position(code);
    let path = slashes(path);
    let path = path.strip_prefix("./").unwrap_or(&path);
    if path.ends_with(['/', '.']) {
        return None;
    }
    let full = files.find(path).or_else(|| index?.named(path))?;
    // The link is read as a web address is, so what means something there is spelled out.
    let mut url = full.replace('%', "%25").replace('#', "%23").replace('?', "%3F");
    for n in [line, col].into_iter().flatten() {
        url.push_str(&format!(":{n}"));
    }
    Some(url)
}

/// How an answer draws the links in it.
#[derive(Clone, Default)]
pub struct Links(Option<Arc<Look>>);

struct Look {
    colors: MollyColors,
    /// Inline code that names a file, and the link that opens it.
    files: HashMap<String, String>,
    /// Those links.
    opens: HashSet<String>,
    /// Web links, and what is known about each.
    web: HashMap<String, String>,
}

impl Links {
    /// The links in `drawn`, an answer as it is drawn.
    pub fn of(drawn: &str, pages: &Pages, files: &Files, index: Option<&FileIndex>, colors: &MollyColors) -> Self {
        let mut look = Look { colors: *colors, files: HashMap::new(), opens: HashSet::new(), web: HashMap::new() };
        if drawn.contains('`') {
            reading(drawn, |read| {
                for (code, _) in &read.code {
                    if !look.files.contains_key(code.trim())
                        && let Some(link) = file_link(code, files, index)
                    {
                        look.opens.insert(link.clone());
                        look.files.insert(code.trim().to_owned(), link);
                    }
                }
            });
        }
        for link in links(drawn) {
            let Some(page) = pages.known(&link.url).cloned().or_else(|| Source::new(&link.url, "")) else { continue };
            let help = page.help();
            look.web.entry(link.url).or_insert(if help == link.label.trim() { String::new() } else { help });
        }
        if look.files.is_empty() && look.web.is_empty() { Links::default() } else { Links(Some(Arc::new(look))) }
    }

    /// The link behind inline code that names a file.
    pub fn code(&self, words: &str) -> Option<String> {
        self.0.as_ref()?.files.get(words.trim()).cloned()
    }

    pub fn help(&self, url: &str) -> Option<String> {
        let look = self.0.as_ref()?;
        if let Some(help) = look.web.get(url) {
            return (!help.is_empty()).then(|| streamer::plain(help).into_owned());
        }
        look.opens.contains(url).then(|| streamer::plain(&format!("Open {}", crate::percent::decode(url))).into_owned())
    }

    /// The code in `src` that opens a file keeps its chip, which Rune drops from code that is a link.
    pub fn chips(&self, src: &str) -> Vec<(Vec<Range<usize>>, Highlight)> {
        let Some(look) = self.0.as_ref().filter(|look| !look.files.is_empty()) else { return Vec::new() };
        let named = |r: &Reading| {
            let at = r.code.iter().filter(|(words, _)| look.files.contains_key(words.trim()));
            at.filter_map(|(_, at)| at.clone()).collect::<Vec<_>>()
        };
        reading(src, named).into_iter().map(|code| (vec![code], streamer::code_chip(look.colors.code_chip))).collect()
    }

    /// `words` with all of it on. `src` is what they are made of.
    pub fn on(&self, words: Markdown, src: &str) -> Markdown {
        let Some(look) = &self.0 else { return words };
        let (code, help) = (self.clone(), self.clone());
        words
            .highlights(self.chips(src))
            .code_link(look.colors.link, move |words| code.code(words))
            .link_help(move |url| help.help(url))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, summary: &str, output: &str) -> Item {
        Item::Tool {
            id: summary.into(),
            name: name.into(),
            summary: summary.into(),
            state: ToolState::Done,
            output: output.into(),
            diffs: Vec::new(),
            steps: Vec::new(),
        }
    }

    fn web() -> Vec<Item> {
        vec![
            call(
                "WebSearch",
                "retry jitter",
                r#"Links: [{"title":"Backoff And Jitter","url":"https://aws.amazon.com/jitter/"},{"title":"backoff","url":"https://crates.io/crates/backoff"}]"#,
            ),
            call("WebFetch", "https://aws.amazon.com/jitter", "**Full jitter** finishes with the least work."),
            call("WebFetch", "https://docs.rs/tokio-retry", ""),
        ]
    }

    #[test]
    fn a_title_leaves_its_sites_name_to_the_site() {
        assert_eq!(unsigned("tokio-retry - docs.rs", "docs.rs"), "tokio-retry");
        assert_eq!(unsigned("Retry in bash - Loops | Stack Overflow", "stackoverflow.com"), "Retry in bash - Loops");
        assert_eq!(unsigned("Loops - Part 2", "docs.rs"), "Loops - Part 2");
        assert_eq!(unsigned("docs.rs", "docs.rs"), "docs.rs");
    }

    #[test]
    fn an_answers_sources_are_what_it_links_and_what_was_opened() {
        let pages = Pages::of(&web());
        let all = pages.sources("As [AWS](https://aws.amazon.com/jitter/#full) found. See [the guide](https://example.com/guide), or [AWS](https://aws.amazon.com/jitter/) again.");
        assert_eq!(
            all.iter().map(|p| (p.host.as_str(), p.title.as_str())).collect::<Vec<_>>(),
            [("aws.amazon.com", "Backoff And Jitter"), ("example.com", "the guide"), ("docs.rs", "")]
        );
        assert_eq!(all[0].help(), "Backoff And Jitter\naws.amazon.com\nFull jitter finishes with the least work.");
        assert!(all.iter().all(|p| p.host != "crates.io"), "a result nobody opened or linked isn't one");
        assert!(
            Pages::of(&[call("Read", "a.rs", "")]).sources("[AWS](https://aws.amazon.com/)").is_empty(),
            "without the web a link is just a link"
        );
        let failed = Item::Tool {
            id: "x".into(),
            name: "WebFetch".into(),
            summary: "https://a.com".into(),
            state: ToolState::Failed,
            output: String::new(),
            diffs: Vec::new(),
            steps: Vec::new(),
        };
        assert!(Pages::of(&[failed]).sources("").is_empty());
    }

    #[test]
    fn an_answer_that_links_every_page_needs_no_list() {
        let pages = Pages::of(&web());
        assert!(
            pages
                .sources("[AWS](https://aws.amazon.com/jitter) and [tokio-retry](https://docs.rs/tokio-retry/) agree.")
                .is_empty()
        );
        assert_eq!(
            pages.sources("[AWS](https://aws.amazon.com/jitter) says so.").len(),
            2,
            "one it opened isn't linked"
        );
    }

    #[test]
    fn a_long_page_is_quoted_in_part() {
        let said = opening(&"many words, ".repeat(80));
        assert!(said.chars().count() <= SAID_CHARS + 1 && said.ends_with("words…"), "{said}");
    }

    #[test]
    fn code_that_names_a_file_opens_it() {
        let items = [
            call("Read", "/w/src/net/fetch.rs", ""),
            call("Edit", "src/net/fetch.rs", ""),
            call("Read", "/w/src/a/mod.rs", ""),
            call("Read", "/w/src/b/mod.rs", ""),
            call("Read", "/etc/100% sure#1.txt", ""),
            call("Delete", "/w/src/old.rs", ""),
            call("Grep", "todo.rs", ""),
        ];
        let files = Files::of(&items, Some("/w"));
        let index: FileIndex =
            ["src/lib.rs", "src/net/client.rs", "tests/client.rs"].map(str::to_owned).into_iter().collect();
        let open = |code: &str| file_link(code, &files, Some(&index));
        assert_eq!(
            open("fetch.rs").as_deref(),
            Some("src/net/fetch.rs"),
            "read by one path, changed by another, still one file"
        );
        assert_eq!(open("./src/net/fetch.rs:42:7").as_deref(), Some("src/net/fetch.rs:42:7"));
        assert_eq!(open("net/fetch.rs").as_deref(), Some("src/net/fetch.rs"));
        assert_eq!(open("mod.rs"), None, "either could be meant");
        assert_eq!(open("a/mod.rs").as_deref(), Some("src/a/mod.rs"));
        assert_eq!(open("lib.rs").as_deref(), Some("src/lib.rs"), "from the project's own list");
        assert_eq!(open("client.rs"), None);
        assert_eq!(open("tests/client.rs").as_deref(), Some("tests/client.rs"));
        for none in [
            "etch.rs",
            "old.rs",
            "todo.rs",
            "self.fetch()",
            "Result<Value>",
            "cargo test src/lib.rs",
            "https://a.com/lib.rs",
            "src/",
            "..",
            "",
        ] {
            assert_eq!(open(none), None, "{none}");
        }
        let odd = only(files.0["100% sure#1.txt"].iter().map(String::as_str), "/etc/100% sure#1.txt");
        assert_eq!(odd, Some("/etc/100% sure#1.txt"));
        assert_eq!(
            Files::of(&[call("Read", r"C:\w\src\app.rs", "")], Some(r"C:\w")).find("src/app.rs"),
            Some("src/app.rs"),
            "Windows paths too"
        );
    }

    #[test]
    fn a_files_link_leads_back_to_it() {
        let files = Files::of(&[call("Read", "/w/50% off#2?/a.rs", "")], Some("/w"));
        let link = file_link("a.rs:3", &files, None).unwrap();
        let to = crate::files::resolve_link(&link, Some(std::path::Path::new("/w")), None);
        assert_eq!(to, crate::files::LinkTarget::File { path: "/w/50% off#2?/a.rs".into(), line: Some(3), col: None });
    }

    #[test]
    fn an_answer_holds_the_same_as_it_arrives_and_at_once() {
        for src in [
            "Read `a.rs`, then [one](https://a.com).\n\n- `b.rs`\n\n  <https://b.com>\n\n[`c`](https://c.com) x\n\ny\n",
            "1. `a`\n\n2. `b`\n\n```\n`c`\n\n[d](https://d.com)\n```\n\n| `e` | f |\n| - | - |\n| `g\\|h` | i |\n\n`j`",
            "```ts\n[a: b]: c\n```\n\n`vec![1]` ![d][x]\n\n![e](f.png)\n\n[x]:\nhttps://a.com\n\n`g` ![h][x]\n",
            "`a` and [one][x].\n\n`b`\n\n[x]: https://a.com\n\nand `c`\n",
        ] {
            RECENT.take();
            for end in 0..=src.len() {
                let part = &src[..end];
                let mut at_once = Reading::default();
                at_once.read(part);
                reading(part, |r| {
                    assert_eq!(
                        (&r.code, &r.links, &r.images),
                        (&at_once.code, &at_once.links, &at_once.images),
                        "{part:?}"
                    )
                });
            }
        }
        let long = "`a.rs` and [b](https://b.com).\n\n".repeat(400);
        reading(&long, |r| assert!(long.len() - r.settled.0 < 100, "only the end is read again"));
    }

    #[test]
    fn a_link_says_where_it_leads() {
        let mc = crate::theme::colors(true);
        let src = "[AWS](https://aws.amazon.com/jitter/) says so. [A whole sentence that carries on for a while](https://docs.rs/tokio-retry) does too, and `fetch.rs`.";
        let links =
            Links::of(src, &Pages::of(&web()), &Files::of(&[call("Read", "/w/fetch.rs", "")], Some("/w")), None, &mc);
        assert_eq!(
            links.help("https://aws.amazon.com/jitter/").as_deref(),
            Some("Backoff And Jitter\naws.amazon.com\nFull jitter finishes with the least work.")
        );
        assert_eq!(links.help("fetch.rs").as_deref(), Some("Open fetch.rs"));
        assert_eq!(links.chips(src).len(), 1);
        assert!(Links::of("Plain words and `code`.", &Pages::default(), &Files::default(), None, &mc).0.is_none());
    }

    /// Molly with one of the trail's scenes open.
    fn molly(scene: fn(&mut crate::state::Molly)) -> rune::Runtime<crate::state::Molly> {
        let mut s = crate::tests::hermetic();
        scene(&mut s);
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        rt.set_system_reduced_motion(true);
        rest(&mut rt);
        rt
    }

    fn rest(rt: &mut rune::Runtime<crate::state::Molly>) {
        for _ in 0..4 {
            rt.frame(0.05);
        }
    }

    fn click(rt: &mut rune::Runtime<crate::state::Molly>, key: &str) {
        rt.try_click(key).unwrap_or_else(|e| panic!("{key}: {e:?}"));
        rest(rt);
    }

    #[test]
    fn an_answers_sources_open_inside_molly() {
        assert!(molly(crate::pages::trail_scenes::web).find("msg-5-sources").is_none(), "its links lead to every page");
        let mut rt = molly(crate::pages::trail_scenes::sources);
        rt.state.settings.open_links_in_molly = true;
        click(&mut rt, "msg-5-sources");
        assert!(rt.find("msg-5-source-0").is_none());
        click(&mut rt, "msg-5-sources");
        assert!(rt.find("msg-5-source-1").is_some() && rt.find("msg-5-source-2").is_none(), "one row a page");
        click(&mut rt, "msg-5-source-0");
        assert_eq!(rt.state.rail_tab, crate::state::RailTab::Browser);
        assert!(rt.state.rail.is_open());
        click(&mut rt, "msg-5-sources");
        assert!(rt.find("msg-5-source-0").is_none());
    }

    #[test]
    fn an_answer_without_the_web_lists_no_sources() {
        let rt = molly(crate::pages::trail_scenes::short);
        assert!(rt.find("msg-1-copy").is_some() && rt.find("msg-1-sources").is_none());
    }

    #[test]
    fn a_file_named_in_an_answer_opens_beside_the_chat() {
        let dir = std::env::temp_dir().join(format!("molly-reply-links-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("fetch.rs"), "fn fetch() {}\n").unwrap();
        let mut rt = molly(crate::pages::trail_scenes::short);
        let folder = dir.to_string_lossy().into_owned();
        rt.update(|s, _| {
            let t = &mut s.threads[0];
            t.cwd = Some(folder.clone());
            t.push(call("Read", &format!("{folder}/fetch.rs"), ""));
            t.push(Item::Assistant { text: "It lives in `fetch.rs:1`.".into() });
        });
        rest(&mut rt);
        click(&mut rt, "fetch.rs:1");
        assert_eq!(rt.state.rail_tab, crate::state::RailTab::Files);
        assert_eq!(rt.state.rail_preview.as_ref().map(|p| (p.name.as_str(), p.line)), Some(("fetch.rs", Some(1))));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
