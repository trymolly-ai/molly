//! What the first run draws. It takes the whole window, and every part of the shell it shows is
//! the shell's own and in the shell's own place: the card, the wordmark's line, the name at the
//! bottom left. So nothing is swapped at the end; the card widens and the sidebar comes in.

use rune::{Cx, El, Icon, ScrollSpec, Spring, SpringPair, Transition, col, el, icon, row, text};
use rune_kit::{Kit, Spinner};

use super::install::Stage;
use super::{Step, arrival, art, lead::Lead};
use crate::bring_in::view::chats;
use crate::icons;
use crate::installer;
use crate::overlays::dialogs;
use crate::pages::welcome::{AgentState, status_label};
use crate::shell::{self, provider_mark};
use crate::state::{Molly, ProviderInfo};
use crate::theme::{self, GUTTER, MollyColors};

/// The column every step's words, choices and keys share: as wide as the three themes side by side.
pub(super) const COLUMN: f32 = 58.0 * GUTTER;
/// A step from its title to Back, in the middle of a card with more room. It's one height for all
/// of them, so the title and the main key stay where they were from step to step.
const STEP_H: f32 = 60.0 * GUTTER;
/// The same for a step that has only its words and its keys.
const LEAD_H: f32 = 21.5 * GUTTER;
/// After a key at a row's end, so its word ends where a check does.
const KEY_END: f32 = 0.5 * GUTTER;
/// The picture's share of the window beside the card, and the window it needs.
const SIDE: [f32; 2] = [33.0 * GUTTER, 43.0 * GUTTER];
const SIDE_ROOM: f32 = 108.0 * GUTTER;
const HEADER_H: f32 = theme::PANE_HEADER_H;
pub(super) const KEY_H: f32 = 4.0 * GUTTER;
/// The main key.
pub(super) const NEXT_H: f32 = 5.0 * GUTTER;
pub(super) const NEXT_PAD: f32 = 3.0 * GUTTER;
const ROW_H: f32 = 44.0;
/// Room for most agents' names, so what is said about each starts in one place.
const NAME_W: f32 = 10.0 * GUTTER;
const TERMINAL_H: f32 = 26.0 * GUTTER;
/// The wordmark on Welcome, and the small one it turns into.
const MARK: f32 = 22.0 * GUTTER;
/// How far a step travels as it comes and goes.
const TRAVEL: f32 = 3.0 * GUTTER;
/// A window this short (a small one, or large text) gives its choices the room other gaps had.
const SHORT: f32 = 50.0 * GUTTER;
/// Agents to install shown before the rest are asked for.
const FIRST_INSTALLS: usize = 3;

/// Where the card starts: beside the picture, or at the window's edge when there's no room.
pub(super) fn card_left(width: f32) -> f32 {
    if width < SIDE_ROOM { GUTTER } else { (width * 0.27).round().clamp(SIDE[0], SIDE[1]) }
}

