//! The rail's Browser tab: tabs, the navigation bar, the page (a Chromium surface), and what a
//! page asks of the person on top of it. State and engine plumbing live in `browser.rs`.

use crate::streamer::{self, one_line, text};
use ::browser::{
    Broke, Dialog, DialogKind, Edit, Failure, MenuChoice, Permission, PermissionAnswer, Question, State, Tab, Why,
    address,
};
use rune::{El, Icon, Tx, col, el, icon, row};
use rune_kit::{Kit, Spinner, TextInput};

use crate::browser::{ADDRESS_KEY, AUTH_USER_KEY, FIND_KEY, PROMPT_KEY, SURFACE_KEY, open_external};
use crate::find_bar::{self, Found};
use crate::overlays::dialogs::quiet_labeled;
use crate::pages::empty::empty;
use crate::state::Molly;
use crate::{icons, theme};

const NAV_H: f32 = crate::rail::BAR_H;
const MENU_W: f32 = 220.0;
const STATUS_KEY: &str = "browser-address-status";
/// The note about the address, while it's over a page.
const STATUS_H: f32 = 56.0;

pub(crate) fn icon_btn(
    key: impl Into<String>,
    glyph: &'static Icon,
    label: impl Into<String>,
    unavailable: Option<&'static str>,
    k: &Kit,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly, &mut Tx) + 'static,
) -> El {
    led_btn(key, icon(glyph, theme::ICON_TOOL).color(k.c.text_muted), label, unavailable, mc, on_press)
}

