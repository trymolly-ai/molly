//! Which addresses may load, what typed text means, and what's shown of an address.
//!
//! Everything here only looks at text. What it doesn't know, it refuses.

use std::net::{Ipv4Addr, Ipv6Addr};

use crate::files::unseen;

/// What an address is loaded as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// A tab's main frame.
    Page,
    /// A frame inside a page.
    Frame,
    /// Anything else a page loads: a picture, a script, a request, a socket.
    Part,
}

/// Why an address a person asked for doesn't open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// It carries a user name or password. `https://bank.com@evil.com` reads as the bank's.
    Credentials,
    /// It isn't a web page.
    NotWeb,
}

/// The one extension there is: Chromium's own PDF viewer.
const PDF_VIEWER: &str = "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai";

/// Whether a web tab may load this, from wherever the wish came: the person, a script, a redirect.
pub fn may_load(url: &str, place: Place) -> bool {
    let url = url.trim_ascii();
    let Some((scheme, rest)) = url.split_once(':') else { return false };
    let scheme = scheme.to_ascii_lowercase();
    match (&*scheme, place) {
        ("http" | "https", Place::Part) => parse(url).err() != Some(Refusal::NotWeb),
        ("http" | "https", _) => parse(url).is_ok(),
        // A web address in all but its scheme.
        ("ws" | "wss", Place::Part) => parse(&format!("http:{rest}")).err() != Some(Refusal::NotWeb),
        ("about", Place::Page) => is_blank(url),
        ("about", Place::Frame) => is_blank(url) || rest == "srcdoc",
        ("data", Place::Frame | Place::Part) => true,
        ("blob", Place::Frame | Place::Part) => is_web_blob(rest),
        ("chrome-extension", Place::Frame | Place::Part) => {
            url.strip_prefix(PDF_VIEWER).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        }
        // The PDF viewer's buttons and styles. Chromium keeps other pages out of these itself.
        ("chrome" | "chrome-untrusted", Place::Part) => true,
        _ => false,
    }
}

/// Why this can't open as a page of its own, or `None` when it can.
pub fn refusal(url: &str) -> Option<Refusal> {
    let url = url.trim_ascii();
    if is_blank(url) { None } else { parse(url).err() }
}

/// Where a download may come from.
pub fn may_download(url: &str) -> bool {
    let url = url.trim_ascii();
    match url.split_once(':') {
        Some((scheme, _)) if scheme.eq_ignore_ascii_case("data") => true,
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("blob") => is_web_blob(rest),
        _ => parse(url).is_ok(),
    }
}

/// `scheme://host[:port]` as Chromium writes it, without the port its scheme has anyway. Only of a
/// web address, and only when its host is in the letters Chromium gives one (`xn--` for others).
pub fn origin(url: &str) -> Option<String> {
    let web = parse(url.trim_ascii()).ok()?;
    let scheme = if web.secure { "https" } else { "http" };
    web.host.is_ascii().then(|| format!("{scheme}://{}", web.shown()))
}

/// Whether nobody in between can change what this origin sends, so it may ask for permissions.
pub fn secure(origin: &str) -> bool {
    parse(origin.trim_ascii()).is_ok_and(|web| web.secure || is_this_computer(&web.host))
}

/// The host, and the port if it's unusual, for the person to judge who asks. A long one loses its
/// start: the end is what says whose it is. Empty when it isn't a web address.
pub fn site(url_or_origin: &str) -> String {
    const LONGEST: usize = 64;
    let Some(origin) = origin(url_or_origin) else { return String::new() };
    let host = origin.split_once("://").map_or("", |(_, host)| host);
    if host.len() <= LONGEST { host.to_owned() } else { format!("…{}", &host[host.len() - (LONGEST - 1)..]) }
}

/// The address for what the person typed: an address stays or gets its scheme, anything else is
/// searched for. An address that won't open stays as it is, so that it's refused: searching for it
/// would send what's in it to a search engine. Typing the answer again gives the same answer.
pub fn typed(text: &str) -> String {
    const NEVER_SEARCHED: [&str; 16] = [
        "about",
        "data",
        "javascript",
        "vbscript",
        "blob",
        "filesystem",
        "file",
        "mailto",
        "tel",
        "view-source",
        "chrome",
        "chrome-extension",
        "chrome-untrusted",
        "devtools",
        "ws",
        "wss",
    ];
    let text = text.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("about:blank") {
        return "about:blank".into();
    }
    let spaced = text.contains(char::is_whitespace);
    if let Some((scheme, rest)) = text.split_once(':') {
        let known = NEVER_SEARCHED.iter().any(|s| scheme.eq_ignore_ascii_case(s));
        // A file's path with a space in it is still nobody else's business.
        let path = scheme.eq_ignore_ascii_case("file") && rest.starts_with(['/', '\\']);
        if known && !spaced || path {
            return text.into();
        }
        if let Some(rest) = rest.strip_prefix("//").filter(|_| is_scheme(scheme)) {
            // One with `@` may hold a password.
            let kept = authority(rest).contains('@') || host_and_port(authority(rest)).is_some();
            return if kept { text.into() } else { search(text) };
        }
    }
    if spaced {
        return search(text);
    }
    if let Some(rest) = text.strip_prefix(':') {
        return match port(authority(rest)) {
            Some(1..) => format!("http://localhost{text}"),
            _ => search(text),
        };
    }
    let authority = authority(text);
    // An `@` here makes it an e-mail address, which has no valid host.
    let Some((host, port)) = host_and_port(authority) else { return search(text) };
    // As it was typed: a lone number is also a host, but nobody means that.
    let name = authority.trim_end_matches(':');
    let dotted = name.contains('.') && !name.starts_with('.') && !name.ends_with('.') && !name.contains("..");
    if !(dotted || port.is_some() || host.starts_with('[') || host.eq_ignore_ascii_case("localhost")) {
        return search(text);
    }
    let scheme = if is_this_computer(&host) { "http" } else { "https" };
    format!("{scheme}://{text}")
}

