//! Streamer mode: email addresses are blurred wherever Molly shows one, until they're pressed.
//!
//! Every view starts with [`begin`], which keeps what is hidden where drawing can read it. A place
//! that shows words then says which kind it is:
//! - [`words`]: a line on its own (an account), blurred for real and un-blurred by a press;
//! - [`prose`] and [`markdown`]: running text people read and select, hidden in place by paint alone;
//! - [`text`]: words inside something that is itself a button, hidden but not pressable;
//! - [`line`]: a line of a diff or an open file, uncovered for the whole file by its [`file_key`];
//! - [`plain`]: where nothing can be drawn over them (tooltips, toasts, names read aloud).
//!
//! Only the drawing changes. What is stored, sent, copied and searched keeps the real address.
//! While a screen reader is on, [`crate::streamer_said`] keeps it out of what a reply says too.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, hash_map::DefaultHasher};
use std::hash::{BuildHasher, Hash, Hasher, RandomState};
use std::ops::Range;
use std::rc::Rc;

use rune::text::{Link, LinkPaint, Span, TextHighlight};
use rune::{Color, Cursor, Cx, El, Spring, TextStyle, el, row};
use rune_kit::Markdown;
use rune_kit::diff::FileDiff;
use rune_kit::markdown::{Highlight, Rendered, TextLink};

use crate::reply_links::Links;
use crate::state::{ComposerMenuKind, Molly, Overlay, Route};
use crate::streamer_said::Said;
use crate::theme::{self, MollyColors};

/// How soft the hidden words are, in points: past reading, short of a smear.
const BLUR: f32 = 4.5;
/// The blur an address comes out of. It follows the pointer's press, so it's quick.
const REVEAL: Spring = Spring::new(0.24, 0.0);
/// Starts the id of every address in running text, so a press on one is told from a link's.
const ID: &str = "email:";
/// Starts the places inside the model menu: they hide again as it closes.
pub const MENU: &str = "menu";

/// What the person has uncovered, and where. Never saved.
#[derive(Default)]
pub struct Streamer {
    shown: RefCell<HashSet<String>>,
    page: Cell<u64>,
    /// Counts the changes, for what is drawn once and kept.
    turn: Cell<u64>,
    /// The files in Changes, and whether the one open in Files, hold an address: looked for once,
    /// as they load.
    pub changed: HashSet<String>,
    pub open_file: bool,
    /// What Git names a part of a changed file after, where that holds an address: the file, the
    /// part and the words. Rune draws those itself, so the diff's own are swapped with the mode.
    pub parts: Vec<(usize, usize, String)>,
    /// Draws as it does with a screen reader on (fixture scenes only).
    pub heard: bool,
}

impl Streamer {
    pub fn flip(&self, id: &str) {
        let mut shown = self.shown.borrow_mut();
        if !shown.remove(id) {
            shown.insert(id.to_owned());
        }
        self.turn.set(self.turn.get() + 1);
    }

    fn forget(&self, gone: impl Fn(&str) -> bool) {
        let mut shown = self.shown.borrow_mut();
        let before = shown.len();
        shown.retain(|id| !gone(id));
        if shown.len() != before {
            self.turn.set(self.turn.get() + 1);
        }
    }
}

/// Streamer mode as the view being drawn has it.
#[derive(Clone)]
struct Now {
    on: bool,
    /// A screen reader is on. What it says keeps the secret too, which costs a second look.
    heard: bool,
    shown: HashSet<String>,
    turn: u64,
    /// No graphics chip: nothing here can blur.
    flat: bool,
    still: bool,
    colors: Option<MollyColors>,
}

thread_local! {
    static NOW: RefCell<Now> = RefCell::new(Now { on: false, heard: false, shown: HashSet::new(), turn: 0, flat: false, still: false, colors: None });
    /// Where the addresses are in the Markdown drawn lately.
    static FOUND: RefCell<HashMap<u64, Rc<Vec<Mark>>>> = RefCell::new(HashMap::new());
    /// The same for a screen reader, whose words change with what has been uncovered.
    static SAID: RefCell<HashMap<u64, Rc<Said>>> = RefCell::new(HashMap::new());
}

/// Reads the mode for the view about to be drawn, and covers everything again once the page it was
/// uncovered on is left.
pub fn begin(s: &Molly, cx: &Cx<Molly>) {
    let on = s.settings.streamer_mode;
    let held = &s.streamer;
    if !on {
        held.forget(|_| true);
    }
    // A chat in its own window leaves the main window's page where it was.
    if cx.window_key().is_none() {
        let mut h = DefaultHasher::new();
        let chats = matches!(s.route, Route::Chat)
            .then(|| s.live_tree().map_or_else(|| s.active_thread.into_iter().collect(), |tree| tree.ids()));
        let settings = if let Route::Settings(section) = s.route { Some(section as u8) } else { None };
        (std::mem::discriminant(&s.route), chats, settings, s.onboarding.step().map(|step| step as u8)).hash(&mut h);
        let page = h.finish();
        if held.page.replace(page) != page {
            held.forget(|_| true);
        }
        if s.overlay != Some(Overlay::ComposerMenu(ComposerMenuKind::Model)) {
            held.forget(|id| id[ID.len()..].starts_with(MENU));
        }
    }
    let heard = on && (cx.a11y_active() || held.heard);
    let (flat, still) = (cx.renderer_kind().is_cpu(), cx.is_reduced_motion());
    let colors = Some(theme::colors(s.is_dark(cx.system_dark())));
    NOW.with_borrow_mut(|now| {
        let shown = held.shown.borrow();
        if now.shown != *shown {
            now.shown.clone_from(&shown);
        }
        *now = Now { on, heard, shown: std::mem::take(&mut now.shown), turn: held.turn.get(), flat, still, colors };
    });
}

/// Part of the version of anything that is drawn once and kept.
pub fn stamp() -> u64 {
    NOW.with_borrow(|now| if now.on { now.turn.wrapping_mul(4) + 2 * u64::from(now.heard) + 1 } else { 0 })
}

fn on() -> bool {
    NOW.with_borrow(|now| now.on)
}

pub(crate) fn is_shown(id: &str) -> bool {
    NOW.with_borrow(|now| now.shown.contains(id))
}

/// The id of `address` at `place`: every mention of it there opens and closes as one.
pub(crate) fn id_of(place: &str, address: &str) -> String {
    let mut h = DefaultHasher::new();
    address.to_lowercase().hash(&mut h);
    format!("{ID}{place}:{:x}", h.finish())
}

// ── Finding addresses ──

/// Characters an address holds before its `@`.
fn in_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-')
}

/// Endings that look like a domain's but are a file's or a system unit's (`icon@2x.png`).
const NOT_DOMAINS: &[&str] = &[
    "avif", "bmp", "css", "exe", "gif", "heic", "html", "ico", "jpeg", "jpg", "js", "json", "jsx", "less", "lock",
    "map", "mjs", "mount", "mp3", "mp4", "pdf", "png", "scss", "service", "slice", "socket", "svg", "swift", "target",
    "tgz", "timer", "toml", "ts", "tsx", "txt", "vue", "webm", "webp", "xml", "yaml", "yml",
];
/// Endings an address is sure of, for telling it from the name of a file that follows it.
const COMMON: &[&str] = &["app", "co", "com", "dev", "edu", "gov", "io", "me", "net", "org"];
/// Names before an `@` that are never a person's: a Git server's user, and labels in code.
const NOT_PEOPLE: &[&str] = &["break", "continue", "git", "hg", "return", "super", "svn", "this"];
/// Commands that take `user@host` as where to go.
const REACH: &[&str] = &["autossh", "mosh", "sftp", "ssh", "ssh-copy-id", "sshfs"];