pub fn build(s: &Molly, step: Step, zoom: f32, cx: &mut Cx<Molly>) -> El {
    let dark = s.is_dark(cx.system_dark());
    let reduced = cx.is_reduced_motion();
    let still = reduced || cx.renderer_kind().is_cpu();
    let k = theme::ground_kit(dark, reduced);
    cx.focus_ring(2.0, 0.0, k.c.border_focus);
    let mc = theme::ground(dark);
    let size = cx.window_size();
    s.viewport.set(size);
    s.reduced_motion_seen.set(reduced);
    s.theme_reveal.seen.set(Some(crate::theme_reveal::Seen {
        system_dark: cx.system_dark(),
        still,
        ground: mc.tray,
        zoom,
    }));
    let line = shell::top_line(s, cx, zoom);
    let left = card_left(size.0);
    let beside = left > GUTTER;
    let welcome = step == Step::Welcome;

    let glass = crate::glass::look(s, cx);
    let picture = (!cx.renderer_kind().is_cpu() && (welcome || beside))
        .then(|| s.onboarding.art.layer(dark, mc.tray, left, reduced))
        .flatten();
    let named = line.named;
    let root = el()
        .key(shell::ROOT)
        .w_full()
        .h_full()
        .fill(crate::glass::ground(glass, &mc))
        .children(crate::glass::underlay(glass, &mc))
        .children(picture)
        // What the last key plays is made ready under the card before it's pressed.
        .children((s.at_last_step() && !still).then(arrival::warm))
        .child(
            el().key("onboarding-drag").pin(Some(0.0), Some(0.0), Some(0.0), None).h(GUTTER + HEADER_H).window_drag(),
        )
        .children((welcome && s.onboarding.shown).then(|| opening(size.1 < SHORT, s.onboarding.waiting, &k, &mc)))
        .children((!welcome).then(|| {
            // Its place is the chat card's, so at the end it only has to widen.
            let come = if reduced {
                Transition::opacity()
            } else {
                // Whole until it's out of the window: the picture's edge is under it. It goes a little
                // past it, so its last slow steps are out of sight.
                Transition::offset(size.0 - left + 5.0 * GUTTER, 0.0)
                    .fade_last(0.01)
                    .springs(SpringPair::new(art::ASIDE, art::ASIDE))
            };
            el().key("main-sheet")
                .role("main")
                .pin(Some(left), Some(GUTTER), Some(GUTTER), Some(GUTTER))
                .radius(theme::RADIUS_SHEET)
                .fill(mc.page_card)
                .motion(shell::sheet_spring(&k))
                .paint_order(shell::SHEET)
                .box_shadow(mc.elevation.sheet_contact)
                .box_shadow(mc.elevation.sheet_ambient)
                .transition(come)
                .child(card(s, step, (size.0 - left - GUTTER, size.1 - 2.0 * GUTTER), reduced, dark))
        }))
        .children((!welcome).then(|| {
            row()
                .key("window-chrome")
                .paint_order(shell::CHROME)
                .pin(Some(line.start), Some(GUTTER), None, None)
                .h(HEADER_H)
                .center_y()
                .motion(shell::sheet_spring(&k))
                .drawn_rect_into(&line.drawn)
                .children(named.then(|| small_mark(s.onboarding.art.settled(), &mc, still)))
        }))
        .children(crate::overlays::toast::dock(s, &k, dark, 20.0, None, true).map(|el| el.paint_order(shell::OVERLAY)));
    crate::overlays::build(s, &k, dark, [0.0, cx.window_size().0], cx)
        .into_iter()
        .fold(root, |root, overlay| root.child(overlay.paint_order(shell::OVERLAY)))
        .children(s.theme_reveal.layer().map(|el| el.paint_order(shell::REVEAL)))
        .children(crate::window_buttons::layer(s, cx).into_iter().map(|el| el.paint_order(shell::LIGHTS)))
}

/// Welcome's wordmark flies to its small place as the card comes in. Only here: past a sidebar or
/// a page of words it would cross them.
fn flying(mark: El, still: bool) -> El {
    if still { mark } else { mark.matched("onboarding-wordmark").matched_motion(art::ASIDE) }
}

/// The shell's wordmark. On its way there it is the large one drawn small, which stays sharp.
fn small_mark(landed: bool, mc: &MollyColors, still: bool) -> El {
    if still || landed {
        return flying(shell::wordmark("sidebar-wordmark", shell::WORDMARK_W, mc.text_quiet), still);
    }
    flying(
        row()
            .key("sidebar-wordmark")
            .label("Molly")
            .size(shell::WORDMARK_W, shell::WORDMARK_H)
            .center_y()
            .clip_soft(0.0)
            .child(
                icon(&crate::wordmark::MOLLY_WORDMARK, MARK)
                    .key("large")
                    .transition(Transition::none())
                    .color(mc.text_quiet)
                    .scale(shell::WORDMARK_W / MARK)
                    .origin(0.0, 0.5),
            ),
        still,
    )
}

// ── Welcome ──

fn opening(short: bool, waiting: bool, k: &Kit, mc: &MollyColors) -> El {
    // One after the other, each a little later than the last.
    let come = |el: El, nth: f32| {
        el.enter_delay(0.12 + nth * 0.07).transition(
            Transition::offset(0.0, 1.5 * GUTTER)
                .combined(Transition::opacity())
                .springs(SpringPair::new(Spring::new(0.6, 0.0), Spring::new(0.16, 0.0))),
        )
    };
    let gap = if short { 2.0 } else { 4.0 } * GUTTER;
    let still = k.motion.control == Spring::NONE;
    col()
        .key("onboarding-welcome")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .px(3.0 * GUTTER)
        // The middle of the words sits a little above the middle of the window.
        .pb(if short { 0.0 } else { 6.0 * GUTTER })
        // The words come in one by one and leave as one.
        .transition(
            Transition { insertion: Transition::none().insertion, ..Transition::opacity() }
                .springs(SpringPair::new(Spring::NONE, Spring::new(0.16, 0.0))),
        )
        .child(come(
            col().key("welcome-mark").child(flying(shell::wordmark("onboarding-wordmark", MARK, mc.text), still)),
            0.0,
        ))
        .child(come(
            heading(Step::Welcome, "Chat with AI that does the work", mc).align(rune::Align::Center).mt(gap),
            1.0,
        ))
        .child(come(
            col().key("welcome-keys").items_center().mt(gap).child(
                dialogs::primary_shell("onboarding-next", "Set up Molly".into(), false, k, mc)
                    .h(NEXT_H)
                    .px(NEXT_PAD)
                    // The words keep their place while it finds out what to ask.
                    .children(waiting.then(|| {
                        row()
                            .key("busy")
                            .pin(Some(GUTTER), Some(0.0), None, Some(0.0))
                            .center_y()
                            .child(Spinner::new().size(theme::ICON_DETAIL).color(mc.primary_key_fg).build(k))
                    }))
                    .default_button()
                    .on_press(Molly::next_step),
            ),
            2.0,
        ))
}