fn led_btn(
    key: impl Into<String>,
    glyph: El,
    label: impl Into<String>,
    unavailable: Option<&'static str>,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly, &mut Tx) + 'static,
) -> El {
    let label = label.into();
    let help = unavailable.map_or_else(|| label.clone(), |why| format!("{label} · {why}"));
    let b = row()
        .key(key.into())
        .role("button")
        .label(help.clone())
        .help(help)
        .size(28.0, 28.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .child(glyph);
    if unavailable.is_none() {
        b.focusable(true).hover(mc.hover).press(mc.press).on_press_tx(on_press)
    } else {
        // A glyph with nothing to do steps back; it carries no text to read.
        b.disabled(true).opacity(0.4)
    }
}

/// An icon button that stays lit while its mode is on.
pub(crate) fn toggle_btn(
    key: &'static str,
    glyph: &'static Icon,
    label: &'static str,
    on: bool,
    unavailable: Option<&'static str>,
    k: &Kit,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly, &mut Tx) + 'static,
) -> El {
    if unavailable.is_some() {
        return icon_btn(key, glyph, label, unavailable, k, mc, on_press);
    }
    row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .a11y_selected(on)
        .size(28.0, 28.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .fill(if on { mc.selected } else { mc.transparent })
        .border(1.0, if on { mc.chosen_edge } else { mc.transparent })
        .focusable(true)
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(on_press)
        .child(icon(glyph, theme::ICON_TOOL).color(if on { k.c.text_base } else { k.c.text_muted }))
}

pub(crate) fn button(
    key: impl Into<String>,
    label: impl Into<String>,
    primary: bool,
    enabled: bool,
    k: &Kit,
    mc: &theme::MollyColors,
    on_press: impl Fn(&mut Molly, &mut Tx) + 'static,
) -> El {
    let label = label.into();
    let b = row()
        .key(key.into())
        .role("button")
        .label(streamer::plain(&label))
        .h(28.0)
        .px(12.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .fill(if primary { mc.primary_key } else { mc.selected })
        .child(text(label).font(k.ty.ui_medium).color(if primary { mc.primary_key_fg } else { k.c.text_base }));
    if !enabled {
        return b.help("Wait a moment before responding to this page.").disabled(true);
    }
    let b = b.focusable(true).on_press_tx(on_press);
    if primary { b.hover(mc.primary_key_hover).press(mc.primary_key_press) } else { b.hover(mc.hover).press(mc.press) }
}

pub fn build(s: &Molly, k: &Kit, mc: &theme::MollyColors, dark: bool, area: (f32, f32), software: bool) -> El {
    let b = &s.browser;
    b.pages.set_dark(dark);
    b.pages.set_software(software);
    let mut root = col().key("browser-pane").w_full().grow(1.0).min_h(0.0);
    if b.tabs.len() > 1 || (b.active.is_none() && !b.tabs.is_empty()) {
        root = root.child(tab_strip(s, k, mc));
    }
    s.browser.notes.look.set((dark, k.motion.control == rune::Spring::NONE));
    root = root.child(nav_bar(s, k, mc));
    let strip = if b.tabs.len() > 1 || (b.active.is_none() && !b.tabs.is_empty()) { crate::tabs::STRIP_H } else { 0.0 };
    // A page can't be covered, so over one the note stays under the address bar.
    let status = b.status.as_ref().filter(|_| shows_page(b));
    let status_height = if status.is_some() { STATUS_H } else { 0.0 };
    if let Some(note) = status {
        root = root.child(
            col()
                .key(STATUS_KEY)
                .role("status")
                .w_full()
                .h(status_height)
                .px(12.0)
                .center_y()
                .child(text(note.clone()).font(k.ty.small).color(mc.text_muted).wrap().min_w(0.0)),
        );
    }
    let page_area = (area.0, (area.1 - NAV_H - strip - status_height).max(0.0));
    root.child(body(s, k, mc, page_area))
}

fn tab_strip(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    let c = &k.c;
    let b = &s.browser;
    let tabs = b
        .tabs
        .iter()
        .filter_map(|&id| {
            let t = b.pages.tab(id)?;
            let lead = if t.loading {
                Spinner::new().size(14.0).color(c.text_muted).build(k)
            } else {
                icon(&icons::GLOBE, theme::ICON_ROW).color(c.text_muted)
            };
            Some(crate::tabs::Tab::new(
                format!("browser-tab-{id}"),
                b.name_of(t),
                lead,
                b.active == Some(id),
                move |s, _| s.browser.select(id),
                move |s, _| s.browser.close(id),
            ))
        })
        .collect();
    let pending = b.active.is_none().then(|| crate::tabs::placeholder("browser-tab-new", "New tab", k, mc));
    crate::tabs::strip("browser-tabs", tabs, pending, k, mc)
}

pub(crate) fn header_actions(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let b = &s.browser;
    let tab = b.active_tab()?;
    let url = b.address_of(tab);
    Some(
        row()
            .gap(2.0)
            .center_y()
            .children((!url.is_empty() && url != "about:blank").then(|| {
                icon_btn("browser-external", &icons::EXTERNAL, "Open in default browser", None, k, mc, move |_, _| {
                    open_external(&url)
                })
            }))
            .child(icon_btn(
                "browser-new-tab",
                &icons::PLUS,
                "New tab",
                b.at_capacity().then_some(crate::browser::TAB_LIMIT),
                k,
                mc,
                |s, tx| {
                    if s.browser.new_tab() {
                        tx.focus(ADDRESS_KEY, false);
                    }
                },
            )),
    )
}

fn nav_bar(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    let b = &s.browser;
    let tab = b.active_tab();
    let (back, fwd, loading) = tab.map_or((false, false, false), |t| (t.back, t.forward, t.loading));
    let has_page = tab.is_some();

    let mut address = crate::rail::search_input(&b.address)
        .label("Search or enter an address")
        .placeholder("Search or enter an address")
        .on_edit(|s: &mut Molly| &mut s.browser.address)
        .on_submit(|s: &mut Molly, tx| {
            s.browser.submit_address();
            tx.focus(SURFACE_KEY, false);
        });
    if !b.address.text.is_empty() && b.address_focused {
        address = address
            .trailing(crate::shell::clear_field(ADDRESS_KEY, "Clear address", k, |s, _| s.browser.address.clear()));
    }
    let address = address
        .build(k)
        .key(ADDRESS_KEY)
        .grow(1.0)
        .on_focus_within_change(|s: &mut Molly, focused, _| s.browser.address_focused = focused);
    // A light layer, not a box, says where to type.
    let address = crate::rail::quiet_field("browser-address-field", address, b.address_focused, k, mc);

    let external = tab.map(|t| t.url.clone()).filter(|u| !u.is_empty() && u != "about:blank");

    let unavailable = if loading {
        Some("Wait for the page to finish loading")
    } else if external.is_none() || tab.is_some_and(|t| b.outgrown(t.id).is_some()) {
        Some("Open a page first")
    } else if tab.is_some_and(|t| t.broke.is_some()) {
        Some("Reload the page first")
    } else {
        None
    };

    let nav = row()
        .key("browser-nav")
        .w_full()
        .h(NAV_H)
        .px(crate::rail::BTN_INSET)
        .gap(2.0)
        .center_y()
        // The page under it is another site's surface; a hairline keeps it off the chrome.
        .border_sides([0.0, 0.0, 1.0, 0.0], mc.card_edge);
    if !has_page {
        return nav.child(address);
    }
    nav.child(icon_btn(
        "browser-back",
        &icons::ARROW_LEFT,
        "Go back",
        (!back).then_some("No earlier page in this tab"),
        k,
        mc,
        |s, _| s.browser.back(),
    ))
    .child(icon_btn(
        "browser-forward",
        &icons::ARROW_RIGHT,
        "Go forward",
        (!fwd).then_some("No later page in this tab"),
        k,
        mc,
        |s, _| s.browser.forward(),
    ))
    .child(led_btn(
        "browser-reload",
        s.morphs.switching(
            "browser-reload",
            [&icons::REFRESH, &icons::CLOSE],
            loading,
            theme::ICON_TOOL,
            mc.text_muted,
        ),
        if loading { "Stop loading" } else { "Reload page" },
        None,
        mc,
        |s, _| s.browser.reload_or_stop(false),
    ))
    .child(row().px(4.0).grow(1.0).min_w(0.0).child(address))
    .child(crate::browser_notes_view::nav_button(s, unavailable, k, mc))
}

/// Whether a page fills the pane, rather than a message in its place.
fn shows_page(b: &crate::browser::Browser) -> bool {
    matches!(b.pages.state(), State::Running)
        && b.active_tab().is_some_and(|t| (t.broke.is_none() || t.loading) && b.outgrown(t.id).is_none())
}

/// A message where there's no page: small, with its lines centered.
fn message(words: impl Into<String>, k: &Kit, mc: &theme::MollyColors) -> El {
    text(words.into())
        .font(k.ty.small)
        .color(mc.text_muted)
        .align(rune::Align::Center)
        .wrap()
        .max_w(45.0 * theme::GUTTER)
}

/// The note about the address, where there's no page.
fn status_message(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    s.browser.status.as_ref().map(|note| message(note.clone(), k, mc).key(STATUS_KEY).role("status"))
}

/// The pane with no page in it: one line, the note about the address if there is one, then the
/// next step.
fn no_page(s: &Molly, line: &str, more: Option<String>, action: Option<El>, k: &Kit, mc: &theme::MollyColors) -> El {
    let below = match status_message(s, k, mc) {
        Some(note) => Some(col().items_center().gap(2.0 * theme::GUTTER).child(note).children(action)),
        None => action,
    };
    empty(line, more, below, k)
}

/// Where the engine is, in the shape of every empty page.
fn setup(s: &Molly, line: &str, action: Option<El>, k: &Kit, mc: &theme::MollyColors) -> El {
    no_page(s, line, None, action, k, mc).key("browser-setup")
}

/// What the Browser tab says when there's no engine beside this Molly. Only a development build
/// (`dev`) points at the script that builds the engine here; people using a release never see it.
pub(crate) fn not_installed_line(dev: bool) -> &'static str {
    if dev {
        "Run scripts/build-engine.sh to build the browser"
    } else {
        "The browser isn't available in this version yet"
    }
}

/// A failure in a few plain words, and whether Try again says what to do about it (else it
/// restarts one that ran).
pub(crate) fn failure(failure: &Failure) -> (String, bool) {
    let (line, again) = match failure.why {
        Why::Damaged => ("The browser's files are damaged", true),
        Why::DiskFull => ("The disk is full", true),
        Why::CouldntSave => ("Couldn't save the browser's files", true),
        Why::Drawing => {
            ("The Browser couldn't start drawing on this computer. Links open in your default browser.", true)
        }
        Why::CouldntStart => ("The browser couldn't start", false),
        Why::QuitStarting => ("The browser quit while starting", false),
        Why::Stopped => ("The browser stopped unexpectedly", false),
        Why::OutOfMemory => ("The browser ran out of memory", false),
        Why::Hung => ("The browser isn't responding", false),
    };
    (line.to_owned(), again)
}

/// Why a design's page can't run yet, and whether setting the browser up is what helps.
pub(crate) fn unready(b: &crate::browser::Browser) -> Option<(String, bool)> {
    match b.pages.state() {
        State::Idle | State::Starting | State::Running => None,
        State::Missing => Some((not_installed_line(cfg!(debug_assertions)).to_owned(), false)),
        State::Unsupported => Some((UNSUPPORTED.to_owned(), false)),
        State::Failed(why) => Some(failure(why)),
    }
}

const UNSUPPORTED: &str = "The browser isn't available on this computer";

fn body(s: &Molly, k: &Kit, mc: &theme::MollyColors, area: (f32, f32)) -> El {
    let b = &s.browser;
    let tab = b.active_tab();
    let restart = |label: &'static str| {
        Some(button("browser-retry", label, false, true, k, mc, |s: &mut Molly, _| s.browser.pages.restart()))
    };
    // The page asked for (the tab's address, else what's in the address bar), opened in the
    // default browser. There's nothing to open when none was asked for, or one that Molly's browser
    // refuses: the system would open a file, or start a program.
    let external = |s: &Molly| {
        let url = s.browser.active_tab().map(|t| t.url.clone()).unwrap_or_else(|| s.browser.address.text.clone());
        let url = if url.trim().is_empty() { String::new() } else { address::typed(&url) };
        if url.is_empty() || url == "about:blank" || address::refusal(&url).is_some() {
            return Some(button("browser-enter-address", "Enter an address", false, true, k, mc, |_, tx| {
                tx.focus(ADDRESS_KEY, false)
            }));
        }
        Some(button("browser-open-external", "Open in default browser", false, true, k, mc, move |_, tx| {
            if tx.open_url(&url).is_err() {
                open_external(&url);
            }
        }))
    };
    // Look again for the engine, or open the page in the Mac's browser meanwhile:
    // Check again stays a next step when there's no address to open yet.
    let check_or_open = |s: &Molly| {
        Some(
            row()
                .key("browser-setup-actions")
                .flex_wrap()
                .gap(8.0)
                .center_y()
                .children(restart("Check again"))
                .children(external(s)),
        )
    };
    // With no engine to come, an empty tab still lists the local servers; they open in the
    // default browser, under a line that says why.
    let no_engine = match b.pages.state() {
        State::Missing | State::Unsupported => unready(b).map(|(line, _)| line),
        _ => None,
    };
    if b.cant_draw() {
        let line = failure(&Why::Drawing.into()).0;
        if tab.is_none() {
            return start_page(s, k, mc, Some(message(line, k, mc).key("browser-drawing-failed")));
        }
        return setup(s, &line, external(s), k, mc);
    }
    if let Some(line) = no_engine.filter(|_| tab.is_none() && b.address.text.trim().is_empty()) {
        let note = col()
            .key("browser-no-engine")
            .items_center()
            .gap(theme::GUTTER)
            .child(message(format!("{line}. These open in your default browser."), k, mc))
            .child(crate::pages::settings::row_action("browser-retry", "Check again", k, mc, |s| {
                s.browser.pages.restart()
            }));
        return start_page(s, k, mc, Some(note));
    }
    match (b.pages.state(), tab) {
        (State::Idle | State::Starting | State::Running, None) => start_page(s, k, mc, None),
        (State::Running, Some(tab)) => page(s, tab, k, mc, area),
        (State::Idle | State::Starting, Some(_)) => setup(s, "Starting the browser", None, k, mc),
        // A development build builds the engine on a Mac; a release says so plainly and offers
        // the default browser meanwhile.
        (State::Missing, _) => {
            let dev = cfg!(debug_assertions);
            setup(s, not_installed_line(dev), if dev { restart("Check again") } else { check_or_open(s) }, k, mc)
        }
        (State::Unsupported, _) => setup(s, UNSUPPORTED, external(s), k, mc),
        (State::Failed(why), _) => {
            let (line, again) = failure(why);
            setup(s, &line, restart(if again { "Try again" } else { "Restart the browser" }), k, mc)
        }
    }
}