/// The email addresses in `s`, in order. What only looks like one is left alone: Git remotes,
/// npm scopes and versions, handles, decorators, `ssh user@host`, and a link's own sign-in.
pub fn find(s: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (at, mark) in signs(s) {
        if let Some(found) = around(s, at, mark).filter(|r| out.iter().all(|o| o.end <= r.start || r.end <= o.start)) {
            out.push(found);
        }
    }
    out.sort_unstable_by_key(|r| r.start);
    out
}

/// Where every `@` is and how many bytes it takes, as itself or as a link writes it.
fn signs(s: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let link = if s.contains('%') { s } else { "" };
    s.match_indices('@').map(|(i, _)| (i, 1)).chain(link.match_indices("%40").map(|(i, _)| (i, 3)))
}

/// The addresses in words still arriving: one at the very end is hidden from its `@` on, not from
/// when it's whole.
fn find_arriving(s: &str) -> Vec<Range<usize>> {
    let mut out = find(s);
    let from = s.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    if let Some(at) = s[from..].rfind('@').map(|i| from + i)
        && out.last().is_none_or(|r| r.end <= at)
    {
        let start = at - s[..at].chars().rev().take_while(|c| in_name(*c)).map(char::len_utf8).sum::<usize>();
        let host = &s[at + 1..];
        let whole = host.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-'))
            && !host.starts_with(|c: char| c.is_ascii_digit());
        if start < at && whole && !NOT_PEOPLE.contains(&&s[start..at]) && !reaches(&s[..start]) {
            out.push(start..s.len());
        }
    }
    out
}

fn around(s: &str, at: usize, mark: usize) -> Option<Range<usize>> {
    let (before, after) = (&s[..at], &s[at + mark..]);
    let name = &before[before.char_indices().rev().take_while(|(_, c)| in_name(*c)).last()?.0..];
    // In a link's query a name follows whatever was encoded before it.
    let name =
        name.rsplit_once("%3D").or(name.rsplit_once("%3d")).or(name.rsplit_once("%20")).map_or(name, |(_, name)| name);
    let name = name.trim_start_matches(['.', '%', '+', '-']);
    let start = at - name.len();
    if name.is_empty() || name.ends_with('.') || NOT_PEOPLE.contains(&name) {
        return None;
    }

    let host = &after[..after.find(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '-'))).unwrap_or(after.len())];
    let host = host.trim_end_matches(['.', '-']);
    // A preview can stop inside one: what's left of it still says whose it is.
    if s[at + mark + host.len()..].starts_with('…')
        && !host.starts_with(|c: char| c.is_ascii_digit())
        && !reaches(&s[..start])
    {
        return Some(start..at + mark + host.len());
    }
    let host = belongs_to(host);
    let labels: Vec<&str> = host.split('.').collect();
    let last = labels.last()?;
    let ending = last.len() >= 2 && (last.chars().all(char::is_alphabetic) || last.starts_with("xn--"));
    if labels.len() < 2 || !ending || labels.iter().any(|l| l.is_empty() || l.starts_with('-') || l.ends_with('-')) {
        return None;
    }
    if NOT_DOMAINS.contains(&last.to_ascii_lowercase().as_str()) || is_version(&labels) {
        return None;
    }

    // `@person@server` is a handle, and `a://user:key@host` signs in to a server.
    let lead = s[..start].chars().next_back();
    if lead == Some('@') {
        return None;
    }
    let token = s[..start]
        .rfind(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '(' | '['))
        .map_or(0, |i| i + 1);
    if let Some(slashes) = s[token..start].find("://")
        && !s[token + slashes + 3..start].contains(['/', '?', '#'])
    {
        return None;
    }

    let end = at + mark + host.len();
    let mut rest = s[end..].chars();
    match rest.next() {
        // `call@thing.method()`, and one more `@` makes it neither.
        Some('(' | '@') => return None,
        // `user@host:path` and `user@host:22` name a place on a server.
        Some(':') => {
            let path = s[end + 1..].split(char::is_whitespace).next().unwrap_or_default();
            let port = path.trim_end_matches(|c: char| !c.is_ascii_digit());
            if path.starts_with(['~', '.', '/'])
                || path.contains('/')
                || !port.is_empty() && port.chars().all(|c| c.is_ascii_digit())
            {
                return None;
            }
        }
        _ => {}
    }
    (!reaches(&s[..start])).then_some(start..end)
}

/// The `example.com` of `ada@example.com.json` and `ada@example.com-2024.old.json`: files that
/// belong to an address.
fn belongs_to(host: &str) -> &str {
    let last = host.rsplit('.').next().unwrap_or_default();
    if last.starts_with("xn--")
        || last.chars().all(char::is_alphabetic) && !NOT_DOMAINS.contains(&last.to_ascii_lowercase().as_str())
    {
        return host;
    }
    host.match_indices('.')
        .find_map(|(dot, _)| {
            let label = host[dot + 1..].split(['.', '-']).next()?;
            COMMON.contains(&label.to_ascii_lowercase().as_str()).then(|| &host[..dot + 1 + label.len()])
        })
        .unwrap_or(host)
}

/// `1.2.3`, `v4.x`, `2x.png`: what follows the `@` of a package or a picture, not of a person.
fn is_version(labels: &[&str]) -> bool {
    let number = |l: &str| l.trim_start_matches(['v', 'V']).starts_with(|c: char| c.is_ascii_digit());
    let first = labels[0].trim_start_matches(['v', 'V']);
    number(labels[0]) && (number(labels[1]) || matches!(first, "1x" | "2x" | "3x" | "4x"))
}

/// Whether the words before an address send a shell to it: `ssh -p 22 ada@example.com`.
fn reaches(before: &str) -> bool {
    let line = &before[before.rfind('\n').map_or(0, |i| i + 1)..];
    let mut words = line.split_whitespace().rev().peekable();
    while let Some(word) = words.next() {
        let word = word.trim_start_matches(['`', '"', '\'', '(', '$']);
        if REACH.contains(&word.rsplit('/').next().unwrap_or(word)) {
            return true;
        }
        if word.starts_with('-') || words.peek().is_some_and(|w| w.starts_with('-') && w.len() == 2) {
            continue;
        }
        return false;
    }
    false
}

/// `s` with every address said rather than shown, for where nothing can be drawn over it.
pub fn plain(s: &str) -> Cow<'_, str> {
    if on() { masked(s) } else { s.into() }
}

/// The name read aloud for something that shows `said` as [`words`] at `place`: an address
/// uncovered there is said there.
pub fn spoken<'a>(place: &str, said: &'a str) -> Cow<'a, str> {
    if is_hidden(place, said) { plain(said) } else { said.into() }
}

/// An account's name for a tooltip or a name read aloud. One that's only an address goes by its
/// number, as its mark does, so two of them still read apart.
pub fn account(name: &str, number: usize) -> Cow<'_, str> {
    if hides(name) && find(name)[0] == (0..name.len()) { format!("Account {number}").into() } else { plain(name) }
}

/// `s` with its addresses said rather than shown, whatever the mode is.
pub fn masked(s: &str) -> Cow<'_, str> {
    if !maybe(s) {
        return s.into();
    }
    let found = find(s);
    if found.is_empty() {
        return s.into();
    }
    let (mut out, mut from) = (String::with_capacity(s.len()), 0);
    for r in found {
        out.push_str(&s[from..r.start]);
        // It opens a sentence, or sits in one.
        out.push_str(if out.trim().is_empty() { "Hidden email" } else { "hidden email" });
        from = r.end;
    }
    out.push_str(&s[from..]);
    out.into()
}

/// A cheap look before a real one: most words hold no address.
fn maybe(s: &str) -> bool {
    s.contains('@') || s.contains('%') && s.contains("%40")
}