/// A step's title. It takes focus as the step opens, without a ring: it is read out, and what comes
/// after it is next.
fn heading(step: Step, words: &'static str, mc: &MollyColors) -> El {
    text(words)
        .key(step.title_key())
        .role("heading")
        .font(theme::launch_title(true))
        .color(mc.text)
        .wrap()
        .focusable(true)
        .keyboard_focus_only()
        .tab_index(-1)
        .no_focus_ring()
}

/// A key other than the main one. While it shows the focus ring Return presses it, not the main
/// one, and a click leaves Return with the main one.
pub(super) fn key(el: El) -> El {
    el.focusable(true).keyboard_focus_only().press_on_return()
}

/// Words that are a key, with nothing around them until the pointer is there.
pub(super) fn ghost(id: &'static str, label: &'static str, k: &Kit, mc: &MollyColors) -> El {
    key(row().key(id))
        .role("button")
        .label(label)
        .min_h(KEY_H)
        .min_w(0.0)
        .shrink()
        .px(1.5 * GUTTER)
        .center()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .child(text(label).font(k.ty.ui).color(mc.text_muted).wrap().align(rune::Align::Center).min_w(0.0))
}

// ── The card ──

fn card(s: &Molly, step: Step, (width, height): (f32, f32), reduced: bool, dark: bool) -> El {
    let (k, mc) = (&theme::kit(dark, reduced), &theme::colors(dark));
    let ob = &s.onboarding;
    let short = height + 2.0 * GUTTER < SHORT;
    let lead = if step == Step::Agents { s.lead() } else { None };
    let around = ((height - if lead.is_some() { LEAD_H } else { STEP_H }) / 2.0).max(GUTTER);
    let column = COLUMN.min(width - 4.0 * GUTTER);
    // A step comes from the side it lies on, and the one it replaces leaves the other way.
    let slide = |x: f32| {
        if reduced {
            Transition::opacity()
        } else {
            Transition::offset(x, 0.0)
                .combined(Transition::opacity())
                .springs(SpringPair::new(Spring::new(0.36, 0.0), Spring::new(0.13, 0.0)))
        }
    };
    let toward = if ob.back { -TRAVEL } else { TRAVEL };
    let (title, about) = words(s, step);
    let about = lead.as_ref().map_or_else(|| about.into(), |lead| lead.about(false));
    let choices = match step {
        Step::Welcome => Vec::new(),
        Step::Agents if lead.is_some() => Vec::new(),
        Step::Agents => agents(s, column, k, mc, dark),
        Step::Projects => vec![projects(s, k, mc)],
    };
    let page = col()
        .key(format!("onboarding-{}", step.name()))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .items_center()
        .transition(slide(toward))
        .enter_delay(0.07)
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(2.0 * GUTTER)
        // Clear of the fade.
        .scroll_margin(2.0 * GUTTER)
        .child(
            col()
                .w(column)
                .pt(if lead.is_some() { GUTTER } else { (around - HEADER_H).max(GUTTER) })
                .pb(if lead.is_some() { 4.0 * GUTTER - over_keys(short) } else { 2.0 * GUTTER })
                // Close to the key they lead to, which stands still: a second line goes above.
                .min_h(if lead.is_some() {
                    height - HEADER_H - around - over_keys(short) - NEXT_H - GUTTER - KEY_H
                } else {
                    0.0
                })
                .justify_end()
                // The words under it are read with it: focus never comes to them.
                .child(heading(step, title, mc).description(about.replace('\n', " ")).align(rune::Align::Center))
                .child(text(about).font(k.ty.body).color(mc.text_muted).wrap().align(rune::Align::Center).mt(GUTTER))
                .children((!choices.is_empty()).then(|| {
                    col().w_full().mt(if short { 2.0 } else { 4.0 } * GUTTER).gap(theme::ITEM_GAP).children(choices)
                })),
        );
    // Its own card's inside, so at the end this leaves at once and the chat comes in after it.
    let leave = Transition::opacity().springs(SpringPair::new(k.motion.control, Spring::new(0.12, 0.0)));
    col()
        .key("onboarding-card")
        .transition(leave)
        .w_full()
        .h_full()
        .radius(theme::RADIUS_SHEET)
        .clip_rounded(theme::RADIUS_SHEET)
        .fill(mc.page_card)
        .child(row().key("onboarding-header").w_full().h(HEADER_H).window_drag())
        .child(
            el().key("onboarding-stage")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .clip_soft(0.0)
                .child_exit(slide(-toward))
                .child(page),
        )
        .child(footer(s, step, lead, column, short, around, k, mc))
}

