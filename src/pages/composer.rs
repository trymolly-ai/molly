//! The message editor, its suggestions and the controls for the next turn.

use std::path::PathBuf;

use crate::streamer::{self, one_line, text};
use rune::{El, col, icon, row};
use rune_kit::{Kit, TextArea};

use super::{attachments, send_button};
use crate::motion::piece;
use crate::onboarding::arrival::{self, Part};
use crate::onboarding::sheet::Missing;
use crate::state::{ComposerMenuKind, EnvMode, InteractionMode, Molly, Overlay, Permission};
use crate::thread::{ControlKind, Thread};
use crate::{icons, theme};

/// The pointer at the model menu after a sign-in, when the agent's models first appear there.
/// Dismissed with Got it, Esc, or a click outside.
pub fn model_hint(k: &Kit, dark: bool) -> rune_kit::Popover {
    let mc = theme::colors(dark);
    rune_kit::Popover::new("model-hint")
        .anchor_key("composer-model")
        .placement(rune_kit::Placement::Top)
        .arrow(true)
        .gutter(6.0)
        .open(true)
        .max_width(280.0)
        .title("Choose your model here")
        .description("You’re signed in. Choose a model or use the agent’s default.")
        .child(row().justify_end().child(crate::overlays::dialogs::quiet_labeled(
            "model-hint-got-it",
            "Got it",
            k,
            &mc,
            |s: &mut Molly| {
                s.model_hint = false;
            },
        )))
        .non_blocking_dismiss(true)
        .on_close(|s: &mut Molly| s.model_hint = false)
}

/// One row of the `/` menu: the agent's own command, a skill, or a custom command.
#[derive(Clone, Copy)]
enum Slash<'a> {
    /// The agent's own command; the flag marks one that is a skill Molly also knows.
    Agent(&'a crate::thread::SlashCommand, bool),
    Skill(&'a crate::skills::Skill),
    Custom(&'a crate::skills::Command),
}

impl Slash<'_> {
    fn name(&self) -> &str {
        match self {
            Slash::Agent(c, _) => &c.name,
            Slash::Skill(s) => &s.name,
            Slash::Custom(c) => &c.name,
        }
    }

    fn description(&self) -> &str {
        match self {
            Slash::Agent(c, _) => &c.description,
            Slash::Skill(s) => &s.description,
            Slash::Custom(c) => &c.description,
        }
    }

    fn hint(&self) -> &str {
        match self {
            Slash::Agent(c, _) => &c.hint,
            Slash::Skill(_) | Slash::Custom(_) => "",
        }
    }

    /// What the row is, beside its name.
    fn kind(&self) -> &'static str {
        match self {
            Slash::Agent(_, false) => "",
            // Molly's own is there from the start, so nobody needs the word for it.
            Slash::Skill(skill) if **skill == *crate::skills::DESIGN => "",
            Slash::Agent(_, true) | Slash::Skill(_) => "Skill",
            Slash::Custom(_) => "Command",
        }
    }

    /// Picking it: the agent's command fills itself in; a skill or command puts its text in
    /// the composer, ready to add to or send.
    fn insertion(self) -> String {
        match self {
            Slash::Agent(c, _) => format!("/{} ", c.name),
            Slash::Skill(skill) => format!("/{} ", skill.name),
            Slash::Custom(cmd) => cmd.body.clone(),
        }
    }
}

fn insert_command(s: &mut Molly, text: String) {
    s.composer = rune::TextEdit::new(text);
    s.focus_composer_soon();
}

/// Rank prefixes first. Only the chosen command needs a copy of its instructions.
/// Grok Build lists each synced skill twice, the second under an id-stamped name.
fn synced_copy(name: &str) -> bool {
    name.strip_prefix("synced-").is_some_and(|rest| rest.contains('_'))
}

fn command_matches<'a>(s: &'a Molly, t: Option<&'a Thread>) -> Option<Vec<Slash<'a>>> {
    let q = s.composer.text.strip_prefix('/')?;
    if s.command_off || q.contains(char::is_whitespace) || s.draft_protection(s.active_thread).is_some() {
        return None;
    }
    let q = q.to_lowercase();
    // The agent's own commands come first, as it understands them: its built-ins, then the
    // skills it lists. Molly's copy of a skill the agent already lists would only repeat it.
    let agent = s.commands_for(t);
    // `/design` is Molly's once it's added, and only for an agent that can make one.
    let ours = |name: &str| crate::skills::taken(name, s.settings.design);
    let no_designs = s.no_designs(t).is_some();
    // Before that it's only there for who writes its name, if that's nobody else's. Sending it adds it.
    let design = s.settings.design
        || !q.is_empty() && crate::skills::DESIGN.name.starts_with(&q) && !no_designs && s.design_is_free(t);
    let is_skill = |name: &str| name.starts_with("skill:") || s.skills.skills.iter().any(|k| k.name == name);
    let own = agent.iter().filter(|c| !synced_copy(&c.name) && !ours(&c.name));
    let natives = own.clone().filter(|c| !is_skill(&c.name)).map(|c| Slash::Agent(c, false));
    let skills = own.filter(|c| is_skill(&c.name)).map(|c| Slash::Agent(c, true));
    let listed = |name: &str| agent.iter().any(|c| c.name == name || c.name.strip_prefix("skill:") == Some(name));
    let all = natives
        .chain(skills)
        .chain(
            s.skills
                .offered(design)
                .filter(|k| if crate::skills::taken(&k.name, design) { !no_designs } else { !listed(&k.name) })
                .map(Slash::Skill),
        )
        .chain(s.skills.commands.iter().filter(|c| !ours(&c.name)).map(Slash::Custom));
    let mut hits = Vec::new();
    let mut partial = Vec::new();
    for cmd in all {
        let name = cmd.name().to_lowercase();
        if name.starts_with(&q) {
            hits.push(cmd);
        } else if name.contains(&q) {
            partial.push(cmd);
        }
    }
    hits.extend(partial);
    // A pasted absolute path should not open an empty command list.
    (!hits.is_empty() || !q.contains('/')).then_some(hits)
}

/// A typed `/name args` for a custom command expands in place on Enter instead of sending.
fn expand_command(s: &mut Molly) -> bool {
    let text = s.composer.text.clone();
    let Some(rest) = text.strip_prefix('/') else { return false };
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let Some(cmd) = s.skills.commands.iter().find(|c| c.name == name && !crate::skills::taken(name, s.settings.design))
    else {
        return false;
    };
    s.composer = rune::TextEdit::new(crate::skills::expand(&cmd.body, args));
    s.focus_composer_soon();
    true
}

/// The `@…` token being typed before the caret: where it starts and what follows the `@`.
pub(crate) fn mention_query(s: &Molly) -> Option<(usize, String)> {
    let text = s.composer.text.as_str();
    let (_, caret) = s.composer.range();
    let caret = caret.min(text.len());
    let before = &text[..caret];
    let at = before.rfind('@')?;
    if s.draft_protection(s.active_thread).is_some() {
        return None;
    }
    // A mention starts a word, and takes no spaces.
    if at > 0 && !before[..at].ends_with(char::is_whitespace) {
        return None;
    }
    let query = &before[at + 1..];
    (!query.contains(char::is_whitespace)).then(|| (at, query.to_owned()))
}

/// Replaces the `@…` token with the chosen path.
fn insert_mention(s: &mut Molly, path: &str) {
    let Some((start, query)) = mention_query(s) else { return };
    s.composer.set_selection(start, start + 1 + query.len());
    s.composer.insert(&format!("@{path} "));
}

/// Handles a key for the `@` file list: arrows move, Enter or Tab inserts, Esc closes.
fn mention_key(s: &mut Molly, key: &rune::Key, tx: &mut rune::Tx) -> bool {
    if s.mention_off
        || !matches!(key, rune::Key::Up | rune::Key::Down | rune::Key::Enter | rune::Key::Tab | rune::Key::Escape)
    {
        return false;
    }
    let Some((_, query)) = mention_query(s) else { return false };
    if *key == rune::Key::Escape {
        s.mention_off = true;
        return true;
    }
    let hits = s.files_index.mentions(&query);
    if hits.is_empty() {
        return false;
    }
    let last = hits.len() - 1;
    match key {
        rune::Key::Up => {
            s.mention_sel = s.mention_sel.min(last).saturating_sub(1);
            tx.scroll_into_view(format!("mention-{}", hits[s.mention_sel]));
            true
        }
        rune::Key::Down => {
            s.mention_sel = (s.mention_sel + 1).min(last);
            tx.scroll_into_view(format!("mention-{}", hits[s.mention_sel]));
            true
        }
        rune::Key::Enter | rune::Key::Tab => {
            let path = hits[s.mention_sel.min(last)].clone();
            insert_mention(s, &path);
            true
        }
        _ => false,
    }
}

/// Handles a key for the `/` command list: arrows move, Enter or Tab picks, Esc closes.
fn command_key(s: &mut Molly, key: &rune::Key, tx: &mut rune::Tx) -> bool {
    if !matches!(key, rune::Key::Up | rune::Key::Down | rune::Key::Enter | rune::Key::Tab | rune::Key::Escape) {
        return false;
    }
    let Some(hits) = command_matches(s, s.current_thread()) else { return false };
    if *key == rune::Key::Escape {
        s.command_off = true;
        return true;
    }
    if hits.is_empty() {
        return false;
    }
    let last = hits.len() - 1;
    match key {
        rune::Key::Up | rune::Key::Down => {
            let index = if *key == rune::Key::Up {
                s.command_sel.min(last).saturating_sub(1)
            } else {
                (s.command_sel + 1).min(last)
            };
            tx.scroll_into_view(format!("slash-option-{index}"));
            s.command_sel = index;
            true
        }
        rune::Key::Enter | rune::Key::Tab => {
            let text = hits[s.command_sel.min(last)].insertion();
            insert_command(s, text);
            true
        }
        _ => false,
    }
}

fn suggestions(key: &'static str, label: &'static str) -> El {
    col().key(format!("{key}-rows")).role("listbox").label(label).w_full().padding(SUGGEST_INSET).gap(1.0)
}

/// The scroll viewport round a list of rows (`key`, which arrow keys scroll). A revealed row
/// keeps the inset from the edge it scrolls to, as the first and last rows do at rest.
fn scrolling(key: &'static str, rows: El) -> El {
    col()
        .key(key)
        .w_full()
        .max_h(theme::SUGGESTIONS_H)
        .min_h(0.0)
        .shrink()
        .scroll_margin(SUGGEST_INSET)
        .child(rows)
        .scroll(rune::ScrollSpec::default())
}

