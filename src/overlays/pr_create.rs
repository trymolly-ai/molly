//! The Create pull request dialog (`crate::pr_create`): a title, a description and one sentence
//! that says what will happen, or the one next step when there is nothing to create. The title is
//! its own heading, and Esc or a press outside closes it.

use rune::{El, col, row};
use rune_kit::{Kit, Spinner, TextArea, TextInput};

use super::dialogs::{action_btn, modal_card, modal_frame};
use crate::checkpoints::discard::on_its_own;
use crate::pr_create::{Found, TITLE_KEY};
use crate::pull_requests::{INSTALL_URL, PrError};
use crate::state::Molly;
use crate::streamer::text;
use crate::theme;

const WIDTH: f32 = 480.0;

pub fn build(s: &Molly, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let c = &s.pr_create;
    let frame = |body: El, footer: Option<El>| {
        modal_frame("pr-create", "Create pull request".into(), WIDTH, k, &mc, body, footer)
    };
    let words = |words: String| text(words).font(k.ty.ui).color(k.c.text_muted).wrap();
    let step = |why: String, action: Option<El>| frame(words(why), action);
    let again = || action_btn("pr-create-again".into(), "Check again".into(), true, k, &mc, |s| s.read_pr_create());
    match &c.found {
        // After a first look the fields stay while the folder is read again.
        Found::Reading if c.title.text.is_empty() => frame(
            row()
                .key("pr-create-reading")
                .w_full()
                .gap(theme::GUTTER)
                .center_y()
                .child(Spinner::new().size(14.0).color(k.c.text_muted).build(k))
                .child(words("Looking at your changes".into())),
            None,
        ),
        Found::Nothing => frame(
            words("Nothing has changed here yet. Ask an agent for a change first.".into()),
            Some(action_btn("pr-create-chat".into(), "Start a chat".into(), true, k, &mc, |s| s.start_new_chat())),
        ),
        Found::Already(url) => {
            let number = crate::links::parse(url).map(|(_, number, _)| number);
            let url = url.clone();
            step(
                "This branch already has a pull request. What you push to the branch joins it.".into(),
                Some(action_btn(
                    "pr-create-see".into(),
                    "Open pull request".into(),
                    true,
                    k,
                    &mc,
                    move |s| match number {
                        Some(number) => s.open_pr(number),
                        None => s.open_link_later(url.clone()),
                    },
                )),
            )
        }
        Found::Refused(PrError::GhMissing) => step(
            "Molly creates pull requests with GitHub’s own CLI, which isn’t installed yet.".into(),
            Some(action_btn("pr-create-install".into(), "Install GitHub CLI".into(), true, k, &mc, |s| {
                s.overlay = None;
                s.open_pr_page(INSTALL_URL);
            })),
        ),
        Found::Refused(PrError::SignedOut) => step(
            "Sign in to GitHub first. It finishes in your browser.".into(),
            Some(action_btn("pr-create-sign-in".into(), "Sign in to GitHub".into(), true, k, &mc, |s| {
                s.sign_in_to_github()
            })),
        ),
        Found::Refused(PrError::NotGitHub) => step(
            "This folder isn’t connected to a repository on GitHub, so there is nowhere to send a pull request.".into(),
            Some(action_btn("pr-create-put".into(), "Put on GitHub".into(), true, k, &mc, |_| {}).on_press_tx(
                |s: &mut Molly, tx| {
                    s.send_pressed = Some(tx.clock());
                    s.open_put_on_github();
                },
            )),
        ),
        Found::Refused(PrError::Failed(why)) => step(why.clone(), Some(again())),
        Found::Work(_) | Found::Reading => {
            let title = TextInput::new(&c.title)
                .plain()
                .text_style(rune::TextStyle::new(16.0, 500.0).lh(24.0))
                .height(32.0)
                .width(None)
                .placeholder("What does this change?")
                .on_key(|s: &mut Molly, e, _| create_key(s, e))
                .label("Title")
                .invalid(c.needs_title)
                .on_edit(|s: &mut Molly| &mut s.pr_create.title)
                .on_change(|s: &mut Molly, _| s.pr_create.needs_title = false)
                .build(k)
                .key(TITLE_KEY)
                .w_full();
            let body = TextArea::new(&c.body)
                .plain()
                .auto_grow(3, 12)
                .width(None)
                .placeholder("Add a description")
                .on_key(|s: &mut Molly, e, _| create_key(s, e))
                .label("Description")
                .return_inserts_newline(true)
                .on_edit(|s: &mut Molly| &mut s.pr_create.body)
                .build(k)
                .key("pr-create-body");
            // One line under the fields, whatever it has to say.
            let (line, ink) = if c.needs_title {
                ("Give it a title first.".to_owned(), mc.danger_text)
            } else if let Some(why) = &c.error {
                (why.clone(), mc.danger_text)
            } else if let Found::Work(work) = &c.found {
                (work.plan(), k.c.text_muted)
            } else {
                ("Looking at your changes".to_owned(), k.c.text_muted)
            };
            let ready = matches!(c.found, Found::Work(_)) && !c.busy;
            let label = match (c.busy, c.draft) {
                (true, _) => "Creating",
                (_, true) => "Create draft",
                _ => "Create pull request",
            };
            let send = action_btn("pr-create-ok".into(), label.into(), true, k, &mc, |_| {})
                .shrink_by(0.0)
                .on_press_tx(|s: &mut Molly, tx| {
                    if on_its_own(&mut s.send_pressed, tx.clock()) {
                        s.create_pr()
                    }
                })
                .help(crate::keys::label("⌘↩"));
            let send = if ready {
                send
            } else {
                send.busy(c.busy).aria_disabled(true).opacity(if c.busy { 1.0 } else { 0.5 })
            };
            // The two read as one page to write on, and the fields' own inset makes up the card's.
            let name = if c.draft { "Create draft pull request" } else { "Create pull request" };
            modal_card(
                "pr-create",
                name.into(),
                WIDTH,
                &mc,
                [
                    // What was written stays while it's sent, out of reach.
                    col()
                        .w_full()
                        .min_h(0.0)
                        .shrink()
                        .px(theme::GUTTER)
                        .pt(12.0)
                        .child(title.disabled(c.busy))
                        .child(body.disabled(c.busy))
                        .opacity(if c.busy { 0.5 } else { 1.0 })
                        .key("pr-create-words")
                        .scroll(rune::ScrollSpec::default()),
                    // In sight however little room there is.
                    row()
                        .w_full()
                        .flex_wrap()
                        .shrink_by(0.0)
                        .px(16.0)
                        .pt(theme::GUTTER)
                        .pb(16.0)
                        .gap(12.0)
                        .center_y()
                        .child(text(line).key("pr-create-plan").font(k.ty.small).color(ink).wrap().w(160.0).grow(1.0))
                        .child(send),
                ],
            )
        }
    }
}

/// ⌘Return creates it from either field.
fn create_key(s: &mut Molly, e: &rune::KeyEvent) -> bool {
    let send = e.key == rune::Key::Enter && (e.mods.cmd || e.mods.ctrl);
    if send {
        s.create_pr();
    }
    send
}