pub(super) fn words(s: &Molly, step: Step) -> (&'static str, &'static str) {
    match step {
        Step::Welcome => ("", ""),
        Step::Agents if s.lead().is_some() || s.providers.iter().all(|p| p.path.is_none()) => {
            ("Install your first AI agent", "Molly runs it on this computer.")
        }
        Step::Agents if s.providers.iter().filter(|p| p.path.is_some() && s.usable_agent(p)).count() > 1 => {
            ("Connect your agents", "New chats start with the one you choose.")
        }
        Step::Agents => ("Connect your agents", "Molly runs them on this computer with your own accounts."),
        Step::Projects if s.onboarding.recents.iter().flatten().next().is_some() => {
            ("Pick up where you left off", "The folders you keep bring their chats from the last month.")
        }
        Step::Projects => ("Choose your projects", "A project is a folder your agents work in."),
    }
}

fn over_keys(short: bool) -> f32 {
    if short { GUTTER } else { 3.0 * GUTTER }
}

/// One key, and a quieter one under it: a way back where there is something behind, or the other
/// agents. Over a list in a short window it's beside it instead, which leaves the list another row.
/// The key is a filled one, and Return's, only while there is something to go on with.
fn footer(
    s: &Molly,
    step: Step,
    lead: Option<Lead>,
    column: f32,
    short: bool,
    around: f32,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    let back = step == Step::Projects || s.onboarding.again;
    let id = "onboarding-next";
    let main = match &lead {
        Some(lead) => lead.key(s, id, k, mc),
        None if step == Step::Agents && !s.providers.iter().any(|p| s.may_take_one(p)) => {
            key(dialogs::quiet_labeled(id, "Skip for now", k, mc, Molly::skip_agents)).h(NEXT_H).px(NEXT_PAD)
        }
        None => dialogs::primary_shell(id, "Continue".into(), false, k, mc)
            .h(NEXT_H)
            .px(NEXT_PAD)
            .default_button()
            .on_press(Molly::next_step),
    };
    let back = back.then(|| ghost("onboarding-back", "Back", k, mc).on_press(Molly::previous_step));
    let keys = if short && lead.is_none() {
        row().w(column).justify_center().center_y().gap(GUTTER).children(back).child(main)
    } else {
        // Their place is kept, so the key over it never moves.
        let under = row().h(KEY_H).center().gap(GUTTER).children(lead.map(|lead| lead.other(k, mc))).children(back);
        col().w(column).items_center().gap(GUTTER).child(main).child(under)
    };
    col().key("onboarding-footer").w_full().shrink_by(0.0).items_center().pt(over_keys(short)).pb(around).child(keys)
}

// ── Parts the steps share ──

/// A step's choices, one under the other with nothing around them.
fn list() -> El {
    col().w_full().gap(theme::ITEM_GAP)
}

fn line(id: impl Into<String>) -> El {
    row()
        .key(id.into())
        .w_full()
        .min_h(ROW_H)
        .py(0.5 * GUTTER)
        .px(1.5 * GUTTER)
        .gap(1.5 * GUTTER)
        .center_y()
        .radius(theme::RADIUS_ROW)
}

/// A row that is one of several answers. The check at its end says which.
fn answer(id: String, label: String, on: bool, mc: &MollyColors) -> El {
    line(id).role("radio").label(label).checked(on).focusable(true).focus_selected(on).hover(mc.hover).press(mc.press)
}

/// The check at a row's end. Its place is kept, so choosing moves nothing.
fn check(on: bool, k: &Kit, mc: &MollyColors) -> El {
    row().size(theme::ICON_TOOL, theme::ICON_TOOL).center().a11y_hidden().children(on.then(|| {
        icon(&icons::CHECK, theme::ICON_ROW).color(mc.text).key("on").transition(
            Transition::scale(0.6).allow_small_scale().combined(Transition::opacity()).springs(
                if k.motion.control == Spring::NONE {
                    rune::tok::motion::pair::INSTANT
                } else {
                    rune::tok::motion::pair::POP
                },
            ),
        )
    }))
}

// ── Agents ──

