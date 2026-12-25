//! The questions of a page that wait for the person: dialogs, permissions, sign-ins, downloads and
//! the menu.
//!
//! Chromium holds the page still until each has its answer, so none may be forgotten. What's left when
//! a page goes gets a no.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use browser_shared::address;
use browser_shared::message::{Dialog, DialogAnswer, DialogKind, Id, Permission, SignIn, ToMolly};
use cef::*;

use crate::channel::say;
use crate::menus::Target;
use crate::tabs::{self, Tab};
use crate::text;

/// A page's words for a dialog, and those already typed in it. Chromium cuts both there in its own
/// (`kMessageTextMaxSize`, `kDefaultPromptMaxSize`).
const LONGEST_TEXT: usize = 2000;
/// A server's words over its question for a password. Molly shows three lines of them.
const LONGEST_REALM: usize = 256;
/// A dialog this soon after the last can be told to be the last. The page left the person no time to do
/// anything in between, such as to close it. A longer time would offer that for ordinary dialogs too.
const SOON: Duration = Duration::from_secs(1);
/// Wrong passwords before the page is shown as the server gives it, which a reload begins anew. One or
/// two are easily mistyped. More could lock the person out of their account at work: Microsoft advises
/// companies to do that after 10, and each may count for several servers.
const MOST_TRIES: u8 = 3;

pub enum Ask {
    Dialog(JsdialogCallback),
    Permission { origin: String, permissions: Vec<Permission>, granting: Vec<Granting> },
    SignIn { origin: String, scheme: String, callbacks: Vec<AuthCallback> },
    Download { callback: BeforeDownloadCallback, item: u32 },
    Menu { callback: RunContextMenuCallback, target: Target },
}

/// How Chromium asks for a permission.
pub enum Granting {
    Devices(MediaAccessCallback, u32),
    Prompt(PermissionPromptCallback, u64),
    /// Before Chromium asks at all.
    #[cfg(target_os = "macos")]
    Held(crate::devices::Held),
}

impl Granting {
    pub fn answer(self, yes: bool) {
        match self {
            Self::Devices(callback, bits) if yes => callback.cont(bits),
            Self::Devices(callback, _) => callback.cancel(),
            // Never "deny": Chromium would keep that for good.
            #[cfg(target_os = "macos")]
            Self::Held(held) => held.answer(yes),
            Self::Prompt(callback, _) => {
                callback.cont(if yes { PermissionRequestResult::ACCEPT } else { PermissionRequestResult::DISMISS })
            }
        }
    }
}

impl Ask {
    fn refuse(self) {
        match self {
            Self::Dialog(callback) => callback.cont(0, None),
            Self::Permission { granting, .. } => {
                for one in granting {
                    one.answer(false);
                }
            }
            Self::SignIn { callbacks, .. } => {
                for callback in callbacks {
                    callback.cancel();
                }
            }
            // Letting go of it cancels the download.
            Self::Download { .. } => {}
            Self::Menu { callback, .. } => callback.cancel(),
        }
    }
}

#[derive(Default)]
pub struct Asks {
    open: RefCell<Vec<(Id, Ask)>>,
    /// The person wants no more dialogs from this page.
    quiet: Cell<bool>,
    last_dialog: Cell<Option<Instant>>,
    /// How often each origin and kind of sign-in was answered.
    tries: RefCell<HashMap<(String, String), u8>>,
}

/// A number no question had before.
pub fn number() -> Id {
    thread_local! { static LAST: Cell<Id> = const { Cell::new(0) }; }
    LAST.set(LAST.get() + 1);
    LAST.get()
}

impl Asks {
    /// Whether something covers the page that a press or key could answer by accident, or that the
    /// page could have the person press.
    pub fn covers_page(&self) -> bool {
        self.open.borrow().iter().any(|(_, a)| matches!(a, Ask::Dialog(_) | Ask::SignIn { .. }))
    }

    pub fn hold(&self, ask: Ask) -> Id {
        let id = number();
        self.open.borrow_mut().push((id, ask));
        id
    }