const PLACE_H: f32 = 32.0;

/// Under the address bar: the local servers this computer is running, one press each, in one
/// group that stays put as servers start and stop. What there is to say is in the middle of the
/// room that leaves, and a long list scrolls above it. With no engine (`no_engine` says why, with
/// its next step), each server opens in the default browser.
fn start_page(s: &Molly, k: &Kit, mc: &theme::MollyColors, no_engine: Option<El>) -> El {
    let external = no_engine.is_some();
    let servers = &s.dev_servers.list;
    // One line for each place to go, as the Files list has them: what it's called, then where it is.
    let place = |key: String, glyph: &'static rune::Icon, name: El, about: El, label: &str, help: &str| {
        row()
            .key(key)
            .role("button")
            .label(streamer::plain(label))
            .help(streamer::plain(help))
            .focusable(true)
            .w_full()
            .h(PLACE_H)
            .px(theme::GUTTER)
            .gap(theme::GUTTER)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .child(icon(glyph, theme::ICON_ROW).color(mc.text_muted))
            .child(name.font(k.ty.ui).color(mc.text).shrink().min_w(24.0))
            .child(about.font(k.ty.ui).color(mc.text_muted).shrink_by(1000.0).min_w(0.0))
    };
    let pages: Vec<El> = s
        .chat_pages()
        .into_iter()
        .enumerate()
        .map(|(i, page)| {
            let name = crate::trail::file_name(&page).to_owned();
            let folder = std::path::Path::new(&page).parent().unwrap_or(std::path::Path::new(""));
            let folder = if rune::dirs::home().is_some_and(|home| home == folder) {
                "Home folder".to_owned()
            } else {
                crate::agent::tilde(&folder.to_string_lossy())
            };
            place(
                format!("chat-page-{i}"),
                crate::files_view::file_icon(&name),
                text(name.clone()).truncate_middle(),
                text(folder.clone()).truncate_middle(),
                &format!("Open {name}, {folder}"),
                &page,
            )
            .on_press_tx(move |s: &mut Molly, tx| s.open_file(&page, tx))
        })
        .collect();
    let rows: Vec<El> = servers
        .iter()
        .map(|server| {
            let url = server.url();
            let open = url.clone();
            let help = if external { format!("{url} · opens in your default browser") } else { url };
            let key = place(
                format!("dev-server-{}", server.port),
                &icons::GLOBE,
                one_line(server.title.clone()),
                one_line(server.detail.clone()),
                &format!("Open {}, {}", server.title, server.detail),
                &help,
            );
            if external {
                key.on_press_tx(move |_: &mut Molly, tx| {
                    if tx.open_url(&open).is_err() {
                        open_external(&open);
                    }
                })
            } else {
                key.on_press(move |s: &mut Molly| s.browser.go(&open))
            }
        })
        .collect();
    let group = |name: &'static str, rows: Vec<El>| {
        col()
            .w_full()
            .child(
                row()
                    .w_full()
                    .h(28.0)
                    .px(theme::GUTTER)
                    .center_y()
                    .child(text(name).role("heading").font(k.ty.small_medium).color(mc.text_muted)),
            )
            .children(rows)
    };
    // What the tab is for, while there's nothing in it. A group is named once it has something,
    // and until the first look for servers is done nothing is said that it might take back.
    let nothing = pages.is_empty() && rows.is_empty();
    let status = status_message(s, k, mc);
    let hint = (s.dev_servers.scanned && nothing && (status.is_none() || external)).then(|| {
        message("Pages your agent makes and sites running on this computer show up here.", k, mc).key("browser-empty")
    });
    let said: Vec<El> = [hint, status, no_engine].into_iter().flatten().collect();
    let list = col()
        .key("dev-servers")
        .w_full()
        .shrink()
        .min_h(0.0)
        .child(
            col()
                .w_full()
                .max_w(640.0)
                .gap(16.0)
                .px(crate::rail::BTN_INSET)
                .py(theme::GUTTER)
                .children((!pages.is_empty()).then(|| group("Pages in this chat", pages)))
                .children((!rows.is_empty()).then(|| group("Local servers", rows))),
        )
        .scroll(rune::ScrollSpec::default());
    col().key("browser-start").w_full().grow(1.0).min_h(0.0).children((!nothing).then_some(list)).children(
        (!said.is_empty()).then(|| {
            col()
                .w_full()
                .grow(1.0)
                .shrink_by(0.0)
                .center()
                .gap(2.0 * theme::GUTTER)
                .px(theme::SETTINGS_GAP)
                .py(theme::GUTTER)
                .children(said)
        }),
    )
}

fn page_failure(broke: &Broke) -> String {
    let Broke::Load(why) = broke else {
        return "The page stopped responding and closed. Reload to open it again.".into();
    };
    match why.trim().trim_start_matches("net::") {
        "ERR_INTERNET_DISCONNECTED" | "net error -106" => {
            "This computer is offline. Reconnect to the internet and reload.".into()
        }
        "ERR_NAME_NOT_RESOLVED" | "net error -105" => {
            "The site address couldn’t be found. Check the spelling and your connection.".into()
        }
        "ERR_CONNECTION_REFUSED" | "net error -102" => {
            "The server refused the connection. Check the address and whether the server is running.".into()
        }
        "ERR_TIMED_OUT" | "ERR_CONNECTION_TIMED_OUT" | "net error -118" => {
            "The server took too long to respond. Check your connection and try again.".into()
        }
        code if code.starts_with("ERR_CERT_") => {
            "The site’s certificate couldn’t be verified. Check the address or contact the site owner.".into()
        }
        "" => "Check the address and your connection, then reload the page.".into(),
        code => format!("Check the address and your connection. Browser error: {code}"),
    }
}

/// Room the agent strip takes above the page: a 40pt bar with 8pt around it.
const AGENT_STRIP: f32 = 56.0;