/// The agents here, ready or not, and those to install: for setup, and for the sheet the chat box
/// opens (`sheet.rs`).
pub(super) fn agents(s: &Molly, column: f32, k: &Kit, mc: &MollyColors, dark: bool) -> Vec<El> {
    let ob = &s.onboarding;
    let (mut ready, mut waiting) = (Vec::new(), Vec::new());
    for p in s.providers.iter().filter(|p| p.path.is_some()) {
        if s.usable_agent(p) { ready.push(p) } else { waiting.push(p) }
    }
    let none = ready.is_empty() && waiting.is_empty();
    let start = s.chosen_agent();
    // One list: those that can start a chat, then those that need something first.
    let mut found = list().key("onboarding-found");
    if !ready.is_empty() {
        found = found.child(
            list().key("onboarding-ready").role("radiogroup").label("New chats start with").focus_group().children(
                ready
                    .iter()
                    .map(|p| {
                        let (id, on) = (p.id, start == Some(p.id));
                        // One that is ready needs no words. Its account is in Settings, under Agents.
                        let about = if s.agent_state(p) == AgentState::SignedOut {
                            "Signs in with your first message"
                        } else {
                            ""
                        };
                        (
                            id,
                            answer(format!("onboarding-agent-{id}"), p.name.into(), on, mc)
                                .on_press(move |s: &mut Molly| s.start_chats_with(id))
                                .children(agent_name(p, about, k, mc))
                                .child(check(on, k, mc)),
                        )
                    })
                    .map(|(id, row)| agent_place(id, row, k, mc)),
            ),
        );
    }
    if !waiting.is_empty() {
        found = found.child(list().key("onboarding-waiting").children(
            waiting.iter().flat_map(|p| with_terminal(s, p.id, waiting_agent(s, p, k, mc), column, k, mc, dark)),
        ));
    }
    let mut parts = Vec::new();
    if !none {
        parts.push(found);
    }
    let list = |id: &'static str, agents: &[&ProviderInfo]| installs(s, id, agents, column, k, mc, dark);
    if none {
        let (first, rest) = to_install(s);
        parts.push(
            col()
                .key("onboarding-install-part")
                .w_full()
                .gap(theme::ITEM_GAP)
                .child(list("onboarding-installs", &first))
                .children((!rest.is_empty()).then(|| more("More agents", ob.more_agents, k, mc)))
                .children((ob.more_agents && !rest.is_empty()).then(|| list("onboarding-installs-more", &rest))),
        );
    } else if s.providers.iter().any(installable) {
        let all: Vec<_> = s.providers.iter().filter(|p| installable(p)).collect();
        let rows = ob.more_agents.then(|| list("onboarding-installs", &all));
        parts.push(
            col()
                .key("onboarding-install-part")
                .w_full()
                .gap(theme::ITEM_GAP)
                .child(more("Install another agent", ob.more_agents, k, mc))
                .children(rows),
        );
    }
    parts
}

pub(super) fn installable(p: &ProviderInfo) -> bool {
    p.path.is_none() && installer::guide(p.id).is_some()
}

/// The agents that aren't on this computer: a few to choose from, the one that asks for nothing
/// first, and the rest.
fn to_install(s: &Molly) -> (Vec<&ProviderInfo>, Vec<&ProviderInfo>) {
    let mut first: Vec<_> = s.providers.iter().filter(|p| installable(p)).collect();
    first.sort_by_key(|p| !installer::starts_free(p.id));
    let rest = first.split_off(FIRST_INSTALLS.min(first.len()));
    (first, rest)
}

/// Agents to install, each with what it asks for and how its install is going.
fn installs(
    s: &Molly,
    id: &'static str,
    agents: &[&ProviderInfo],
    column: f32,
    k: &Kit,
    mc: &MollyColors,
    dark: bool,
) -> El {
    list()
        .key(id)
        .role("group")
        .label("Agents to install")
        .transition(appear(k))
        .children(agents.iter().flat_map(|p| with_terminal(s, p.id, install(s, p, k, mc), column, k, mc, dark)))
}

/// An agent's row, and its terminal right under it while setup shows that.
fn with_terminal(
    s: &Molly,
    id: &str,
    line: El,
    column: f32,
    k: &Kit,
    mc: &MollyColors,
    dark: bool,
) -> impl Iterator<Item = El> {
    let open = s.open_step_terminal().is_some_and(|(agent, _)| agent == id);
    [
        Some(agent_place(id, line, k, mc)),
        open.then(|| {
            col()
                .key("onboarding-terminal")
                .w_full()
                .h(TERMINAL_H)
                .radius(theme::RADIUS_ROW)
                .clip_rounded(theme::RADIUS_ROW)
                .fill(mc.card_panel)
                .child(crate::rail::terminal_surface(s, k, mc, dark, (column, TERMINAL_H)))
        }),
    ]
    .into_iter()
    .flatten()
}