/// The same for Markdown, which can spell the `@` as HTML does.
fn maybe_drawn(src: &str) -> bool {
    maybe(src) || src.contains("&#") || src.contains("&commat;")
}

/// Whether streamer mode hides something in `s`.
pub fn hides(s: &str) -> bool {
    on() && holds(s)
}

/// Whether there is an address in `s`, whatever the mode is.
pub fn holds(s: &str) -> bool {
    signs(s).any(|(at, mark)| around(s, at, mark).is_some())
}

/// Whether a line of `file` holds an address.
pub fn in_file(file: &FileDiff) -> bool {
    file.hunks.iter().flat_map(|h| &h.lines).any(|l| holds(&l.text))
}

/// Whether a changed file holds an address, in its lines or in its own name.
pub fn in_change(file: &FileDiff) -> bool {
    in_file(file) || [&file.old_path, &file.new_path].into_iter().flatten().any(|path| holds(path))
}

/// The words Git puts after a hunk's `@@` that hold an address, for [`Streamer::parts`].
pub fn parts(files: &[FileDiff]) -> Vec<(usize, usize, String)> {
    files
        .iter()
        .enumerate()
        .flat_map(|(file, f)| f.hunks.iter().enumerate().map(move |(part, h)| (file, part, &h.section)))
        .filter(|(.., said)| holds(said))
        .map(|(file, part, said)| (file, part, said.clone()))
        .collect()
}

/// Leaves the addresses out of those words, or puts them back.
pub fn name_parts(files: &mut [FileDiff], parts: &[(usize, usize, String)], hidden: bool) {
    for (file, part, said) in parts {
        let Some(hunk) = files.get_mut(*file).and_then(|f| f.hunks.get_mut(*part)) else { continue };
        hunk.section = if hidden { masked(said).into_owned() } else { said.clone() };
    }
}

/// Chance that comes out the same each time for one address, so nothing moves between two frames.
/// Its own for each launch, so a guess can't be checked against a picture.
struct Dice(u64);

impl Dice {
    fn new(address: &str) -> Self {
        static SALT: std::sync::LazyLock<RandomState> = std::sync::LazyLock::new(RandomState::new);
        Self(SALT.hash_one(address) | 1)
    }

    /// Up to `n`, not including it.
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// Whether an address in `said` is still covered at `place`.
pub fn is_hidden(place: &str, said: &str) -> bool {
    on() && maybe(said) && find(said).into_iter().any(|r| !is_shown(&id_of(place, &said[r])))
}

/// Other letters in `address`'s place: as wide in all, but neither its letters nor where its wide
/// and thin ones were, so what's under the blur keeps its shape and gives nothing away.
fn stand_in(address: &str) -> String {
    const WIDTHS: [&[u8]; 4] = [b"iljtfr", b"acesvxz", b"bdghnopqu", b"mw"];
    let mut roll = Dice::new(address);
    let fixed = |c: char| matches!(c, '@' | '.');
    let mut letters: Vec<char> = address
        .chars()
        .filter(|c| !fixed(*c))
        .map(|c| {
            let low = c.to_ascii_lowercase() as u32;
            let set = WIDTHS.iter().find(|set| set.iter().any(|b| u32::from(*b) == low)).unwrap_or(&WIDTHS[1]);
            let letter = char::from(set[roll.next(set.len())]);
            if c.is_uppercase() { letter.to_ascii_uppercase() } else { letter }
        })
        .collect();
    for i in (1..letters.len()).rev() {
        letters.swap(i, roll.next(i + 1));
    }
    address.chars().map(|c| if fixed(c) { c } else { letters.pop().unwrap_or(c) }).collect()
}

// ── A line of its own ──

/// One line of words, any address in it blurred until it's pressed. `place` names where it is, so
/// the same address elsewhere stays hidden. Inside a row that is a button itself, a press on the
/// address uncovers it and never reaches the row.
pub fn words(place: &str, said: &str, font: TextStyle, ink: Color) -> El {
    let part = |words: &str| rune::text(words.to_owned()).font(font).color(ink);
    if !hides(said) {
        return part(said).truncate_fade();
    }
    let (mut line, mut from) = (row().min_w(0.0).shrink(), 0);
    for r in find(said) {
        if from < r.start {
            line = line.child(part(&said[from..r.start]).shrink_by(0.0));
        }
        line = line.child(address(place, &said[r.clone()], font, ink));
        from = r.end;
    }
    if from < said.len() {
        // A closing bracket or a full stop stays whole; longer words give way with the address.
        let rest = &said[from..];
        line = line.child(part(rest).truncate_fade().min_w(0.0).shrink_by(if rest.chars().count() > 2 {
            1.0
        } else {
            0.0
        }));
    }
    line
}

fn address(place: &str, address: &str, font: TextStyle, ink: Color) -> El {
    let Now { flat, still, colors, .. } = NOW.with_borrow(|now| Now { shown: HashSet::new(), ..*now });
    let mc = colors.unwrap_or_else(|| theme::colors(true));
    let id = id_of(place, address);
    let open = is_shown(&id);
    let ease = if still { Spring::NONE } else { REVEAL };
    let line = |words: String| rune::text(words).font(font).color(ink).truncate_fade().min_w(0.0);
    let fade = |e: El, seen: bool| e.opacity(if seen { 1.0 } else { 0.0 }).opacity_motion(ease);
    // The real words keep their place, but are drawn only once they're asked for.
    let real =
        fade(line(address.to_owned()).shrink(), open).blur(if open || flat { 0.0 } else { BLUR }).blur_motion(ease);
    let cover = if flat {
        let other = stand_in(address);
        let all = 0..other.len();
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).clip_x().child(covered(
            rune::text(other.clone()).font(font).nowrap(),
            &other,
            all,
            false,
        ))
    } else {
        // Cut where the real words end, under the blur, so its edge is as soft as the rest.
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .blur(BLUR)
            .child(el().w_full().clip_x().child(rune::text(stand_in(address)).font(font).color(ink).nowrap()))
    };
    // The target reaches past the words without moving what's around them.
    const REACH: f32 = 0.5 * theme::GUTTER;
    // Its ring keeps to the words' own line, clear of a name right above it.
    let ring = el().pin(Some(0.0), Some(REACH), Some(0.0), Some(REACH)).radius(theme::RADIUS_MARK).focus_ring_for(
        id.clone(),
        2.0,
        -2.0,
        mc.focus_edge,
    );
    row()
        .key(id.clone())
        .role("button")
        .label(if open { address.to_owned() } else { "Hidden email".to_owned() })
        .help(if open { "Hide email" } else { "Show email" })
        .focusable(true)
        .keyboard_focus_only()
        .press_on_return()
        .no_focus_ring()
        .cursor(Cursor::Pointer)
        .min_w(0.0)
        .shrink()
        .px(REACH)
        .mx(-REACH)
        .py(REACH)
        .my(-REACH)
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| s.streamer.flip(&id))
        .child(el().min_w(0.0).shrink().a11y_hidden().child(real).child(fade(cover, !open)))
        .child(ring)
}

// ── Running text ──

/// One translucent layer over some of an address: which of it, how far past the letters it goes
/// across, and up and down.
struct Layer {
    over: Range<usize>,
    pad: f32,
    vpad: f32,
}

/// Each a little past the last, so an edge fades instead of stopping.
const FEATHER: [[f32; 2]; 5] = [[-4.0, 0.0], [-2.0, 0.0], [0.0, 0.5], [2.0, 1.0], [4.0, 1.5]];
/// Round, whatever the size of the words.
const ROUND: f32 = 14.0;

/// Covering many addresses in one text, each gets a plainer cover: every letter drawn asks every
/// layer.
const RICH: usize = 12;

