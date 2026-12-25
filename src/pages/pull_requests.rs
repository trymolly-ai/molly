//! The Pull requests page: open pull requests in the active project's GitHub repository, read
//! with `gh` (see `crate::pull_requests`). Each row says what its pull request needs, those that
//! need you first, and opens it in full on this page (`pr_detail.rs`). Filters and a search come
//! once there are enough rows; every state without rows names its one next step.

use crate::streamer::{self, one_line, text};
use rune::{El, ScrollSpec, col, icon, row};
use rune_kit::{Kit, Spinner, TextInput};

use crate::icons;
use crate::overlays::dialogs::action_btn as button;
use crate::pull_requests::{INSTALL_URL, Mark, PrError, PullRequest, Stands, filter_key, now, spoken};
use crate::state::{Molly, PrFilter};
use crate::theme::{self, MollyColors};

/// What a row keeps inside its highlight. The filters and headings above keep the same, so
/// words and marks start on one line and only the highlights hang outside it.
const ROW_PAD: f32 = 12.0;

fn filter_pill(filter: PrFilter, active: bool, k: &Kit, mc: &MollyColors) -> El {
    let c = &k.c;

    row()
        .key(filter_key(filter))
        .role("tab")
        .label(filter.label())
        .a11y_selected(active)
        .focusable(true)
        .h(28.0)
        .px(ROW_PAD)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .fill(if active { mc.selected } else { mc.transparent })
        .border(1.0, if active { mc.chosen_edge } else { mc.transparent })
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly| s.set_pr_filter(filter))
        .child(text(filter.label()).font(k.ty.ui).color(if active { c.text_base } else { c.text_muted }))
}

/// A 28pt icon button that turns into a spinner, at the same size, while a read is under way.
fn refresh_button(loading: bool, k: &Kit, mc: &MollyColors) -> El {
    let glyph = if loading {
        Spinner::new().size(14.0).color(k.c.text_muted).build(k)
    } else {
        icon(&icons::REFRESH, 16.0).color(k.c.text_muted)
    };
    row()
        .key("pr-refresh")
        .role("button")
        .label(if loading { "Refreshing pull requests" } else { "Refresh pull requests" })
        .help(if loading { "Refreshing from GitHub" } else { "Refresh pull requests" })
        .focusable(true)
        .size(28.0, 28.0)
        .radius(theme::RADIUS_ROW)
        .center()
        .hover(mc.hover)
        .press(mc.press)
        .on_press(|s: &mut Molly| s.refresh_pull_requests())
        .child(glyph)
}

pub(super) fn loading_state(label: &'static str, k: &Kit) -> El {
    col()
        .key("pr-loading")
        .w_full()
        .grow(1.0)
        .center()
        .gap(theme::GUTTER)
        .child(Spinner::new().size(16.0).color(k.c.text_muted).build(k))
        .child(text(label).font(k.ty.ui).color(k.c.text_muted))
}

pub(super) fn cached(message: impl Into<String>, k: &Kit) -> El {
    col().key("pr-cached").w_full().px(16.0).py(4.0).child(
        text(message.into())
            .key("pr-cached-message")
            .w_full()
            .font(k.ty.small)
            .color(k.c.text_muted)
            .wrap()
            .align(rune::Align::Center),
    )
}

pub(super) fn empty(says: impl Into<String>, more: Option<String>, action: Option<El>, k: &Kit) -> El {
    super::empty::empty(says, more, action, k).key("pr-empty")
}

/// A person beside what they did, named on hover.
pub(super) fn avatar(name: &str) -> El {
    row()
        .size(20.0, 20.0)
        .role("img")
        .label(streamer::plain(name))
        .help(streamer::plain(name))
        .child(crate::avatar::person(name, 20.0))
}

/// The mark that leads a row. Only what needs you has a colour.
fn mark(stands: &Stands, mc: &MollyColors) -> El {
    let (glyph, ink) = match stands.mark {
        Mark::Wrong => (&icons::ALERT, mc.danger_text),
        Mark::Asks => (&icons::CIRCLE_HALF, mc.attention),
        Mark::Ready => (&icons::CIRCLE_CHECK, mc.success_text),
        Mark::Moving => (&icons::CIRCLE_HALF, mc.text_dim),
        Mark::Draft => (&icons::CIRCLE, mc.text_dim),
    };
    row()
        .size(16.0, 16.0)
        .center()
        .child(icon(glyph, 16.0).color(if stands.yours { ink } else { mc.text_dim }).a11y_hidden())
}