/// An agent has one row, whichever list it is in: installing it or signing in carries that row to
/// its next place.
fn agent_place(id: &str, line: El, k: &Kit, mc: &MollyColors) -> El {
    // Filled as the page is, so on the way it covers the rows it passes.
    row()
        .key(format!("onboarding-place-{id}"))
        .w_full()
        .radius(theme::RADIUS_ROW)
        .fill(mc.page_card)
        .matched(format!("onboarding-place-{id}"))
        .matched_crop()
        .transition(appear(k))
        .child(line)
}

/// How rows come and go by themselves: what leaves is out of the way before the rest closes up.
fn appear(k: &Kit) -> Transition {
    if k.motion.control == Spring::NONE {
        return Transition::none();
    }
    Transition::opacity().springs(SpringPair::new(Spring::new(0.3, 0.0), Spring::new(0.1, 0.0)))
}

/// An agent's mark and name, and a few quieter words after it, or under it where they don't fit.
fn agent_name(p: &ProviderInfo, about: &str, k: &Kit, mc: &MollyColors) -> [El; 2] {
    [
        provider_mark(p.id, theme::ICON_TOOL, mc.text, k, mc),
        row()
            .grow(1.0)
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .child(text(p.name).font(k.ty.ui_medium).color(mc.text).min_w(NAME_W).shrink_by(0.0).mr(1.5 * GUTTER))
            .child(text(about.to_owned()).font(k.ty.small).color(mc.text_muted).wrap().shrink().min_w(0.0)),
    ]
}

fn waiting_agent(s: &Molly, p: &ProviderInfo, k: &Kit, mc: &MollyColors) -> El {
    let id = p.id;
    let state = s.agent_state(p);
    let named = |suffix: &str| format!("onboarding-{id}-{suffix}");
    let act = |suffix: &str, label: &'static str, name: String| act(named(suffix), label, name, k, mc);
    if let Some(login) = s.onboarding.login.as_ref().filter(|login| login.agent == id) {
        let next = match (login.late, s.onboarding.terminal == Some(login.terminal)) {
            (false, _) => "Finish in your browser",
            (true, false) => super::NO_PAGE,
            (true, true) => super::OPEN_PAGE,
        };
        return line(named("row"))
            .children(agent_name(p, next, k, mc))
            .child(Spinner::new().size(theme::ICON_ROW).color(mc.text_muted).build(k))
            .child(row().gap(2.0).mr(-0.5 * GUTTER).child(terminal_key(s, id, login.terminal, mc)).child(
                small(named("cancel"), &icons::CLOSE, "Cancel sign-in", mc).on_press_tx(move |s: &mut Molly, tx| {
                    hand_on(tx, id, "cancel", "sign-in");
                    s.cancel_step_login();
                    s.say("Sign-in canceled");
                }),
            ));
    }
    // A check on an agent known to be signed out leaves its key where it is.
    let known_out = s.agent_auth.get(id).is_some_and(|auth| auth.signed_in == Some(false));
    let state = if state == AgentState::Checking && known_out { AgentState::SignedOut } else { state };
    let failed = s.onboarding.unfinished == Some(id);
    let about = match state {
        AgentState::SignedOut if failed => "Sign-in didn’t finish",
        state => status_label(state),
    };
    let next = match state {
        AgentState::Off => Some(
            act("turn-on", "Turn on", format!("Turn on {}", p.name)).on_press(move |s: &mut Molly| s.turn_on_agent(id)),
        ),
        AgentState::SignedOut => Some(
            act("sign-in", if failed { "Try again" } else { "Sign in" }, format!("Sign in to {}", p.name)).on_press_tx(
                move |s: &mut Molly, tx| {
                    s.sign_in_at_step(id);
                    // Not to Cancel: another Return must not undo this.
                    if s.onboarding.login.is_some() {
                        hand_on(tx, id, "sign-in", "terminal");
                    }
                },
            ),
        ),
        AgentState::Checking => Some(Spinner::new().size(theme::ICON_ROW).color(mc.text_muted).build(k)),
        AgentState::NotInstalled | AgentState::Ready => None,
    };
    line(named("row")).pr(KEY_END).children(agent_name(p, about, k, mc)).children(next)
}

/// Keeps the keyboard on an agent's row when the key it pressed gives way to another.
fn hand_on(tx: &mut rune::Tx, id: &str, from: &str, to: &str) {
    if tx.focus_within(&format!("onboarding-{id}-{from}")) {
        tx.focus_when_shown(format!("onboarding-{id}-{to}"), true);
    }
}

/// A row's own key, named for its agent: words until the pointer is there.
fn act(id: String, label: &'static str, name: String, k: &Kit, mc: &MollyColors) -> El {
    key(row().key(id))
        .role("button")
        .label(name)
        .h(28.0)
        .px(1.25 * GUTTER)
        .center()
        .shrink_by(0.0)
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .child(text(label).font(k.ty.ui_medium).color(mc.text))
}