/// Hides an address by paint alone. Its letters aren't drawn; in their place thin round layers over
/// a letter or two each pile up into something uneven and soft at its edges, as blurred words are.
/// Where they sit comes from chance, not from the letters.
fn cover(address: &str, many: bool) -> Vec<Layer> {
    let mut out = Vec::new();
    let mut roll = Dice::new(address);
    let ends: Vec<usize> = address.char_indices().map(|(i, _)| i).chain([address.len()]).collect();
    let last = ends.len() - 1;
    for _ in 0..if many { 0 } else { 2 } {
        let mut at = 0;
        while at < last {
            let to = (at + 2 + roll.next(4)).min(last);
            let wide = roll.next(3) as f32;
            out.extend(FEATHER.map(|[pad, vpad]| Layer { over: ends[at]..ends[to], pad: pad + wide, vpad }));
            at = to + roll.next(2);
        }
    }
    // Over all of it, so no letter is left out.
    out.extend(FEATHER.map(|[pad, vpad]| Layer { over: 0..address.len(), pad, vpad }));
    if many {
        out.extend(FEATHER.map(|[pad, vpad]| Layer { over: 0..address.len(), pad: pad + 1.0, vpad }));
    }
    out
}

fn veil() -> [Color; 2] {
    NOW.with_borrow(|now| now.colors).map_or([Color::TRANSPARENT; 2], |mc| [mc.veil, mc.transparent])
}

/// Words like [`rune::text`], any address in them covered: for words inside something that is
/// itself a button, such as a chat's title.
pub fn text(said: impl Into<String>) -> El {
    let said = said.into();
    let found = if on() && maybe(&said) { find(&said) } else { Vec::new() };
    let many = found.len() > RICH;
    let covers: Vec<(String, Range<usize>)> = found.into_iter().map(|r| (said[r.clone()].to_owned(), r)).collect();
    covers.into_iter().fold(rune::text(said), |e, (address, range)| covered(e, &address, range, many))
}

/// `e`, a text that shows `said`, fading out where it's cut. A cover can't fade letter by letter as
/// words do, so it ends round instead.
pub fn fade(e: El, said: &str) -> El {
    if hides(said) { e.truncate() } else { e.truncate_fade() }
}

/// [`text`] on one line, fading out where there's no more room.
pub fn one_line(said: impl Into<String>) -> El {
    let said = said.into();
    fade(text(said.clone()), &said)
}

/// Covers the address at `range` of a text. Nothing is measured again, so it wraps, selects and
/// copies as before.
fn covered(e: El, address: &str, range: Range<usize>, many: bool) -> El {
    e.text_highlights(paint(address, range.start, many)).a11y_replace(range, "hidden email")
}

/// The cover of an address that starts at `at`, as a text draws it.
fn paint(address: &str, at: usize, many: bool) -> impl Iterator<Item = TextHighlight> {
    let [veil, clear] = veil();
    cover(address, many).into_iter().map(move |l| {
        TextHighlight::new(at + l.over.start..at + l.over.end, veil).color(clear).pad(l.pad).vpad(l.vpad).radius(ROUND)
    })
}

/// The covers of a line of code that Rune's own diff view draws, in a diff or an open file. The
/// words there select, so what `place` (the file) hides opens as one, with its [`file_key`].
pub fn line(place: &str, said: &str) -> Vec<TextHighlight> {
    if !hides(said) || file_shown(place) {
        return Vec::new();
    }
    let found = find(said);
    let many = found.len() > RICH;
    found.into_iter().flat_map(|r| paint(&said[r.clone()], r.start, many)).collect()
}

/// The key that uncovers the addresses in all of a file at once.
pub fn file_key(key: &str, place: &str) -> Option<El> {
    if on() { eye(key.to_owned(), vec![file_id(place)]) } else { None }
}

/// Whether [`file_key`] has uncovered what `place` holds.
pub fn file_shown(place: &str) -> bool {
    is_shown(&file_id(place))
}

/// Words about a file, such as its path, uncovered along with what's in it.
pub fn file_words(place: &str, said: &str) -> El {
    if file_shown(place) { rune::text(said.to_owned()) } else { text(said) }
}

/// The same words where nothing can be drawn over them.
pub fn file_plain<'a>(place: &str, said: &'a str) -> Cow<'a, str> {
    if file_shown(place) { said.into() } else { plain(said) }
}

fn file_id(place: &str) -> String {
    format!("{ID}file:{place}")
}

/// An eye that opens and closes `ids` together, where the words themselves can't be pressed.
fn eye(key: String, ids: Vec<String>) -> Option<El> {
    let mc = NOW.with_borrow(|now| now.colors)?;
    let open = ids.iter().all(|id| is_shown(id));
    let label = if open { "Hide emails" } else { "Show emails" };
    Some(
        row()
            .key(key)
            .role("button")
            .label(label)
            .help(label)
            .focusable(true)
            .press_on_return()
            .size(28.0, 28.0)
            .radius(theme::RADIUS_MARK)
            .center()
            .hover(mc.hover)
            .press(mc.press)
            .on_press(move |s: &mut Molly| {
                for id in ids.iter().filter(|id| is_shown(id) == open) {
                    s.streamer.flip(id);
                }
            })
            .child(
                rune::icon(if open { &crate::icons::EYE_OFF } else { &crate::icons::EYE }, theme::ICON_ROW)
                    .color(mc.text_muted),
            ),
    )
}

/// Any address in `e`, a text that shows `said`, hidden until it's pressed.
pub fn prose(e: El, place: &str, said: &str) -> El {
    if !on() || !maybe(said) {
        return e;
    }
    let found = find(said);
    if found.is_empty() {
        return e;
    }
    let quiet = NOW.with_borrow(|now| now.colors).map(|mc| mc.hover).unwrap_or(Color::TRANSPARENT);
    let many = found.len() > RICH;
    found
        .into_iter()
        .fold(e, |e, range| {
            let address = &said[range.clone()];
            let id = id_of(place, address);
            let open = is_shown(&id);
            let link = Link::new(range.clone(), id)
                .role("button")
                .hover(LinkPaint::new().bg(quiet))
                .label(if open { address } else { "Hidden email" })
                .help(if open { "Hide email" } else { "Show email" });
            let e = e.link(link);
            if open { e } else { covered(e, address, range, many) }
        })
        .link_menu(false)
        .on_link(|s: &mut Molly, id, _| s.streamer.flip(id))
}

/// An address in a Markdown source.
pub(crate) struct Mark {
    pub address: String,
    /// The source it was written as, in pieces where marks cut it.
    pub written: Vec<Range<usize>>,
    /// Its cover, over that source.
    layers: Vec<(Vec<Range<usize>>, Layer)>,
}

/// The addresses `src` shows once it's drawn, wherever its marks cut them.
pub(crate) fn marks(src: &str, arriving: bool) -> Rc<Vec<Mark>> {
    let mut h = DefaultHasher::new();
    (src, arriving).hash(&mut h);
    kept(&FOUND, h.finish(), || {
        let drawn = Rendered::new(src);
        let blocks = drawn.texts().count();
        let last = blocks.saturating_sub(1);
        let found_in: Vec<(usize, &str, Range<usize>)> = drawn
            .texts()
            .enumerate()
            .filter(|(_, text)| maybe(text))
            .flat_map(|(block, text)| {
                let here = if arriving && block == last { find_arriving(text) } else { find(text) };
                here.into_iter().map(move |r| (block, text, r))
            })
            .collect();
        let many = found_in.len() > RICH;
        found_in
            .into_iter()
            .map(|(block, text, r)| {
                let address = text[r.clone()].to_owned();
                let layers = cover(&address, many)
                    .into_iter()
                    .map(|l| (drawn.source_ranges(src, block, r.start + l.over.start..r.start + l.over.end), l))
                    .collect();
                Mark { address, written: drawn.source_ranges(src, block, r), layers }
            })
            .collect()
    })
}