/// Rows sit this far inside the floating card, so its corner is the row's plus this.
const SUGGEST_INSET: f32 = 4.0;
const SUGGEST_PAD: f32 = 10.0;

pub(super) struct Picker {
    pub card: El,
    selection: Option<Selection>,
}

struct Selection {
    list: &'static str,
    key: String,
    label: String,
    multiple: bool,
}

pub(super) fn picker(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Option<Picker> {
    if s.overlay.is_some() {
        return None;
    }
    let (list, selection) = mention_list(s, k, mc).or_else(|| command_list(s, s.current_thread(), k, mc))?;
    let radius = theme::RADIUS_ROW + SUGGEST_INSET;
    let mut card = col()
        .key("composer-suggestions")
        .w_full()
        .min_h(0.0)
        .shrink()
        .radius(radius)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
        .preserve_focus_on_press(true)
        .instant_changes()
        .child(list);
    if s.viewport.get().1 < SHORT && s.current_thread().is_some() && selection.is_some() {
        // Keep two whole suggestions and the permission request in a short window.
        card = card.max_h(2.0 * (28.0 + SUGGEST_INSET) + 1.0);
    }
    Some(Picker { card, selection })
}

pub(crate) fn suggestion(key: String, label: String, selected: bool, mc: &theme::MollyColors) -> El {
    let r = row()
        .key(key)
        .role("option")
        .label(streamer::plain(&label))
        .a11y_selected(selected)
        .focusable(true)
        .tab_index(-1)
        .preserve_focus_on_press(true)
        .w_full()
        .h(28.0)
        .px(SUGGEST_PAD)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        // The filled row must agree with the next Return, even on key repeat.
        .motion(rune::Spring::NONE)
        .hover(mc.hover)
        .press(mc.press);
    if selected { r.fill(mc.selected) } else { r }
}

fn picker_status(prefix: &str, note: String, dismiss: fn(&mut Molly), k: &Kit, mc: &theme::MollyColors) -> El {
    let button = crate::overlays::dialogs::quiet_labeled(format!("{prefix}-dismiss"), "Dismiss", k, mc, move |s| {
        dismiss(s);
        s.focus_composer_soon();
    })
    .help("Dismiss suggestions (Esc)")
    .tab_always(true);
    row()
        .key(format!("{prefix}-status"))
        .role("status")
        .w_full()
        .min_h(28.0 + 2.0 * SUGGEST_INSET)
        .center_y()
        .gap(theme::GUTTER)
        .px(SUGGEST_INSET + SUGGEST_PAD)
        .py(SUGGEST_INSET)
        .child(text(note).font(k.ty.ui).color(mc.text_muted).wrap().grow(1.0).min_w(0.0))
        .child(button)
}

fn mention_status(s: &Molly) -> String {
    if let Some(away) = s.tools_away() {
        return away.ask().into();
    }
    let Some(root) = s.workspace_root() else {
        return "Choose a project folder to mention files.".into();
    };
    let folder = s
        .current_project()
        .filter(|p| p.path == root && !p.name.trim().is_empty())
        .map(|p| p.name.as_str())
        .or_else(|| std::path::Path::new(&root).file_name()?.to_str())
        .unwrap_or(&root);
    let folder = crate::overlays::toast::short_title(&folder.split_whitespace().collect::<Vec<_>>().join(" "));
    if s.files_indexing {
        format!("Looking for files in {folder}")
    } else if let Some(why) = s.files_index_issue {
        format!("{folder} · {why}")
    } else if s.files_index.is_empty() {
        format!("No files in {folder} yet. Add one, or choose another folder.")
    } else {
        "No matching files. Try a shorter name.".into()
    }
}

fn mention_list(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Option<(El, Option<Selection>)> {
    if s.mention_off {
        return None;
    }
    let (_, query) = mention_query(s)?;
    let hits = s.files_index.mentions(&query);
    if hits.is_empty() {
        let status = picker_status("mention", mention_status(s), |s| s.mention_off = true, k, mc);
        return Some((status, None));
    }
    let selected = s.mention_sel.min(hits.len() - 1);
    let mut list = suggestions("file-mentions", "Files");
    for (i, path) in hits.iter().enumerate() {
        let (name, dir) = crate::files::split_path(path);
        let chosen = path.clone();
        let r = suggestion(format!("mention-{path}"), path.clone(), i == selected, mc);
        let r = crate::tips::when_cut(r, if dir.is_empty() { "name" } else { "folder" }, streamer::plain(path))
            .on_press(move |s: &mut Molly| insert_mention(s, &chosen))
            .child(icon(crate::files_view::file_icon(name), theme::ICON_ROW).color(mc.text_muted).a11y_hidden())
            .child(text(name).key("name").font(k.ty.ui).color(k.c.text_base).truncate_middle().shrink().min_w(0.0))
            .child(text(dir).key("folder").font(k.ty.ui).color(k.c.text_muted).truncate_head().grow(1.0).min_w(0.0));
        list = list.child(r);
    }
    let selection = Selection {
        list: "file-mentions",
        key: format!("mention-{}", hits[selected]),
        label: hits[selected].clone(),
        multiple: hits.len() > 1,
    };
    Some((scrolling(selection.list, list), Some(selection)))
}

fn command_list(s: &Molly, t: Option<&Thread>, k: &Kit, mc: &theme::MollyColors) -> Option<(El, Option<Selection>)> {
    let c = &k.c;
    let hits = command_matches(s, t)?;
    if hits.is_empty() {
        let note = if let Some(id) = s.composer_agent().filter(|id| s.command_probes.contains(id)) {
            format!("Looking for {} commands", crate::agent::provider_name(id))
        } else if s.composer.text == "/" {
            "No commands available. Add a command or choose another agent.".into()
        } else {
            "No matching commands. Try a shorter name.".into()
        };
        let status = picker_status("slash", note, |s| s.command_off = true, k, mc);
        return Some((status, None));
    }
    let selected = s.command_sel.min(hits.len() - 1);
    let mut list = suggestions("slash-commands", "Slash commands");
    // In the narrowest window the name takes the room; its tooltip has the rest.
    let brief = s.viewport.get().0 < 40.0 * theme::GUTTER;
    // The names share a column as wide as the longest, so what they do reads down one edge.
    let longest = hits.iter().map(|cmd| cmd.name().chars().count() + 1).max().unwrap_or_default();
    let names = (longest as f32 * k.text_size(7.0)).clamp(9.0 * theme::GUTTER, 20.0 * theme::GUTTER);
    for (i, cmd) in hits.iter().enumerate() {
        let name = cmd.name().to_owned();
        let hint = cmd.hint().to_owned();
        let description = cmd.description().to_owned();
        let kind = cmd.kind();
        // Every row says what it is, in the agent's words or, when it gives none, in Molly's.
        let shown = if !description.is_empty() {
            description.clone()
        } else {
            let whose = s
                .composer_agent()
                .filter(|_| matches!(cmd, Slash::Agent(..)))
                .map_or("Your", crate::agent::provider_name);
            format!("{whose} {}", if kind == "Skill" { "skill" } else { "command" })
        };
        let chosen = name.clone();
        let r = suggestion(format!("slash-option-{i}"), format!("/{name}"), i == selected, mc);
        let whole = format!(
            "/{name} {}",
            [hint.as_str(), description.as_str()].into_iter().filter(|v| !v.is_empty()).collect::<Vec<_>>().join(" ")
        );
        let r = if brief {
            r.help(streamer::plain(&whole))
        } else {
            crate::tips::when_cut(r, "about", streamer::plain(&whole))
        };
        let mut r = r
            .on_press(move |s: &mut Molly| {
                let Some(hits) = command_matches(s, s.current_thread()) else { return };
                if let Some(cmd) = hits.get(i).filter(|c| c.name() == chosen && c.kind() == kind) {
                    let text = cmd.insertion();
                    insert_command(s, text);
                }
            })
            .child(if brief {
                text(format!("/{name}")).font(k.ty.ui).color(c.text_base).truncate_middle().grow(1.0).min_w(0.0)
            } else {
                text(format!("/{name}"))
                    .font(k.ty.ui_medium)
                    .color(c.text_base)
                    .truncate_middle()
                    .w(names)
                    .shrink_by(0.0)
            });
        if !brief {
            r = r.child(
                one_line(shown).key("about").font(k.ty.ui).color(c.text_muted).grow(1.0).min_w(12.0 * theme::GUTTER),
            );
            // What it takes shows on the row Return would pick.
            r = r.children(
                (i == selected && !hint.is_empty())
                    .then(|| one_line(hint).font(k.ty.ui).color(c.text_muted).shrink().min_w(0.0).max_w(160.0)),
            );
        }
        if !kind.is_empty() {
            r = r.child(text(kind).font(k.ty.ui).color(c.text_muted));
        }
        list = list.child(r);
    }
    let selection = Selection {
        list: "slash-commands",
        key: format!("slash-option-{selected}"),
        label: format!("/{}", hits[selected].name()),
        multiple: hits.len() > 1,
    };
    Some((scrolling(selection.list, list), Some(selection)))
}

/// Where a chat works: `Own copy · <branch>`, or `Project folder · <folder>`.
pub fn chat_env_label(t: &Thread) -> String {
    if let Some(branch) = &t.worktree_branch {
        return format!("{} · {branch}", EnvMode::Worktree.label());
    }
    if t.in_worktree() {
        return EnvMode::Worktree.label().to_owned();
    }
    let folder =
        t.cwd.as_deref().and_then(|p| std::path::Path::new(p).file_name()).map(|n| n.to_string_lossy().into_owned());
    match folder {
        Some(f) => format!("{} · {f}", EnvMode::Local.label()),
        None => EnvMode::Local.label().to_owned(),
    }
}

/// What's switched on for the next message beyond the model, each a pill with its own way off.
#[derive(Clone, Copy, PartialEq, Eq)]
enum On {
    Board,
    Plan,
    Fast,
    Ultracode,
}

impl On {
    /// The ones on now, in a fixed order. Plan is Molly's own; an agent's modes have a menu.
    fn all(s: &Molly, own_modes: bool, agent_settings: bool) -> Vec<On> {
        let mut on = Vec::new();
        if crate::board::input::about(s).is_some() {
            on.push(On::Board);
        }
        if !own_modes && s.mode == InteractionMode::Plan {
            on.push(On::Plan);
        }
        if agent_settings || s.composer_signed_out() {
            return on;
        }
        let Some(caps) = s.composer_caps() else { return on };
        if caps.fast_tier.is_some() && s.service_tier(caps) == caps.fast_tier {
            on.push(On::Fast);
        }
        if s.ultracode && caps.ultracode {
            on.push(On::Ultracode);
        }
        on
    }

    fn look(self) -> (&'static str, &'static str, &'static str, &'static rune::Icon) {
        match self {
            On::Board => ("composer-about", "composer-about-off", "", &icons::BOARD),
            On::Plan => ("composer-mode", "composer-mode-off", "Plan", &icons::CHECKLIST),
            On::Fast => ("composer-fast", "composer-fast-off", "Fast", &icons::ZAP),
            On::Ultracode => ("composer-ultracode", "composer-ultracode-off", "Ultracode", &icons::SPARKLE),
        }
    }

    fn name(self, s: &Molly) -> String {
        if self == On::Board {
            return streamer::plain(&format!("About {}", crate::board::input::about(s).unwrap_or_default()))
                .into_owned();
        }
        self.look().2.to_owned()
    }

    /// About how wide it is with its words, a long name cut to the least of it.
    fn width(self, s: &Molly, k: &Kit) -> f32 {
        match self {
            On::Board => self.about(s, k).min(ABOUT_LEAST) + 56.0,
            On::Ultracode => 104.0,
            _ => 82.0,
        }
    }

    /// How wide the words are that say what a message is about; the others' never give way.
    fn about(self, s: &Molly, k: &Kit) -> f32 {
        if self == On::Board { rune::text::advance(&self.name(s), k.ty.ui_compact) } else { 0.0 }
    }

    fn off(self, s: &mut Molly) {
        match self {
            On::Board => crate::board::input::let_go(s, s.board_key()),
            On::Plan => s.mode = InteractionMode::Chat,
            On::Fast => s.toggle_fast(),
            On::Ultracode => s.ultracode = false,
        }
    }
}

/// One of those pills: its words open the menu it's set in, its × switches it off. A narrow box
/// keeps only the glyph, which switches it off. `words` is the most room for what it says.
fn on_pill(s: &Molly, on: On, open: bool, words: Option<f32>, k: &Kit, mc: &theme::MollyColors) -> El {
    let ((key, off_key, _, glyph), name) = (on.look(), on.name(s));
    let (says, opens, off) = match on {
        On::Board => (name.clone(), "Show it on the board", "Leave it out of the message".to_owned()),
        On::Plan => (format!("{name} is on"), "Change how the agent works", format!("Turn off {name}")),
        On::Fast | On::Ultracode => (format!("{name} is on"), "Change model settings", format!("Turn off {name}")),
    };
    let pill = row()
        .h(28.0)
        .shrink_by(0.0)
        .center_y()
        .radius(PILL)
        .fill(mc.composer_pill)
        .transition(rune::Transition::opacity());
    let Some(most) = words else {
        return pill
            .key(key)
            .role("button")
            .label(format!("{says}. {off}"))
            .help(if on == On::Board { format!("{says}. {off}") } else { off })
            .focusable(true)
            .w(28.0)
            .center()
            .hover(mc.hover)
            .press(mc.press)
            .on_press_tx(move |s: &mut Molly, tx: &mut rune::Tx| {
                send_button::back_to(key, crate::browser::COMPOSER_KEY, tx);
                on.off(s)
            })
            .child(icon(glyph, theme::ICON_ROW).color(mc.text));
    };
    pill.key(format!("{key}-pill"))
        .child(
            row()
                .key(key)
                .role("button")
                .label(says)
                .help(opens)
                .expanded(open)
                .focusable(true)
                .h(28.0)
                .pl(10.0)
                .pr(2.0)
                .gap(4.0)
                .center_y()
                .corners([PILL, theme::RADIUS_MARK, theme::RADIUS_MARK, PILL])
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(move |s: &mut Molly, tx: &mut rune::Tx| match on {
                    On::Board => {
                        // A press opens the line into the whole box, and what's typed next is the message.
                        if !tx.focus_visible() {
                            send_button::back_to(key, crate::browser::COMPOSER_KEY, tx);
                        }
                        let key = s.board_key();
                        crate::board::input::fit_selected(s, key, tx)
                    }
                    On::Plan => s.toggle_overlay(Overlay::ComposerMenu(ComposerMenuKind::Mode)),
                    On::Fast | On::Ultracode => s.toggle_model_menu(true),
                })
                .child(icon(glyph, theme::ICON_ROW).color(mc.text_muted))
                .child(one_line(name).font(k.ty.ui_compact).color(mc.text).max_w(most)),
        )
        .child(
            row()
                .key(off_key)
                .role("button")
                .label(off.clone())
                .help(off)
                .focusable(true)
                .size(24.0, 28.0)
                .center()
                .corners([theme::RADIUS_MARK, PILL, PILL, theme::RADIUS_MARK])
                .hover(mc.hover)
                .press(mc.press)
                .on_press_tx(move |s: &mut Molly, tx: &mut rune::Tx| {
                    send_button::back_to(off_key, crate::browser::COMPOSER_KEY, tx);
                    on.off(s)
                })
                .child(icon(&icons::CLOSE, 10.0).color(mc.text_muted)),
        )
}

/// Half a 28pt control: its ends are round, like the send key's.
const PILL: f32 = 14.0;
/// The most room for what a message is about, in the pill that says so, and the least that still
/// tells one thing from another.
const ABOUT_W: f32 = 240.0;
const ABOUT_LEAST: f32 = 84.0;
const ASKS: &str = "Ask about this";

/// The model's name as its pill says it. Beside Claude's own mark, "Claude Opus 5.5" is "Opus 5.5".
fn shown_model<'a>(provider: Option<&str>, name: &'a str) -> &'a str {
    let name = crate::agent::models::display_parts(name).0;
    // The agent itself, with no model picked, keeps its whole name.
    if provider == Some("claude") && name != crate::agent::provider_name("claude") {
        name.strip_prefix("Claude ").unwrap_or(name)
    } else {
        name
    }
}

