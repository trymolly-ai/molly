//! The tab strip the rail's Browser and Terminal share: one look and one behaviour. Tabs scroll
//! sideways when they outgrow the strip; the new-tab button stays in the pane header.

use crate::streamer::{self, one_line, text};
use rune::{El, Tx, icon, row};
use rune_kit::Kit;

use crate::state::Molly;
use crate::{icons, theme};

/// The strip is one of the rail's tool bars, so it shares their height.
pub const STRIP_H: f32 = crate::rail::BAR_H;

type Act = Box<dyn Fn(&mut Molly, &mut Tx)>;

/// One tab: its key (also the prefix of its close button's), what it says, and what it does.
pub struct Tab {
    pub key: String,
    pub label: String,
    pub lead: El,
    pub active: bool,
    /// A tab whose program has ended reads quieter.
    pub faded: bool,
    pub select: Act,
    pub close: Act,
}

impl Tab {
    pub fn new(
        key: String,
        label: String,
        lead: El,
        active: bool,
        select: impl Fn(&mut Molly, &mut Tx) + 'static,
        close: impl Fn(&mut Molly, &mut Tx) + 'static,
    ) -> Tab {
        Tab { key, label, lead, active, faded: false, select: Box::new(select), close: Box::new(close) }
    }

    pub fn faded(mut self, faded: bool) -> Tab {
        self.faded = faded;
        self
    }
}

fn pill(t: Tab, k: &Kit, mc: &theme::MollyColors) -> El {
    let c = &k.c;
    let ink = if t.active && !t.faded { c.text_base } else { c.text_muted };
    let Tab { key, label, lead, active, select, close, .. } = t;
    // Like the rail header's tools: the one on screen takes a light fill, no edge. Its close
    // button shows on the one on screen and under the pointer; the others keep its room, so
    // nothing moves as it comes and goes. Concentric: pill 6 = close button 4 + inset 2.
    crate::tips::when_cut(row().key(key.clone()), "words", streamer::plain(&label))
        .role("tab")
        .label(streamer::plain(&label))
        .a11y_selected(active)
        .focusable(true)
        .hover_group_focus()
        .h(28.0)
        .min_w(72.0)
        .max_w(180.0)
        .pl(8.0)
        .pr(2.0)
        .gap(4.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .fill(if active { mc.selected } else { mc.transparent })
        .border(1.0, if active { mc.chosen_edge } else { mc.transparent })
        .hover(mc.hover)
        .press(mc.press)
        .on_press_tx(move |s: &mut Molly, tx| select(s, tx))
        .child(lead)
        .child(one_line(label.clone()).key("words").font(k.ty.ui).color(ink).grow(1.0).min_w(0.0))
        .child(
            row()
                .key(format!("{key}-close"))
                .role("button")
                .label(streamer::plain(&format!("Close {label}")))
                .focusable(true)
                .size(24.0, 24.0)
                .radius(theme::RADIUS_MARK)
                .center()
                .group_opacity(if active { 1.0 } else { 0.0 }, 1.0)
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(move |s: &mut Molly, tx| close(s, tx))
                .child(icon(&icons::CLOSE, 12.0).color(c.text_muted)),
        )
}

/// A plain tab that isn't a page or program yet (the browser's new tab before its address).
pub fn placeholder(key: &str, label: &str, k: &Kit, mc: &theme::MollyColors) -> El {
    row()
        .key(key.to_owned())
        .role("tab")
        .label(label.to_owned())
        .a11y_selected(true)
        .h(28.0)
        .px(8.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .fill(mc.selected)
        .border(1.0, mc.chosen_edge)
        .child(text(label.to_owned()).font(k.ty.ui).color(k.c.text_base))
}

/// Tab creation lives in the pane header. The full strip is available to scroll.
pub fn strip(key: &'static str, tabs: Vec<Tab>, extra: Option<El>, k: &Kit, mc: &theme::MollyColors) -> El {
    let mut list = row().h(STRIP_H).px(theme::RING).gap(2.0).center_y();
    for t in tabs {
        list = list.child(pill(t, k, mc));
    }
    if let Some(e) = extra {
        list = list.child(e);
    }
    row()
        .key(key)
        .role("tablist")
        .w_full()
        .h(STRIP_H)
        // Tabs from 8 put their glyphs on the rail's 16pt line.
        .pl(8.0)
        .pr(crate::rail::BTN_INSET)
        .gap(2.0)
        .center_y()
        .child(
            row()
                .key(format!("{key}-scroll"))
                .ml(-theme::RING)
                .shrink()
                .min_w(0.0)
                .h(STRIP_H)
                .scroll_x()
                .scroll_x_wheel(true)
                .scroll_edge_fade(12.0)
                .child(list),
        )
        .child(rune::el().grow(1.0).h(STRIP_H))
}

impl Molly {
    /// Keeps the tab on screen in view in its strip whenever it changes: a new tab, a shortcut,
    /// a closed neighbour, or the strip itself coming back. Called each poll.
    pub fn reveal_active_tab(&mut self, tx: &mut Tx) {
        let want = if self.terminal_shown() {
            self.visible_shell().map(|sh| ("terminal-tabs", format!("terminal-tab-{}", sh.id)))
        } else if self.browser_shown() {
            let tab =
                self.browser.active.map_or_else(|| "browser-tab-new".to_owned(), |id| format!("browser-tab-{id}"));
            Some(("browser-tabs", tab))
        } else {
            None
        };
        let key = want.as_ref().map(|(_, tab)| tab.clone());
        if key == self.tab_revealed {
            return;
        }
        if let Some((strip, tab)) = want {
            tx.scroll_into_view_in(format!("{strip}-scroll"), tab);
        }
        self.tab_revealed = key;
    }
}
