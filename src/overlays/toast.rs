//! A notice: a line behind the chat box where there is one, else at the bottom centre of the page, with its own next step: Undo (an archive or a deleted scheduled
//! task), Open chat (a chat off screen finished or needs you; nowhere while its row
//! in the sidebar says it), Open release or Try again (Check for updates), or Show crash log and
//! Report a problem (Molly quit unexpectedly). Toasts with an action stay until dismissed.

use rune::{El, Transition, Tx, icon, row, text};
use rune_kit::Kit;

use crate::activity::Attention;
use crate::state::{Molly, Route, Toast, ToastOffer};
use crate::{icons, theme};

/// Longest chat title a toast quotes before cutting it short.
const TITLE_CHARS: usize = 32;

/// A chat title short enough to leave the toast's status words visible.
pub fn short_title(title: &str) -> String {
    crate::thread::start_of(title, TITLE_CHARS).to_owned()
}

/// How long a plain confirmation stays on screen (at least 5 s).
const PLAIN_SECS: f64 = 6.0;

/// Errors stay until dismissed; only plain confirmations leave on their own.
fn reads_as_error(message: &str) -> bool {
    let m = message.to_lowercase().replace('’', "'");
    ["couldn't", "could not", "can't", "failed", "error", "fatal"].iter().any(|w| m.contains(w))
}

impl Molly {
    /// A toast with Undo or Open chat stays until it's used or dismissed, but for a limit's news.
    fn toast_has_action(&self, t: &Toast) -> bool {
        t.undo
            || (t.open_chat.is_some() && !crate::limits::is_news(&t.message))
            || t.offer.is_some()
            || self.restore_undo_on(t)
            || self.worktree_toast_action().is_some()
    }

    /// Each poll: a chat's toast goes once that chat is on screen, and a plain confirmation
    /// leaves after [`PLAIN_SECS`] on screen, its clock held while the pointer rests on it.
    pub fn sync_toast(&mut self, now: f64, tx: &mut Tx) -> bool {
        let Some(t) = self.toast.as_ref() else {
            self.toast_since = None;
            self.toast_hover = false;
            return false;
        };
        if t.open_chat.is_some_and(|id| self.chat_on_screen(id) || self.row_says(id, &t.message)) {
            self.toast = None;
            return true;
        }
        if self.toast_has_action(t) || (t.open_chat.is_none() && reads_as_error(&t.message)) {
            self.toast_since = None;
            return false;
        }
        let message = t.message.clone();
        let since = match &self.toast_since {
            Some((m, at)) if *m == message && !self.toast_hover => *at,
            _ => now,
        };
        self.toast_since = Some((message, since));
        let left = PLAIN_SECS - (now - since);
        if left <= 0.0 {
            self.toast = None;
            self.toast_since = None;
            return true;
        }
        tx.wake_after(std::time::Duration::from_secs_f64(left.max(0.05)));
        false
    }

    /// Whether the chat's row in the sidebar already says this: that it waits for you, or finished.
    fn row_says(&self, id: usize, what: &str) -> bool {
        crate::sidebar::in_sight(self, id)
            && (what.ends_with("is ready")
                || self.threads.iter().any(|t| t.id == id && t.attention() == Some(Attention::Input)))
    }

    /// The chat the user is looking at right now.
    pub fn chat_on_screen(&self, thread_id: usize) -> bool {
        self.route == Route::Chat && self.active_thread == Some(thread_id) && !self.onboarding.is_open()
    }

    /// Tells the user about a chat that's off screen (`'Title' {what}`), with Open chat.
    /// Respects the notifications setting, never toasts the chat on screen, and never replaces
    /// an Undo. `notify_chat` in `alerts.rs` also reaches you in another app.
    pub(crate) fn chat_toast(&mut self, thread_id: usize, what: &str) {
        if !self.settings.activity_toasts
            || self.chat_on_screen(thread_id)
            || self.row_says(thread_id, what)
            || (what == crate::alerts::NEEDS && self.asked_on_screen(thread_id))
            || self.toast.as_ref().is_some_and(|t| t.undo || self.restore_undo_on(t))
            || matches!(self.worktree_toast_action(), Some(crate::worktrees::ToastAction::Undo(_)))
        {
            return;
        }
        let Some(message) = self.chat_news(thread_id, what) else { return };
        self.toast = Some(Toast { message, undo: false, open_chat: Some(thread_id), offer: None });
    }