fn page_escape(s: &mut Molly, ev: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    ev.key == rune::Key::Escape && ev.mods == rune::Mods::default() && s.browser_key(ev, tx)
}

fn page(s: &Molly, t: &Tab, k: &Kit, mc: &theme::MollyColors, area: (f32, f32)) -> El {
    let b = &s.browser;
    let agent = s.agent_uses_browser();
    let area = if agent.is_some() { (area.0, (area.1 - AGENT_STRIP).max(0.0)) } else { area };
    let id = t.id;
    let surface = b
        .pages
        .page::<Molly>(SURFACE_KEY, id, s.ui_scale, |s| &mut s.browser.pages, |s| s.browser.menu_action(None))
        .on_key_preview(|s: &mut Molly, ev, tx| crate::browser_notes_view::keys(s, ev, tx) || s.notes_page_key(ev, tx));
    let mut stack =
        el().key(format!("browser-page-{id}")).w_full().grow(1.0).min_h(0.0).fill(mc.page_card).child(surface);

    let over = || col().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(mc.page_card);
    let outgrown = b.outgrown(id);
    if let Some(why) = outgrown {
        let open =
            button("browser-open-file", "Open in default browser", false, true, k, mc, move |s: &mut Molly, tx| {
                if let Some(path) = s.browser.file_in(id).map(str::to_owned) {
                    s.open_file(&path, tx);
                }
            });
        let said = [Some(message(why, k, mc).role("status")), status_message(s, k, mc), Some(open)];
        stack = stack.child(
            over().center().gap(2.0 * theme::GUTTER).px(theme::SETTINGS_GAP).children(said.into_iter().flatten()),
        );
    } else if let Some(broke) = t.broke.as_ref().filter(|_| !t.loading) {
        stack = stack.child(over().child(no_page(
            s,
            "This page didn't load",
            Some(page_failure(broke)),
            Some(quiet_labeled("browser-reload-page", "Reload page", k, mc, move |s| {
                s.browser.pages.reload(id, false)
            })),
            k,
            mc,
        )));
    }

    // Commenting sits under the page's own notices, so a permission or dialog still shows.
    if let Some(set) = b.notes_here().filter(|set| set.on && outgrown.is_none()) {
        stack = stack.children(crate::browser_notes_view::layer(s, set, k, mc, area));
    }

    let mut bars = col().pin(Some(8.0), Some(8.0), Some(8.0), None).gap(8.0);
    let mut any_bar = false;
    if b.find_open {
        bars = bars.child(find_in_page(s, t, k, mc));
        any_bar = true;
    }
    if let Some(q) = t.permissions.first() {
        let (req, armed) = (q.id, q.ready);
        let what = q.asks.of.iter().map(|k| permission_name(*k)).collect::<Vec<_>>().join(" and ");
        let msg = format!("{} wants to use your {what}", address::site(&q.asks.origin));
        bars = bars.child(bar(
            "browser-permission",
            msg,
            vec![
                button("browser-permission-block", "Block", false, armed, k, mc, move |s, _| {
                    s.browser.answer_permission(id, req, PermissionAnswer::Block)
                }),
                button("browser-permission-once", "Allow this time", false, armed, k, mc, move |s, _| {
                    s.browser.answer_permission(id, req, PermissionAnswer::AllowNow)
                }),
                button("browser-permission-always", "Always allow", true, armed, k, mc, move |s, _| {
                    s.browser.answer_permission(id, req, PermissionAnswer::AllowAlways)
                }),
            ],
            Some(Box::new(move |s: &mut Molly| s.browser.answer_permission(id, req, PermissionAnswer::Dismiss))),
            k,
            mc,
        ));
        any_bar = true;
    }
    if let Some(q) = &t.blocked {
        let count = q.asks;
        let msg = if count > 1 { format!("{count} pop-ups blocked") } else { "Pop-up blocked".to_owned() };
        bars = bars.child(bar(
            "browser-popup",
            msg,
            vec![button("browser-popup-open", "Open pop-up", true, q.ready, k, mc, move |s, _| {
                if s.browser.at_capacity() {
                    s.notify(crate::browser::TAB_LIMIT);
                } else {
                    s.browser.open_blocked_popup(id);
                }
            })],
            Some(Box::new(move |s: &mut Molly| {
                s.browser.pages.wave_off_blocked(id);
            })),
            k,
            mc,
        ));
        any_bar = true;
    }
    if let Some(q) = &t.app_link {
        let scheme = q.asks.split(':').next().unwrap_or_default();
        bars = bars.child(bar(
            "browser-app-link",
            format!("This page wants to open a {scheme}: link in another app"),
            vec![button("browser-app-link-open", "Open link", true, q.ready, k, mc, move |s, _| {
                if let Some(url) = s.browser.pages.take_app_link(id, true) {
                    open_external(&url);
                }
            })],
            Some(Box::new(move |s: &mut Molly| {
                s.browser.pages.take_app_link(id, false);
            })),
            k,
            mc,
        ));
        any_bar = true;
    }
    if any_bar {
        stack = stack.child(bars);
    }

    if let Some(q) = &t.dialog {
        stack = stack.child(dialog_card(s, id, q, k, mc));
    } else if let Some(q) = &t.sign_in {
        stack = stack.child(auth_card(s, id, q, k, mc));
    }

    if let Some(m) = b.menu.as_ref().filter(|m| m.tab == id) {
        stack = stack.child(context_menu(&m.menu, t, k, mc, area));
    }
    // An agent is driving this browser: say so above the page, not over it, and let the person
    // take it back.
    let Some(control) = agent else { return stack };
    let name = s
        .threads
        .iter()
        .find(|t| t.id == control.thread)
        .map(|t| crate::agent::provider_name(&t.provider).to_owned())
        .unwrap_or_else(|| "An agent".to_owned());
    let strip = bar(
        "browser-agent-control",
        format!("{name} is using this browser"),
        vec![button("browser-take-back", "Take back control", false, true, k, mc, |s, _| s.take_back_browser())],
        None,
        k,
        mc,
    );
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(mc.page_card)
        .child(el().w_full().px(8.0).py(8.0).child(strip))
        .child(stack)
}

fn permission_name(kind: Permission) -> &'static str {
    match kind {
        Permission::Camera => "camera",
        Permission::Microphone => "microphone",
        Permission::Location => "location",
        Permission::Clipboard => "clipboard",
    }
}

type Dismiss = Option<Box<dyn Fn(&mut Molly)>>;