/// Whether a link for another app may be offered to the person. Only apps known to take links
/// from strangers, and only links that can't slip an option or a file into the app's command line.
pub fn app_link(url: &str) -> bool {
    const APPS: [&str; 24] = [
        "mailto",
        "tel",
        "sms",
        "facetime",
        "slack",
        "msteams",
        "zoommtg",
        "zoomus",
        "discord",
        "spotify",
        "figma",
        "linear",
        "notion",
        "obsidian",
        "tg",
        "whatsapp",
        "x-github-client",
        "github-windows",
        "github-mac",
        "vscode",
        "vscode-insiders",
        "cursor",
        "zed",
        "jetbrains",
    ];
    if url.len() > 200 || !url.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b)) {
        return false;
    }
    let Some(plain) = percent_decoded(url) else { return false };
    if plain.iter().any(u8::is_ascii_control) {
        return false;
    }
    let Some((scheme, rest)) = url.split_once(':') else { return false };
    let scheme = scheme.to_ascii_lowercase();
    if !APPS.contains(&&*scheme) || rest.starts_with('-') {
        return false;
    }
    if rest.strip_prefix("//").is_some_and(|rest| authority(rest).contains('@')) {
        return false;
    }
    scheme != "mailto" || is_plain_mail(rest)
}

/// Whether what follows `mailto:` only writes a message. Some mail apps would attach a file of the
/// person's if the link says so.
fn is_plain_mail(mail: &str) -> bool {
    let text = |part: &str| String::from_utf8(percent_decoded(part)?).ok();
    let hidden =
        |c: char| c.is_control() || unseen(c) || matches!(c, '\u{180e}' | '\u{200b}'..='\u{200d}' | '\u{2060}');
    let Some(all) = text(mail) else { return false };
    if mail.is_empty() || mail.starts_with("//") || all.contains(hidden) {
        return false;
    }
    // Also where only an app that decodes twice, or splits wrongly, would see it.
    let all = all.to_ascii_lowercase();
    if all.contains("attach=") || all.contains("attachment=") {
        return false;
    }
    let Some((_, query)) = mail.split_once('?') else { return true };
    query.split(['&', ';']).all(|field| {
        let key = text(field.split_once('=').map_or(field, |(key, _)| key));
        key.is_some_and(|key| {
            ["to", "cc", "bcc", "subject", "body"].iter().any(|known| key.eq_ignore_ascii_case(known))
        })
    })
}

/// The bytes behind the percent codes, or `None` when one is malformed.
pub(crate) fn percent_decoded(text: &str) -> Option<Vec<u8>> {
    let digit = |b: Option<u8>| char::from(b?).to_digit(16).map(|d| d as u8);
    let mut bytes = text.bytes();
    let mut plain = Vec::with_capacity(text.len());
    while let Some(b) = bytes.next() {
        plain.push(if b == b'%' { digit(bytes.next())? << 4 | digit(bytes.next())? } else { b });
    }
    Some(plain)
}

/// A web address, taken apart.
struct Web {
    secure: bool,
    /// Written the one way Chromium writes it, but for letters outside ASCII.
    host: String,
    port: Option<u16>,
}

impl Web {
    fn shown(&self) -> String {
        match self.port {
            Some(port) if port != if self.secure { 443 } else { 80 } => format!("{}:{port}", self.host),
            _ => self.host.clone(),
        }
    }
}

/// Stricter than a browser, which repairs an address first: it drops tabs and takes `\` for `/`,
/// so that what's checked and what's loaded could be two different sites.
fn parse(url: &str) -> Result<Web, Refusal> {
    let (scheme, rest) = url.split_once("://").ok_or(Refusal::NotWeb)?;
    let secure = scheme.eq_ignore_ascii_case("https");
    if !secure && !scheme.eq_ignore_ascii_case("http") {
        return Err(Refusal::NotWeb);
    }
    let authority = authority(rest);
    let (user, site) = authority.rsplit_once('@').map_or((None, authority), |(user, site)| (Some(user), site));
    let (host, port) = host_and_port(site).ok_or(Refusal::NotWeb)?;
    match user {
        Some(user) if user.contains(|c: char| c == '\\' || c.is_whitespace() || c.is_control()) => Err(Refusal::NotWeb),
        Some(_) => Err(Refusal::Credentials),
        None => Ok(Web { secure, host, port }),
    }
}