    fn open_news(&mut self, id: usize) {
        self.toast = None;
        if self.onboarding.is_open() {
            self.close_onboarding();
        }
        self.open_chat(id);
    }

    /// Whether the box on screen already says that agent chat `id` needs an answer, or asks for it:
    /// the box of the chat that started it does.
    pub(crate) fn asked_on_screen(&self, id: usize) -> bool {
        self.threads
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.delegated_from)
            .is_some_and(|parent| self.chat_on_screen(parent))
    }

    pub(crate) fn chat_news(&self, thread_id: usize, what: &str) -> Option<String> {
        let t = self.threads.iter().find(|t| t.id == thread_id)?;
        Some(format!("“{}” {what}", short_title(&t.title)))
    }

    /// Molly quit unexpectedly last time: says so, with its newest crash log (if any) and
    /// Report a problem.
    pub fn crash_toast(&mut self, log: Option<std::path::PathBuf>) {
        self.toast = Some(Toast {
            message: "Molly quit unexpectedly".into(),
            undo: false,
            open_chat: None,
            offer: Some(ToastOffer::Crash(log)),
        });
    }

    /// Shows a crash log selected in the file manager (its folder, if the log is gone).
    pub fn show_crash_log(&mut self, log: &std::path::Path, tx: &mut Tx) {
        match Some(log).filter(|l| l.exists()).or_else(|| log.parent().filter(|d| d.is_dir())) {
            Some(path) => {
                let _ = tx.reveal_path(path);
            }
            None => self.notify("That crash log is no longer on this computer."),
        }
    }

    /// Opens a new GitHub issue for Molly in the browser, filled with the version and system.
    pub fn report_problem(&mut self, tx: &mut Tx) {
        self.overlay = None;
        let _ = tx.open_url(&crate::updates::report_url());
    }
}