/// A notice across the top of the page: what it's about, its choices, and a way to wave it off.
fn bar(key: &'static str, msg: String, actions: Vec<El>, dismiss: Dismiss, k: &Kit, mc: &theme::MollyColors) -> El {
    let c = &k.c;
    let mut b = row()
        .key(key)
        .role("alert")
        .w_full()
        .flex_wrap()
        .pl(12.0)
        .pr(6.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        // Concentric: 14 = buttons 8 + padding 6.
        .radius(theme::RADIUS_OVERLAY)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .child(
            text(msg)
                .key(format!("{key}-message"))
                .font(k.ty.ui_medium)
                .color(c.text_base)
                .wrap()
                .grow(1.0)
                .min_w(120.0),
        )
        .children(actions);
    if let Some(dismiss) = dismiss {
        b = b.child(
            row()
                .key(format!("{key}-dismiss"))
                .role("button")
                .label("Dismiss")
                .focusable(true)
                .size(28.0, 28.0)
                .radius(theme::RADIUS_ROW)
                .center()
                .hover(mc.hover)
                .press(mc.press)
                .on_press(move |s: &mut Molly| dismiss(s))
                .child(icon(&icons::CLOSE, theme::ICON_ROW).color(c.text_muted)),
        );
    }
    b
}

pub(crate) const GAP: f32 = 8.0;

/// Where the comment card goes in a `pane`-sized page: below the element, else above it, else
/// along the bottom, never off the page and never over the element when there's room.
pub(crate) fn place_card(rect: Option<[f32; 4]>, card: (f32, f32), pane: (f32, f32)) -> (f32, f32) {
    let (cw, ch) = card;
    let (pw, ph) = pane;
    let max_left = (pw - cw - GAP).max(GAP);
    let max_top = (ph - ch - GAP).max(GAP);
    let Some([x, y, _, h]) = rect else { return (((pw - cw) / 2.0).clamp(GAP, max_left), GAP) };
    let left = x.clamp(GAP, max_left);
    let below = y + h + GAP;
    let above = y - GAP - ch;
    let top = if below + ch <= ph - GAP {
        below.max(GAP)
    } else if above >= GAP {
        above
    } else {
        max_top
    };
    (left, top.min(max_top))
}

fn find_in_page(s: &Molly, t: &Tab, k: &Kit, mc: &theme::MollyColors) -> El {
    let query = &s.browser.find.text;
    // Nothing is said while the page is still looked through.
    let found = t
        .found
        .filter(|_| !query.is_empty() && t.finds == *query)
        .map(|(current, total)| Found { at: Some((current as usize).saturating_sub(1)), total: total as usize });
    let input = crate::rail::search_input(&s.browser.find)
        .label("Find in page")
        .placeholder("Find in page")
        .on_edit(|s: &mut Molly| &mut s.browser.find)
        .on_change(|s: &mut Molly, _| s.browser.find_step(true))
        .on_submit(|s: &mut Molly, _| s.browser.find_step(true))
        .build(k)
        .key(FIND_KEY)
        .on_key_preview(page_escape);
    find_bar::floating(
        find_bar::bar(
            "browser-find",
            input,
            found,
            k,
            mc,
            |s, on, _| s.browser.find_step(on),
            |s, tx| {
                s.browser.close_find();
                tx.focus(SURFACE_KEY, false);
            },
        ),
        mc,
    )
}

/// A card over a dimmed page: the page waits on it (`alert`, `confirm`, `prompt`, leaving).
fn modal(
    key: &'static str,
    tab: u64,
    label: String,
    body: El,
    mc: &theme::MollyColors,
    dismiss: impl Fn(&mut Molly) + 'static,
) -> El {
    col().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(mc.scrim).center().px(16.0).child(
        col()
            .key(key)
            .role("alertdialog")
            .label(streamer::plain(&label))
            .focusable(true)
            .tab_index(-1)
            .on_mount(move |_: &mut Molly, tx| tx.focus(key, false))
            .modal(false, dismiss)
            .modal_scope(format!("browser-page-{tab}"))
            .focus_return(SURFACE_KEY)
            .w_full()
            .max_w(360.0)
            .padding(16.0)
            .gap(12.0)
            .radius(theme::RADIUS_OVERLAY)
            .fill(mc.popover_bg)
            .border(1.0, mc.card_edge)
            .box_shadow(mc.elevation.modal_contact)
            .box_shadow(mc.elevation.modal_ambient)
            .child(body),
    )
}

fn dialog_card(s: &Molly, tab: u64, q: &Question<Dialog>, k: &Kit, mc: &theme::MollyColors) -> El {
    let c = &k.c;
    let (id, d, armed) = (q.id, &q.asks, q.ready);
    let site = address::site(&d.origin);
    let site = if site.is_empty() { "This page".to_owned() } else { site };
    let title = match d.kind {
        DialogKind::Leave => "Leave this page?".to_owned(),
        _ => format!("{site} says"),
    };
    let mut body = col().gap(8.0).child(text(title.clone()).font(k.ty.ui_medium).color(c.text_base));
    if !d.text.is_empty() && d.kind != DialogKind::Leave {
        body = body.child(text(d.text.clone()).font(k.ty.ui).color(c.text_base).max_lines(12));
    }
    if d.kind == DialogKind::Leave {
        body = body.child(text("Changes you made may not be saved.").font(k.ty.ui).color(c.text_muted));
    }
    if d.kind == DialogKind::Prompt {
        body = body.child(
            TextInput::new(&s.browser.prompt_text)
                .height(30.0)
                .width(None)
                .on_edit(|s: &mut Molly| &mut s.browser.prompt_text)
                .on_submit(move |s: &mut Molly, _| s.browser.answer_dialog(tab, id, true, false))
                .build(k)
                .key(PROMPT_KEY),
        );
    }
    let mut actions = row().w_full().flex_wrap().justify_end().gap(8.0).center_y();
    if d.can_stop {
        actions =
            actions.child(button("browser-dialog-stop", "Block more dialogs", false, armed, k, mc, move |s, _| {
                s.browser.answer_dialog(tab, id, false, true)
            }));
    }
    let (cancel, accept) = match d.kind {
        DialogKind::Alert => (None, "Close"),
        DialogKind::Confirm | DialogKind::Prompt => (Some("Cancel"), "Confirm"),
        DialogKind::Leave => (Some("Stay on page"), "Leave page"),
    };
    if let Some(cancel) = cancel {
        actions = actions.child(button("browser-dialog-cancel", cancel, false, armed, k, mc, move |s, _| {
            s.browser.answer_dialog(tab, id, false, false)
        }));
    }
    actions = actions.child(button("browser-dialog-accept", accept, true, armed, k, mc, move |s, tx| {
        s.browser.answer_dialog(tab, id, true, false);
        tx.focus(SURFACE_KEY, false);
    }));
    let is_alert = d.kind == DialogKind::Alert;
    modal("browser-dialog", tab, title, body.child(actions), mc, move |s| {
        if armed {
            s.browser.answer_dialog(tab, id, is_alert, false);
        }
    })
}

fn auth_card(s: &Molly, tab: u64, q: &Question<::browser::Asks>, k: &Kit, mc: &theme::MollyColors) -> El {
    let c = &k.c;
    let (id, asks, armed) = (q.id, &q.asks, q.ready);
    let title = format!("Sign in to {}", address::site(&asks.origin));
    let mut body = col().gap(8.0).child(text(title.clone()).font(k.ty.ui_medium).color(c.text_base));
    if !asks.realm.is_empty() {
        body = body.child(text(asks.realm.clone()).font(k.ty.ui).color(c.text_muted).max_lines(3));
    }
    if asks.origin.starts_with("http://") {
        body = body.child(text("This site's connection isn't private.").font(k.ty.ui).color(mc.danger_text));
    }
    body = body
        .child(
            TextInput::new(&s.browser.auth_user)
                .height(30.0)
                .width(None)
                .placeholder("Username")
                .on_edit(|s: &mut Molly| &mut s.browser.auth_user)
                .build(k)
                .key(AUTH_USER_KEY),
        )
        .child(
            TextInput::new(&s.browser.auth_pass)
                .height(30.0)
                .width(None)
                .secure()
                .placeholder("Password")
                .on_edit(|s: &mut Molly| &mut s.browser.auth_pass)
                .on_submit(move |s: &mut Molly, _| s.browser.answer_auth(tab, id, true))
                .build(k)
                .key("browser-auth-pass"),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(el().grow(1.0))
                .child(button("browser-auth-cancel", "Cancel", false, armed, k, mc, move |s, _| {
                    s.browser.answer_auth(tab, id, false)
                }))
                .child(button("browser-auth-sign-in", "Sign in", true, armed, k, mc, move |s, tx| {
                    s.browser.answer_auth(tab, id, true);
                    tx.focus(SURFACE_KEY, false);
                })),
        );
    modal("browser-auth", tab, title, body, mc, move |s| {
        if armed {
            s.browser.answer_auth(tab, id, false);
        }
    })
}

#[derive(Clone)]
enum MenuAct {
    Page(MenuChoice),
    Paste,
    Back,
    Forward,
    Reload,
    NewTab(String),
    Copy(String),
    External(String),
    /// Selected text, or the page itself with `None`, into the chat.
    Chat(Option<String>),
}

fn context_menu(m: &::browser::Menu, tab: &Tab, k: &Kit, mc: &theme::MollyColors, area: (f32, f32)) -> El {
    let c = &k.c;
    let tab = tab.id;
    let mut items: Vec<Option<(&'static str, String, MenuAct)>> = Vec::new();
    let section = |items: &mut Vec<Option<(&'static str, String, MenuAct)>>,
                   add: Vec<(&'static str, String, MenuAct)>| {
        if add.is_empty() {
            return;
        }
        if !items.is_empty() {
            items.push(None);
        }
        items.extend(add.into_iter().map(Some));
    };
    if m.editable && !m.spellings.is_empty() {
        section(
            &mut items,
            m.spellings
                .iter()
                .take(4)
                .map(|w| ("suggestion", w.clone(), MenuAct::Page(MenuChoice::Spelling(w.clone()))))
                .collect(),
        );
    }
    if let Some(link) = m.link.clone() {
        section(
            &mut items,
            vec![
                ("link-tab", "Open link in new tab".into(), MenuAct::NewTab(link.clone())),
                ("link-external", "Open link in default browser".into(), MenuAct::External(link.clone())),
                ("link-copy", "Copy link".into(), MenuAct::Copy(link)),
            ],
        );
    }
    if m.image || m.image_address.is_some() {
        let mut add = Vec::new();
        if m.image {
            add.push(("image-copy", "Copy image".into(), MenuAct::Page(MenuChoice::CopyImage)));
        }
        if let Some(address) = m.image_address.clone() {
            add.push(("image-save", "Save image".into(), MenuAct::Page(MenuChoice::SaveImage)));
            add.push(("image-copy-address", "Copy image address".into(), MenuAct::Copy(address)));
        }
        section(&mut items, add);
    }
    let mut edit = Vec::new();
    if m.editable && m.cut {
        edit.push(("cut", "Cut".into(), MenuAct::Page(MenuChoice::Edit(Edit::Cut))));
    }
    if m.copy && !m.selection.is_empty() {
        edit.push(("copy", "Copy".into(), MenuAct::Page(MenuChoice::Edit(Edit::Copy))));
    }
    if m.editable && m.paste {
        edit.push((
            "paste",
            "Paste".into(),
            if !::browser::one_clipboard() { MenuAct::Paste } else { MenuAct::Page(MenuChoice::Edit(Edit::Paste)) },
        ));
    }
    if m.editable && m.select_all {
        edit.push(("select-all", "Select all".into(), MenuAct::Page(MenuChoice::Edit(Edit::SelectAll))));
    }
    section(&mut items, edit);
    if items.is_empty() {
        section(
            &mut items,
            vec![
                ("back", "Back".into(), MenuAct::Back),
                ("forward", "Forward".into(), MenuAct::Forward),
                ("reload", "Reload".into(), MenuAct::Reload),
            ],
        );
    }
    let selection = m.selection.trim();
    section(
        &mut items,
        if selection.is_empty() {
            vec![("chat-page", "Add page to chat".into(), MenuAct::Chat(None))]
        } else {
            vec![("chat-selection", "Add selection to chat".into(), MenuAct::Chat(Some(selection.to_owned())))]
        },
    );

    let rows = items.len() as f32;
    let est_h = rows * 30.0 + 12.0;
    let x = (m.x as f32).clamp(4.0, (area.0 - MENU_W - 4.0).max(4.0));
    let y = (m.y as f32).clamp(4.0, (area.1 - est_h - 4.0).max(4.0));

    let mut menu = col()
        .key("browser-menu")
        .role("menu")
        .directional_focus()
        .absolute(x, y)
        .w(MENU_W)
        .padding(6.0)
        .radius(theme::RADIUS_OVERLAY)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient);
    for (i, item) in items.into_iter().enumerate() {
        let Some((key, label, act)) = item else {
            menu = menu.child(el().w_full().h(1.0).my(4.0).fill(mc.card_edge));
            continue;
        };
        menu = menu.child(
            row()
                .key(format!("browser-menu-{key}-{i}"))
                .role("menuitem")
                .label(streamer::plain(&label))
                .focusable(true)
                .w_full()
                .h(28.0)
                .px(10.0)
                .center_y()
                .radius(theme::RADIUS_ROW)
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(move |s: &mut Molly, tx| match act.clone() {
                    MenuAct::Page(choice) => s.browser.menu_action(Some(choice)),
                    MenuAct::Paste => {
                        s.browser.menu_action(None);
                        tx.read_clipboard(move |s: &mut Molly, content, _| s.browser.pages.paste(tab, content.text()));
                    }
                    MenuAct::Back | MenuAct::Forward | MenuAct::Reload => {
                        s.browser.menu_action(None);
                        match act {
                            MenuAct::Back => s.browser.pages.back(tab),
                            MenuAct::Forward => s.browser.pages.forward(tab),
                            _ => s.browser.pages.reload(tab, false),
                        }
                    }
                    MenuAct::NewTab(url) => {
                        s.browser.menu_action(None);
                        if !s.browser.open_beside(&url, tab) {
                            s.notify(crate::browser::TAB_LIMIT);
                        }
                    }
                    MenuAct::Copy(text) => {
                        s.browser.menu_action(None);
                        tx.copy(text);
                    }
                    MenuAct::External(url) => {
                        s.browser.menu_action(None);
                        open_external(&url);
                    }
                    MenuAct::Chat(selection) => {
                        s.browser.menu_action(None);
                        match selection {
                            Some(text) => s.add_selection_to_chat(tab, &text, tx),
                            None => s.add_page_to_chat(tx),
                        }
                    }
                })
                .child(one_line(label).font(k.ty.ui).color(c.text_base)),
        );
    }
    // A press anywhere else closes the menu (the page hears nothing of it).
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_press(|s: &mut Molly| s.browser.menu_action(None))
        .child(menu)
}

#[cfg(test)]
mod tests {
    use super::{not_installed_line, place_card};

    #[test]
    fn drawing_failure_explains_where_links_open() {
        assert_eq!(
            super::failure(&super::Why::Drawing.into()).0,
            "The Browser couldn't start drawing on this computer. Links open in your default browser."
        );
    }

    /// The default browser would open a file, and the system would start a program.
    #[test]
    fn only_what_the_browser_opens_itself_is_offered_to_the_default_one() {
        let shown = |ask: &dyn Fn(&mut crate::state::Molly)| {
            let mut s = crate::tests::hermetic();
            s.rail.toggle();
            s.rail_tab = crate::state::RailTab::Browser;
            s.browser.pages.pretend(super::State::Unsupported);
            ask(&mut s);
            let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
            rt.frame(0.0);
            assert_ne!(rt.find("browser-open-external").is_some(), rt.find("browser-enter-address").is_some());
            rt
        };
        let handed_over = |text: &str| {
            let mut rt = shown(&|s| s.browser.address = rune::TextEdit::new(text));
            let (x, y) = rt.find("browser-open-external")?;
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
            Some(rt.take_url_requests())
        };
        for (text, url) in [
            ("example.com/a", "https://example.com/a"),
            ("http://localhost:5173/", "http://localhost:5173/"),
            ("how do tides work", "https://www.google.com/search?q=how%20do%20tides%20work"),
        ] {
            assert_eq!(handed_over(text), Some(vec![url.to_owned()]));
        }
        for text in [
            "file:///home/ana/notes.txt",
            "file:///C:/Windows/System32/calc.exe",
            "file://server/share/a.mp4",
            "https://me:password@example.com",
            "mailto:ana@example.com",
            "/home/ana/notes.txt",
            r"C:\Windows\System32\calc.exe",
        ] {
            assert!(shown(&|s| s.browser.address = rune::TextEdit::new(text)).find("browser-open-external").is_none());
        }
        // A link from a chat has a tab, which keeps an address that was refused.
        let rt = shown(&|s| s.browser.go("file://server/share/a.mp4"));
        assert!(rt.state.browser.active.is_some() && rt.find("browser-open-external").is_none());
    }

    #[test]
    fn escape_closes_the_page_menu_before_find_when_the_page_has_focus() {
        let mut s = crate::tests::hermetic();
        s.rail.toggle();
        s.rail_tab = crate::state::RailTab::Browser;
        s.browser.go("http://localhost:46321/");
        let tab = s.browser.active.unwrap();
        s.browser.find_open = true;
        s.browser.menu =
            Some(crate::browser::Menu { tab, id: 1, menu: ::browser::Menu { x: 20.0, y: 20.0, ..Default::default() } });
        let mut rt = rune::Runtime::new(
            s,
            |s, _| {
                let tab = s.browser.active_tab().unwrap();
                super::page(s, tab, &crate::theme::kit(false, true), &crate::theme::colors(false), (420.0, 380.0))
            },
            (420.0, 380.0),
            rune::Env::new(false, 1.0),
        );
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus(super::SURFACE_KEY, false));
        rt.frame(0.0);
        assert_eq!(rt.presented_focus_key(), Some(super::SURFACE_KEY));
        crate::tests::press(&mut rt, rune::Key::Escape, rune::Mods::default());
        assert!(rt.state.browser.menu.is_none());
        assert!(rt.state.browser.find_open);
        crate::tests::press(&mut rt, rune::Key::Escape, rune::Mods::default());
        assert!(!rt.state.browser.find_open);
    }

    #[test]
    fn escape_closes_the_page_menu_when_find_still_has_focus() {
        let mut s = crate::tests::hermetic();
        s.rail.toggle();
        s.rail_tab = crate::state::RailTab::Browser;
        s.browser.go("http://localhost:46321/");
        s.browser.find_open = true;
        s.browser.menu = Some(crate::browser::Menu {
            tab: s.browser.active.unwrap(),
            id: 1,
            menu: ::browser::Menu { x: 20.0, y: 20.0, ..Default::default() },
        });
        let mut rt = rune::Runtime::new(
            s,
            |s, _| {
                super::page(
                    s,
                    s.browser.active_tab().unwrap(),
                    &crate::theme::kit(false, true),
                    &crate::theme::colors(false),
                    (420.0, 380.0),
                )
            },
            (420.0, 380.0),
            rune::Env::new(false, 1.0),
        );
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus(super::FIND_KEY, false));
        rt.frame(0.0);
        assert_eq!(rt.presented_focus_key(), Some("input"));
        crate::tests::press(&mut rt, rune::Key::Escape, rune::Mods::default());
        assert!(rt.state.browser.menu.is_none());
        assert!(rt.state.browser.find_open);
        crate::tests::press(&mut rt, rune::Key::Escape, rune::Mods::default());
        assert!(!rt.state.browser.find_open);
    }

    #[test]
    fn a_refused_address_explains_what_the_browser_can_open() {
        let mut s = crate::tests::hermetic();
        s.browser.go("http://localhost:46321/");
        let tab = s.browser.active.unwrap();
        s.browser.address = rune::TextEdit::new("file:///scratch/notes.txt");
        s.browser.submit_address();
        let mut rt = rune::Runtime::new(
            s,
            |s, _| {
                super::build(
                    s,
                    &crate::theme::kit(false, true),
                    &crate::theme::colors(false),
                    false,
                    (280.0, 400.0),
                    false,
                )
            },
            (280.0, 400.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        assert_eq!(rt.state.browser.active, Some(tab));
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.text.as_deref() == Some("Enter a web address that starts with https:// or http://."))
        );
    }

    /// Each in the middle of the room under the address bar, both ways, in the narrowest pane.
    #[test]
    fn messages_sit_in_the_middle_where_there_is_no_page() {
        use ::browser::{State, Why};
        let refused = |s: &mut crate::state::Molly| {
            s.browser.address = rune::TextEdit::new("ftp://files.example.com");
            s.browser.submit_address();
        };
        let cases: [(&str, State, bool); 4] = [
            (super::STATUS_KEY, State::Running, true),
            ("browser-empty", State::Running, false),
            ("browser-drawing-failed", State::Failed(Why::Drawing.into()), false),
            ("browser-no-engine", State::Unsupported, false),
        ];
        for size in [(268.0, 400.0), (504.0, 716.0)] {
            for (key, state, refuse) in cases.clone() {
                let mut s = crate::tests::hermetic();
                s.browser.pages.pretend(state);
                // Where there's no engine the hint would sit above the note.
                s.dev_servers.scanned = key == "browser-empty";
                if refuse {
                    refused(&mut s);
                }
                let mut rt = pane(s, size);
                rt.frame(0.0);
                let [x, y, w, h] = rect(&rt, key);
                let middle = (super::NAV_H + size.1) / 2.0;
                assert!((x + w / 2.0 - size.0 / 2.0).abs() < 1.0, "{key} in {size:?}: {x} {w}");
                assert!((y + h / 2.0 - middle).abs() < 1.0, "{key} in {size:?}: {y} {h}, not {middle}");
                assert!(x >= 0.0 && x + w <= size.0, "{key} fits {size:?}: {x} {w}");
            }
        }
    }

    #[test]
    fn a_long_list_of_servers_keeps_the_message_in_view() {
        let mut s = crate::tests::hermetic();
        s.browser.pages.pretend(::browser::State::Running);
        s.dev_servers.scanned = true;
        s.dev_servers.list = (0..30)
            .map(|n| crate::dev_servers::DevServer {
                port: 5173 + n,
                title: "Fernhill Pottery".into(),
                detail: "Vite".into(),
            })
            .collect();
        s.browser.address = rune::TextEdit::new("ftp://files.example.com");
        s.browser.submit_address();
        let mut rt = pane(s, (268.0, 400.0));
        rt.frame(0.0);
        let [_, top, _, tall] = rect(&rt, "dev-servers");
        let [_, y, _, h] = rect(&rt, super::STATUS_KEY);
        assert!(top + tall <= y && y + h <= 400.0, "list {top} {tall}, message {y} {h}");
    }

    #[test]
    fn a_message_stays_under_the_address_bar_while_a_page_shows() {
        let mut s = crate::tests::hermetic();
        s.browser.pages.stand_in();
        let tab = s.browser.pages.open("http://localhost:46321/");
        s.browser.tabs.push(tab);
        s.browser.active = Some(tab);
        s.browser.address = rune::TextEdit::new("https://ana:tulip@example.com");
        s.browser.submit_address();
        let mut rt = pane(s, (268.0, 400.0));
        rt.frame(0.0);
        let [_, y, _, h] = rect(&rt, super::STATUS_KEY);
        let [_, page, _, _] = rect(&rt, &format!("browser-page-{tab}"));
        assert_eq!((y, y + h), (super::NAV_H, page));
    }

    fn pane(s: crate::state::Molly, size: (f32, f32)) -> rune::Runtime<crate::state::Molly> {
        let view: fn(&_, &mut _) -> _ = |s, _| {
            let (k, mc) = (crate::theme::kit(false, true), crate::theme::colors(false));
            super::build(s, &k, &mc, false, (268.0, 400.0), false)
        };
        rune::Runtime::new(s, view, size, rune::Env::new(false, 1.0))
    }

    fn rect(rt: &rune::Runtime<crate::state::Molly>, key: &str) -> [f32; 4] {
        rt.elements().into_iter().find(|el| el.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("no {key}")).rect
    }

    #[test]
    fn a_long_browser_notice_wraps_without_covering_its_actions() {
        let mut rt = rune::Runtime::new(
            crate::tests::hermetic(),
            |_, _| {
                let k = crate::theme::kit(false, true);
                let mc = crate::theme::colors(false);
                super::bar(
                    "browser-permission",
                    "preview.localhost:46321 wants to use your camera and notifications".into(),
                    [("block", "Block"), ("once", "Allow this time"), ("always", "Always allow")]
                        .into_iter()
                        .map(|(key, label)| super::button(key, label, false, true, &k, &mc, |_, _| {}))
                        .collect(),
                    Some(Box::new(|_| {})),
                    &k,
                    &mc,
                )
            },
            (268.0, 380.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let bounds = |key| rt.elements().into_iter().find(|el| el.key.as_deref() == Some(key)).unwrap().rect;
        let notice = bounds("browser-permission");
        let message = bounds("browser-permission-message");
        assert!(message[3] > 24.0, "the long notice must wrap: {message:?}");
        for key in ["block", "once", "always", "browser-permission-dismiss"] {
            let action = bounds(key);
            let separated = action[1] >= message[1] + message[3] || action[0] >= message[0] + message[2];
            assert!(
                separated && action[0] + action[2] <= notice[0] + notice[2],
                "{key} {action:?} overlaps {message:?} or overflows {notice:?}"
            );
        }
    }

    #[test]
    fn repeated_page_dialog_fits_the_narrow_rail_and_takes_keyboard_focus() {
        let mut s = crate::tests::hermetic();
        let _engine = s.browser.pages.stand_in();
        s.browser.go("http://127.0.0.1/");
        let tab = s.browser.pages.engine_number(s.browser.active.unwrap()).unwrap();
        let dialog = super::Dialog {
            kind: super::DialogKind::Confirm,
            origin: "http://127.0.0.1".into(),
            text: "Offline confirm?".into(),
            typed: String::new(),
            can_stop: true,
        };
        s.browser.pages.say(::browser::message::ToMolly::AsksDialog { tab, id: 1, dialog });
        let ready = |s: &crate::state::Molly| s.browser.active_tab().unwrap().dialog.as_ref().unwrap().ready;
        s.browser.step(true);
        assert!(!ready(&s), "nobody presses what they haven't read");
        std::thread::sleep(std::time::Duration::from_millis(550));
        s.browser.step(true);
        assert!(ready(&s));
        let mut rt = rune::Runtime::new(
            s,
            |s, _| {
                let k = crate::theme::kit(false, true);
                let mc = crate::theme::colors(false);
                let tab = s.browser.active.unwrap();
                rune::el()
                    .key(format!("browser-page-{tab}"))
                    .w_full()
                    .h_full()
                    .child(rune::el().key("browser-surface").size(50.0, 50.0).focusable(true))
                    .child(super::dialog_card(
                        s,
                        tab,
                        s.browser.pages.tab(tab).unwrap().dialog.as_ref().unwrap(),
                        &k,
                        &mc,
                    ))
            },
            (312.0, 380.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        assert_eq!(rt.presented_focus_key(), Some("browser-dialog"));
        let bounds = |key| rt.elements().into_iter().find(|el| el.key.as_deref() == Some(key)).unwrap().rect;
        let card = bounds("browser-dialog");
        for key in ["browser-dialog-stop", "browser-dialog-cancel", "browser-dialog-accept"] {
            let action = bounds(key);
            assert!(
                action[0] >= card[0] && action[0] + action[2] <= card[0] + card[2],
                "{key} {action:?} overflows the dialog {card:?}"
            );
        }
        for _ in 0..4 {
            rt.key(rune::KeyEvent::from(rune::Key::Tab));
            rt.frame(0.0);
            assert!(rt.presented_focus_key().is_some_and(|key| key.starts_with("browser-dialog-")));
        }
    }

    #[test]
    fn a_release_never_asks_people_to_run_a_developer_script() {
        let line = not_installed_line(false);
        assert!(!line.contains(".sh"), "{line}");
        assert!(not_installed_line(true).contains("scripts/build-engine.sh"));
    }

    const PANE: (f32, f32) = (480.0, 600.0);
    const CARD: (f32, f32) = (320.0, 110.0);

    #[test]
    fn the_comment_card_never_covers_its_element_or_leaves_the_page() {
        // Room below: just under the element, lined up with it.
        assert_eq!(place_card(Some([40.0, 100.0, 120.0, 30.0]), CARD, PANE), (40.0, 138.0));
        // Near the bottom: above it.
        assert_eq!(place_card(Some([40.0, 520.0, 120.0, 30.0]), CARD, PANE), (40.0, 402.0));
        // Near the right edge: pulled back inside.
        assert_eq!(place_card(Some([400.0, 100.0, 60.0, 30.0]), CARD, PANE), (152.0, 138.0));
        // An element taller than the page leaves room nowhere: along the bottom.
        assert_eq!(place_card(Some([0.0, 0.0, 480.0, 600.0]), CARD, PANE), (8.0, 482.0));
        // No box known: centred at the top.
        assert_eq!(place_card(None, CARD, PANE), (80.0, 8.0));
        // A pane narrower than the card still starts inside it.
        assert_eq!(place_card(Some([10.0, 10.0, 20.0, 20.0]), CARD, (200.0, 300.0)), (8.0, 38.0));
    }

    #[test]
    fn navigation_failures_explain_the_next_step() {
        let said = |why: &str| super::page_failure(&super::Broke::Load(why.into()));
        assert!(super::page_failure(&super::Broke::Crashed).contains("Reload"));
        assert!(said("net::ERR_INTERNET_DISCONNECTED").contains("offline"));
        assert!(said("net error -102").contains("server"));
        assert!(said("ERR_CERT_DATE_INVALID").contains("certificate"));
        assert!(said("ERR_UNEXPECTED").contains("ERR_UNEXPECTED"));
    }

    #[test]
    fn damaged_files_are_tried_again_and_a_stopped_browser_restarts() {
        use super::Why;
        assert_eq!(super::failure(&Why::Damaged.into()), ("The browser's files are damaged".to_owned(), true));
        assert_eq!(super::failure(&Why::Stopped.into()), ("The browser stopped unexpectedly".to_owned(), false));
        assert!(!super::failure(&Why::Hung.into()).1);
    }
}