fn pr_row(pr: &PullRequest, stands: &Stands, me: bool, now: i64, k: &Kit, mc: &MollyColors) -> El {
    let number = pr.number;
    let open = move |s: &mut Molly, tx: &mut rune::Tx| {
        let keyboard = tx.focus_visible();
        s.open_pr(number);
        // This row goes away, so the keyboard moves to the way back to it.
        if keyboard {
            tx.focus_when_shown("pr-back", true);
        }
    };
    // What it needs, then quiet facts: which, whose when it isn't yours, and when.
    let who = (!me && !pr.author.is_empty()).then(|| streamer::plain(&pr.author).into_owned());
    let when = pr.updated.map(|t| crate::pull_requests::ago(t, now));
    let facts: Vec<String> = [Some(format!("#{number}")), who, when].into_iter().flatten().collect();
    let line = row()
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .center_y()
        .child(
            one_line(stands.words.clone())
                .key("needs")
                .font(k.ty.small)
                .color(if stands.yours { mc.text } else { mc.text_muted })
                .shrink()
                .min_w(0.0),
        )
        .child(text(format!("· {}", facts.join(" · "))).font(k.ty.small).color(mc.text_dim).nowrap());
    crate::tips::when_cut(row().key(format!("pr-row-{number}")), "words/title", streamer::plain(&pr.title))
        .role("link")
        .label(streamer::plain(&spoken(pr, stands, now)))
        .focusable(true)
        .w_full()
        .h(60.0)
        .px(ROW_PAD)
        .gap(12.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(open)
        .on_key_preview(move |s: &mut Molly, ev: &rune::KeyEvent, tx| {
            if ev.key != rune::Key::Enter || ev.mods != rune::Mods::default() {
                return false;
            }
            open(s, tx);
            true
        })
        // The mark leads, centred on the title's 20pt line: the two lines (20 + 4 + 16) sit
        // centred in the row, so it starts 10pt down + 2.
        .child(mark(stands, mc).self_start().mt(12.0))
        .child(
            col()
                .key("words")
                .grow(1.0)
                .min_w(0.0)
                .gap(4.0)
                .child(one_line(pr.title.clone()).key("title").w_full().font(k.ty.ui_medium).color(mc.text).min_w(0.0))
                .child(line),
        )
}

/// Reads the next page of the list, when GitHub has more than is shown.
fn load_more(s: &Molly, k: &Kit, mc: &MollyColors) -> Option<El> {
    let key = s.pr_key().filter(|key| s.prs.more.contains(key))?;
    let label = if s.prs.loading_more(&key) { "Loading more" } else { "Load more pull requests" };
    Some(button("pr-load-more".into(), label.into(), false, k, mc, |s: &mut Molly| s.load_more_pull_requests()))
}

fn results(s: &Molly, prs: &[(&PullRequest, Stands)], bar: bool, k: &Kit, mc: &MollyColors) -> El {
    let now = now();
    let mut list = col()
        .w_full()
        .max_w(theme::READING_W)
        .px(12.0)
        .pt(if bar { theme::GUTTER } else { 2.0 * theme::GUTTER })
        .pb(16.0)
        .children(prs.iter().map(|(pr, stands)| pr_row(pr, stands, s.pr_is_mine(pr), now, k, mc)));
    if let Some(more) = load_more(s, k, mc) {
        list = list.child(row().w_full().center().pt(16.0).child(more));
    }
    // A row that begins to need you moves up, above the reader: the row at the top stays put.
    col()
        .key("pr-results")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_center()
        .child(list)
        .scroll(ScrollSpec::default())
        .scroll_anchor()
}

/// The line under an empty answer, per filter.
fn nothing_for(filter: PrFilter) -> &'static str {
    match filter {
        PrFilter::All => "No open pull requests",
        PrFilter::ReviewRequested => "No reviews requested from you",
        PrFilter::Assigned => "No pull requests assigned to you",
        PrFilter::Created => "You have no open pull requests",
    }
}

/// One step that fixes a state, then looking again for whoever took it outside Molly.
pub(super) fn then_check_again(step: El, k: &Kit, mc: &MollyColors, again: impl Fn(&mut Molly) + 'static) -> El {
    row().flex_wrap().justify_center().gap(theme::GUTTER).child(step).child(button(
        "pr-check-again".into(),
        "Check again".into(),
        false,
        k,
        mc,
        again,
    ))
}