fn action(key: &'static str, word: &'static str, label: &'static str, k: &Kit, dark: bool) -> El {
    let mc = theme::colors(dark);
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .h(28.0)
        .px(8.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .hover(mc.hover)
        .press(mc.press)
        .child(text(word).font(k.ty.ui_medium).color(k.c.text_base))
}

/// What a notice offers to do next, each drawn by `button` from its key, word and label.
fn actions(s: &Molly, t: &Toast, button: &dyn Fn(&'static str, &'static str, &'static str) -> El) -> Vec<El> {
    use crate::worktrees::ToastAction;
    if s.restore_undo_on(t) {
        return vec![button("toast-undo", "Undo", "Undo restore").on_press(|s: &mut Molly| s.undo_restore())];
    }
    if t.undo {
        return vec![button("toast-undo", "Undo", "Undo").on_press(|s: &mut Molly| {
            s.undo_last();
        })];
    }
    if let Some(id) = t.open_chat {
        let open = button("toast-open-chat", "Open chat", "Open chat").on_press(move |s: &mut Molly| s.open_news(id));
        return vec![if s.next_needing() == Some(id) {
            open.help("Open chat").help_keys(s.settings.keys.caps("⌘J"))
        } else {
            open
        }];
    }
    match (t.offer.clone(), s.worktree_toast_action()) {
        (Some(ToastOffer::Crash(log)), _) => {
            let show = log.map(|log| {
                button("toast-crash-log", "Show crash log", "Show crash log")
                    .on_press_tx(move |s: &mut Molly, tx| s.show_crash_log(&log, tx))
            });
            let report =
                button("toast-report", "Report a problem", "Report a problem").on_press_tx(|s: &mut Molly, tx| {
                    s.toast = None;
                    s.report_problem(tx);
                });
            show.into_iter().chain([report]).collect()
        }
        (Some(offer @ (ToastOffer::ViewUpdate | ToastOffer::InstallUpdate)), _) => {
            let (key, word) = if matches!(offer, ToastOffer::InstallUpdate) {
                ("toast-install-update", "Install update")
            } else {
                ("toast-view-update", "View update")
            };
            vec![button(key, word, word).on_press(|s: &mut Molly| {
                s.toast = None;
                s.open_update();
            })]
        }
        (Some(ToastOffer::RetryUpdate), _) => {
            vec![
                button("toast-retry-update", "Try again", "Check for updates again")
                    .on_press(|s: &mut Molly| s.retry_update_check()),
            ]
        }
        (None, Some(ToastAction::OpenWorktrees)) => {
            vec![
                button("toast-open-worktrees", "Show", "Show it in Settings, Own copies")
                    .on_press(|s: &mut Molly| s.open_worktrees()),
            ]
        }
        (None, Some(ToastAction::Undo(id))) => {
            vec![
                button("toast-undo", "Undo", "Undo removing the copy")
                    .on_press(move |s: &mut Molly| s.undo_remove_worktree(id)),
            ]
        }
        (None, None) => Vec::new(),
    }
}

/// The line behind the chat box that says other chats wait for an answer. A `listed` one is on the
/// page already.
pub(crate) fn waiting(s: &Molly, listed: impl Fn(usize) -> bool, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    if s.onboarding.is_open() {
        return None;
    }
    let chats: Vec<_> = s.waiting_elsewhere().into_iter().filter(|id| !listed(*id)).collect();
    let said = crate::streamer::plain(&s.asks_for_you(&chats)?).into_owned();
    let dot = rune::el().size(6.0, 6.0).shrink_by(0.0).radius(theme::RADIUS_FULL).fill(mc.attention).a11y_hidden();
    let close = close_key("chat-waits-close", k, mc, Molly::hush_waiting);
    Some(
        row()
            .key("chat-waits")
            .role("status")
            .w_full()
            .min_h(28.0)
            .pl(theme::GUTTER)
            .gap(theme::GUTTER)
            .center_y()
            .hover_group()
            .child(dot)
            .child(crate::streamer::one_line(said).font(k.ty.ui).color(mc.text).min_w(0.0).shrink())
            // Pointing at the line, or tabbing to it, shows the key that closes it. It's beside the words
            // because this line can come up under a press meant for the question just answered.
            .child(close.group_opacity(0.0, 1.0))
            .child(row().grow(1.0))
            .child(open_key(s, "chat-waits-open", chats[0], "Answer", k, mc)),
    )
}

fn close_key(key: &str, k: &Kit, mc: &theme::MollyColors, close: fn(&mut Molly)) -> El {
    crate::pages::chat::tiny_key(key.into(), &icons::CLOSE, "Dismiss notification", k, mc, close).shrink_by(0.0)
}

/// The notice, on the line behind the chat box. News of another chat waits (`asking`) while the open
/// one has a question of its own.
pub(crate) fn line(s: &Molly, asking: bool, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let t = s.toast.as_ref().filter(|_| !s.onboarding.is_open() && !s.toast_asks())?;
    let said = crate::streamer::plain(&t.message).into_owned();
    let close = close_key("toast-close", k, mc, |s| s.toast = None);
    let shelf = row()
        .key("chat-news")
        .role("status")
        .w_full()
        .min_h(28.0)
        .pl(theme::GUTTER)
        .gap(theme::GUTTER)
        .center_y()
        .hover_group()
        .on_hover_change(|s: &mut Molly, inside, _| s.toast_hover = inside);
    if let Some(id) = t.open_chat {
        if asking {
            return None;
        }
        return Some(
            shelf
                .child(crate::streamer::one_line(said).font(k.ty.ui).color(mc.text).min_w(0.0).shrink())
                .child(close.group_opacity(0.0, 1.0))
                .child(row().grow(1.0))
                .child(open_key(s, "toast-open-chat", id, "Open", k, mc)),
        );
    }
    let actions = actions(s, t, &|key, word, label| {
        crate::overlays::dialogs::quiet_shell(key, label, mc)
            .shrink_by(0.0)
            .hover(mc.selected)
            .press(mc.press)
            .child(text(word).font(k.ty.ui).color(mc.text))
    });
    // One that stays with nothing else to press shows how to close it.
    let stays = actions.is_empty() && reads_as_error(&t.message);
    Some(
        shelf
            .flex_wrap()
            .child(text(said).font(k.ty.ui).color(mc.text).wrap_anywhere().min_w(128.0).shrink().grow(1000.0).py(4.0))
            .child(
                row()
                    .grow(1.0)
                    .justify_end()
                    .gap(theme::GUTTER)
                    .center_y()
                    .child(if stays { close } else { close.group_opacity(0.0, 1.0) })
                    .children(actions),
            ),
    )
}

fn open_key(s: &Molly, key: &'static str, id: usize, word: &'static str, k: &Kit, mc: &theme::MollyColors) -> El {
    let open =
        crate::overlays::dialogs::quiet_labeled(key, word, k, mc, move |s: &mut Molly| s.open_news(id)).shrink_by(0.0);
    if s.next_needing() == Some(id) {
        open.help("Open chat").help_keys(s.settings.keys.caps("⌘J"))
    } else {
        open.help("Open chat")
    }
}

/// Stack the transcript's jump button above the measured toast, including wrapped actions.
pub fn dock(s: &Molly, k: &Kit, dark: bool, bottom: f32, jump: Option<El>, show_toast: bool) -> Option<El> {
    let toast = if show_toast { build(s, k, dark) } else { None };
    if toast.is_none() && jump.is_none() {
        return None;
    }
    Some(
        rune::col()
            .key("toast-host")
            .pin(Some(12.0), None, Some(12.0), Some(bottom))
            .gap(theme::GUTTER)
            .items_center()
            .children(jump)
            .children(toast),
    )
}

fn build(s: &Molly, k: &Kit, dark: bool) -> Option<El> {
    let t = s.toast.as_ref()?;
    let c = &k.c;
    let mc = theme::colors(dark);

    // The crash toast's two actions get the room to keep its message on one line.
    let wide = matches!(t.offer, Some(ToastOffer::Crash(Some(_))));
    let mut pill = row()
        .key("molly-toast")
        .role("status")
        .w_full()
        .max_w(if wide { 500.0 } else { 420.0 })
        .min_w(0.0)
        .shrink()
        .flex_wrap()
        // A long message wraps to a second line rather than losing its end.
        .min_h(40.0)
        .py(6.0)
        .pl(14.0)
        .pr(6.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_OVERLAY)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
        .on_hover_change(|s: &mut Molly, inside, _| s.toast_hover = inside)
        .child(
            text(crate::streamer::plain(&t.message).into_owned())
                .font(k.ty.ui)
                .color(c.text_base)
                .wrap_anywhere()
                .shrink()
                .min_w(128.0)
                .grow(1000.0),
        );

    // Together, and at the end of whichever line has room for them.
    let mut keys = row().grow(1.0).justify_end().gap(8.0).center_y();
    if s.viewport.get().0 < 40.0 * theme::GUTTER {
        keys = keys.flex_wrap();
    }
    keys = keys.children(actions(s, t, &|key, word, label| action(key, word, label, k, dark)));

    keys = keys.child(
        row()
            .key("toast-dismiss")
            .role("button")
            .label("Dismiss notification")
            .focusable(true)
            .size(28.0, 28.0)
            .radius(theme::RADIUS_ROW)
            .center()
            .hover(mc.hover)
            .press(mc.press)
            .on_press(|s: &mut Molly| s.toast = None)
            .child(icon(&icons::CLOSE, 12.0).color(c.text_muted)),
    );

    pill = pill.child(keys);

    if k.motion.control != rune::Spring::NONE {
        pill = pill.transition(Transition::offset(0.0, 8.0).combined(Transition::opacity()));
    }
    Some(pill)
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::path::Path;
    use std::path::PathBuf;
    #[cfg(unix)]
    use std::time::{Duration, Instant};

    use rune::{Env, Runtime};

    use crate::shell::view;
    #[cfg(unix)]
    use crate::state::Route;
    use crate::state::{Molly, SettingsSection};

    /// A stand-in for Claude Code's stream-json mode: asks to run a command when the prompt
    /// says "approve", else answers at once.
    #[cfg(unix)]
    const FAKE_CLAUDE: &str = r#"#!/bin/bash
while read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      echo '{"type":"control_response","response":{"subtype":"success","request_id":"molly-init","response":{"commands":[],"models":[]}}}'
      continue;;
    *'"type":"control_request"'*) continue;;
  esac
  echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
  case "$line" in
    *'approve'*)
      echo '{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}}'
      read -r answer;;
  esac
  echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}'