enum PickerLead<'a> {
    /// The agent, and which of its accounts (by number and name) when it has several.
    Model(Option<&'a str>, Option<(usize, &'a str)>),
    /// Draws the level's icon in the given ink.
    Reasoning(&'a dyn Fn(rune::Color) -> El),
    Mode,
    Context(&'static rune::Icon),
}

fn picker_ink(
    key: &'static str,
    a11y: &'static str,
    lead: PickerLead<'_>,
    value: String,
    open: bool,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    // The accessible name stays intact when only the provider mark fits.
    let current = match lead {
        PickerLead::Model(Some(id), Some((n, account))) => {
            format!("{} ({}) / {value}", crate::agent::provider_name(id), crate::streamer::account(account, n))
        }
        PickerLead::Model(Some(id), None) if crate::agent::provider_name(id) == value => value.clone(),
        PickerLead::Model(Some(id), None) => format!("{} / {value}", crate::agent::provider_name(id)),
        _ => value.clone(),
    };
    let description = if current == a11y { current } else { format!("{a11y} · {current}") };
    // With nothing chosen yet, the words on it say what it's for.
    let named = if value == a11y {
        crate::tips::when_cut(row().key(key), "value", a11y)
    } else {
        row().key(key).help(streamer::plain(&description))
    };
    let mut b = named
        .role("button")
        .label(streamer::plain(&description))
        .expanded(open)
        .focusable(true)
        .h(28.0)
        .min_w(0.0)
        .shrink()
        .px(6.0)
        .gap(4.0)
        .center_y()
        .hover_group_focus()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press);
    b = match lead {
        PickerLead::Model(Some(id), account) => {
            let number = account.map(|(n, _)| n);
            b.child(
                crate::shell::account_mark(id, number, theme::ICON_ROW, mc.text_muted, k, mc)
                    .shrink_by(0.0)
                    .mr(if number.is_some() { 5.0 } else { 0.0 }),
            )
        }
        PickerLead::Context(mark) => b.child(icon(mark, theme::ICON_ROW).color(mc.text_muted).a11y_hidden()),
        PickerLead::Reasoning(glyph) => b.child(glyph(if open { mc.text } else { mc.text_muted })),
        _ => b,
    };
    let ink = if open || matches!(lead, PickerLead::Model(..)) { mc.text } else { mc.text_muted };
    let value =
        if let PickerLead::Model(provider, _) = lead { shown_model(provider, &value).to_owned() } else { value };
    let value = one_line(value).key("value").font(k.ty.ui_compact).color(ink).group_color(mc.text).shrink().min_w(0.0);
    // A longer level name opens up with the pill instead of running over the chevron.
    let value =
        if matches!(lead, PickerLead::Reasoning(_)) { row().shrink().min_w(0.0).clip_x().child(value) } else { value };
    b = b.child(value);
    if open { b.fill(mc.selected) } else { b }
}

