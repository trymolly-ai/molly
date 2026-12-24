//! The rail's Browser tab: tabs, the navigation bar, the page (a Chromium surface), and what a
//! page asks of the person on top of it. State and engine plumbing live in `browser.rs`.

use crate::streamer::{self, one_line, text};
use browser_pane::{
    BrowserHost, ContextMenuCommand, DialogKind, Fault, Net, PermissionDecision, PermissionKind, host_of,
};
use rune::{El, Icon, Tx, col, el, icon, row};
use rune_kit::{Kit, Spinner, TextInput};

use crate::browser::{ADDRESS_KEY, AUTH_USER_KEY, FIND_KEY, PROMPT_KEY, Phase, SURFACE_KEY, open_external};
use crate::find_bar::{self, Found};
use crate::overlays::dialogs::quiet_labeled;
use crate::pages::empty::empty;
use crate::state::Molly;
use crate::{icons, theme};

const NAV_H: f32 = crate::rail::BAR_H;
const MENU_W: f32 = 220.0;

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
    b.host.set_color_scheme(dark);
    let mut root = col().key("browser-pane").w_full().grow(1.0).min_h(0.0);
    if b.tabs.len() > 1 || (b.active.is_none() && !b.tabs.is_empty()) {
        root = root.child(tab_strip(s, k, mc));
    }
    s.browser.notes.look.set((dark, k.motion.control == rune::Spring::NONE));
    root = root.child(nav_bar(s, k, mc));
    let strip = if b.tabs.len() > 1 || (b.active.is_none() && !b.tabs.is_empty()) { crate::tabs::STRIP_H } else { 0.0 };
    let status =
        b.status.as_ref().map(|note| text(note.clone()).font(k.ty.small).color(mc.text_muted).wrap().min_w(0.0));
    let status_height = if status.is_some() { 56.0 } else { 0.0 };
    if let Some(status) = status {
        root = root.child(
            col()
                .key("browser-address-status")
                .role("status")
                .w_full()
                .h(status_height)
                .px(12.0)
                .center_y()
                .child(status),
        );
    }
    let page_area = (area.0, (area.1 - NAV_H - strip - status_height).max(0.0));
    root.child(body(s, k, mc, page_area, software))
}