fn small(id: String, glyph: &'static Icon, name: &'static str, mc: &MollyColors) -> El {
    key(row().key(id))
        .role("button")
        .label(name)
        .help(name)
        .size(28.0, 28.0)
        .center()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .child(icon(glyph, theme::ICON_ROW).color(mc.text_muted))
}

/// Shows and hides what an agent's sign-in or installer writes, in place of another agent's.
fn terminal_key(s: &Molly, id: &str, terminal: u64, mc: &MollyColors) -> El {
    let open = s.onboarding.terminal == Some(terminal);
    let key = small(
        format!("onboarding-{id}-terminal"),
        &icons::TERMINAL,
        if open { "Hide terminal" } else { "Show terminal" },
        mc,
    )
    .on_press_tx(move |s: &mut Molly, tx| {
        s.onboarding.terminal = (s.onboarding.terminal != Some(terminal)).then_some(terminal);
        if s.onboarding.terminal.is_some() {
            tx.focus_when_shown("terminal-screen", false);
        }
    });
    if open { key.fill(mc.selected) } else { key }
}

/// An agent that isn't on this computer. Its key runs the maker's own installer, or opens the
/// guide where Molly knows of none.
fn install(s: &Molly, p: &ProviderInfo, k: &Kit, mc: &MollyColors) -> El {
    let (id, name) = (p.id, p.name);
    let named = |suffix: &str| format!("onboarding-{id}-{suffix}");
    let row_of = |about: &str| line(named("row")).pr(KEY_END).children(agent_name(p, about, k, mc));
    let install = |label: &'static str| {
        installer::command(id, cfg!(windows)).map(|command| {
            let runs = format!("Runs {command}");
            // Said aloud, what it needs comes before how it's done.
            let about = installer::needs(id).map_or_else(|| runs.clone(), |needs| format!("{needs}. {runs}"));
            act(format!("onboarding-install-{id}"), label, format!("Install {name}"), k, mc)
                .help(runs)
                .description(about)
                .on_press_tx(move |s: &mut Molly, tx| {
                    // Not to Cancel: another Return must not undo this.
                    if tx.focus_within(&format!("onboarding-install-{id}")) {
                        tx.focus_when_shown(format!("onboarding-{id}-terminal"), true);
                    } else {
                        tx.focus(super::AGENTS_TITLE, false);
                    }
                    s.install_agent(id);
                })
        })
    };
    let guide = |key: El| {
        key.role("link").on_press_tx(move |s: &mut Molly, tx| {
            if let Some(url) = installer::guide(id)
                && tx.open_url(url).is_err()
            {
                s.notify(format!("Couldn’t open the guide. Open {url} in your browser."));
            }
        })
    };
    let Some(going) = s.install_of(id) else {
        return row_of(installer::needs(id).unwrap_or_default()).child(install("Install").unwrap_or_else(|| {
            guide(act(
                format!("onboarding-install-{id}"),
                "Open guide",
                format!("Open the {name} installation guide"),
                k,
                mc,
            ))
        }));
    };
    // What the installer writes is for whoever asks: the row says the same in plain words.
    let quiet = |key: El, open: bool| key.group_opacity(if open { 1.0 } else { 0.0 }, 1.0);
    let terminal = going
        .terminal
        .map(|terminal| quiet(terminal_key(s, id, terminal, mc), s.onboarding.terminal == Some(terminal)));
    if let Stage::Failed(why) = going.stage {
        let failed =
            row_of("Couldn’t install")
                .hover_group()
                .child(row().gap(2.0).children(terminal).child(quiet(
                    guide(small(named("guide"), &icons::EXTERNAL, "Open the installation guide", mc)),
                    false,
                )))
                .children(install("Try again"));
        // Under the name: what to do about it, which its terminal says only to those who can read one.
        return col().w_full().child(failed).child(
            text(why)
                .font(k.ty.ui)
                .color(mc.text_muted)
                .wrap()
                .pl(3.0 * GUTTER + theme::ICON_TOOL)
                .pr(1.5 * GUTTER)
                .pb(1.25 * GUTTER),
        );
    }
    row_of(if going.slow { installer::SLOW[1] } else { "Installing" })
        .pr(1.5 * GUTTER)
        .hover_group()
        .children(terminal)
        .child(Spinner::new().size(theme::ICON_ROW).color(mc.text_muted).build(k))
        .child(row().mr(-0.5 * GUTTER).child(small(named("cancel"), &icons::CLOSE, "Cancel install", mc).on_press_tx(
            move |s: &mut Molly, tx| {
                if tx.focus_within(&format!("onboarding-{id}-cancel")) {
                    tx.focus_when_shown(format!("onboarding-install-{id}"), true);
                }
                s.end_install(id);
                s.say("Install canceled");
            },
        )))
}