done
"#;

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    fn runtime(dir: &Path) -> Runtime<Molly> {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("claude");
        std::fs::write(&bin, FAKE_CLAUDE).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut s = crate::tests::hermetic();
        let p = s.providers.iter_mut().find(|p| p.id == "claude").unwrap();
        p.path = Some(bin);
        p.installed = true;
        p.enabled = true;
        s.projects.push(crate::state::Project {
            id: 1,
            name: "fixture".into(),
            path: dir.to_string_lossy().into_owned(),
        });
        s.active_project = Some(1);
        let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt
    }

    /// Starts a new chat with `text`; returns its id.
    #[cfg(unix)]
    fn start(rt: &mut Runtime<Molly>, text: &str) -> usize {
        rt.state.start_new_chat();
        rt.state.composer.text = text.into();
        rt.state.send_composer();
        rt.state.active_thread.unwrap()
    }

    #[cfg(unix)]
    fn wait_until(rt: &mut Runtime<Molly>, what: &str, done: impl Fn(&Molly) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(&rt.state) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            rt.state.drain_agent_events();
            std::thread::sleep(Duration::from_millis(10));
        }
        rt.invalidate();
        rt.frame(0.0);
    }

    #[test]
    fn an_error_is_known_by_either_apostrophe() {
        for said in ["Couldn't open the folder", "Couldn’t open the folder", "Molly can’t save right now"] {
            assert!(super::reads_as_error(said), "{said}");
        }
        assert!(!super::reads_as_error("Copied"));
    }

    #[test]
    #[cfg(unix)]
    fn chats_off_screen_raise_one_toast_that_opens_them() {
        let dir = std::env::temp_dir().join(format!("molly-test-toast-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup = Scratch(dir.clone());
        let mut rt = runtime(&dir);

        // The chat on screen finishes: no toast.
        let a = start(&mut rt, "hello");
        wait_until(&mut rt, "chat A", |s| !s.agents.is_running(a));
        assert!(rt.state.toast.is_none());

        // A chat off screen asks for approval: one toast naming it, with Open chat.
        let b = start(&mut rt, "approve this");
        rt.state.active_thread = Some(a);
        wait_until(&mut rt, "chat B's approval", |s| s.toast.is_some());
        let toast = rt.state.toast.as_ref().unwrap();
        assert_eq!(toast.message, "“approve this” needs your approval");
        assert_eq!(toast.open_chat, Some(b));

        // Open chat shows it, even from Settings.
        rt.state.open_settings(SettingsSection::General);
        rt.invalidate();
        rt.frame(0.0);
        let (x, y) = rt.find("toast-open-chat").expect("Open chat is on screen");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert_eq!(rt.state.route, Route::Chat);
        assert_eq!(rt.state.active_thread, Some(b));
        assert!(rt.state.toast.is_none());

        // Off screen because Settings is open: finishing tells you.
        let c = start(&mut rt, "hello again");
        rt.state.open_settings(SettingsSection::General);
        wait_until(&mut rt, "chat C", |s| !s.agents.is_running(c));
        let toast = rt.state.toast.as_ref().expect("a toast for chat C");
        assert_eq!((toast.message.as_str(), toast.open_chat), ("“hello again” is ready", Some(c)));

        // Activity toasts off: nothing.
        rt.state.toast = None;
        rt.state.settings.activity_toasts = false;
        let d = start(&mut rt, "quiet");
        rt.state.active_thread = Some(c);
        wait_until(&mut rt, "chat D", |s| !s.agents.is_running(d));
        assert!(rt.state.toast.is_none());
        rt.state.agents.shutdown();
    }

    #[test]
    fn the_crash_toast_shows_the_log_and_reports_a_problem() {
        use rune::PathAction;
        let dir = std::env::temp_dir().join(format!("molly-test-crash-toast-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let logs = dir.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let _cleanup = Scratch(dir.clone());
        for n in [1, 2] {
            std::fs::write(logs.join(format!("crash-{n}.log")), "report").unwrap();
        }
        let mut rt = Runtime::new(crate::tests::hermetic(), view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.frame(0.0);
        // As `setup` does when `crash::take_pending()` says the last run crashed.
        rt.update(|s, _| s.crash_toast(crate::crash::newest_log(&logs)));
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(0.0);
        let click = |rt: &mut Runtime<Molly>, key: &str| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} should be on screen"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
        };
        assert!(rt.find("toast-report").is_some(), "Report a problem shows beside it");
        click(&mut rt, "toast-crash-log");
        let reveals = rt.take_path_requests();
        assert_eq!(reveals.len(), 1);
        assert_eq!((reveals[0].path.clone(), reveals[0].action), (logs.join("crash-2.log"), PathAction::Reveal));
        assert!(reveals[0].path.starts_with(&logs), "a file under logs/");
        assert!(rt.state.toast.is_some(), "the toast stays for Report a problem");

        // A log removed since: its folder shows instead.
        std::fs::remove_file(logs.join("crash-2.log")).unwrap();
        click(&mut rt, "toast-crash-log");
        assert_eq!(
            rt.take_path_requests().into_iter().map(|r| r.path).collect::<Vec<_>>(),
            std::slice::from_ref(&logs)
        );

        click(&mut rt, "toast-report");
        let urls = rt.take_url_requests();
        assert!(urls.len() == 1 && urls[0].contains("trymolly-ai/molly/issues/new"), "{urls:?}");
        assert!(rt.state.toast.is_none());

        // Settings › General › Logs shows the logs folder.
        rt.update(|s, _| s.open_settings(SettingsSection::General));
        rt.frame(0.0);
        rt.update(|_, tx| tx.scroll_into_view("advanced-show-logs"));
        rt.settle_all();
        rt.frame(0.0);
        click(&mut rt, "advanced-show-logs");
        let reveals = rt.take_path_requests();
        assert!(
            reveals.len() == 1 && reveals[0].path.ends_with("logs") && reveals[0].action == PathAction::Reveal,
            "{reveals:?}"
        );
    }

    /// Chats 1 to 60 in the sidebar, the first one open.
    fn many() -> Runtime<Molly> {
        let mut s = crate::tests::hermetic();
        for id in 1..=60 {
            let mut t = crate::thread::Thread::new(id, format!("Chat {id}"), None);
            t.push(crate::thread::Item::User {
                text: "hello".into(),
                attachments: Vec::new(),
                context: Vec::new(),
                checkpoint: None,
            });
            t.updated_at = crate::clock::now() as u64 - id as u64 * 60;
            s.threads.push(t);
        }
        s.active_thread = Some(1);
        s.tick_alerts();
        let mut rt = Runtime::new(s, view, (1240.0, 780.0), Env::new(true, 1.0));
        rest(&mut rt);
        rt
    }

    /// Long enough for the sidebar to know which rows can be read.
    fn rest(rt: &mut Runtime<Molly>) {
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn ask(rt: &mut Runtime<Molly>, id: usize) {
        rt.update(|s, tx| {
            let t = s.threads.iter_mut().find(|t| t.id == id).unwrap();
            t.items.push(crate::thread::Item::Approval {
                request_id: id.to_string(),
                tool: "Bash".into(),
                summary: "ls".into(),
                detail: String::new(),
                state: crate::thread::ApprovalState::Pending,
                options: Vec::new(),
                diffs: Vec::new(),
                choice: None,
            });
            t.status = crate::thread::ThreadStatus::Waiting;
            s.tick_alerts();
            s.sync_toast(0.0, tx);
        });
        rt.frame(0.0);
    }

    #[test]
    fn a_row_in_sight_says_it_alone() {
        let mut rt = many();
        assert!(crate::sidebar::in_sight(&rt.state, 2) && !crate::sidebar::in_sight(&rt.state, 60));
        ask(&mut rt, 2);
        assert!(rt.state.toast.is_none(), "its row has the dot and the question");
        ask(&mut rt, 60);
        assert_eq!(
            rt.state.toast.as_ref().unwrap().message,
            "“Chat 60” needs your answer",
            "only the one out of sight"
        );
        assert!(
            rt.find("chat-waits").is_some() && rt.find("molly-toast").is_none(),
            "on the chat box, not over the page"
        );
    }

    #[test]
    fn with_no_sidebar_the_chat_box_says_it() {
        let mut rt = many();
        rt.update(|s, _| s.sidebar.toggle());
        rest(&mut rt);
        ask(&mut rt, 2);
        assert!(rt.find("chat-waits").is_some());
        // Its row coming into sight is enough, and the box takes over again when the row goes.
        for said in [false, true] {
            rt.update(|s, _| s.sidebar.toggle());
            rest(&mut rt);
            rt.update(|s, tx| {
                s.tick_alerts();
                s.sync_toast(1.0, tx);
            });
            rt.frame(0.0);
            assert_eq!(rt.find("chat-waits").is_some(), said);
        }
    }

    #[test]
    fn an_undo_does_not_hide_that_a_chat_waits() {
        let mut rt = many();
        rt.update(|s, _| s.sidebar.toggle());
        rest(&mut rt);
        rt.update(|s, _| {
            s.toast = Some(crate::state::Toast {
                message: "Archived “Chat 9”".into(),
                undo: true,
                open_chat: None,
                offer: None,
            })
        });
        ask(&mut rt, 2);
        rest(&mut rt);
        assert!(rt.find("toast-undo").is_some() && rt.find("chat-waits").is_some());
        // Closed, it stays away until the sidebar closes again. Undo is still there.
        rt.try_click("chat-waits-close").unwrap();
        rest(&mut rt);
        assert!(rt.find("toast-undo").is_some() && rt.find("chat-waits").is_none());
        for shows in [false, true] {
            rt.update(|s, _| s.sidebar.toggle());
            rest(&mut rt);
            rt.update(|s, _| {
                s.tick_alerts();
            });
            rest(&mut rt);
            assert_eq!(rt.find("chat-waits").is_some(), shows);
        }
        rt.try_click("chat-waits-open").unwrap();
        assert_eq!(rt.state.active_thread, Some(2));
    }

    #[test]
    fn a_failure_is_said_even_beside_its_row() {
        let mut rt = many();
        rt.update(|s, _| s.notify_chat(2, "stopped with an error"));
        rt.frame(0.0);
        assert!(rt.find("chat-news").is_some(), "the row doesn't say what went wrong");
        rt.try_click("toast-open-chat").unwrap();
        assert_eq!(rt.state.active_thread, Some(2));
    }

    #[test]
    fn new_chat_says_it_once() {
        let mut rt = many();
        rt.update(|s, _| {
            s.sidebar.toggle();
            s.start_new_chat();
        });
        rest(&mut rt);
        ask(&mut rt, 2);
        assert!(rt.state.toast.is_some());
        assert!(rt.find("resume-2").is_some() && rt.find("chat-waits").is_none() && rt.find("molly-toast").is_none());
    }

    #[test]
    fn long_titles_are_cut_short() {
        assert_eq!(super::short_title("Fix login"), "Fix login");
        assert_eq!(super::short_title("Refactor the whole authentication module and its tests"), "Refactor the whole");
    }
}
