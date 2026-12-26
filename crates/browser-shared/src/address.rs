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
    if is_blank(url) {
        return None;
    }
    if has_password(url) { Some(Refusal::Credentials) } else { parse(url).err() }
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
    /// The mark of the cut, and 63 characters: as many as one name between two dots can have (RFC
    /// 1035), so what someone registered is cut only if it's about that long itself. A whole host
    /// can have 253, which would push the question itself out of a narrow pane.
    const LONGEST: usize = 1 + 63;
    let Some(origin) = origin(url_or_origin) else { return String::new() };
    let host = origin.split_once("://").map_or("", |(_, host)| host);
    if host.len() <= LONGEST { host.to_owned() } else { format!("…{}", &host[host.len() - (LONGEST - 1)..]) }
}

/// The address for what the person typed: an address stays or gets its scheme, anything else is
/// searched for. An address that won't open stays as it is, so that it's refused: searching for it
/// would send what's in it to a search engine. Typing the answer again gives the same answer.
pub fn typed(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("about:blank") {
        return "about:blank".into();
    }
    let spaced = text.contains(char::is_whitespace);
    if let Some((scheme, rest)) = text.split_once(':') {
        // A file's path is nobody else's business, also with a space in it: `file:/a b`, `C:\a b`.
        let names_files = scheme.eq_ignore_ascii_case("file") || is_drive(scheme);
        if names_files && rest.starts_with(['/', '\\']) || !spaced && is_private(scheme) {
            return text.into();
        }
        if let Some(rest) = rest.strip_prefix("//").filter(|_| is_scheme(scheme)) {
            // One with `@` may hold a password, which can have any sign but `/` in it.
            let kept = rest.split('/').next().is_some_and(|site| site.contains('@'));
            let kept = kept || host_and_port(authority(rest)).is_some();
            return if kept { text.into() } else { search(text) };
        }
    }
    if is_path(text) || has_password(text) {
        return text.into();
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

/// Whether an address of this kind says what's only the person's to know, so that a search engine
/// never gets it. Another word before a colon is searched for, as in `std::vec` or `site:a.com`.
fn is_private(scheme: &str) -> bool {
    let scheme = scheme.to_ascii_lowercase();
    match &*scheme {
        // It names a place on this computer.
        "file" | "filesystem" | "blob" => true,
        // Or in the browser, by Chromium's `url_constants.h`. Not all with `chrome-`: that can be
        // the start of a host, `chrome-box:3000`.
        "about" | "view-source" | "devtools" => true,
        "chrome" | "chrome-error" | "chrome-extension" | "chrome-native" | "chrome-untrusted" => true,
        // It holds the thing itself: a page, a picture, a script.
        "data" | "javascript" | "vbscript" => true,
        // It's someone's address or number.
        "mailto" | "tel" | "sms" | "facetime" => true,
        // It's for a program, and often has the key to the server in it.
        "ws" | "wss" => true,
        _ => false,
    }
}

/// Whether the text is a path to a file, as macOS and Linux write one, or to a server's folder. A
/// word alone after the `/` isn't: `/help` is how people write a command, and at the top of a disk
/// are the system's folders, whose names tell nothing.
fn is_path(text: &str) -> bool {
    /// Below these are people's own files, and those of the disks they plug in.
    const PEOPLES: [&str; 6] = ["home", "users", "root", "volumes", "media", "mnt"];
    if let Some(rest) = text.strip_prefix(r"\\").or_else(|| text.strip_prefix("//")) {
        // `\\server\share`. What's in front is a computer's name, so not `\\n and \\t`.
        return rest.split_once(['\\', '/']).is_some_and(|(server, share)| {
            !server.is_empty() && !server.contains(char::is_whitespace) && !share.is_empty() && !share.starts_with('\\')
        });
    }
    if let Some(rest) = text.strip_prefix('~') {
        return rest.len() > 1 && rest.starts_with(['/', '\\']);
    }
    let Some(rest) = text.strip_prefix('/') else { return false };
    let parts: Vec<&str> = rest.split('/').filter(|part| !part.is_empty()).collect();
    let peoples = |part: &&str| PEOPLES.iter().any(|name| part.eq_ignore_ascii_case(name));
    if parts.len() < 2 {
        false
    } else if parts[..parts.len() - 1].iter().take(2).any(peoples) {
        true
    } else {
        // With a space it's more likely about a path, as in `/usr/bin/env: No such file`. Reddit's
        // communities and people are written `/r/rust` and `/u/ana`.
        !text.contains(char::is_whitespace) && !matches!(parts[0], "r" | "u")
    }
}

/// Whether the text is a name, a password and a host, `me:password@site.com`, without `https://`.
/// Not with a space, as in `what does a:b@c mean`.
fn has_password(text: &str) -> bool {
    let Some((user, host)) = text.split('/').next().and_then(|site| site.rsplit_once('@')) else { return false };
    let Some((name, _)) = user.split_once(':') else { return false };
    // It opens by itself: `localhost:3000?for=ana@site.com`.
    if name.is_empty() || host_and_port(authority(text)).is_some() {
        return false;
    }
    // A version isn't a host: `npm:react@18.2.0`.
    let named = host.contains(char::is_alphabetic) || host.starts_with('[') || host.matches('.').count() == 3;
    named && host_and_port(authority(host)).is_some() && !is_private(name) && !text.contains(char::is_whitespace)
}

fn is_drive(text: &str) -> bool {
    matches!(text.as_bytes(), [letter] if letter.is_ascii_alphabetic())
}

/// Whether a link for another app may be offered to the person, who is always asked first. The page
/// wrote it, and it ends up in the command line of an app that may trust what it's given.
pub fn app_link(url: &str) -> bool {
    // Windows cuts a link off after 2,083 characters and opens what's left, which may mean something
    // else. That's 2,048 after its scheme (`INTERNET_MAX_URL_LENGTH`).
    const LONGEST: usize = 2048;
    // Microsoft warns apps of spaces, quotes and `\` in their links, which can start another
    // argument. No address has them, nor the rest of these (RFC 3986).
    let fits = |b: u8| b.is_ascii_graphic() && !br#""\<>^`{|}"#.contains(&b);
    if url.len() > LONGEST || !url.bytes().all(fits) {
        return false;
    }
    let Some((scheme, rest)) = url.split_once(':') else { return false };
    let scheme = scheme.to_ascii_lowercase();
    opens_a_known_app(&scheme)
        && in_every_reading(rest, |rest| {
            let site = rest.strip_prefix(b"//").and_then(|rest| rest.split(|b| b"/?#".contains(b)).next());
            // Not an option for the app, nor one site's name in front of another's.
            !rest.starts_with(b"-")
                && !rest.iter().any(u8::is_ascii_control)
                && !site.is_some_and(|site| site.contains(&b'@'))
                // Codes that change a phone's settings. Apple doesn't dial them either.
                && !(scheme == "tel" && rest.iter().any(|b| b"*#".contains(b)))
        })
        && (scheme != "mailto" || only_writes_mail(rest))
}

/// The apps a page's link may open. Molly's people work on code with agents, so these are where the
/// pages about that work lead. What isn't here is refused and not asked about: the systems have
/// schemes that start programs or change settings, and nobody can tell that from a question.
fn opens_a_known_app(scheme: &str) -> bool {
    match scheme {
        // To the code.
        "vscode" | "vscode-insiders" | "cursor" | "zed" | "jetbrains" | "x-github-client" => true,
        // To what's to be made of it: the task, the drawing, the notes.
        "linear" | "figma" | "notion" | "obsidian" | "todoist" => true,
        // To where it's talked about.
        "slack" | "msteams" | "zoommtg" | "discord" | "tg" | "whatsapp" => true,
        // To one person: RFC 6068, 3966 and 5724, and Apple's own for FaceTime.
        "mailto" | "tel" | "sms" | "facetime" => true,
        // To something to hear meanwhile.
        "spotify" => true,
        _ => false,
    }
}

/// Whether all is well with a text as it is and each time its percent codes are taken out. An app
/// may do that once more than it should, and leave a `%` that starts no code as it is.
fn in_every_reading(text: &str, well: impl Fn(&[u8]) -> bool) -> bool {
    let mut text = text.as_bytes().to_vec();
    if percent_decoded(&text).is_none() {
        return false;
    }
    loop {
        if !well(&text) {
            return false;
        }
        let mut plain = Vec::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            let code = text.get(at..at + 3).filter(|code| code[0] == b'%').and_then(percent_decoded);
            at += if code.is_some() { 3 } else { 1 };
            plain.push(code.map_or(text[at - 1], |code| code[0]));
        }
        if plain.len() == text.len() {
            return true;
        }
        text = plain;
    }
}

/// Whether what follows `mailto:` only starts a message that the person sees whole (RFC 6068). A
/// file of theirs could be attached otherwise, or someone get a copy unseen.
fn only_writes_mail(mail: &str) -> bool {
    let seen = |text: &[u8]| {
        let Ok(text) = std::str::from_utf8(text) else { return false };
        // The word in front of each `=`, wherever an app may think that a field begins.
        let mut names = text.split('=').rev().skip(1).map(|before| {
            let before = before.trim_end().to_lowercase();
            before.rsplit(|c: char| !(c.is_alphanumeric() || "-_".contains(c))).next().unwrap_or_default().to_owned()
        });
        !text.starts_with("//") && !text.contains(is_invisible) && !names.any(|n| n == "bcc" || n.contains("attach"))
    };
    let known = |field: &str| {
        let name = field.split_once('=').and_then(|(name, _)| percent_decoded(name.as_bytes()));
        name.is_some_and(|name| matches!(&*name.to_ascii_lowercase(), b"to" | b"cc" | b"subject" | b"body"))
    };
    // Some apps take `;` for `&`.
    let fields = mail.split_once('?').map(|(_, fields)| fields.split(['&', ';']));
    !mail.is_empty() && in_every_reading(mail, seen) && fields.is_none_or(|mut fields| fields.all(known))
}

/// Characters that end a line, turn the text or leave no mark, so a message isn't what it seems.
/// Those that only choose an emoji's look are fine.
fn is_invisible(c: char) -> bool {
    c.is_control()
        || unseen(c)
        || matches!(c, '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
        || matches!(c, '\u{e0000}'..='\u{e007f}')
}

/// The bytes behind the percent codes, or `None` when one is malformed.
pub(crate) fn percent_decoded(text: &[u8]) -> Option<Vec<u8>> {
    let digit = |b: Option<u8>| char::from(b?).to_digit(16).map(|d| d as u8);
    let mut bytes = text.iter().copied();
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
