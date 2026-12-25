//! The dialog that puts a project on GitHub (`crate::put_on_github`): a name, who can see it, one
//! line that says what is sent, and one button.

use rune::{El, col, row};
use rune_kit::{Kit, TextInput};

use super::dialogs::{action_btn, modal_card};
use crate::checkpoints::discard::on_its_own;
use crate::pages::settings::switch_track;
use crate::put_on_github::NAME_KEY;
use crate::state::Molly;
use crate::streamer::text;
use crate::theme;

const WIDTH: f32 = 440.0;

pub fn build(s: &Molly, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    let p = &s.put_on_github;
    let name = TextInput::new(&p.name)
        .plain()
        .text_style(rune::TextStyle::new(16.0, 500.0).lh(24.0))
        .height(32.0)
        .width(None)
        .placeholder("Name it")
        .label("Repository name")
        .on_key(|s: &mut Molly, e, _| {
            let send = e.key == rune::Key::Enter;
            if send {
                s.put_on_github();
            }
            send
        })
        .on_edit(|s: &mut Molly| &mut s.put_on_github.name)
        .on_change(|s: &mut Molly, _| s.put_on_github.error = None)
        .build(k)
        .key(NAME_KEY)
        .w_full();
    let who = row()
        .key("put-github-public")
        .role("switch")
        .label("Anyone can see it")
        .checked(p.public)
        .focusable(true)
        .w_full()
        .h(32.0)
        .px(theme::GUTTER)
        .gap(theme::GUTTER)
        .center_y()
        .justify_between()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .on_press(|s: &mut Molly| s.put_on_github.public = !s.put_on_github.public)
        .child(text("Anyone can see it").font(k.ty.ui).color(k.c.text_muted))
        .child(switch_track("put-github-public", p.public, k, &mc));
    let (line, ink) = match (&p.error, &p.plan) {
        (Some(why), _) | (None, Some(Err(why))) => (why.clone(), mc.danger_text),
        (None, Some(Ok(plan))) => (plan.words(), if plan.secrets.is_empty() { k.c.text_muted } else { mc.danger_text }),
        (None, None) => ("Looking at your files".into(), k.c.text_muted),
    };
    let ready = !p.busy && matches!(&p.plan, Some(Ok(plan)) if !plan.is_empty());
    let send = action_btn(
        "put-github-ok".into(),
        if p.busy { "Sending" } else { "Put on GitHub" }.into(),
        true,
        k,
        &mc,
        |_| {},
    )
    .shrink_by(0.0)
    .on_press_tx(|s: &mut Molly, tx| {
        if on_its_own(&mut s.send_pressed, tx.clock()) {
            s.put_on_github()
        }
    });
    let send = if ready { send } else { send.busy(p.busy).aria_disabled(true).opacity(if p.busy { 1.0 } else { 0.5 }) };
    modal_card(
        "put-github",
        "Put this project on GitHub".into(),
        WIDTH,
        &mc,
        [
            col()
                .w_full()
                .px(theme::GUTTER)
                .pt(12.0)
                .gap(theme::GUTTER)
                .child(name.disabled(p.busy))
                .child(who.disabled(p.busy))
                .opacity(if p.busy { 0.5 } else { 1.0 }),
            row()
                .w_full()
                .flex_wrap()
                .px(16.0)
                .pt(theme::GUTTER)
                .pb(16.0)
                .gap(12.0)
                .center_y()
                .child(text(line).key("put-github-plan").font(k.ty.small).color(ink).wrap().w(160.0).grow(1.0))
                .child(send),
        ],
    )
}