#[cfg(target_os = "linux")]
fn pick_attachments_without_portal(
    s: &mut Molly,
    error: &rune::FileDialogError,
    pick: fn(&str) -> Option<Vec<PathBuf>>,
) -> bool {
    if error.0 != "no XDG desktop portal FileChooser is available" {
        return false;
    }
    s.spawn_job(move || {
        let picked = pick("Attach files");
        Box::new(move |s| {
            match picked {
                Some(paths) if !paths.is_empty() => s.attach_files(&paths),
                Some(_) => {}
                None => s.notify(
                    "Couldn’t open the file picker. Install xdg-desktop-portal, zenity or kdialog, then try again.",
                ),
            }
            s.focus_composer_soon();
        })
    });
    true
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn unavailable_portal_uses_the_file_picker_fallback_but_busy_does_not() {
    let mut s = crate::tests::hermetic();
    let unavailable = rune::FileDialogError("no XDG desktop portal FileChooser is available".into());
    let busy = rune::FileDialogError("a file dialog is already open".into());
    assert!(!pick_attachments_without_portal(&mut s, &busy, |_| panic!("don't open a second picker")));
    assert!(pick_attachments_without_portal(&mut s, &unavailable, |title| {
        assert_eq!(title, "Attach files");
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        Some(vec![root.join("Cargo.toml"), root.join("README.md")])
    }));
    assert_eq!(s.composer_files.iter().map(|file| file.name.as_str()).collect::<Vec<_>>(), ["Cargo.toml", "README.md"]);
    assert!(s.toast.is_none());
    assert!(pick_attachments_without_portal(&mut s, &unavailable, |_| Some(Vec::new())));
    assert_eq!(s.composer_files.len(), 2);
    assert!(s.toast.is_none());
    assert!(pick_attachments_without_portal(&mut s, &unavailable, |_| None));
    assert!(s.toast.as_ref().unwrap().message.contains("Install xdg-desktop-portal"));
}

/// A new word restarts the lists' highlight, and opens them again after Esc.
pub(crate) fn written(s: &mut Molly) {
    (s.command_sel, s.mention_sel) = (0, 0);
    (s.command_off, s.mention_off) = (false, false);
}

/// A press on the box writes in it, and on a board brings all of it.
fn write_here(s: &mut Molly, tx: &mut rune::Tx) {
    s.box_unfolds();
    tx.focus(crate::browser::COMPOSER_KEY, false);
}

/// Sends the composer's message and brings the chat to its end, where the message lands.
fn send_message(s: &mut Molly, tx: &mut rune::Tx, behavior: crate::state::FollowupBehavior) {
    if s.missing_agent(s.active_thread).is_some() {
        if !s.box_is_empty() {
            s.find_agent(s.active_thread, true);
        }
        return;
    }
    if s.draft_protection(s.active_thread).is_none() && expand_command(s) {
        return;
    }
    if behavior == s.settings.followup_behavior {
        s.submit_composer();
    } else {
        s.submit_composer_with(behavior);
    }
    s.box_went();
    if let Some(id) = s.active_thread {
        crate::pages::chat::scroll_to_latest(s, id, tx);
    }
}

/// The same where there's no page to scroll: from the sheet that found an agent for it.
pub(crate) fn send_written(s: &mut Molly) {
    if s.draft_protection(s.active_thread).is_some() || !expand_command(s) {
        s.submit_composer();
    }
}

/// Starts a chat and leaves New chat open, ready for the next one.
fn send_and_stay(s: &mut Molly) {
    if s.find_agent(None, false) {
        return;
    }
    if s.draft_protection(None).is_some() || !expand_command(s) {
        s.submit_and_stay();
    }
}

/// The send key, and Stop before it while the agent works. With nothing written Stop stands alone.
fn send_keys(s: &Molly, has_text: bool, k: &Kit, mc: &theme::MollyColors) -> (Option<El>, Option<El>) {
    let running = s.active_turn_running();
    let id = s.active_thread;
    if let Some(missing) = s.missing_agent(id) {
        return (
            None,
            Some(send_button::find("composer-find-agent", missing, k, mc, move |s| {
                s.find_agent(id, !s.box_is_empty());
            })),
        );
    }
    let has_text = has_text || id.is_some_and(|id| super::ask::ticks(s, id));
    let send = (!running || has_text).then(|| {
        send_button::build(
            "composer-send",
            send_button::action(s, id, &s.composer.text),
            send_button::held(s, crate::browser::COMPOSER_KEY, id),
            s.needs_worktree_project(),
            send_button::blocker(s, id),
            has_text,
            send_button::aside(s, id),
            k,
            mc,
            move |s, tx| {
                send_button::back_to("composer-send", crate::browser::COMPOSER_KEY, tx);
                if send_button::held(s, crate::browser::COMPOSER_KEY, s.active_thread)
                    == Some(send_button::Act::StartAndStay)
                {
                    return send_and_stay(s);
                }
                let behavior = send_button::clicked(s, crate::browser::COMPOSER_KEY, s.active_thread);
                send_message(s, tx, behavior);
            },
        )
    });
    // Pressed once, it asks the agent to stop. Pressed again, it doesn't wait for it.
    let stopping = s.current_thread().is_some_and(|t| t.stopping);
    let (says, soft) = (if stopping { "Stop now" } else { "Stop the agent" }, has_text || stopping);
    let stop = running.then(|| {
        row()
            .size(28.0, 28.0)
            .shrink_by(0.0)
            .radius(PILL)
            .center()
            .key("composer-stop")
            .role("button")
            .label(says)
            .help(format!("{says}{}", s.settings.keys.aside("⌘.")))
            .focusable(true)
            .fill(if soft { mc.composer_pill } else { mc.primary_key })
            .hover(if soft { mc.hover } else { mc.primary_key_hover })
            .press(if soft { mc.press } else { mc.primary_key_press })
            .on_press_tx(|s: &mut Molly, tx| {
                send_button::back_to("composer-stop", crate::browser::COMPOSER_KEY, tx);
                s.stop_active_turn();
            })
            .child(icon(&icons::STOP, theme::ICON_TOOL).color(if soft { mc.text } else { mc.primary_key_fg }))
    });
    (stop, send)
}

/// How many other chats have an agent at work in the project folder a new chat would use.
fn at_work_here(s: &Molly) -> usize {
    let Some(project) = s.current_project().filter(|_| !s.project_has_no_git_worktree()) else { return 0 };
    s.threads
        .iter()
        .filter(|t| {
            !t.archived
                && t.host.is_none()
                && !t.in_worktree()
                && !t.worktree_pending
                && t.cwd.as_deref() == Some(project.path.as_str())
                && s.turn_running(t.id)
        })
        .count()
}

/// The words of its switch: what it's for, once others are at work in the folder.
fn own_copy_words(s: &Molly) -> String {
    let name = EnvMode::Worktree.label();
    match at_work_here(s) {
        0 => name.to_owned(),
        1 => format!("{name}, separate from 1 other"),
        n => format!("{name}, separate from {n} others"),
    }
}

/// How wide its switch is with these `words`, at most.
pub(super) fn own_copy_takes(words: &str) -> f32 {
    words.chars().count() as f32 * 6.1 + 69.5
}

/// Whether a new chat gets its own copy: one switch beside its folder. With no room for its `words`
/// it's the copy's glyph, filled while it's on.
fn own_copy_switch(s: &Molly, words: Option<String>, k: &Kit, mc: &theme::MollyColors) -> El {
    let on = s.env_mode == EnvMode::Worktree;
    let no_git = !on && s.project_has_no_git_worktree();
    let help = if no_git { "Needs a project with Git" } else { EnvMode::Worktree.description() };
    let switch = row()
        .key("launch-own-copy")
        .role("switch")
        .label(own_copy_words(s))
        .checked(on)
        .help(help)
        .focusable(true)
        .h(28.0)
        .shrink_by(0.0)
        .center()
        .radius(theme::RADIUS_FULL);
    let ink = if on { mc.text } else { mc.text_muted };
    let switch = if let Some(words) = words {
        switch
            .px(theme::GUTTER)
            .gap(theme::GUTTER)
            .child(text(words).font(k.ty.ui_compact).color(ink).group_color(mc.text))
            .child(crate::pages::settings::switch_track("launch-own-copy", on, k, mc))
    } else {
        switch
            .w(28.0)
            .fill(if on { mc.selected } else { mc.transparent })
            .child(icon(&icons::WORKTREE, theme::ICON_ROW).color(ink).group_color(mc.text))
    };
    if no_git {
        switch.disabled(true).opacity(0.4)
    } else {
        switch.hover(mc.hover).press(mc.press).hover_group_focus().on_press(|s: &mut Molly| {
            s.env_mode = if s.env_mode == EnvMode::Worktree { EnvMode::Local } else { EnvMode::Worktree };
            s.focus_composer_soon();
        })
    }
}

/// Asks for files to attach.
pub(crate) fn pick_files(tx: &mut rune::Tx) {
    let options = rune::FileDialogOptions { title: "Attach files".into(), ..Default::default() };
    tx.open_files(options, |s: &mut Molly, picked, _| {
        match picked {
            Ok(Some(paths)) => s.attach_files(&paths),
            Ok(None) => {}
            Err(e) => {
                #[cfg(target_os = "linux")]
                if pick_attachments_without_portal(s, &e, crate::desktop::pick_files_by_tool) {
                    return;
                }
                s.notify(format!("Couldn’t open the file picker. {e}"));
            }
        }
        s.focus_composer_soon();
    });
}

/// Asks for a folder to attach. Most systems' file pickers won't take one.
pub(crate) fn pick_attached_folder(tx: &mut rune::Tx) {
    let options = rune::FileDialogOptions { title: "Attach folder".into(), ..Default::default() };
    tx.open_folder(options, |s: &mut Molly, picked, _| {
        let attach = |s: &mut Molly, path: PathBuf| {
            s.attach_files(&[path]);
            s.focus_composer_soon();
        };
        match picked {
            Ok(Some(path)) => attach(s, path),
            Ok(None) => s.focus_composer_soon(),
            Err(e) => s.pick_folder_without_portal("Attach folder", e.to_string(), attach),
        }
    });
}

/// Where the open chat works, when only the plus says so: a local chat's folder is already its
/// project's name in the header. A worktree or another machine is said on the box itself.
pub(crate) fn quiet_place(s: &Molly) -> Option<String> {
    s.current_thread()
        .filter(|t| {
            t.host.is_none() && (crate::copy_back::speaks(s) || !t.in_worktree() && t.worktree_branch.is_none())
        })
        .map(chat_env_label)
}

/// Whether only the plus says what the agent may do: while it asks before everything, nothing can
/// happen that the box should warn of. Any other choice is said on the box itself.
pub(crate) fn quiet_permission(s: &Molly) -> bool {
    may_unasked(s, s.current_thread()) == (Permission::Supervised, false)
        && s.asks(s.active_thread) == Permission::Supervised
        && s.composer_agent() != Some("pi")
}

/// What the agent of `t` may do without asking, or of the chat about to start, and whether that's
/// only until its turn ends: a turn goes on as it began, also when it's to ask more from now on. One
/// that began with a plan does too, once the plan is approved.
fn may_unasked(s: &Molly, t: Option<&crate::thread::Thread>) -> (Permission, bool) {
    let next = t.map_or_else(
        || s.permission_for(s.asks(None), s.composer_model()),
        |t| s.permission_for(s.asks_in(t), s.thread_model(t)),
    );
    let now = t.filter(|t| s.agents.is_running(t.id)).and_then(|t| t.turn_access).filter(|(may, _)| *may > next);
    (now.map_or(next, |(may, _)| may), now.is_some())
}

fn may_label((may, this_turn): (Permission, bool)) -> String {
    if this_turn { format!("{} this turn", may.label()) } else { may.label().into() }
}

/// The same for the one-line box of a chat beside the open one, and for its card on a board: what
/// its agent may do without asking, or nothing while it asks first. An agent with modes of its own
/// says those, as on the open chat: which of them ask isn't Molly's to tell.
pub(crate) fn acts_unasked(s: &Molly, t: Option<&crate::thread::Thread>) -> Option<String> {
    if t.is_some_and(|t| t.host.is_some()) {
        return None;
    }
    if let Some(mode) =
        t.filter(|t| !crate::agent::composer_drives_mode(&t.provider)).and_then(|t| t.control(ControlKind::Mode))
    {
        return Some(mode.current_name().to_owned());
    }
    let may = may_unasked(s, t);
    let pi = t.map_or_else(|| s.composer_agent() == Some("pi"), |t| t.provider == "pi");
    let asks = may.0 == Permission::Supervised || (pi && may.0 != Permission::FullAccess);
    (!asks).then(|| may_label(may))
}

const STRIP_H: f32 = 32.0;

/// The most room for the name of where a chat works.
const PLACE_W: f32 = 200.0;
/// What the plus, the model's mark, the reasoning's and the send key take, with the room between them.
const MARKS: f32 = 165.0;
/// The least that says a few letters of it. With less, its glyph and tooltip do.
const PLACE_LEAST: f32 = 80.0;

/// The strip tucked behind the box's top edge, for the drafts of a chat. It's as much
/// narrower as the box's corners are round, so the two edges meet on the straight.
pub(super) fn place_strip(s: &Molly, place: El, launch: bool, dark: bool, mc: &theme::MollyColors) -> El {
    let r = theme::RADIUS_OVERLAY;
    let strip =
        row().key("composer-place").w_full().h(STRIP_H).px(6.0).center_y().corners([r, r, 0.0, 0.0]).child(place);
    let strip = if launch {
        crate::backdrop::frosted(s, strip, dark, mc.card_panel, mc.text_muted)
    } else {
        strip.fill(mc.card_panel)
    };
    col().w_full().px(theme::RADIUS_TRAY).child(strip)
}

/// The lines over the box on a board, where cards pass behind them, and a usage limit or a
/// question anywhere: more of that strip. It
/// reaches under the strip that's there, so their corners leave no gap. `drawer` comes out from
/// behind its top edge, over the page. `place` names the box.
pub(super) fn shelf(place: &str, drawer: Option<El>, lines: Vec<El>, k: &Kit, mc: &theme::MollyColors) -> El {
    let r = theme::RADIUS_OVERLAY;
    let key = format!("{place}-shelf-lines");
    // The strip grows up from the box to the height its words were last laid out at, and shows only
    // what it has grown over. One line turns into a question and back in one piece, and with
    // nothing left to say it folds behind the box.
    let height = if lines.is_empty() { 0.0 } else { rune::memo::layout_size(&key).map_or(STRIP_H, |[_, h]| h) };
    let lines = (!lines.is_empty()).then(|| {
        col()
            .key(key)
            .padding(4.0)
            .pb(r + 4.0)
            .gap(4.0)
            .frame_motion(rune::Anim::INSTANT)
            .pin(Some(0.0), None, Some(0.0), Some(0.0))
            .children(lines)
    });
    let foot = rune::el().key("composer-shelf-foot").w_full().h(0.0).frame_motion(rune::Anim::INSTANT).child(
        rune::el()
            .key("composer-shelf-plate")
            .pin(Some(0.0), None, Some(0.0), Some(0.0))
            .h(height)
            .corners([r, r, 0.0, 0.0])
            .fill(mc.card_panel)
            .clip_rounded(r)
            .children(lines),
    );
    let room = rune::el().key("composer-shelf-room").w_full().h(height.max(r)).frame_motion(rune::Anim::INSTANT);
    let shelf = col()
        .key("composer-shelf")
        .w_full()
        .px(theme::RADIUS_TRAY)
        .motion(k.motion.control)
        .children(drawer)
        .child(room)
        .child(foot);
    col()
        .key("composer-lines")
        .w_full()
        .mb(-theme::GUTTER - r)
        .animated_changes()
        // Its place lands with the box under it, whatever opens over it.
        .frame_motion(rune::Anim::INSTANT)
        .child(shelf)
}

/// How much taller the box is for the lines of `place`'s shelf, as last laid out.
pub(super) fn shelf_rise(place: &str) -> f32 {
    rune::memo::layout_size(&format!("{place}-shelf-lines")).map_or(STRIP_H, |[_, h]| h) - theme::RADIUS_OVERLAY
}

/// The way through a chat's drafts, at the right end of that strip once there are two. A narrow
/// box keeps the keys that move, and the count's menu has the others; a read-only chat has no
/// others.
fn draft_keys(s: &Molly, all: bool, protected: bool, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let (at, of) = s.draft_place();
    if of < 2 {
        return None;
    }
    let key = |key: &'static str, glyph: &'static rune::Icon, name: &'static str, keys: &str| {
        row()
            .key(key)
            .role("button")
            .label(name)
            .help(name)
            .help_keys(s.settings.keys.caps(keys))
            .focusable(true)
            .size(28.0, 28.0)
            .shrink_by(0.0)
            .center()
            .radius(theme::RADIUS_ROW)
            .hover(mc.hover)
            .press(mc.press)
            .child(icon(glyph, theme::ICON_ROW).color(mc.text_muted).group_color(mc.text))
            .hover_group_focus()
    };
    let open = s.overlay == Some(Overlay::ComposerMenu(ComposerMenuKind::Drafts));
    // Room for "13/13" from the first of 13, so the keys beside it stay under the pointer.
    let count_w = 14.0 + 17.0 * of.to_string().len() as f32;
    let count = row()
        .key("composer-drafts")
        .role("button")
        .label(format!("Draft {at} of {of}"))
        .help("All drafts")
        .expanded(open)
        .focusable(true)
        .h(28.0)
        .min_w(count_w)
        .px(4.0)
        .shrink_by(0.0)
        .center()
        .radius(theme::RADIUS_ROW)
        .fill(if open { mc.selected } else { mc.transparent })
        .hover(mc.hover)
        .press(mc.press)
        .on_press(move |s: &mut Molly, tx: &mut rune::Tx| {
            s.toggle_overlay(Overlay::ComposerMenu(ComposerMenuKind::Drafts));
            tx.scroll_center_unless_visible_in_instant("drafts-list", format!("draft-{}", at - 1));
        })
        .child(rune::text(format!("{at}/{of}")).font(k.ty.ui_compact).font_features([(*b"tnum", 1)]).color(if open {
            mc.text
        } else {
            mc.text_muted
        }));
    let keys = row()
        .key("draft-keys")
        .role("group")
        .label("Drafts")
        .shrink_by(0.0)
        .center_y()
        .child(
            key("draft-previous", &icons::CHEVRON_LEFT, "Previous draft", "⌥⌘[")
                .on_press(|s: &mut Molly| s.step_draft(false)),
        )
        .child(count)
        .child(
            key("draft-next", &icons::CHEVRON_RIGHT, "Next draft", "⌥⌘]").on_press(|s: &mut Molly| s.step_draft(true)),
        );
    if !all || protected {
        return Some(keys);
    }
    // An empty box is a new draft already, and has nothing for the board.
    let written = !s.box_is_empty();
    let about = |el: El, on: fn(&mut Molly)| if written { el.on_press(on) } else { el.disabled(true).opacity(0.4) };
    Some(
        keys.child(about(key("draft-new", &icons::PLUS, "New draft", "⌥⌘N").ml(theme::GUTTER / 2.0), Molly::new_draft))
            .child(about(key("draft-to-board", &icons::BOARD, "Save to board", ""), Molly::save_draft_to_board))
            .child(key("draft-delete", &icons::TRASH, "Delete draft", "").on_press(Molly::delete_draft)),
    )
}