/// What `make` gives for `key`, made once while it's drawn again and again.
fn kept<T>(
    of: &'static std::thread::LocalKey<RefCell<HashMap<u64, Rc<T>>>>,
    key: u64,
    make: impl FnOnce() -> T,
) -> Rc<T> {
    if let Some(hit) = of.with_borrow(|all| all.get(&key).cloned()) {
        return hit;
    }
    let made = Rc::new(make());
    of.with_borrow_mut(|all| {
        if all.len() > 64 {
            all.clear();
        }
        all.insert(key, made.clone());
    });
    made
}

/// The addresses a reply shows, for what presses do in it.
#[derive(Clone, Default)]
pub struct Veil {
    place: String,
    marks: Rc<Vec<Mark>>,
    /// The words standing in for them, while a screen reader is on.
    said: Rc<Said>,
    /// What its diagrams hold.
    diagrams: Vec<String>,
}

impl Veil {
    /// Nothing to hide here.
    pub fn is_empty(&self) -> bool {
        self.marks.is_empty() && self.diagrams.is_empty()
    }

    /// What [`Self::press`] goes by, for words kept with the handler they had.
    pub fn key(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.place.hash(&mut h);
        self.marks.iter().for_each(|m| m.address.hash(&mut h));
        h.finish()
    }

    /// Uncovers or covers the address behind `url`. False for a real link, which then opens.
    pub fn press(&self, s: &Molly, url: &str) -> bool {
        if url.starts_with(ID) {
            s.streamer.flip(url);
            return true;
        }
        // `<ada@example.com>` is a link of its own: it opens once it can be read.
        let Some(id) = self.mail(url).filter(|id| !is_shown(id)) else { return false };
        s.streamer.flip(&id);
        true
    }

    fn mail(&self, url: &str) -> Option<String> {
        let address = url.strip_prefix("mailto:").unwrap_or(url).split('?').next()?;
        self.marks.iter().any(|m| m.address.eq_ignore_ascii_case(address)).then(|| id_of(&self.place, address))
    }

    /// The key that uncovers what a code block or a diagram holds: its words can't be pressed.
    pub fn code_key(&self, key: String, source: &str) -> Option<El> {
        let ids: Vec<String> = if source.contains(IN_DIAGRAM) && !self.diagrams.is_empty() {
            self.diagrams.clone()
        } else {
            find(source).into_iter().map(|r| id_of(&self.place, &source[r])).collect()
        };
        if ids.is_empty() || !on() { None } else { eye(key, ids) }
    }

    /// `drawn`, the words a code block draws, as they were written.
    pub fn real<'a>(&self, drawn: &'a str) -> Cow<'a, str> {
        self.said.real(drawn)
    }

    /// `e`, the words once they're built, giving the real address to a copy whatever they say.
    pub fn copies(&self, e: El) -> El {
        Said::copies(&self.said, e)
    }
}

/// Markdown that `make` makes of `drawn`, any address in it hidden until it's pressed. Its link
/// handler asks the [`Veil`] first, which also finishes it with [`Veil::copies`]. Where the
/// addresses are is kept with the words, so a reply is looked through once.
///
/// `links` are the rest of its links: an address hidden among them comes first.
pub fn markdown(
    make: impl FnOnce(String) -> Markdown,
    place: &str,
    drawn: &str,
    arriving: bool,
    links: &Links,
) -> (Markdown, Veil) {
    let colors = NOW.with_borrow(|now| now.colors);
    let Some(mc) = colors.filter(|_| on() && maybe_drawn(drawn)) else {
        return (links.on(make(drawn.to_owned()), drawn), Veil::default());
    };
    let (drawn, diagrams) = diagrams(drawn, place, arriving);
    let marks = marks(&drawn, arriving);
    if marks.is_empty() {
        return (
            links.on(make(drawn.clone().into_owned()), &drawn),
            Veil { place: place.to_owned(), diagrams, ..Veil::default() },
        );
    }
    let said = if NOW.with_borrow(|now| now.heard) || in_math(&drawn, &marks) {
        let mut h = DefaultHasher::new();
        (drawn.as_ref(), arriving, place, stamp()).hash(&mut h);
        kept(&SAID, h.finish(), || Said::new(&drawn, place, &marks))
    } else {
        Rc::default()
    };
    let look = |l: &Layer| Highlight::new().bg(mc.veil).fg(mc.transparent).pad(l.pad).vpad(l.vpad).radius(ROUND);
    let source = said.source().map_or(drawn, |source| source.to_owned().into());
    // Rune draws code that is a link without its chip. An address is still code to whoever reads it.
    let mut hidden: Vec<(Vec<Range<usize>>, Highlight)> =
        chips(&source, &said).into_iter().map(|code| (vec![code], code_chip(mc.code_chip))).collect();
    hidden.extend(
        links
            .chips(&source)
            .into_iter()
            .filter(|(code, _)| !hidden.iter().any(|(chip, _)| chip == code))
            .collect::<Vec<_>>(),
    );
    if said.is_empty() {
        hidden.extend(
            marks
                .iter()
                .filter(|m| !is_shown(&id_of(place, &m.address)))
                .flat_map(|m| &m.layers)
                .map(|(source, l)| (source.clone(), look(l))),
        );
    } else {
        let many = said.spots().count() > RICH;
        for (at, words) in said.spots() {
            hidden.extend(
                cover(words, many)
                    .iter()
                    .map(|l| (std::iter::once(at + l.over.start..at + l.over.end).collect(), look(l))),
            );
        }
    }
    let veil = Veil { place: place.to_owned(), marks, said, diagrams };
    let (runs, code, help, style) = (veil.clone(), veil.clone(), veil.clone(), veil.clone());
    let (linked, says) = (links.clone(), links.clone());
    let words = make(source.into_owned())
        .highlights(hidden)
        .text_links((stamp(), place.to_owned()), move |run: &str| {
            let real = if maybe(run) { find(run) } else { Vec::new() };
            runs.said
                .found(run)
                .into_iter()
                .chain(real.into_iter().map(|r| (r.clone(), &run[r])))
                .map(|(r, address)| TextLink::new(r, id_of(&runs.place, address)))
                .collect()
        })
        .code_link(mc.text, move |words| {
            let said = code.said.found(words).first().map(|(_, address)| id_of(&code.place, address));
            said.or_else(|| find(words).first().map(|r| id_of(&code.place, &words[r.clone()])))
                .or_else(|| linked.code(words))
        })
        .link_style(move |url| {
            if url.starts_with(ID) || style.mail(url).is_some_and(|id| !is_shown(&id)) {
                Some((Span::new(0, 0).color(mc.text), LinkPaint::new().bg(mc.hover)))
            } else {
                None
            }
        })
        .link_help(move |url| {
            let id = if url.starts_with(ID) { Some(url.to_owned()) } else { help.mail(url).filter(|id| !is_shown(id)) };
            match id {
                Some(id) => Some(if is_shown(&id) { "Hide email" } else { "Show email" }.to_owned()),
                None => says.help(url),
            }
        });
    (words, veil)
}

/// Whether an address is part of a formula. Its letters are drawn over any cover, so a reply with
/// one says it as it does to a screen reader.
fn in_math(src: &str, marks: &[Mark]) -> bool {
    rune_kit::markdown::math_delimiters(src)
        .iter()
        .any(|[open, close]| marks.iter().flat_map(|m| &m.written).any(|r| open.end <= r.start && r.end <= close.start))
}

/// How far Rune's own chip behind inline code reaches past it, and its corner.
const CHIP_PAD: f32 = 3.5;
const CHIP_RADIUS: f32 = 4.0;

/// The chip behind inline code, for code that Rune draws without one because it's a link.
pub(crate) fn code_chip(fill: Color) -> Highlight {
    Highlight::new().bg(fill).pad(CHIP_PAD).radius(CHIP_RADIUS)
}