    /// The question of that number, if it's of the expected kind and still open.
    pub fn take(&self, id: Id, kind: impl Fn(&Ask) -> bool) -> Option<Ask> {
        let mut open = self.open.borrow_mut();
        let at = open.iter().position(|(n, ask)| *n == id && kind(ask))?;
        Some(open.remove(at).1)
    }

    /// Answers no to every question `which` picks, and tells Molly. They're taken out first, because
    /// an answer can make Chromium call back at once.
    fn refuse(&self, tab: &Tab, which: impl Fn(&Ask) -> bool) {
        let gone: Vec<_> = self.open.borrow_mut().extract_if(.., |(_, ask)| which(ask)).collect();
        for (id, ask) in gone {
            say(ToMolly::Withdrawn { tab: tab.number, id });
            ask.refuse();
        }
    }

    /// The tab closed.
    pub fn refuse_all(&self, tab: &Tab) {
        self.refuse(tab, |_| true);
    }

    /// Its page went. A download goes on without the page that began it.
    pub fn refuse_for_page(&self, tab: &Tab) {
        self.quiet.set(false);
        self.refuse(tab, |ask| !matches!(ask, Ask::Download { .. }));
    }

    /// The person goes elsewhere or tries again.
    pub fn refuse_sign_ins(&self, tab: &Tab) {
        self.tries.borrow_mut().clear();
        self.refuse(tab, |ask| matches!(ask, Ask::SignIn { .. }));
    }

    /// A page has one menu.
    pub fn refuse_menu(&self, tab: &Tab) {
        self.refuse(tab, |ask| matches!(ask, Ask::Menu { .. }));
    }

    // Dialogs.

    pub fn answer_dialog(&self, id: Id, answer: DialogAnswer) {
        let Some(Ask::Dialog(callback)) = self.take(id, |a| matches!(a, Ask::Dialog(_))) else { return };
        self.last_dialog.set(Some(Instant::now()));
        match answer {
            DialogAnswer::Yes(typed) => callback.cont(1, Some(&text::cef(&typed))),
            DialogAnswer::No => callback.cont(0, None),
            DialogAnswer::NoMore => {
                self.quiet.set(true);
                callback.cont(0, None);
            }
        }
    }

    fn dialog(&self, tab: &Tab, kind: DialogKind, origin: &str, words: &str, typed: &str, callback: &JsdialogCallback) {
        let can_stop = kind != DialogKind::Leave && self.last_dialog.get().is_some_and(|at| at.elapsed() < SOON);
        let origin = if tab.preview.is_some() { String::new() } else { address::origin(origin).unwrap_or_default() };
        let id = self.hold(Ask::Dialog(callback.clone()));
        let dialog = Dialog {
            kind,
            origin,
            text: text::shown(words, LONGEST_TEXT),
            typed: text::shown(typed, LONGEST_TEXT),
            can_stop,
        };
        say(ToMolly::AsksDialog { tab: tab.number, id, dialog });
    }

    /// How many downloads wait for their place.
    pub fn downloads(&self) -> usize {
        self.open.borrow().iter().filter(|(_, ask)| matches!(ask, Ask::Download { .. })).count()
    }

    // Permissions.

    pub fn permission(&self, tab: &Tab, origin: String, permissions: Vec<Permission>, granting: Granting) {
        // The same question twice is one, or a page could keep the person from ever answering.
        for (_, ask) in self.open.borrow_mut().iter_mut() {
            if let Ask::Permission { origin: o, permissions: p, granting: all } = ask
                && *o == origin
                && *p == permissions
            {
                return all.push(granting);
            }
        }
        let id = self.hold(Ask::Permission {
            origin: origin.clone(),
            permissions: permissions.clone(),
            granting: vec![granting],
        });
        say(ToMolly::AsksPermission { tab: tab.number, id, origin, permissions });
    }