/// On a board the box is one line until it's written in: the plus, the words, what they're about,
/// what the agent may do without asking and the send key. The plus and the send key stand where the
/// whole box has them. The board is what's looked at there.
fn at_rest(s: &Molly) -> bool {
    s.board_showing()
        && s.box_is_empty()
        && !s.composer_drop_hover
        && s.draft_place().1 == 1
        && s.boards.get(&s.board_key()).is_none_or(|ui| !ui.held)
        && s.draft_protection(s.active_thread).is_none()
        && !s.composer_signed_out()
        && !matches!(s.overlay, Some(Overlay::ComposerMenu(kind)) if !matches!(kind, ComposerMenuKind::Permission | ComposerMenuKind::Mode))
        && (s.active_thread.is_some() || s.providers.iter().any(|p| p.enabled))
}

/// How far in from the box's own edge the words in it start.
pub(crate) fn words_in(s: &Molly) -> f32 {
    2.0 * theme::GUTTER + if at_rest(s) { BESIDE_ADD } else { theme::TRAY_INSET }
}

/// The plus in that line, with the room before it.
const BESIDE_ADD: f32 = theme::GUTTER + 28.0;

/// Whether the box is on its way between that line and all of it.
pub(crate) fn grows(s: &Molly) -> bool {
    s.board_showing() && s.box_is_empty() && s.boards.get(&s.board_key()).is_some_and(|ui| ui.grows)
}