/// The inline code in `src` that holds an address.
fn chips(src: &str, said: &Said) -> Vec<Range<usize>> {
    code_ranges(src, |words| holds(words) || !said.found(words).is_empty())
}

/// Where the inline code in `src` that `wanted` picks is written, without its backticks.
pub(crate) fn code_ranges(src: &str, wanted: impl Fn(&str) -> bool) -> Vec<Range<usize>> {
    if !src.contains('`') {
        return Vec::new();
    }
    parsed(src)
        .filter_map(|(event, r)| {
            let pulldown_cmark::Event::Code(words) = event else { return None };
            if !wanted(&words) {
                return None;
            }
            let start = r.start + src[r.clone()].find(words.as_ref())?;
            Some(start..start + words.len())
        })
        .collect()
}

pub(crate) fn parsed(src: &str) -> impl Iterator<Item = (pulldown_cmark::Event<'_>, Range<usize>)> {
    pulldown_cmark::Parser::new_ext(src, crate::activity::PLAIN_MARKDOWN_OPTIONS).into_offset_iter()
}

const IN_DIAGRAM: &str = "hidden email";

/// `src` with the addresses in its diagrams said rather than shown, and their ids: Rune draws a
/// diagram's words itself, so nothing covers them.
fn diagrams<'a>(src: &'a str, place: &str, arriving: bool) -> (Cow<'a, str>, Vec<String>) {
    use pulldown_cmark::{CodeBlockKind, Event, Tag, TagEnd};
    let (mut ids, mut out, mut from) = (Vec::new(), String::new(), 0);
    if !src.contains("mermaid") {
        return (src.into(), ids);
    }
    let mut open: Option<(Range<usize>, String)> = None;
    for (event, r) in parsed(src) {
        match (event, &mut open) {
            (Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(kind))), _)
                if kind.trim_start().starts_with("mermaid") =>
            {
                open = Some((r, String::new()))
            }
            (Event::Text(line), Some((_, code))) => code.push_str(&line),
            (Event::End(TagEnd::CodeBlock), Some(_)) => {
                let Some((block, code)) = open.take().filter(|(_, code)| holds(code)) else { continue };
                // A kind Rune can't draw is code, covered and copied as any other. While it's still
                // being written there's no telling.
                if !arriving && Rendered::new(src).texts().any(|text| text.trim_end() == code.trim_end()) {
                    continue;
                }
                for r in find(&src[block.clone()]) {
                    let id = id_of(place, &src[block.start + r.start..block.start + r.end]);
                    if !is_shown(&id) {
                        out.push_str(&src[from..block.start + r.start]);
                        out.push_str(IN_DIAGRAM);
                        from = block.start + r.end;
                    }
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
            _ => {}
        }
    }
    if from == 0 {
        return (src.into(), ids);
    }
    out.push_str(&src[from..]);
    (out.into(), ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(s: &str) -> Vec<&str> {
        find(s).into_iter().map(|r| &s[r]).collect()
    }

    #[test]
    fn addresses_are_found_wherever_they_sit() {
        assert_eq!(found("ada@example.com"), ["ada@example.com"]);
        assert_eq!(
            found("Signed in as ada.l+work@mail.example.co.uk."),
            ["ada.l+work@mail.example.co.uk"],
            "not the full stop"
        );
        assert_eq!(found("Ada <ada@example.com>, (bob@example.org)"), ["ada@example.com", "bob@example.org"]);
        assert_eq!(found("Work (ada@example.com): paid"), ["ada@example.com"]);
        assert_eq!(found("mailto:ada@example.com"), ["ada@example.com"]);
        assert_eq!(found("https://example.com/in?email=ada@example.com&x=1"), ["ada@example.com"]);
        assert_eq!(found("https://example.com/in?email=ada%40example.com"), ["ada%40example.com"]);
        assert_eq!(found("ada@example.com: hello"), ["ada@example.com"]);
        assert_eq!(found("I set up ssh for ada@example.com"), ["ada@example.com"], "words, not a command");
        assert_eq!(found("git config user.email ada@example.com"), ["ada@example.com"]);
        assert_eq!(found("Invite ada@exam…"), ["ada@exam"], "a preview cut it short");
        assert_eq!(found("Zoë writes zoë@exämple.de"), ["zoë@exämple.de"]);
        assert_eq!(found("Author: Ada <ada@Adas-MacBook.local>"), ["ada@Adas-MacBook.local"]);
        for file in [
            "ada@example.com.json",
            "ada@example.com.2024-01-31.json",
            "ada@example.com-2024.old.json",
            "ada@example.com.exports-2",
        ] {
            assert_eq!(found(&format!("/accounts/{file}")), ["ada@example.com"], "{file}, named after one");
        }
        assert_eq!(
            found("~/Library/CloudStorage/GoogleDrive-ada@example.com/My Drive"),
            ["GoogleDrive-ada@example.com"]
        );
    }

    #[test]
    fn what_only_looks_like_an_address_stays() {
        for s in [
            "git@github.com:org/repo",
            "git@github.com:org/repo.git",
            "git@git…",
            "react@18…",
            "ssh://git@github.com/org/repo",
            "https://ada:key@example.com/repo.git",
            "@types/node",
            "@types/node@20.1.0",
            "react@18.2.0",
            "react@18.0.0-canary.abc",
            "npm i left-pad@1.2.3",
            "actions/checkout@v4.1.x",
            "next@canary",
            "ssh ada@server.example.com",
            "ssh -p 2222 -i key ada@server.example.com",
            "$ /usr/bin/ssh ada@server.example.com",
            "ada@server.example.com:/srv/www",
            "scp x ada@server.example.com:~/x",
            "ada@server.example.com:22",
            "@Component",
            "@ada",
            "@ada@social.example",
            "ada@localhost",
            "icon@2x.png",
            "site@main.min.js",
            "next@14.0.0-dev.3",
            "tool@1.0.dev-3",
            "getty@tty1.service",
            "this@MainActivity.binding",
            "return@list.map",
            "a@b.dot(c)",
            "@",
            "a@",
            "@b.com",
            "ada@.com",
            "ada@example..com",
            "",
        ] {
            assert_eq!(found(s), Vec::<&str>::new(), "{s}");
        }
    }

    #[test]
    fn an_address_is_said_instead_where_it_cant_be_drawn_over() {
        assert_eq!(masked("ada@example.com"), "Hidden email");
        assert_eq!(masked("Now using ada@example.com."), "Now using hidden email.");
        assert_eq!(masked("Claude Code · Work"), "Claude Code · Work");
        assert!(matches!(masked("react@18.2.0"), Cow::Borrowed(_)), "nothing to hide, nothing copied");
        assert_eq!(plain("ada@example.com"), "ada@example.com", "off until a view says it's on");
    }

    #[test]
    fn what_is_under_the_blur_is_not_the_address() {
        let (real, other) = ("Ada.Lovelace@example.com", stand_in("Ada.Lovelace@example.com"));
        assert_eq!(real.chars().count(), other.chars().count());
        assert_eq!(real.find('@'), other.find('@'));
        assert_eq!(other, stand_in(real), "it holds still from one frame to the next");
        let sorted = |s: &str| {
            let mut all: Vec<char> = s.chars().filter(|c| "mw".contains(*c)).collect();
            all.sort_unstable();
            all.len()
        };
        assert_eq!(sorted(real), sorted(&other), "as wide as it was");
        let same = real.chars().zip(other.chars()).filter(|(a, b)| a == b && a.is_alphabetic()).count();
        assert!(same < real.len() / 2, "{other}");
    }

    #[test]
    fn a_reply_finds_addresses_through_its_marks() {
        let src = "Write to **ada**@example.com or `bob@example.com`.\n\n```\nuser.email=cy@example.com\n```\n";
        let all = marks(src, false);
        assert_eq!(
            all.iter().map(|m| m.address.as_str()).collect::<Vec<_>>(),
            ["ada@example.com", "bob@example.com", "cy@example.com"]
        );
        let of =
            |m: &Mark| m.layers.last().unwrap().0.iter().map(|r| &src[r.clone()]).collect::<String>().replace('*', "");
        assert!(
            all.iter().all(|m| of(m) == m.address),
            "every letter of it is covered, whatever is written between them"
        );
    }

    #[test]
    fn an_address_is_found_in_a_reply_however_its_at_is_written() {
        for src in ["Mail ada&#64;example.com.", "Mail ada&#x40;example.com.", "Mail ada&commat;example.com."] {
            assert!(maybe_drawn(src));
            assert_eq!(
                marks(src, false).iter().map(|m| m.address.as_str()).collect::<Vec<_>>(),
                ["ada@example.com"],
                "{src}"
            );
        }
    }

    #[test]
    fn a_formula_says_its_address_rather_than_draw_it() {
        let formula = |src: &str| in_math(src, &marks(src, false));
        assert!(formula("Mail $ada@example.com$.") && formula("Mail \\(ada@example.com\\)."));
        assert!(
            !formula("It is $x = 3$, says ada@example.com.") && !formula("Send $5 to ada@example.com and $10 back.")
        );
    }

    #[test]
    fn an_address_is_hidden_before_it_is_whole() {
        let hidden = |s: &'static str| find_arriving(s).into_iter().map(|r| &s[r]).collect::<Vec<_>>();
        assert_eq!(hidden("Write to ada@"), ["ada@"]);
        assert_eq!(hidden("Write to ada@example.c"), ["ada@example.c"]);
        assert_eq!(hidden("Write to ada@example.com"), ["ada@example.com"]);
        for s in ["Write to ada", "npm i react@18", "Clone git@github", "ssh ada@server", "Use @types", "ada@ example"]
        {
            assert_eq!(hidden(s), Vec::<&str>::new(), "{s}");
        }
    }

    #[test]
    fn a_press_uncovers_one_place_and_a_second_covers_it() {
        let held = Streamer::default();
        let (here, there) = (id_of("providers/claude", "ada@example.com"), id_of("menu/claude", "ada@example.com"));
        assert_ne!(here, there);
        assert_eq!(here, id_of("providers/claude", "Ada@Example.com"));
        held.flip(&here);
        assert!(held.shown.borrow().contains(&here) && !held.shown.borrow().contains(&there));
        held.flip(&here);
        assert!(held.shown.borrow().is_empty());
    }

    fn window(s: Molly) -> rune::Runtime<Molly> {
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 860.0), rune::Env::new(false, 1.0));
        rt.set_system_reduced_motion(true);
        settle(&mut rt);
        rt
    }

    fn settle(rt: &mut rune::Runtime<Molly>) {
        rt.invalidate();
        for _ in 0..4 {
            rt.frame(0.016);
        }
        rt.settle_all();
        rt.frame(0.016);
    }

    fn press(rt: &mut rune::Runtime<Molly>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    fn drawn(rt: &rune::Runtime<Molly>, key: &str) -> rune::ElementInfo {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap_or_else(|| panic!("{key} is drawn"))
    }

    #[test]
    fn it_is_on_for_everyone_until_turned_off() {
        use crate::state::SettingsState;
        assert!(SettingsState::default().streamer_mode);
        let saved = |json: &str| serde_json::from_str::<SettingsState>(json).unwrap().streamer_mode;
        assert!(saved(r#"{"use_24h_time":true}"#), "a workspace from before it");
        assert!(!saved(r#"{"streamer_mode":false}"#));
    }

    #[test]
    fn a_press_on_an_account_shows_it_and_leaves_its_row_alone() {
        let mut s = crate::tests::hermetic();
        crate::pages::model_scenes::account_settings(&mut s);
        let mut rt = window(s);
        let (open, address) = (rt.state.provider_focus, "ada.lovelace@example.com");
        let key = id_of("provider/claude", address);
        let said = |rt: &rune::Runtime<Molly>| rt.accessibility_json().to_string();
        assert!(!said(&rt).contains('@'), "nothing on the page says an address");
        let before = drawn(&rt, &key);
        assert_eq!(before.label.as_deref(), Some("Hidden email"));
        assert!(before.rect[3] >= 24.0, "room to press: {:?}", before.rect);
        press(&mut rt, &key);
        let after = drawn(&rt, &key);
        assert_eq!((after.label.as_deref(), after.rect), (Some(address), before.rect), "it opens in place");
        assert_eq!(rt.state.provider_focus, open, "the row wasn't pressed");
        assert!(drawn(&rt, "provider-chip-claude").label.unwrap().contains(address), "its row says what it shows");
        assert!(!said(&rt).contains("robin.fairweather"), "only the one that was pressed");

        rt.update(|s, _| s.open_settings(crate::state::SettingsSection::General));
        settle(&mut rt);
        rt.update(|s, _| s.open_settings(crate::state::SettingsSection::Providers));
        settle(&mut rt);
        assert!(!said(&rt).contains(address), "leaving the page covers it again");

        rt.update(|s, _| s.settings.streamer_mode = false);
        settle(&mut rt);
        assert!(said(&rt).contains(address));
    }

    #[test]
    fn the_model_menu_covers_its_account_as_it_closes() {
        let mut s = crate::tests::hermetic();
        crate::pages::model_scenes::few(&mut s);
        let mut rt = window(s);
        press(&mut rt, &id_of(&format!("{MENU}/model-provider-codex/3"), "robin.fairweather@example.com"));
        assert_eq!(rt.state.streamer.shown.borrow().len(), 1);
        rt.update(|s, _| s.close_composer_menu());
        settle(&mut rt);
        assert!(rt.state.streamer.shown.borrow().is_empty());
    }

    #[test]
    fn a_diff_opens_with_its_file_key() {
        let mut s = crate::tests::hermetic();
        crate::pages::model_scenes::streamer_changes(&mut s);
        let mut rt = window(s);
        let covered = |rt: &rune::Runtime<Molly>, address: &str| {
            rt.elements().iter().any(|e| e.role == "mark" && e.label.as_deref() == Some(address))
        };
        let key = |rt: &rune::Runtime<Molly>| {
            rt.elements()
                .iter()
                .filter(|e| e.key.as_deref() == Some("changes-emails"))
                .map(|e| e.label.clone().unwrap_or_default())
                .collect::<Vec<_>>()
        };
        assert!(covered(&rt, "ada.lovelace@example.com") && covered(&rt, "robin@example.org"));
        assert_eq!(key(&rt), ["Show emails"], "only the file that holds one has it");
        press(&mut rt, "changes-emails");
        assert!(!covered(&rt, "ada.lovelace@example.com") && !covered(&rt, "robin@example.org"));
        assert_eq!(key(&rt), ["Hide emails"]);
        assert!(covered(&rt, "ada@example.com"), "the branch is hidden on its own");
        press(&mut rt, "changes-emails");
        assert!(covered(&rt, "robin@example.org"));
    }

    #[test]
    fn a_changed_file_named_after_an_address_opens_with_its_key() {
        let mut s = crate::tests::hermetic();
        crate::pages::model_scenes::streamer_paths(&mut s);
        let mut rt = window(s);
        let said = |rt: &rune::Runtime<Molly>| rt.accessibility_json().to_string();
        let covered = |rt: &rune::Runtime<Molly>, address: &str| {
            rt.elements().iter().any(|e| e.role == "mark" && e.label.as_deref() == Some(address))
        };
        assert!(!said(&rt).contains("@example"), "neither its path nor its summary");
        assert!(covered(&rt, "ada@example.com") && covered(&rt, "robin@example.org"));
        press(&mut rt, "changes-emails");
        assert!(!covered(&rt, "ada@example.com") && covered(&rt, "robin@example.org"), "each file on its own");
        assert!(said(&rt).contains("accounts/ada@example.com.json, 1 added"));
        let folded = rt.state.rail_diffs.collapsed(0);
        press(&mut rt, "toggle");
        assert_ne!(rt.state.rail_diffs.collapsed(0), folded, "its head still folds it");
    }

    #[test]
    fn what_git_names_a_part_after_is_said() {
        let mut file = FileDiff::from_texts("site.toml", "one\n", "two\n");
        file.hunks[0].section = "owner = \"ada@example.com\"".into();
        let mut files = vec![file];
        let said = parts(&files);
        name_parts(&mut files, &said, true);
        assert_eq!(files[0].hunks[0].section, "owner = \"hidden email\"");
        assert!(!in_change(&files[0]));
        name_parts(&mut files, &said, false);
        assert_eq!(files[0].hunks[0].section, "owner = \"ada@example.com\"", "as it was, once the mode is off");
        assert!(in_change(&FileDiff::from_texts("accounts/ada@example.com.json", "one\n", "two\n")));
    }

    #[test]
    fn a_reader_hears_no_address_in_a_reply() {
        fn said(v: &serde_json::Value, out: &mut Vec<String>) {
            match v {
                serde_json::Value::String(s) => out.push(s.clone()),
                serde_json::Value::Array(all) => all.iter().for_each(|v| said(v, out)),
                // Where a link leads is asked for, as a press on it is.
                serde_json::Value::Object(all) => {
                    all.iter().filter(|(k, _)| !matches!(k.as_str(), "url" | "key")).for_each(|(_, v)| said(v, out))
                }
                _ => {}
            }
        }
        let mut s = crate::tests::hermetic();
        crate::pages::model_scenes::streamer_heard(&mut s);
        let mut rt = window(s);
        let heard = |rt: &rune::Runtime<Molly>| {
            let mut out = Vec::new();
            said(&rt.accessibility_json(), &mut out);
            out
        };
        assert_eq!(heard(&rt).into_iter().filter(|s| holds(s)).collect::<Vec<_>>(), Vec::<String>::new());
        let id = id_of("2/msg-1", "ada@example.com");
        rt.update(|s, _| s.streamer.flip(&id));
        settle(&mut rt);
        let now = heard(&rt);
        assert!(
            now.iter().any(|s| s.contains("ada@example.com")) && !now.iter().any(|s| s.contains("robin@example.org")),
            "one that's uncovered is said"
        );
    }

    #[test]
    fn a_diagram_hides_an_address_until_its_key_is_pressed() {
        let mut s = crate::tests::hermetic();
        crate::pages::model_scenes::streamer_shapes(&mut s);
        let mut rt = window(s);
        let drawn = |rt: &rune::Runtime<Molly>, words: &str| {
            rt.elements()
                .iter()
                .filter(|e| e.role == "text" && e.path.contains("diagram") && e.text.as_deref() == Some(words))
                .count()
        };
        assert_eq!((drawn(&rt, "hidden email"), drawn(&rt, "ada@example.com")), (2, 0));
        press(&mut rt, "2/msg-1-diagram-1-emails");
        assert_eq!(
            (drawn(&rt, "hidden email"), drawn(&rt, "ada@example.com"), drawn(&rt, "robin@example.org")),
            (0, 1, 1)
        );
        let code = "```mermaid\nnot a diagram for ada@example.com\n```\n";
        assert!(matches!(diagrams(code, "chat", false).0, Cow::Borrowed(_)), "one that can't be drawn is code");
        assert_eq!(diagrams("```sh\nmail ada@example.com\n```\n\nA mermaid.", "chat", false).1, Vec::<String>::new());
    }

    #[test]
    fn code_that_holds_an_address_keeps_its_chip() {
        let src = "Use `ada@example.com`, not `npm i`.";
        assert_eq!(chips(src, &Said::default()).into_iter().map(|r| &src[r]).collect::<Vec<_>>(), ["ada@example.com"]);
    }

    #[test]
    fn a_chats_own_window_is_named_after_it_without_its_address() {
        use crate::pages::chat::window_title;
        assert_eq!(window_title("Invite ada@example.com", true), "Invite hidden email · Molly");
        assert_eq!(window_title("Invite ada@example.com", false), "Invite ada@example.com · Molly");
    }

    #[test]
    fn a_project_named_after_an_address_never_says_it() {
        let mut s = crate::tests::hermetic();
        s.projects.push(crate::state::Project {
            id: 9,
            name: "Drive of ada@example.com".into(),
            path: "/CloudStorage/GoogleDrive-ada@example.com/site".into(),
        });
        s.active_project = Some(9);
        let rt = window(s);
        assert!(!rt.accessibility_json().to_string().contains("@example"));
        let told: Vec<String> =
            rt.elements().into_iter().filter_map(|e| e.help).filter(|help| help.contains("@example")).collect();
        assert_eq!(told, Vec::<String>::new(), "nor do the tooltips");
    }

    #[test]
    fn a_field_an_agent_filled_in_shows_its_address_once_clicked() {
        use crate::thread::{FieldValue, Item};
        let mut s = crate::tests::hermetic();
        crate::scene_form(&mut s);
        let fields = s.threads[0]
            .items
            .iter_mut()
            .find_map(|i| match i {
                Item::Form { fields, .. } => Some(fields),
                _ => None,
            })
            .unwrap();
        fields[0].default = Some(FieldValue::Text("ada@example.com".into()));
        let mut rt = window(s);
        let field = |rt: &rune::Runtime<Molly>| {
            rt.elements()
                .into_iter()
                .find(|e| e.role == "textbox" && e.path.contains("form-f1") && e.text.is_some())
                .unwrap()
        };
        assert_eq!(field(&rt).text.as_deref(), Some("Hidden email"));
        let [x, y, ..] = field(&rt).rect;
        rt.pointer_down(x + 4.0, y + 4.0);
        rt.pointer_up(x + 4.0, y + 4.0);
        settle(&mut rt);
        assert_eq!(field(&rt).text.as_deref(), Some("ada@example.com"));
    }

    #[test]
    fn a_notice_that_cant_be_blurred_says_hidden_email() {
        let mut s = crate::tests::hermetic();
        s.toast = Some(crate::state::Toast {
            message: "Archived 'Write to ada@example.com'".into(),
            undo: false,
            open_chat: None,
            offer: None,
        });
        let mut rt = window(s);
        let shown =
            |rt: &rune::Runtime<Molly>, words: &str| rt.elements().iter().any(|e| e.text.as_deref() == Some(words));
        assert!(shown(&rt, "Archived 'Write to hidden email'"));
        rt.update(|s, _| s.settings.streamer_mode = false);
        settle(&mut rt);
        assert!(shown(&rt, "Archived 'Write to ada@example.com'"));
    }

    #[test]
    fn a_prompt_keeps_its_place_and_its_words() {
        let mut s = crate::tests::hermetic();
        crate::pages::model_scenes::streamer_chat(&mut s);
        let mut rt = window(s);
        let words = |rt: &rune::Runtime<Molly>| {
            rt.elements()
                .into_iter()
                .find(|e| e.text.as_deref().is_some_and(|t| t.starts_with("Send the invite")))
                .unwrap()
        };
        let hidden = words(&rt);
        assert!(hidden.text.unwrap().contains("ada.lovelace@example.com"), "what is selected and copied is real");
        rt.update(|s, _| s.settings.streamer_mode = false);
        settle(&mut rt);
        assert_eq!(words(&rt).rect, hidden.rect, "hiding moves nothing");
    }
}