    /// Chromium closed its own question.
    pub fn prompt_is_gone(&self, tab: &Tab, prompt: u64) {
        let mut gone = None;
        self.open.borrow_mut().retain_mut(|(id, ask)| {
            let Ask::Permission { granting, .. } = ask else { return true };
            granting.retain(|g| !matches!(g, Granting::Prompt(_, number) if *number == prompt));
            if granting.is_empty() {
                gone = Some(*id);
            }
            !granting.is_empty()
        });
        if let Some(id) = gone {
            say(ToMolly::Withdrawn { tab: tab.number, id });
        }
    }

    // Signing in where the server itself asks for a name and password.

    pub fn sign_in(&self, tab: &Tab, origin: String, scheme: String, realm: &str, callback: AuthCallback) {
        for (_, ask) in self.open.borrow_mut().iter_mut() {
            if let Ask::SignIn { origin: o, scheme: s, callbacks } = ask
                && *o == origin
                && *s == scheme
            {
                return callbacks.push(callback);
            }
        }
        let tries = self.tries.borrow().get(&(origin.clone(), scheme.clone())).copied().unwrap_or(0);
        if tries >= MOST_TRIES {
            return callback.cancel();
        }
        let id = self.hold(Ask::SignIn { origin: origin.clone(), scheme, callbacks: vec![callback] });
        say(ToMolly::AsksSignIn { tab: tab.number, id, origin, realm: text::line(realm, LONGEST_REALM), tries });
    }

    pub fn answer_sign_in(&self, id: Id, with: Option<SignIn>) {
        let Some(Ask::SignIn { origin, scheme, callbacks }) = self.take(id, |a| matches!(a, Ask::SignIn { .. })) else {
            return;
        };
        let mut tries = self.tries.borrow_mut();
        let tries = tries.entry((origin, scheme)).or_default();
        // A no is no until the person goes somewhere.
        *tries = if with.is_some() { *tries + 1 } else { MOST_TRIES };
        for callback in callbacks {
            match &with {
                Some(SignIn { user, password }) => callback.cont(Some(&text::cef(user)), Some(&text::cef(password))),
                None => callback.cancel(),
            }
        }
    }
}

wrap_jsdialog_handler! {
    pub struct Dialogs { tab: u64 }

    impl JsdialogHandler {
        fn on_jsdialog(
            &self,
            _browser: Option<&mut Browser>,
            origin: Option<&CefString>,
            kind: JsdialogType,
            words: Option<&CefString>,
            typed: Option<&CefString>,
            callback: Option<&mut JsdialogCallback>,
            suppress: Option<&mut i32>,
        ) -> i32 {
            let kind = match kind {
                JsdialogType::ALERT => DialogKind::Alert,
                JsdialogType::CONFIRM => DialogKind::Confirm,
                _ => DialogKind::Prompt,
            };
            match (tabs::get(self.tab), callback) {
                (Some(tab), Some(callback)) if !tab.asks.quiet.get() => {
                    tab.asks.dialog(&tab, kind, &text::given(origin), &text::given(words), &text::given(typed), callback);
                    1
                }
                _ => {
                    // The page goes on as if it was answered no.
                    if let Some(suppress) = suppress { *suppress = 1; }
                    0
                }
            }
        }

        fn on_before_unload_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _words: Option<&CefString>,
            _reload: i32,
            callback: Option<&mut JsdialogCallback>,
        ) -> i32 {
            let Some(callback) = callback else { return 0 };
            match tabs::get(self.tab) {
                Some(tab) => {
                    let origin = tab.origin().unwrap_or_default();
                    tab.asks.dialog(&tab, DialogKind::Leave, &origin, "", "", callback);
                }
                None => callback.cont(1, None),
            }
            1
        }

        fn on_reset_dialog_state(&self, _browser: Option<&mut Browser>) { dialog_is_gone(self.tab); }

        fn on_dialog_closed(&self, _browser: Option<&mut Browser>) { dialog_is_gone(self.tab); }
    }
}

fn dialog_is_gone(number: u64) {
    if let Some(tab) = tabs::get(number) {
        tab.asks.refuse(&tab, |ask| matches!(ask, Ask::Dialog(_)));
    }
}