fn tab_strip(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> El {
    let c = &k.c;
    let b = &s.browser;
    let tabs = b
        .tabs
        .iter()
        .filter_map(|&id| {
            let t = b.host.tab(id)?;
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
    let (back, fwd, loading) = tab.map_or((false, false, false), |t| (t.can_go_back, t.can_go_forward, t.loading));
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
    } else if external.is_none() {
        Some("Open a page first")
    } else if tab.is_some_and(|t| t.load_error.is_some()) {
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

/// The setup bar's width and thickness.
const SETUP_BAR: (f32, f32) = (200.0, 4.0);

/// Where the engine is, in the shape of every empty page: one line, then the setup bar with its size
/// beneath or the next step. The bar's fill springs to each new size, and lands
/// at once under Reduce Motion.
fn setup(
    line: impl Into<String>,
    progress: Option<(f32, String)>,
    action: Option<El>,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let bar = progress.map(|(frac, caption)| {
        let (w, h) = SETUP_BAR;
        let fill = el()
            .key("browser-setup-fill")
            .w(w * frac.clamp(0.0, 1.0))
            .h(h)
            .radius(h / 2.0)
            .fill(mc.primary_key)
            .motion(theme::settle(k));
        let bar = row()
            .key("browser-setup-bar")
            .role("progressbar")
            .label(caption.clone())
            .w(w)
            .h(h)
            .radius(h / 2.0)
            .fill(mc.card_edge)
            .child(fill);
        let caption = text(caption).font(k.ty.text_xsmall.features("'tnum' 1")).color(k.c.text_muted);
        col().center().gap(8.0).child(bar).child(caption)
    });
    let next = (bar.is_some() || action.is_some())
        .then(|| col().items_center().gap(theme::SETTINGS_PAD).children(bar).children(action));
    empty(line, None, next, k).key("browser-setup")
}

/// What the Browser tab says when this build has no engine download. Only a development build
/// (`dev`) points at the script that builds the engine here; people using a release never see it.
/// `install-local.sh` builds the engine only on a Mac; elsewhere a development build has none.
pub(crate) fn not_installed_line(dev: bool) -> &'static str {
    if dev && cfg!(target_os = "macos") {
        "Run install-local.sh to install the browser"
    } else {
        "The browser isn't available in this version yet"
    }
}

/// A failure in a few plain words, and whether Try again sets the browser up again (else it
/// restarts one that ran).
fn failure(fault: &Fault) -> (String, bool) {
    let mb = |b: &u64| b.div_ceil(1_000_000);
    let line = match fault {
        Fault::Unreachable { why: Net::Secure, .. } => "Couldn't connect securely to download the browser".to_owned(),
        Fault::Unreachable { why: Net::Proxy, .. } => "The proxy stopped the browser download".to_owned(),
        Fault::Unreachable { .. } => "Couldn't connect to download the browser".to_owned(),
        Fault::Blocked { .. } => "The network blocked the browser download".to_owned(),
        Fault::Server { status: 404 | 410, .. } => "The browser download wasn't found".to_owned(),
        Fault::Server { .. } => "The download server isn't working right now".to_owned(),
        Fault::Unexpected { .. } => "The network answered instead of the download server".to_owned(),
        Fault::Interrupted { have, total } => format!("The download stopped at {} of {} MB", mb(have), mb(total)),
        Fault::Corrupt => "The download was damaged".to_owned(),
        Fault::Untrusted(_) => "The download didn't pass its security check".to_owned(),
        Fault::NoSpace { need, .. } => format!("The browser needs {} MB of free disk space", mb(need)),
        Fault::DiskFull => "The disk is full".to_owned(),
        Fault::NoMemory => "Not enough memory to set up the browser".to_owned(),
        Fault::Write(_) | Fault::Dirs(_) => "Couldn't save the browser's files".to_owned(),
        Fault::Busy => "Another app is downloading the browser".to_owned(),
        Fault::NotPublished | Fault::Incompatible { .. } => "No browser download fits this version of Molly".to_owned(),
        Fault::Damaged(_) => "The browser's files are damaged".to_owned(),
        Fault::Launch(_) | Fault::Prevented(_) => "The browser couldn't start".to_owned(),
        Fault::Exited(_) => "The browser quit while starting".to_owned(),
        Fault::Stopped { .. } => "The browser stopped unexpectedly".to_owned(),
        Fault::OutOfMemory => "The browser ran out of memory".to_owned(),
        Fault::Hung => "The browser isn't responding".to_owned(),
        #[cfg(windows)]
        Fault::Drawing => {
            "The Browser couldn't start drawing on this PC. Links open in your default browser.".to_owned()
        }
    };
    let setup = !matches!(
        fault,
        Fault::Launch(_)
            | Fault::Prevented(_)
            | Fault::Exited(_)
            | Fault::Stopped { .. }
            | Fault::OutOfMemory
            | Fault::Hung
    );
    (line, setup)
}

/// Why a design's page can't run yet, and whether setting the browser up is what helps.
pub(crate) fn unready(b: &crate::browser::Browser) -> Option<(String, bool)> {
    match b.phase() {
        Phase::Page | Phase::Starting => None,
        Phase::Downloading { done, total } => {
            Some((format!("Setting up the browser, {}", progress(done, total).1), false))
        }
        Phase::Verifying => Some(("Setting up the browser".to_owned(), false)),
        Phase::Paused(why) => Some((why, true)),
        Phase::NotInstalled if BrowserHost::engine_downloadable() => {
            Some(("Designs run in Molly’s browser".to_owned(), true))
        }
        Phase::NotInstalled => Some((not_installed_line(cfg!(debug_assertions)).to_owned(), false)),
        Phase::Unsupported => Some(("The browser isn't available on this computer".to_owned(), false)),
        Phase::Failed(fault) => Some(failure(&fault)),
    }
}

/// The download's size so far, against the whole once the index has said it.
fn progress(done: u64, total: Option<u64>) -> (f32, String) {
    let mb = |b: u64| b.div_ceil(1_000_000);
    match total.filter(|&t| t > 0) {
        Some(t) => {
            let amount = if done >= t {
                mb(t).to_string()
            } else if done < 1_000_000 && done > 0 {
                "<1".to_owned()
            } else {
                (done / 1_000_000).to_string()
            };
            ((done.min(t) as f64 / t as f64) as f32, format!("{amount} MB of {} MB", mb(t)))
        }
        None if done == 0 => (0.0, "Starting the download".to_owned()),
        None => (0.0, format!("{} MB", mb(done))),
    }
}

fn body(s: &Molly, k: &Kit, mc: &theme::MollyColors, area: (f32, f32), software: bool) -> El {
    let b = &s.browser;
    let phase = b.phase();
    let tab = b.active_tab();
    let set_up = |label: &'static str| {
        Some(button("browser-retry", label, false, true, k, mc, |s: &mut Molly, _| s.browser.host.retry_install()))
    };
    let cancel = || {
        Some(button("browser-cancel-setup", "Cancel setup", false, true, k, mc, |s: &mut Molly, _| {
            s.browser.cancel_setup()
        }))
    };
    // The page asked for (the tab's address, else what's in the address bar), opened in the
    // Mac's default browser; with nothing asked for there's nothing to open.
    let external = |s: &Molly| {
        let url = s.browser.active_tab().map(|t| t.url.clone()).unwrap_or_else(|| s.browser.address.text.clone());
        let url = if url.trim().is_empty() { String::new() } else { browser_pane::resolve_address(&url) };
        if url.is_empty() || url == "about:blank" {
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
    // Look again for a download, or open the page in the Mac's browser meanwhile:
    // Check again stays a next step when there's no address to open yet.
    let check_or_open = |s: &Molly| {
        Some(
            row()
                .key("browser-setup-actions")
                .flex_wrap()
                .gap(8.0)
                .center_y()
                .children(set_up("Check again"))
                .children(external(s)),
        )
    };
    // With no engine to come, an empty tab still lists the local servers; they open in the
    // default browser, under a line that says why.
    let no_engine = match &phase {
        Phase::NotInstalled => {
            (!BrowserHost::engine_downloadable()).then(|| not_installed_line(cfg!(debug_assertions)).to_owned())
        }
        Phase::Unsupported => Some("The browser isn't available on this computer".to_owned()),
        Phase::Failed(fault @ (Fault::NotPublished | Fault::Incompatible { .. })) => Some(failure(fault).0),
        _ => None,
    };
    #[cfg(windows)]
    if matches!(phase, Phase::Failed(Fault::Drawing)) {
        let line = failure(&Fault::Drawing).0;
        if tab.is_none() {
            let note = text(line).key("browser-drawing-failed").font(k.ty.small).color(mc.text_muted).wrap();
            return start_page(s, k, mc, Some(note));
        }
        return setup(line, None, external(s), k, mc);
    }
    if let Some(line) = no_engine.filter(|_| tab.is_none() && b.address.text.trim().is_empty()) {
        let note = col()
            .key("browser-no-engine")
            .w_full()
            .items_start()
            .child(
                text(format!("{line}. These open in your default browser."))
                    .font(k.ty.small)
                    .color(mc.text_muted)
                    .wrap()
                    .px(theme::GUTTER),
            )
            .child(crate::pages::settings::row_action("browser-retry", "Check again", k, mc, |s| {
                s.browser.host.retry_install()
            }));
        return start_page(s, k, mc, Some(note));
    }
    match phase {
        Phase::Page | Phase::Starting if tab.is_none() => start_page(s, k, mc, None),
        Phase::Page => page(s, tab.expect("guarded above"), k, mc, area, software),
        Phase::Starting => setup("Starting the browser", None, None, k, mc),
        Phase::Downloading { done, total } => {
            setup("Setting up the browser", Some(progress(done, total)), cancel(), k, mc)
        }
        Phase::Verifying => {
            setup("Setting up the browser", Some((1.0, "Checking the download".to_owned())), None, k, mc)
        }
        Phase::Paused(why) => setup(why, None, set_up("Download now"), k, mc),
        Phase::NotInstalled if BrowserHost::engine_downloadable() => {
            setup("The browser isn't set up yet", None, set_up("Set up the browser"), k, mc)
        }
        // No download in this build: a development build builds the engine on this Mac; a
        // release says so plainly and offers the Mac's own browser meanwhile.
        Phase::NotInstalled => {
            let dev = cfg!(debug_assertions);
            let actions = if dev { set_up("Check again") } else { check_or_open(s) };
            setup(not_installed_line(dev), None, actions, k, mc)
        }
        Phase::Unsupported => setup("The browser isn't available on this computer", None, external(s), k, mc),
        Phase::Failed(fault) => {
            let (line, again) = failure(&fault);
            let action = match fault {
                // A download may be published later; meanwhile the Mac's own browser opens the page.
                Fault::NotPublished | Fault::Incompatible { .. } => check_or_open(s),
                _ if again => set_up("Try again"),
                _ => set_up("Restart the browser"),
            };
            setup(line, None, action, k, mc)
        }
    }
}

/// Under the address bar: the local servers this computer is running, one press each, in one
/// group that stays put as servers start and stop. With none, how to start one. With no engine
/// (`no_engine` says why, with its next step), each server opens in the default browser.
const PLACE_H: f32 = 32.0;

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
    let hint = (s.dev_servers.scanned && pages.is_empty() && rows.is_empty()).then(|| {
        text("Pages your agent makes and sites running on this computer show up here.")
            .key("browser-empty")
            .font(k.ty.ui)
            .color(mc.text_muted)
            .wrap()
            .px(theme::GUTTER)
            .pt(6.0)
    });
    col()
        .key("dev-servers")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            col()
                .w_full()
                .max_w(640.0)
                .gap(16.0)
                .px(crate::rail::BTN_INSET)
                .py(theme::GUTTER)
                .children((!pages.is_empty()).then(|| group("Pages in this chat", pages)))
                .children((!rows.is_empty()).then(|| group("Local servers", rows)))
                .children(hint)
                .children(no_engine),
        )
        .scroll(rune::ScrollSpec::default())
}

fn page_failure(why: &str) -> String {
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
        "page_crashed" => "The page stopped responding and closed. Reload to open it again.".into(),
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

fn page(
    s: &Molly,
    t: &browser_pane::BrowserTab,
    k: &Kit,
    mc: &theme::MollyColors,
    area: (f32, f32),
    software: bool,
) -> El {
    let b = &s.browser;
    let agent = s.agent_uses_browser();
    let area = if agent.is_some() { (area.0, (area.1 - AGENT_STRIP).max(0.0)) } else { area };
    let id = t.id;
    let surface = b
        .host
        .surface_el::<Molly>(
            SURFACE_KEY,
            id,
            s.ui_scale,
            1.0,
            software,
            |s| &mut s.browser.host,
            |s, _| {
                s.browser.menu_action(None);
            },
        )
        .on_key_preview(|s: &mut Molly, ev, tx| crate::browser_notes_view::keys(s, ev, tx) || s.notes_page_key(ev, tx));
    let mut stack =
        el().key(format!("browser-page-{id}")).w_full().grow(1.0).min_h(0.0).fill(mc.page_card).child(surface);

    if let Some(why) = t.load_error.as_ref().filter(|_| !t.loading) {
        stack = stack.child(col().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(mc.page_card).child(empty(
            "This page didn't load",
            Some(page_failure(why)),
            Some(quiet_labeled("browser-reload-page", "Reload page", k, mc, move |s| s.browser.host.reload(id))),
            k,
        )));
    }

    // Commenting sits under the page's own notices, so a permission or dialog still shows.
    if let Some(set) = b.notes_here().filter(|set| set.on) {
        stack = stack.children(crate::browser_notes_view::layer(s, set, k, mc, area));
    }

    let mut bars = col().pin(Some(8.0), Some(8.0), Some(8.0), None).gap(8.0);
    let mut any_bar = false;
    if b.find_open {
        bars = bars.child(find_in_page(s, t, k, mc));
        any_bar = true;
    }
    if let Some(q) = t.prompts.permission.active() {
        let armed = t.prompts.permission.armed();
        let req = q.request.id;
        let what = q.request.kinds.iter().map(|k| permission_name(*k)).collect::<Vec<_>>().join(" and ");
        let msg = format!("{} wants to use your {what}", host_of(&q.request.origin));
        bars = bars.child(bar(
            "browser-permission",
            msg,
            vec![
                button("browser-permission-block", "Block", false, armed, k, mc, move |s, _| {
                    s.browser.answer_permission(id, req, PermissionDecision::BlockOnce)
                }),
                button("browser-permission-once", "Allow this time", false, armed, k, mc, move |s, _| {
                    s.browser.answer_permission(id, req, PermissionDecision::AllowOnce)
                }),
                button("browser-permission-always", "Always allow", true, armed, k, mc, move |s, _| {
                    s.browser.answer_permission(id, req, PermissionDecision::AllowAlways)
                }),
            ],
            Some(Box::new(move |s: &mut Molly| s.browser.answer_permission(id, req, PermissionDecision::Dismiss))),
            k,
            mc,
        ));
        any_bar = true;
    }
    if let Some((_, count, live)) = t.prompts.popup.blocked() {
        let msg = if count > 1 { format!("{count} pop-ups blocked") } else { "Pop-up blocked".to_owned() };
        bars = bars.child(bar(
            "browser-popup",
            if live { msg } else { format!("{msg} · request expired") },
            live.then(|| {
                button("browser-popup-open", "Open pop-up", true, true, k, mc, move |s, _| {
                    if s.browser.at_capacity() {
                        s.notify(crate::browser::TAB_LIMIT);
                    } else {
                        s.browser.open_blocked_popup(id);
                    }
                })
            })
            .into_iter()
            .collect(),
            Some(Box::new(move |s: &mut Molly| {
                s.browser.host.dismiss_blocked_popup(id);
            })),
            k,
            mc,
        ));
        any_bar = true;
    }
    if let Some((tab, url)) = b.app_link.as_ref().filter(|(tab, _)| *tab == id) {
        let scheme = url.split(':').next().unwrap_or_default().to_owned();
        let (url, tab) = (url.clone(), *tab);
        bars = bars.child(bar(
            "browser-app-link",
            format!("This page wants to open a {scheme}: link in another app"),
            vec![button("browser-app-link-open", "Open link", true, true, k, mc, move |s, _| {
                open_external(&url);
                s.browser.app_link = None;
            })],
            Some(Box::new(move |s: &mut Molly| {
                if s.browser.app_link.as_ref().is_some_and(|(t, _)| *t == tab) {
                    s.browser.app_link = None;
                }
            })),
            k,
            mc,
        ));
        any_bar = true;
    }
    if any_bar {
        stack = stack.child(bars);
    }

    if let Some(d) = t.prompts.dialog.open() {
        stack = stack.child(dialog_card(s, id, d, t.prompts.dialog.armed(), t.prompts.dialog.repeat(), k, mc));
    } else if let Some(q) = t.prompts.auth.active() {
        stack = stack.child(auth_card(s, id, q.challenge.id, &q.challenge, t.prompts.auth.armed(), k, mc));
    }

    if let Some(m) = b.menu.as_ref().filter(|m| m.tab == id) {
        stack = stack.child(context_menu(&m.menu, id, k, mc, area));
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

fn permission_name(kind: PermissionKind) -> &'static str {
    match kind {
        PermissionKind::Camera => "camera",
        PermissionKind::Microphone => "microphone",
        PermissionKind::Location => "location",
        PermissionKind::Notifications => "notifications",
        PermissionKind::ClipboardRead => "clipboard",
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

fn find_in_page(s: &Molly, t: &browser_pane::BrowserTab, k: &Kit, mc: &theme::MollyColors) -> El {
    let query = &s.browser.find.text;
    // Nothing is said while the page is still looked through.
    let found =
        t.find.matches().filter(|_| !query.is_empty() && t.find.query() == query).map(|(active, total)| Found {
            at: Some(usize::try_from(active).unwrap_or(1).saturating_sub(1)),
            total: usize::try_from(total).unwrap_or(0),
        });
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

fn dialog_card(
    s: &Molly,
    tab: u64,
    d: &browser_pane::PageDialog,
    armed: bool,
    repeat: bool,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let c = &k.c;
    let id = d.id;
    let site = if d.origin.is_empty() { "This page".to_owned() } else { host_of(&d.origin) };
    let title = match d.kind {
        DialogKind::Leave => "Leave this page?".to_owned(),
        _ => format!("{site} says"),
    };
    let mut body = col().gap(8.0).child(text(title.clone()).font(k.ty.ui_medium).color(c.text_base));
    if !d.message.is_empty() && d.kind != DialogKind::Leave {
        body = body.child(text(d.message.clone()).font(k.ty.ui).color(c.text_base).max_lines(12));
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
    if repeat {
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

fn auth_card(
    s: &Molly,
    tab: u64,
    id: u64,
    ch: &browser_pane::AuthChallenge,
    armed: bool,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    let c = &k.c;
    let title = format!("Sign in to {}", ch.host);
    let mut body = col().gap(8.0).child(text(title.clone()).font(k.ty.ui_medium).color(c.text_base));
    if !ch.realm.is_empty() {
        body = body.child(text(ch.realm.clone()).font(k.ty.ui).color(c.text_muted).max_lines(3));
    }
    if ch.scheme.eq_ignore_ascii_case("http") || ch.origin.starts_with("http://") {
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
    Engine(ContextMenuCommand),
    NewTab(String),
    Copy(String),
    External(String),
    /// Selected text, or the page itself with `None`, into the chat.
    Chat(Option<String>),
}

fn context_menu(m: &browser_pane::PageContextMenu, tab: u64, k: &Kit, mc: &theme::MollyColors, area: (f32, f32)) -> El {
    let c = &k.c;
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
    if m.is_editable && !m.suggestions.is_empty() {
        section(
            &mut items,
            m.suggestions
                .iter()
                .take(4)
                .map(|w| {
                    (
                        "suggestion",
                        w.clone(),
                        MenuAct::Engine(ContextMenuCommand::ReplaceMisspelling { word: w.clone() }),
                    )
                })
                .collect(),
        );
    }
    if let Some(link) = m.link_url.clone().filter(|u| !u.is_empty()) {
        section(
            &mut items,
            vec![
                ("link-tab", "Open link in new tab".into(), MenuAct::NewTab(link.clone())),
                ("link-external", "Open link in default browser".into(), MenuAct::External(link.clone())),
                ("link-copy", "Copy link".into(), MenuAct::Copy(link)),
            ],
        );
    }
    if m.is_image || m.has_image_contents {
        let mut add = Vec::new();
        if m.has_image_contents {
            add.push(("image-copy", "Copy image".into(), MenuAct::Engine(ContextMenuCommand::CopyImage)));
        }
        if let Some(src) = m.src_url.clone().filter(|u| !u.is_empty()) {
            add.push((
                "image-save",
                "Save image".into(),
                MenuAct::Engine(ContextMenuCommand::SaveImage { url: src.clone() }),
            ));
            add.push(("image-copy-address", "Copy image address".into(), MenuAct::Copy(src)));
        }
        section(&mut items, add);
    }
    let mut edit = Vec::new();
    if m.is_editable && m.can_cut {
        edit.push(("cut", "Cut".into(), MenuAct::Engine(ContextMenuCommand::Cut)));
    }
    if m.can_copy && !m.selection_text.is_empty() {
        edit.push(("copy", "Copy".into(), MenuAct::Engine(ContextMenuCommand::Copy)));
    }
    if m.is_editable && m.can_paste {
        edit.push(("paste", "Paste".into(), MenuAct::Engine(ContextMenuCommand::Paste)));
    }
    if m.is_editable && m.can_select_all {
        edit.push(("select-all", "Select all".into(), MenuAct::Engine(ContextMenuCommand::SelectAll)));
    }
    section(&mut items, edit);
    if items.is_empty() {
        section(
            &mut items,
            vec![
                ("back", "Back".into(), MenuAct::Engine(ContextMenuCommand::Back)),
                ("forward", "Forward".into(), MenuAct::Engine(ContextMenuCommand::Forward)),
                ("reload", "Reload".into(), MenuAct::Engine(ContextMenuCommand::Reload)),
            ],
        );
    }
    let selection = m.selection_text.trim();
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
                    MenuAct::Engine(cmd) => s.browser.menu_action(Some(cmd)),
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

    #[cfg(windows)]
    #[test]
    fn drawing_failure_explains_where_links_open() {
        assert_eq!(
            super::failure(&super::Fault::Drawing).0,
            "The Browser couldn't start drawing on this PC. Links open in your default browser."
        );
    }

    #[test]
    fn escape_closes_the_page_menu_before_find_when_the_page_has_focus() {
        let mut s = crate::tests::hermetic();
        s.rail.toggle();
        s.rail_tab = crate::state::RailTab::Browser;
        s.browser.go("http://localhost:46321/");
        let tab = s.browser.active.unwrap();
        s.browser.find_open = true;
        s.browser.menu = Some(crate::browser::Menu {
            tab,
            menu: serde_json::from_value(serde_json::json!({"id": 1, "x": 20, "y": 20})).unwrap(),
        });
        let mut rt = rune::Runtime::new(
            s,
            |s, _| {
                let tab = s.browser.active_tab().unwrap();
                super::page(
                    s,
                    tab,
                    &crate::theme::kit(false, true),
                    &crate::theme::colors(false),
                    (420.0, 380.0),
                    false,
                )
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
            menu: serde_json::from_value(serde_json::json!({"id": 1, "x": 20, "y": 20})).unwrap(),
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
                    false,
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
                .any(|el| el.text.as_deref() == Some("Only HTTP, HTTPS, and about:blank URLs are supported."))
        );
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
        let mut rt = rune::Runtime::new(
            crate::tests::hermetic(),
            |s, _| {
                let k = crate::theme::kit(false, true);
                let mc = crate::theme::colors(false);
                let dialog = browser_pane::PageDialog {
                    id: 1,
                    kind: browser_pane::DialogKind::Confirm,
                    origin: "http://127.0.0.1".into(),
                    message: "Offline confirm?".into(),
                    default_text: String::new(),
                };
                rune::el()
                    .key("browser-page-1")
                    .w_full()
                    .h_full()
                    .child(rune::el().key("browser-surface").size(50.0, 50.0).focusable(true))
                    .child(super::dialog_card(s, 1, &dialog, true, true, &k, &mc))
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
        assert!(!line.contains("install-local"), "{line}");
        assert!(!line.contains(".sh"), "{line}");
        assert_eq!(
            not_installed_line(true).contains("install-local.sh"),
            cfg!(target_os = "macos"),
            "the script builds a Mac engine only"
        );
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
        assert!(super::page_failure("net::ERR_INTERNET_DISCONNECTED").contains("offline"));
        assert!(super::page_failure("net error -102").contains("server"));
        assert!(super::page_failure("ERR_CERT_DATE_INVALID").contains("certificate"));
        assert!(super::page_failure("ERR_UNEXPECTED").contains("ERR_UNEXPECTED"));
    }

    #[test]
    fn the_setup_caption_counts_megabytes_and_never_passes_the_whole() {
        use super::progress;
        assert_eq!(progress(52_400_000, Some(124_800_000)).1, "52 MB of 125 MB");
        assert!((progress(62_400_000, Some(124_800_000)).0 - 0.5).abs() < 1e-6);
        assert_eq!(progress(0, None), (0.0, "Starting the download".to_owned()));
        assert_eq!(progress(3_000_000, None), (0.0, "3 MB".to_owned()));
        assert_eq!(progress(130_000_000, Some(124_800_000)), (1.0, "125 MB of 125 MB".into()));
    }

    #[test]
    fn a_failed_download_tries_again_and_a_stopped_browser_restarts() {
        use browser_pane::{Fault, Net};
        let (line, again) = super::failure(&Fault::Unreachable { host: "github.com".into(), why: Net::NotFound });
        assert_eq!((line.as_str(), again), ("Couldn't connect to download the browser", true));
        assert_eq!(
            super::failure(&Fault::Interrupted { have: 42_000_000, total: 118_000_000 }).0,
            "The download stopped at 42 of 118 MB"
        );
        assert!(!super::failure(&Fault::Hung).1);
        assert!(super::failure(&Fault::Damaged(1)).1);
    }
}