fn more(label: &'static str, open: bool, k: &Kit, mc: &MollyColors) -> El {
    key(line("onboarding-more-agents"))
        .role("button")
        .label(label)
        .expanded(open)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(|s: &mut Molly| s.onboarding.more_agents = !s.onboarding.more_agents)
        .child(row().size(theme::ICON_TOOL, theme::ICON_TOOL).center().child(shell::disclosure(open, k, mc.text_muted)))
        .child(text(label).font(k.ty.ui).color(mc.text_muted))
}

// ── Projects ──

fn projects(s: &Molly, k: &Kit, mc: &MollyColors) -> El {
    let ob = &s.onboarding;
    // Each keeps its place whether it's chosen or not: what was found, then what was picked.
    let found: Vec<_> =
        ob.recents.iter().flatten().filter(|r| !s.kept_folder(&r.path)).map(|r| (&r.path, &r.name)).collect();
    let picked: Vec<_> = s
        .step_projects()
        .filter(|p| !ob.kept.contains(&p.id) && !found.iter().any(|(path, _)| **path == p.path))
        .map(|p| (&p.path, &p.name))
        .collect();
    let all: Vec<_> = found.into_iter().chain(picked).collect();
    let rows = list().key("onboarding-folders").children(all.iter().map(|&(path, name)| {
        let twice = all.iter().filter(|(_, other)| *other == name).count() > 1;
        folder(s, path, name, twice, k, mc)
    }));
    if !all.is_empty() {
        return rows;
    }
    // Only seen when macOS holds the look up with a question: most are over before it shows.
    if ob.looking.is_some() {
        return rows.child(
            line("onboarding-folders-looking")
                .transition(appear(k))
                .enter_delay(0.4)
                .role("status")
                .label("Looking for your projects")
                .child(
                    row()
                        .size(theme::ICON_TOOL, theme::ICON_TOOL)
                        .center()
                        .child(Spinner::new().size(theme::ICON_ROW).color(mc.text_muted).build(k)),
                )
                .child(text("Looking for your projects").font(k.ty.ui).color(mc.text_muted)),
        );
    }
    rows.child(
        key(line("onboarding-choose-folder"))
            .role("button")
            .label("Choose a folder")
            .hover(mc.hover)
            .press(mc.press)
            .on_press(Molly::open_add_project)
            .child(icon(&icons::FOLDER_PLUS, theme::ICON_TOOL).color(mc.text_muted))
            .child(text("Choose a folder").font(k.ty.ui).color(mc.text_muted)),
    )
}

/// A folder and how many recent chats it brings. Where it is only tells two of one name apart, and
/// is in its tooltip.
fn folder(s: &Molly, path: &str, name: &str, twice: bool, k: &Kit, mc: &MollyColors) -> El {
    let project = s.projects.iter().find(|p| p.path == path);
    let on = project.is_some();
    let badge = match project {
        Some(p) => shell::project_badge(s, p, mc),
        None => crate::avatar::project(name),
    };
    let parent =
        std::path::Path::new(path).parent().map(|p| crate::agent::tilde(&p.to_string_lossy())).unwrap_or_default();
    let recent = s.recent_in(path);
    let facts = [twice.then_some(parent), (recent > 0).then(|| chats(recent))]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let row = line(format!("onboarding-folder-{path}"))
        .transition(appear(k))
        .role("checkbox")
        .label(crate::streamer::plain(name))
        .checked(on)
        .child(row().size(theme::ICON_TOOL, theme::ICON_TOOL).center().child(badge))
        .child(crate::streamer::one_line(name).font(k.ty.ui_medium).color(mc.text).grow(1.0).min_w(0.0))
        .child(crate::streamer::one_line(facts.clone()).font(k.ty.small).color(mc.text_muted))
        .description(facts);
    // Its drive is away: said where the sidebar says it.
    let row = match project.filter(|p| s.project_away(p.id).is_some()) {
        Some(p) => row.help(crate::streamer::plain(&crate::project_folders::help(s, p))),
        None => row.help(crate::streamer::plain(&crate::agent::tilde(path))),
    };
    let path = path.to_owned();
    row.focusable(true)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| s.toggle_step_folder(&path))
        .child(tick_box(on, k, mc))
}

pub(crate) fn tick_box(on: bool, k: &Kit, mc: &MollyColors) -> El {
    let square = row()
        .size(theme::ICON_TOOL, theme::ICON_TOOL)
        .center()
        .radius(theme::RADIUS_MARK)
        .a11y_hidden()
        .motion(k.motion.control);
    if on {
        square.fill(mc.primary_key).child(icon(&icons::CHECK, theme::ICON_DETAIL).color(mc.primary_key_fg))
    } else {
        square.border(1.0, mc.grip_firm)
    }
}