/// What's between `scheme://` and the path.
fn authority(rest: &str) -> &str {
    rest.split(['/', '?', '#']).next().unwrap_or_default()
}

/// Chromium takes `about:blank` with a query or a fragment for the same empty page.
fn is_blank(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else { return false };
    scheme.eq_ignore_ascii_case("about")
        && rest.strip_prefix("blank").is_some_and(|rest| rest.is_empty() || rest.starts_with(['?', '#']))
}

/// Whether a blob, by what follows `blob:`, was made by a web page or by one without an origin.
/// Those of anything else, such as a file, aren't a page's to load.
fn is_web_blob(rest: &str) -> bool {
    rest.starts_with("null/") || parse(rest).is_ok()
}

fn is_scheme(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
}

/// An empty port after the colon is none. `None` when either isn't valid.
fn host_and_port(site: &str) -> Option<(String, Option<u16>)> {
    // The colon after an IPv6 address, or the only one.
    let colon = site.rfind(':').filter(|at| !site[*at..].contains(']'));
    let (host, after) = colon.map_or((site, ""), |at| (&site[..at], &site[at + 1..]));
    let port = if after.is_empty() { None } else { Some(port(after)?) };
    Some((whole_host(host)?, port))
}

fn port(text: &str) -> Option<u16> {
    text.bytes().all(|b| b.is_ascii_digit()).then(|| text.parse().ok())?
}

/// The host in small letters, a number written as Chromium does, or `None` when it isn't a host.
fn whole_host(host: &str) -> Option<String> {
    if let Some(v6) = host.strip_prefix('[') {
        let v6: Ipv6Addr = v6.strip_suffix(']')?.parse().ok()?;
        // Chromium has no dotted form for these.
        return Some(match v6.segments() {
            [0, 0, 0, 0, 0, 0xffff, high, low] => format!("[::ffff:{high:x}:{low:x}]"),
            _ => format!("[{v6}]"),
        });
    }
    // Percent codes aren't valid either: `good.com%2F.evil.com` shows one host and means another.
    let fits = |c: char| match c {
        _ if c.is_ascii() => c.is_ascii_alphanumeric() || "-._~!$&'()*+,;=".contains(c),
        _ => !(c.is_whitespace() || c.is_control() || unseen(c)),
    };
    if host.is_empty() || !host.chars().all(fits) {
        return None;
    }
    let last = host.strip_suffix('.').unwrap_or(host).rsplit('.').next()?;
    let hex = last.strip_prefix("0x").or_else(|| last.strip_prefix("0X"));
    let is_number = !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit())
        || hex.is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
    if is_number { Some(ipv4(host)?.to_string()) } else { Some(host.to_lowercase()) }
}

/// An IPv4 address in any of the ways the old C functions read, and Chromium with them: one to four
/// numbers, each decimal, octal or hexadecimal, the last one filling the bytes that are left.
fn ipv4(host: &str) -> Option<Ipv4Addr> {
    let number = |text: &str| {
        let (digits, base) = match text.as_bytes() {
            [b'0', b'x' | b'X', ..] => (&text[2..], 16),
            [b'0', _, ..] => (&text[1..], 8),
            _ => (text, 10),
        };
        if digits.is_empty() && base == 16 {
            return Some(0);
        }
        if !digits.chars().all(|c| c.is_digit(base)) {
            return None;
        }
        u32::from_str_radix(digits, base).ok()
    };
    let parts: Vec<&str> = host.strip_suffix('.').unwrap_or(host).split('.').collect();
    let (last, bytes) = parts.split_last()?;
    if bytes.len() > 3 {
        return None;
    }
    let mut address = u64::from(number(last)?);
    if address >= 1 << (8 * (4 - bytes.len())) {
        return None;
    }
    for (n, byte) in bytes.iter().enumerate() {
        address |= u64::from(number(byte).filter(|byte| *byte < 256)?) << (8 * (3 - n));
    }
    u32::try_from(address).ok().map(Ipv4Addr::from)
}

/// Whether a host, as `whole_host` writes it, is the computer Molly runs on.
fn is_this_computer(host: &str) -> bool {
    if let Some(v6) = host.strip_prefix('[').and_then(|host| host.strip_suffix(']')) {
        return v6
            .parse::<Ipv6Addr>()
            .is_ok_and(|v6| v6.is_loopback() || v6.to_ipv4().is_some_and(|v4| v4.is_loopback()));
    }
    let host = host.trim_end_matches('.');
    host == "localhost" || host.ends_with(".localhost") || host.parse::<Ipv4Addr>().is_ok_and(|v4| v4.is_loopback())
}

fn search(text: &str) -> String {
    let mut url = String::from("https://www.google.com/search?q=");
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            url.push(char::from(b));
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    url
}