/// A list with nothing in it. It reads itself again, so the only step worth offering is sending work
/// that waits; someone who has never made one learns where they come from.
fn nothing(s: &Molly, k: &Kit, mc: &MollyColors) -> El {
    let title = nothing_for(s.pr_filter);
    if s.pr_filter != PrFilter::All {
        return empty(title, None, None, k);
    }
    if s.pr_work_waits() {
        let create = button("pr-create-first".into(), "Create pull request".into(), true, k, mc, |_: &mut Molly| {})
            .on_press_tx(|s: &mut Molly, tx| {
                s.send_pressed = Some(tx.clock());
                s.open_pr_create(false);
            });
        return empty(title, Some("There are changes here, ready to send.".into()), Some(create), k);
    }
    empty(title, Some("You send an agent’s work from here.".into()), None, k)
}

pub fn build(s: &Molly, k: &Kit, dark: bool, width: f32) -> El {
    if s.pr_detail.open.is_some() && s.current_project().is_some() {
        return super::pr_detail::build(s, k, dark);
    }
    let c = &k.c;
    let mc = theme::colors(dark);
    let page = col().key("page-pull-requests").w_full().h_full().fill(c.bg_base);

    let Some(project) = s.current_project() else {
        let actions = row()
            .flex_wrap()
            .justify_center()
            .gap(theme::GUTTER)
            .child(button("pr-open-folder".into(), "Open folder".into(), true, k, &mc, |s: &mut Molly| {
                s.open_add_project()
            }))
            .child(button("pr-clone-github".into(), "Clone from GitHub".into(), false, k, &mc, |s: &mut Molly| {
                s.open_clone_github()
            }));
        return page.child(empty("Open a project from GitHub to see its pull requests", None, Some(actions), k));
    };
    let loading = s.pr_loading();
    let listing = s.pr_listing();

    // States that no filter can change show alone, without the bar.
    let alone = matches!(listing, Some(Err(PrError::GhMissing | PrError::SignedOut | PrError::NotGitHub)));
    if loading && alone {
        return page.child(loading_state("Reading pull requests from GitHub", k));
    }
    match listing {
        Some(Err(PrError::GhMissing)) => {
            let install = button("pr-install-gh".into(), "Install GitHub CLI".into(), true, k, &mc, |s: &mut Molly| {
                s.open_pr_page(INSTALL_URL)
            });
            return page.child(empty(
                "Install GitHub CLI to see pull requests here",
                Some("Molly reads them with gh, GitHub’s own program.".into()),
                Some(then_check_again(install, k, &mc, |s| s.refresh_pull_requests())),
                k,
            ));
        }
        Some(Err(PrError::SignedOut)) => {
            let sign_in = button("pr-sign-in".into(), "Sign in to GitHub".into(), true, k, &mc, |s: &mut Molly| {
                s.sign_in_to_github()
            });
            return page.child(empty(
                "Not signed in to GitHub",
                Some("It takes a minute in your browser.\nMolly never sees your password.".into()),
                Some(sign_in),
                k,
            ));
        }
        Some(Err(PrError::NotGitHub)) => {
            // gh gives the same answer for a company's own GitHub it isn't signed in to.
            if let Some(Some(server)) = s.prs.elsewhere.get(&project.path) {
                let sign_in =
                    button("pr-sign-in".into(), "Sign in to GitHub".into(), false, k, &mc, |s: &mut Molly| {
                        s.sign_in_to_github_server()
                    });
                // An address without a server's name in it, such as a folder.
                let server = if server == crate::github_sign_in::GITHUB { "another server" } else { server };
                let body = format!(
                    "Pull requests here come from GitHub. If {server} is your company’s own GitHub, sign in to it."
                );
                return page.child(empty(format!("{} is on {server}", project.name), Some(body), Some(sign_in), k));
            }
            let put = button("pr-put-on-github".into(), "Put on GitHub".into(), true, k, &mc, |_: &mut Molly| {})
                .on_press_tx(|s: &mut Molly, tx| {
                    s.send_pressed = Some(tx.clock());
                    s.open_put_on_github();
                });
            let body = "GitHub keeps a copy of your work, and pull requests start there. Only you can see it unless you choose otherwise.";
            return page.child(empty(format!("{} isn’t on GitHub yet", project.name), Some(body.into()), Some(put), k));
        }
        _ => {}
    }

    let rows: &[PullRequest] = match listing {
        Some(Ok(prs)) => prs,
        _ => &[],
    };
    let query = s.pr_search.text.trim();

    let filters = row().role("tablist").gap(2.0).center_y().children(
        [PrFilter::All, PrFilter::ReviewRequested, PrFilter::Assigned, PrFilter::Created]
            .map(|f| filter_pill(f, s.pr_filter == f, k, &mc)),
    );
    let mut trailing = row().min_w(0.0).shrink().gap(theme::GUTTER).center_y();
    // While another filter first loads the search is there too, so the filters don't move when rows land.
    let searchable = !rows.is_empty() || !query.is_empty() || listing.is_none();
    if searchable {
        let mut search = TextInput::new(&s.pr_search)
            .leading_icon(&icons::SEARCH)
            .leading_icon_size(14.0)
            .height(28.0)
            .width(None)
            .placeholder("Title, @author or #number")
            .label("Search by title, author, branch or number")
            .on_change(|_: &mut Molly, tx| tx.scroll_to("pr-results", 0.0, 0.0))
            .on_edit(|s: &mut Molly| &mut s.pr_search);
        if !s.pr_search.text.is_empty() {
            search = search.trailing(crate::shell::clear_field("pr-search", "Clear search", k, |s, tx| {
                s.pr_search.clear();
                tx.scroll_to_instant("pr-results", 0.0, 0.0);
            }));
        }
        trailing = trailing.child(search.build(k).key("pr-search").grow(1.0).min_w(0.0)).child(
            // Its arrow ends where the rows' times do.
            refresh_button(loading, k, &mc).mr(ROW_PAD - (28.0 - theme::ICON_TOOL) / 2.0 - theme::MARK_INSET),
        );
    }
    let shows_bar = s.prs_have_a_bar();
    // A quiet toolbar under the pane header: no rule, the list starts below it. It keeps to
    // the list's column so filters, search and rows share one edge.
    // With no search beside them the filters have no column edge to line up with, so they
    // sit centred over the empty state instead of floating off to one side.
    let bar = if !searchable {
        row().justify_center().child(filters.flex_wrap().justify_center().shrink().min_w(0.0))
    } else if width < 72.0 * theme::GUTTER {
        col().gap(theme::GUTTER).child(filters.flex_wrap()).child(trailing.w_full())
    } else {
        row().gap(12.0).center_y().justify_between().child(filters).child(trailing.w(256.0))
    }
    .w_full()
    .max_w(theme::READING_W)
    .py(6.0)
    .px(12.0);

    let body = match listing {
        // Nothing yet: never claim "no pull requests" before the first answer.
        None => loading_state("Reading pull requests from GitHub", k),
        _ if loading && rows.is_empty() => loading_state("Reading pull requests from GitHub", k),
        Some(Err(PrError::Failed(why))) => empty(
            // Nothing went wrong while a folder waits to be trusted: Changes says the same.
            if why == crate::trust::NO_GIT_YET { why } else { "Couldn't load pull requests" },
            (why != crate::trust::NO_GIT_YET).then(|| why.clone()),
            Some(button("pr-empty-refresh".into(), "Try again".into(), false, k, &mc, |s: &mut Molly| {
                s.refresh_pull_requests()
            })),
            k,
        ),
        Some(Err(_)) => col(),
        Some(Ok(prs)) if prs.is_empty() => nothing(s, k, &mc),
        Some(Ok(prs)) => {
            let visible = s.pr_rows_in_order();
            if visible.is_empty() {
                let clear = button(
                    "pr-clear-search".into(),
                    "Show all pull requests".into(),
                    false,
                    k,
                    &mc,
                    |s: &mut Molly| s.pr_search.clear(),
                );
                let more = load_more(s, k, &mc);
                let body = more.is_some().then(|| format!("Searched the {} loaded so far.", prs.len()));
                let actions = row().flex_wrap().justify_center().gap(theme::GUTTER).child(clear).children(more);
                empty("No matching pull requests", body, Some(actions), k)
            } else {
                results(s, &visible, shows_bar, k, &mc)
            }
        }
    };

    let mut page = page.children(shows_bar.then(|| row().w_full().center().child(bar)));
    if let Some(why) = s.pr_key().and_then(|key| s.prs.stale.get(&key)) {
        page = page.child(cached(format!("Showing previous results. {why}"), k));
    }
    page.child(body)
}