/// The composer for a chat or a new chat, `width` points across before its own limit.
pub(super) fn build(s: &Molly, k: &Kit, dark: bool, width: f32, picker: Option<&Picker>) -> El {
    let c = &k.c;
    let mc = theme::colors(dark);
    let has_text = !s.composer.text.trim().is_empty() || !s.composer_files.is_empty() || !s.composer_context.is_empty();
    let thread = s.current_thread();
    let launch = thread.is_none();
    let limit = if launch { theme::DRAFT_W } else { super::chat::COMPOSER_W };
    let width = width.min(limit);
    let wide = width >= theme::CHAT_COMFORT_W;
    // OpenCode's Plan and Build are Molly's own Chat/Plan toggle; its permission is Molly's.
    let mode_control =
        thread.filter(|t| !crate::agent::composer_drives_mode(&t.provider)).and_then(|t| t.control(ControlKind::Mode));
    let model_control = thread.and_then(|t| t.control(ControlKind::Model));

    let at_rest = at_rest(s);

    let away = s.chat_away(s.active_thread).map(crate::project_folders::Away::ask);
    let missing = s.missing_agent(s.active_thread);
    let nobody = || missing.and_then(|missing| missing.ask(true));
    let placeholder =
        s.draft_protection(s.active_thread).or(away).map(str::to_owned).or_else(nobody).unwrap_or_else(|| {
            match (s.active_thread, s.mode) {
                (Some(id), _) if s.remote_blocked(id) => "Reconnect to send your draft",
                (Some(_), _) if thread.is_some_and(|t| t.host.is_some() && t.items.is_empty()) => {
                    "Describe a task for this machine"
                }
                // Beside what it's about, on one line, there's room for half of it.
                _ if crate::board::input::about(s).is_some() => {
                    if at_rest {
                        ASKS
                    } else {
                        "Ask about this, or say what to change"
                    }
                }
                (None, InteractionMode::Plan) => "What would you like to plan?",
                // The commands are the agent's, and no news for someone's first message.
                (None, _) if missing.is_some() || s.threads.is_empty() => "Ask anything",
                (None, InteractionMode::Chat) if wide && s.current_project().is_some() => {
                    "Ask anything, / for commands, @ for files"
                }
                (None, InteractionMode::Chat) if wide => "Ask anything, / for commands",
                (None, InteractionMode::Chat) => "Ask anything",
                (Some(id), _) => super::ask::placeholder(s, id).unwrap_or("Send a follow-up"),
            }
            .to_owned()
        });

    let selection = picker.and_then(|p| p.selection.as_ref());
    let list = selection.map(|item| item.list);
    let editor =
        crate::draft_markdown::apply(TextArea::new(&s.composer), &s.composer, s.settings.rich_text_composer, &mc)
            .plain()
            .return_inserts_newline(s.settings.send_shortcut == crate::state::SendShortcut::CmdEnterSends)
            .label("Message")
            .auto_grow(
                match s.viewport.get().1 {
                    _ if at_rest => 1,
                    h if h < SHORT => 1,
                    _ if launch => LAUNCH_LINES,
                    _ => 2,
                },
                most_lines(s),
            )
            // A long message shows that it goes on past the edge.
            .scroll_edge_fade(2.0 * theme::GUTTER)
            .width(None)
            .placeholder(placeholder)
            .on_edit(|s: &mut Molly| &mut s.composer)
            .on_change(move |s: &mut Molly, tx| {
                written(s);
                if let Some(list) = list {
                    tx.scroll_to_instant(list, 0.0, 0.0);
                }
                // A number shows the answer it picks, however far down the list that is.
                if let Some(answer) = super::ask::reached(s) {
                    tx.scroll_into_view(answer);
                }
            })
            .on_input_paste(|s: &mut Molly, content: &rune::ClipboardContent, _| s.paste_into_composer(content))
            .on_submit(|s, tx| send_message(s, tx, s.settings.followup_behavior));
    let editor = if let Some(item) = selection {
        let choose = if item.multiple { "Use the arrow keys to choose. " } else { "" };
        editor.description(streamer::plain(&format!(
            "{} selected. {choose}Return to insert or Escape to dismiss.",
            item.label
        )))
    } else {
        editor
    };
    let editor =
        editor.build(k).key(crate::browser::COMPOSER_KEY).on_focus_within_change(|s: &mut Molly, focused, tx| {
            s.tabbed_to_box = focused && s.tab_pressed && tx.focus_visible();
            // In a low pane the box scrolls with its chat, and may be out of sight as Tab reaches it.
            if focused && tx.focus_visible() && s.current_thread().is_some() {
                tx.scroll_into_view(crate::browser::COMPOSER_KEY);
            }
        });
    let editor = if let Some(item) = selection {
        editor.controls(format!("{}-rows", item.list)).active_descendant(&item.key)
    } else {
        editor
    };

    let add_open = s.overlay == Some(Overlay::ComposerMenu(ComposerMenuKind::Add));
    let add = row()
        .key("composer-add")
        .role("button")
        .label("Add files and options")
        .help("Add files and options")
        .expanded(add_open)
        .focusable(true)
        .size(28.0, 28.0)
        .shrink_by(0.0)
        // Its mark starts on the line the message's words do.
        .ml(5.0)
        .center()
        .radius(PILL)
        .fill(if add_open { mc.selected } else { mc.transparent })
        .hover(mc.hover)
        .press(mc.press)
        .on_press(|s: &mut Molly| s.toggle_overlay(Overlay::ComposerMenu(ComposerMenuKind::Add)))
        .child(icon(&icons::PLUS, theme::ICON_TOOL).color(c.text_muted));

    // An agent with its own modes (Build, Plan, Research…) keeps them in view, in a menu. Molly's
    // own Plan is a pill while it's on, and waits behind the plus otherwise.
    let is_plan = s.mode == InteractionMode::Plan;
    let mode_open = s.overlay == Some(Overlay::ComposerMenu(ComposerMenuKind::Mode));
    let mode_picker = mode_control.map(|m| {
        picker_ink("composer-mode", "Choose mode", PickerLead::Mode, m.current_name().to_owned(), mode_open, k, &mc)
            .radius(PILL)
            .px(theme::GUTTER)
            .children(wide.then(|| icon(&icons::CHEVRON_DOWN, theme::ICON_DETAIL).color(mc.text_quiet).a11y_hidden()))
            .max_w(140.0)
            .shrink_by(0.0)
            .on_press(|s: &mut Molly| s.toggle_overlay(Overlay::ComposerMenu(ComposerMenuKind::Mode)))
    });

    // ACP agents expose their own model and reasoning settings; others use Molly's. (Same
    // test as the picker, so the label always describes what the picker changes.)
    let agent_settings = thread.is_some_and(|t| t.controls.iter().any(|c| c.kind != ControlKind::Mode));
    let signed_out = s.composer_signed_out();
    let (provider, model) = if signed_out {
        (s.composer_agent(), "Sign in".to_owned())
    } else if agent_settings {
        let provider = s.composer_agent();
        let model = model_control
            .map(|m| {
                crate::agent::models::short_name(thread.map_or("", |t| t.provider.as_str()), m.current_name())
                    .to_owned()
            })
            .unwrap_or_else(|| "Default model".to_owned());
        (provider, model)
    } else {
        match s.composer_model() {
            // An unpicked model is the agent's own choice: say the agent, not a made-up name. Its
            // mark leads here as it does once the chat runs.
            Some(m) if m.auto => (Some(m.provider), crate::agent::provider_name(m.provider).to_owned()),
            Some(m) => (Some(m.provider), crate::agent::models::short_name(m.provider, &m.name).to_owned()),
            None => (None, if wide { "Choose model" } else { "Model" }.to_owned()),
        }
    };
    let model_open = s.overlay == Some(Overlay::ComposerMenu(ComposerMenuKind::Model));
    let says_permission = mode_control.is_none() && !quiet_permission(s) && thread.is_none_or(|t| t.host.is_none());
    // Stop counts in every chat, or the line would come and go with the work.
    let beside = MARKS + if thread.is_some() { 32.0 } else { 0.0 } + if quiet_place(s).is_none() { 32.0 } else { 0.0 };
    // An agent's own mode stands in the same place and says the same thing.
    let mode_said = mode_control.map(|m| (m.current_name().chars().count() as f32 * 6.8 + 34.0).min(140.0));
    let permission_takes = mode_said.unwrap_or(if says_permission {
        may_label(may_unasked(s, thread)).chars().count() as f32 * 6.8 + 34.0
    } else {
        0.0
    });
    let own_line = !at_rest && permission_takes > 0.0 && width < beside + permission_takes;
    let pills = On::all(s, mode_control.is_some(), agent_settings);
    // The model gives up its width; the short reasoning value never does, so it never reads "Hi…".
    let account = provider
        .filter(|_| thread.is_none_or(|t| t.host.is_none()))
        .and_then(|p| s.composer_number(p).map(|n| (n, s.account_name(p, n))));
    let lead = PickerLead::Model(provider, account);
    // About how wide the two pickers' own words are, which is what the pills in the middle do without.
    let said = |words: &str| words.chars().count() as f32 * 6.8;
    let model_said = said(shown_model(provider, &model)).min((width * 0.4).max(120.0) - 56.0);
    let picked = model_said + s.reasoning().map_or(-60.0, |r| said(&r.current_name()));
    // The way to an agent stands in send's place, and in the model's too where there are none.
    let picked =
        missing.map_or(picked, |missing| said(missing.act()) + if missing == Missing::Any { 0.0 } else { picked });
    let arrow = || wide.then(|| icon(&icons::CHEVRON_DOWN, theme::ICON_DETAIL).color(mc.text_quiet).a11y_hidden());
    let model_picker = picker_ink("composer-model", "Choose model", lead, model, model_open, k, &mc)
        .children(arrow())
        // A long name leaves room for what's switched on.
        .max_w((width * 0.4).max(120.0))
        .on_press(|s: &mut Molly| s.toggle_model_menu(false));
    let on_tray = |picker: El, open: bool| {
        let picker = picker.radius(PILL).px(theme::GUTTER);
        if open { picker } else { picker.fill(mc.transparent) }
    };
    let reasoning_open = s.overlay == Some(Overlay::ComposerMenu(ComposerMenuKind::Reasoning));
    let reasoning_picker = s.reasoning().map(|r| {
        let still = k.motion.control == rune::Spring::NONE;
        let glyph = |ink| s.effort_glyphs.show(s.active_thread, r.current_glyph(), theme::ICON_ROW, ink, still);
        let label = format!("Reasoning · {}{}", r.current_name(), if r.ultracode { ", with Ultracode" } else { "" });
        // In the smallest box its glyph says it alone, so the model keeps a name.
        let brief = width < 260.0 + if own_line { 0.0 } else { permission_takes };
        let name = if brief { String::new() } else { r.current_name() };
        let pill =
            picker_ink("composer-effort", "Reasoning", PickerLead::Reasoning(&glyph), name, reasoning_open, k, &mc)
                .gap(if brief { 0.0 } else { 4.0 })
                .children(arrow())
                .shrink_by(0.0)
                .label(label.clone())
                .help(label)
                .animated_changes()
                .motion(k.motion.control)
                .on_press(|s: &mut Molly| s.toggle_overlay(Overlay::ComposerMenu(ComposerMenuKind::Reasoning)));
        // The pill's width follows a longer or shorter name. Its place lands at once in this row,
        // with the rest of the box, so it never trails behind the model's own change.
        row().shrink_by(0.0).child(on_tray(pill, reasoning_open))
    });

    let model_picker = on_tray(model_picker, model_open);

    // A new chat says how it will work; a chat says where it does, and that's fixed.
    let env_open = s.overlay == Some(Overlay::ComposerMenu(ComposerMenuKind::Environment));
    let (env_a11y, env_label) = match thread {
        // Its branch is in the tooltip, as it is under the chat's name in the sidebar.
        Some(t) => (
            "Chat environment",
            if t.worktree_branch.is_some() { EnvMode::Worktree.label().to_owned() } else { chat_env_label(t) },
        ),
        None => {
            let name = match (s.env_mode, s.current_project()) {
                (_, Some(p)) => p.name.clone(),
                (EnvMode::Local, None) => "Home folder".to_owned(),
                (EnvMode::Worktree, None) => "Choose Git project".to_owned(),
            };
            ("Choose folder", name)
        }
    };
    let worktree = thread.map_or(s.env_mode == EnvMode::Worktree, |t| t.in_worktree() || t.worktree_branch.is_some());
    let location = if worktree { &icons::WORKTREE } else { &icons::FOLDER };
    // About how much of the row its name takes, when there's room to say it.
    let place_wants = (said(&env_label) + 54.0).min(PLACE_W);
    let env_picker = if launch {
        picker_ink("launch-project", env_a11y, PickerLead::Context(&icons::FOLDER), env_label, env_open, k, &mc)
            .min_w(28.0)
    } else {
        let says = format!("{env_a11y} · {}", thread.map(chat_env_label).unwrap_or_default());
        let says = streamer::plain(&says).into_owned();
        picker_ink("composer-env", env_a11y, PickerLead::Context(location), env_label, env_open, k, &mc)
            .label(says.clone())
            .help(says)
    }
    .on_press(|s: &mut Molly| s.toggle_overlay(Overlay::ComposerMenu(ComposerMenuKind::Environment)));

    let perm_open = s.overlay == Some(Overlay::ComposerMenu(ComposerMenuKind::Permission));
    let (permission, this_turn) = may_unasked(s, thread);
    let read_only = s.composer_agent() == Some("pi") && (permission != Permission::FullAccess || is_plan);
    let perm_label = if read_only { "Read only".to_owned() } else { may_label((permission, this_turn)) };
    let permission_icon = match permission {
        _ if read_only => &icons::SHIELD,
        Permission::Supervised => &icons::SHIELD,
        Permission::AcceptEdits => &icons::EDIT_CHECK,
        Permission::Auto => &icons::SHIELD_CHECK,
        Permission::FullAccess => &icons::UNLOCK,
    };
    // An agent with its own modes already says how much it may do there (Accept edits,
    // Bypass…), so the mode menu stands in for Molly's permission rather than repeating it.
    let permission_picker = says_permission.then(|| {
        // It may act without asking, so it's said in words however narrow the box: the model's
        // name gives way first, and then the words have a line to themselves.
        picker_ink(
            "permission",
            "Choose permission mode",
            PickerLead::Context(permission_icon),
            perm_label.clone(),
            perm_open,
            k,
            &mc,
        )
        .px(theme::GUTTER)
        .max_w(220.0)
        .radius(PILL)
        .shrink_by(0.0)
        .on_press(|s: &mut Molly| s.toggle_overlay(Overlay::ComposerMenu(ComposerMenuKind::Permission)))
    });

    let id = s.active_thread;
    let (stop, send) = send_keys(s, has_text, k, &mc);
    // A new chat's controls come in one after another at the end of setup.
    let come = |el: El| if launch { arrival::come(s, Part::Control, el) } else { el };
    // The words the send key grows reach over Stop and the pill beside it.
    let says = send.is_some()
        && has_text
        && missing.is_none()
        && send_button::blocker(s, id).is_none()
        && !s.needs_worktree_project()
        && send_button::held(s, crate::browser::COMPOSER_KEY, id).is_some();
    let cover = |el: El, on: bool| send_button::covered(el, says && on, k);
    let remote = thread.filter(|t| t.host.is_some());
    // It and the send key have names of their own: Stop coming and going before the send key
    // would otherwise make each a new control, fading in over the old one.
    let execution = row().key("composer-execution").min_w(0.0).shrink().center_y().gap(0.0);
    let execution = if let Some(t) = remote {
        execution
            .child(one_line(crate::agent::provider_name(&t.provider)).font(k.ty.ui).color(mc.text).min_w(0.0).shrink())
            .child(
                text(if t.provider == "pi" { " · Read only" } else { " · Asks first" })
                    .font(k.ty.ui)
                    .color(mc.text_muted),
            )
    } else if missing == Some(Missing::Any) {
        // Nobody's models to choose from.
        execution
    } else {
        let alone = reasoning_picker.is_none();
        execution.child(cover(model_picker, alone)).children(reasoning_picker.map(|p| cover(p, true)))
    };
    // Where it works is the first thing on the box after the plus: a new chat's to choose, a
    // worktree or another machine because the header doesn't say. A local chat's is one click away,
    // behind the plus. A narrow box keeps its glyph, whose tooltip says the rest.
    let place = if let Some(t) = remote {
        let where_ = s
            .hosts
            .iter()
            .find(|h| Some(&h.id) == t.host.as_ref())
            .map(|h| format!("{} · {}", h.name, h.endpoint.as_ref().map_or("Pair again", |e| e.folder.as_str())))
            .unwrap_or_else(|| "Machine no longer paired".into());
        Some(
            crate::overlays::dialogs::quiet_shell("host-location", "Open paired machines", &mc)
                .on_press(|s: &mut Molly| s.open_settings(crate::state::SettingsSection::Providers))
                .fill(mc.transparent)
                .hover(mc.hover)
                .press(mc.press)
                .help(streamer::plain(&where_))
                .child(icon(&icons::SERVER, theme::ICON_ROW).color(mc.text_muted))
                .children(wide.then(|| {
                    text(where_).font(k.ty.ui_compact).color(mc.text_muted).truncate_middle().min_w(0.0).shrink()
                })),
        )
    } else {
        quiet_place(s).is_none().then_some(env_picker)
    };
    let protected = s.draft_protection(id).is_some();
    let (permission_line, mode_picker, permission_picker) = if own_line && !protected {
        (mode_picker.or(permission_picker), None, None)
    } else {
        (None, mode_picker, permission_picker)
    };
    // What the permission takes at its longest, so choosing another never moves what's beside it.
    // While the agent asks first there's nothing to say, and nothing to keep room for.
    let permission_said = if permission_picker.is_none() {
        205.0
    } else if width >= ROOMY {
        309.0
    } else {
        237.0 + said(&perm_label)
    };
    let room = width - picked - permission_said - pills.iter().map(|on| on.width(s, k)).sum::<f32>();
    // The home folder has nothing to copy, but a switch that's on can always be turned off. Agents in
    // one folder edit the same files, so it says how many are at work there while there's room.
    let offers_copy = launch && !protected && (s.env_mode == EnvMode::Worktree || s.current_project().is_some());
    let own_copy = offers_copy.then(|| {
        // Without room for its own words it keeps its glyph, so it never cuts the project's name short.
        let words = [own_copy_words(s), EnvMode::Worktree.label().to_owned()]
            .into_iter()
            .find(|words| wide && room - own_copy_takes(words) >= PLACE_LEAST.max(place_wants));
        (words.as_ref().map_or(32.0, |words| own_copy_takes(words)), own_copy_switch(s, words, k, &mc))
    });
    let own_said = own_copy.as_ref().map_or(0.0, |(w, _)| *w);
    let room = room - own_said;
    let place_w = place.as_ref().map(|_| if wide && room >= PLACE_LEAST { place_wants.min(room) } else { 28.0 });
    let place = place.zip(place_w).map(|(place, w)| {
        let place = place.radius(PILL).hover_group_focus().shrink_by(0.0);
        // Folded to its glyph, it has no room for its arrow.
        let arrow = launch.then(arrow).flatten().map(|a| a.key("launch-project-arrow"));
        if w > 28.0 { place.children(arrow).px(theme::GUTTER).max_w(w) } else { place.px(7.0).w(28.0) }
    });
    let (place, place_w) = match crate::copy_back::control(s, room, said, k, &mc) {
        Some((control, w)) => (Some(control.radius(PILL)), Some(w)),
        None => (place, place_w),
    };
    let place_said = own_said + place_w.map_or(0.0, |w| w + 4.0);
    let toolbar = row()
        .key("composer-controls")
        .w_full()
        .h(28.0 + 2.0 * theme::GUTTER)
        .px(theme::GUTTER - theme::TRAY_INSET)
        .center_y()
        .gap(4.0);
    // An agent that may act without asking is never a surprise, so the line says it. An agent's own
    // modes are its own words, and which of them ask isn't Molly's to tell.
    let may = mode_control.is_some() || remote.is_none() && !read_only && permission != Permission::Supervised;
    let may_w = if may { permission_takes + 4.0 } else { 0.0 };
    // The way to an agent is wider than the send key it stands in for.
    let may_w = may_w + missing.map_or(0.0, |missing| (said(missing.act()) + 20.0 - 28.0).max(0.0));
    // What it's about leaves "Ask about this" room on the line, or those words break.
    let asks = rune::text::advance(ASKS, k.ty.body).ceil() + 2.0 * (theme::GUTTER + 28.0) + 5.0 * theme::GUTTER + may_w;
    let about_most = (ABOUT_LEAST + width - asks - pills.iter().map(|on| on.width(s, k) + 4.0).sum::<f32>())
        .clamp(ABOUT_LEAST, ABOUT_W);
    // How much of the line what's on takes there, before the send key.
    let on_line = if wide {
        pills.iter().map(|on| on.width(s, k) + (on.about(s, k).min(about_most) - ABOUT_LEAST).max(0.0) + 4.0).sum()
    } else {
        32.0 * pills.len() as f32
    };
    let on_line = on_line + may_w;
    let toolbar = if at_rest {
        toolbar
            .children(remote.is_none().then_some(add))
            .child(rune::el().grow(1.0))
            .children((!pills.is_empty()).then(|| {
                piece(
                    row().key("composer-on-line").shrink_by(0.0).gap(4.0).center_y().children(
                        pills.into_iter().map(|on| on_pill(s, on, false, wide.then_some(about_most), k, &mc)),
                    ),
                )
            }))
            .children(mode_picker.or(permission_picker).filter(|_| may).map(piece))
    } else if protected {
        let unsent = s.unsent_texts().len();
        let copy = (unsent > 0).then(|| {
            let label = if unsent == 1 { "Copy draft text" } else { "Copy all drafts" };
            crate::overlays::dialogs::quiet_copy(s, "copy-draft", label, k, &mc)
                .on_press(|s: &mut Molly| s.copy_unsent_texts())
                .radius(PILL)
                .tab_always(true)
        });
        toolbar.justify_end().children(copy)
    } else {
        // They come and go in the free middle, and scroll there once they outgrow it, so the
        // controls on either side keep their places.
        let gone = pills.is_empty();
        // With no room for all their words, they all keep just their glyphs: one hidden past
        // the edge could be costing money unseen.
        let free = width - picked - permission_said - place_said - pills.iter().map(|on| on.width(s, k)).sum::<f32>();
        // What a message is about takes what's left, before a draft can be kept.
        let words = (free >= 0.0).then(|| (ABOUT_LEAST + free).min(ABOUT_W));
        let on = row().h_full().px(2.0).gap(4.0).center_y().children(pills.into_iter().map(|on| {
            let open = if on == On::Plan { mode_open } else { false };
            on_pill(s, on, open, words, k, &mc)
        }));
        let middle = col()
            .key("composer-pills")
            .grow(1.0)
            .h_full()
            .min_w(if gone { 0.0 } else { 32.0 })
            .shrink_by(20.0)
            .child(if k.motion.control == rune::Spring::NONE { on } else { on.animated_changes() })
            .scroll_x()
            .scroll_edge_fade(theme::GUTTER);
        // With no agent, what it would work in and may do there is no question yet.
        let someone = missing != Some(Missing::Any);
        let (place, own_copy) = (place.filter(|_| someone), own_copy.filter(|_| someone));
        let permission_picker = permission_picker.filter(|_| someone && remote.is_none());
        // On a board they come with the keyboard, around the plus and the send key, which stay.
        let add = remote.is_none().then(|| if s.board_showing() { add } else { come(add) });
        let come = |el: El| if s.board_showing() { piece(el) } else { come(el) };
        toolbar
            .children(add)
            .children(place.map(come))
            .children(own_copy.map(|(_, switch)| come(switch)))
            .children(mode_picker.map(come))
            .children(permission_picker.map(come))
            .child(piece(middle))
            .child(come(execution))
    };
    let permission_line = permission_line.map(|picker| {
        row()
            .key("composer-permission-line")
            .w_full()
            .h(28.0)
            .px(theme::GUTTER - theme::TRAY_INSET)
            .center_y()
            .child(come(picker))
    });
    let toolbar =
        toolbar.children(stop.map(|key| cover(key, true))).children(send.map(|el| come(el).key("composer-send-place")));

    // What the box says next comes in once the words that began the chat have left it, or the two
    // would be read through each other.
    let leaving = s.leaving.is_some()
        && k.motion.control != rune::Spring::NONE
        && s.active_thread.is_some_and(|id| s.just_begun(id));
    // Never quite nothing: Rune takes the keyboard from what can't be seen at all.
    let words = col().key("composer-words").w_full().opacity(if leaving { 0.02 } else { 1.0 }).child(editor);
    let draft = col()
        .key("composer-draft")
        .w_full()
        .px(theme::GUTTER)
        .pt(if at_rest { 0.0 } else { theme::GUTTER })
        .children(attachments::composer_row(s, k, &mc))
        .child(words);
    // A file over the box says what letting go does, over the words and not among them.
    let drop = s.composer_drop_hover.then(|| {
        row()
            .key("composer-drop")
            .role("status")
            .label("Drop to attach")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .center()
            .gap(theme::GUTTER)
            .radius(theme::RADIUS_WRITING)
            .fill(mc.composer_surface)
            .border(1.0, mc.primary_key)
            .child(icon(&icons::PAPERCLIP, theme::ICON_TOOL).color(mc.text_muted))
            .child(text("Drop to attach").font(k.ty.ui).color(mc.text))
    });
    let writing = col().key("composer-writing").child(draft).children(drop);
    // One editor in one place whatever the box's shape: another would let go of the keyboard.
    let writing = if at_rest {
        // With the keyboard still in it from the last message, a press is what asks for the rest.
        let press = s.box_folded().then(|| {
            col()
                .key("composer-line")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .a11y_hidden()
                .cursor(rune::Cursor::Text)
                .on_press_tx(write_here)
        });
        writing.pin(Some(BESIDE_ADD), Some(0.0), Some(BESIDE_ADD + on_line), Some(0.0)).justify_center().children(press)
    } else {
        writing.w_full()
    };
    let writing = if launch && has_text {
        crate::motion::becomes(writing.radius(theme::RADIUS_WRITING), "first-message")
    } else {
        writing
    };
    let surface = col()
        .key("composer-surface")
        .w_full()
        .px(theme::TRAY_INSET)
        .pt(if at_rest { 0.0 } else { theme::TRAY_INSET })
        .radius(theme::RADIUS_TRAY)
        .border(1.0, mc.box_edge)
        .box_shadow(mc.elevation.box_contact)
        .box_shadow(mc.elevation.box_ambient)
        .focus_visible_within_ring(1.0, -1.0, c.border_focus)
        .focus_within_ring_except("composer-files")
        .focus_within_ring_except("composer-clear-attachments")
        .focus_within_ring_except("composer-controls")
        .child(writing)
        .children(permission_line)
        .child(toolbar);
    // A press beside its words and keys writes in it too, and doesn't leave the keyboard elsewhere.
    // A screen reader has the field itself for that.
    let surface = surface.on_press_tx(write_here).role("group").a11y_actions(&[]);
    let surface = if launch {
        crate::backdrop::frosted(s, surface, dark, mc.composer_tray, mc.text_muted)
    } else {
        surface.fill(mc.composer_tray)
    };
    // The first message sends the box itself down to the foot of its chat, rather than trading it
    // for another. Beside other chats there's one box for each, so there it stays put.
    // New chat's own is in its place at once: its page scrolls, and would cut the box off on its way.
    let begun = s.active_thread.is_some_and(|id| s.just_begun(id));
    let surface = if s.split_chats().is_some() || !(launch || begun) {
        surface
    } else {
        let surface = crate::motion::becomes(surface, "message-box");
        if launch { surface.matched_motion(rune::Anim::INSTANT) } else { surface.matched_in_place() }
    };
    let drafts = draft_keys(s, wide, protected, k, &mc);
    let behind =
        drafts.map(|drafts| place_strip(s, row().w_full().center_y().justify_end().child(drafts), launch, dark, &mc));
    // It rises from behind the box, which holds still.
    let behind = if k.motion.control == rune::Spring::NONE {
        behind
    } else {
        behind.map(|strip| {
            strip.key("composer-behind").motion(k.motion.control).transition(rune::Transition::offset(0.0, STRIP_H))
        })
    };
    let behind = col().key(format!("composer-top-{id:?}")).w_full().animated_changes().children(behind);

    // Suggestions and attachments must never pass through the editor's hit area. Only a box with
    // nothing in it takes a moment, on its way from one line to all of it and back.
    let whole = if begun {
        crate::motion::leaves(col())
    } else if grows(s) {
        col()
    } else {
        col().instant_changes()
    };
    whole
        .key("composer")
        .w_full()
        .max_w(limit)
        // Esc in the composer, with nothing else for it to dismiss (a menu, a rename, a selection,
        // the slash-command list), stops the running turn; a held Esc doesn't repeat it, since a
        // second Stop ends the agent's process. It's
        // caught before the field, which would otherwise take Esc to let go of the keyboard.
        .on_key_preview(|s: &mut Molly, ev: &rune::KeyEvent, tx| {
            if s.composer.is_composing() || s.draft_protection(s.active_thread).is_some() {
                return false;
            }
            let plain = !ev.mods.shift && !ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl;
            // The @ file list and the / command list take the keyboard while they show.
            if plain && mention_key(s, &ev.key, tx) {
                return true;
            }
            if plain && command_key(s, &ev.key, tx) {
                return true;
            }
            if plain && tx.focus_within(crate::browser::COMPOSER_KEY) && attachments::step_back(s, ev, tx) {
                return true;
            }
            if s.active_turn_running() && send_button::asks_for_opposite(s, ev) {
                send_message(s, tx, s.settings.followup_behavior.opposite());
                return true;
            }
            if s.active_thread.is_none() && send_button::asks_for_opposite(s, ev) {
                send_and_stay(s);
                return true;
            }
            // ⇧Tab in the message steps to the next mode, as in OpenCode, Claude Code and Codex. From
            // the keys under it, and from an empty message that Tab came to or whose agent waits for an
            // answer, it goes back like anywhere else: without a mouse there is no other way there.
            if ev.key == rune::Key::Tab && ev.mods.shift && !ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl {
                let back = s.box_is_empty()
                    && (s.tabbed_to_box || s.current_thread().is_some_and(crate::thread::Thread::has_pending_approval));
                if !tx.focus_within(crate::browser::COMPOSER_KEY) || back {
                    return false;
                }
                s.next_mode();
                return true;
            }
            // What was searched for is put away first, as from anywhere else in the chat.
            if ev.key == rune::Key::Escape && plain && s.overlay.is_none() && s.renaming_thread.is_none() {
                if s.message_match().is_some() {
                    s.search = Default::default();
                    return true;
                }
                if super::find::escape(s, tx) {
                    return true;
                }
            }
            let stops = ev.key == rune::Key::Escape
                && plain
                && !tx.key_repeat()
                && s.overlay.is_none()
                && s.renaming_thread.is_none()
                && s.renaming_project.is_none()
                && s.selected_chats.is_empty()
                && s.active_turn_running();
            if stops {
                s.stop_active_turn();
            }
            stops
        })
        .on_drop_files(|s: &mut Molly, paths: &[std::path::PathBuf], _| s.attach_files(paths))
        .on_drop_hover(|s: &mut Molly, over, _| s.composer_drop_hover = over)
        .child(behind)
        .child(surface)
}

/// How many lines of a message show before it scrolls: eight, or as many as leave the chat above
/// two fifths of the page in a short window or pane.
fn most_lines(s: &Molly) -> usize {
    let page = s.viewport.get().1 - theme::PANE_HEADER_H - 2.0 * theme::GUTTER;
    let tiles = if s.composer_files.is_empty() && s.composer_context.is_empty() {
        0.0
    } else {
        attachments::SIDE + 2.0 * theme::GUTTER
    };
    let lines = move |page: f32| ((page * 0.6 - BARE_H - tiles) / 22.0).clamp(2.0, 8.0) as usize;
    // The page's own height, where a chat has one: a pane of a split is shorter than the window.
    // It's read as lines, so a window on its way to another size builds the box again only when
    // their number changes.
    (s.current_thread().is_some() && !s.board_showing())
        .then(|| rune::memo::layout_with("main", move |r| lines(r[3].min(page))))
        .flatten()
        .unwrap_or_else(|| lines(page))
}

/// The box with no words in it: its controls, and the space around the words.
const BARE_H: f32 = 64.0;

/// A new chat's box opens with room for a few lines; a reply's with two.
pub(super) const LAUNCH_LINES: usize = 3;
/// Under this height the box starts at one line.
pub(super) const SHORT: f32 = 560.0;
/// Under this one the box, the page and an open menu can't all have room.
pub(crate) const TINY: f32 = 340.0;

/// From this width the row keeps room for the longest permission.
const ROOMY: f32 = 540.0;
