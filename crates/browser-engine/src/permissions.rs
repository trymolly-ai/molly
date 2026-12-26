//! Camera, microphone, location and reading the clipboard: who may ask, and what was answered.
//!
//! An answer holds for a visit: until the tab's page is of another site. Molly keeps the lasting ones
//! and gives them at the start. Chromium has a memory of its own, which gets the same answers so
//! that pages are told the truth, and nothing more.

use browser_shared::address;
use browser_shared::message::{Answers, Id, Permission, PermissionAnswer};
use cef::*;

use crate::asks::{Ask, Granting};
use crate::tabs::{self, SETTINGS, Tab};
use crate::{contexts, text};

/// What a site was answered during a visit.
#[derive(Default)]
pub struct Visit {
    origin: Option<String>,
    answers: Answers,
}

impl Visit {
    /// Two questions can wait at once. A no to one isn't undone by the other.
    fn keep(&mut self, permissions: &[Permission], yes: bool) {
        for permission in permissions {
            *self.answers.entry(*permission).or_insert(yes) &= yes;
        }
    }
}

/// Yes, no, or not known yet. Each kind asked for needs a yes, and one no is enough.
fn decide(asked: &[Permission], lasting: &Answers, visit: &Answers) -> Option<bool> {
    let known = |permission| match (lasting.get(permission), visit.get(permission)) {
        (None, None) => None,
        (lasting, visit) => Some(*lasting.unwrap_or(&true) && *visit.unwrap_or(&true)),
    };
    let known: Vec<_> = asked.iter().map(known).collect();
    if asked.is_empty() || known.contains(&Some(false)) {
        return Some(false);
    }
    known.iter().all(Option::is_some).then_some(true)
}

fn lasting(origin: &str) -> Answers {
    SETTINGS.with(|s| s.sites.borrow().get(origin).cloned()).unwrap_or_default()
}

const CLIPBOARD: u32 = 1 << 4;
const LOCATION: u32 = 1 << 8;
const CAMERA: u32 = 1 << 2;
const MICROPHONE: u32 = 1 << 12;

/// What Chromium's question is about, or `None` when any part of it is something Molly has no
/// question for.
fn asked_by_prompt(bits: u32) -> Option<Vec<Permission>> {
    let kinds = [
        (CAMERA, Permission::Camera),
        (MICROPHONE, Permission::Microphone),
        (LOCATION, Permission::Location),
        (CLIPBOARD, Permission::Clipboard),
    ];
    kinds_of(bits, &kinds)
}

/// The same for devices. A picture of the screen isn't among them.
fn asked_by_media(bits: u32) -> Option<Vec<Permission>> {
    kinds_of(bits, &[(1 << 1, Permission::Camera), (1 << 0, Permission::Microphone)])
}

fn kinds_of(bits: u32, kinds: &[(u32, Permission)]) -> Option<Vec<Permission>> {
    let known = kinds.iter().fold(0, |all, (bit, _)| all | bit);
    (bits != 0 && bits & !known == 0)
        .then(|| kinds.iter().filter(|(bit, _)| bits & bit != 0).map(|(_, kind)| *kind).collect())
}

wrap_permission_handler! {
    pub struct Permissions { tab: u64 }

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            origin: Option<&CefString>,
            bits: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> i32 {
            // Until this is answered, Chromium has only listed the devices. It opens one after a yes, and
            // that's when macOS asks its own question, so Molly's always comes first.
            let Some(callback) = callback else { return 0 };
            let main = frame.is_some_and(|f| f.is_main() != 0);
            ask(self.tab, &text::given(origin), if main { asked_by_media(bits) } else { None }, Granting::Devices(callback.clone(), bits));
            1
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            prompt: u64,
            origin: Option<&CefString>,
            bits: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> i32 {
            let Some(callback) = callback else { return 0 };
            let origin = text::given(origin);
            forget_closed_questions(&origin);
            ask(self.tab, &origin, asked_by_prompt(bits), Granting::Prompt(callback.clone(), prompt));
            1
        }

        fn on_dismiss_permission_prompt(&self, _browser: Option<&mut Browser>, prompt: u64, _result: PermissionRequestResult) {
            if let Some(tab) = tabs::get(self.tab) { tab.asks.prompt_is_gone(&tab, prompt); }
        }
    }
}

/// Has Molly ask the person, unless the answer is known.
pub fn ask(number: u64, origin: &str, asked: Option<Vec<Permission>>, granting: Granting) {
    let known = tabs::get(number).zip(asked).and_then(|(tab, asked)| {
        // It's always the site the person sees that asks. A frame of another can't, unless that site
        // lets it: then Chromium asks in the site's own name.
        let origin = address::origin(origin).filter(|o| tab.origin().as_ref() == Some(o) && address::secure(o))?;
        let answer = decide(&asked, &lasting(&origin), &tab.visit.borrow().answers);
        Some((tab, asked, origin, answer))
    });
    match known {
        Some((tab, permissions, origin, None)) => tab.asks.permission(&tab, origin, permissions, granting),
        known => granting.answer(known.is_some_and(|(.., answer)| answer == Some(true))),
    }
}

pub fn answer(tab: &Tab, id: Id, answer: PermissionAnswer) {
    let Some(Ask::Permission { origin, permissions, granting }) =
        tab.asks.take(id, |a| matches!(a, Ask::Permission { .. }))
    else {
        return;
    };
    let yes = matches!(answer, PermissionAnswer::AllowNow | PermissionAnswer::AllowAlways);
    match answer {
        PermissionAnswer::Dismiss => {}
        PermissionAnswer::Block | PermissionAnswer::AllowNow => tab.visit.borrow_mut().keep(&permissions, yes),
        PermissionAnswer::AllowAlways => SETTINGS.with(|s| {
            s.sites.borrow_mut().entry(origin.clone()).or_default().extend(permissions.iter().map(|p| (*p, true)));
        }),
    }
    if yes {
        for permission in &permissions {
            tell_chromium(&origin, *permission, Some(true));
        }
    }
    for one in granting {
        one.answer(yes);
    }
}

/// The tab's page may be of another site now, which gets none of the last one's answers.
pub fn moved_on(tab: &Tab) {
    let origin = tab.origin();
    if tab.visit.borrow().origin == origin {
        return;
    }
    end_visit(tab);
    tab.visit.borrow_mut().origin = origin;
}

pub fn end_visit(tab: &Tab) {
    let visit = tab.visit.take();
    let Some(origin) = visit.origin else { return };
    let lasting = lasting(&origin);
    // Also after a no: another question may have had a yes before it, which Chromium knows of.
    for permission in visit.answers.into_keys() {
        // Another tab may be on the same visit.
        let elsewhere = tabs::all().iter().any(|t| {
            let other = t.visit.borrow();
            other.origin.as_ref() == Some(&origin) && other.answers.get(&permission) == Some(&true)
        });
        if !elsewhere {
            tell_chromium(&origin, permission, lasting.get(&permission).copied());
        }
    }
}

/// Gives Chromium the lasting answers, once it and Molly's list are both there.
pub fn apply_lasting() {
    if !contexts::ready() {
        return;
    }
    let sites = SETTINGS.with(|s| s.sites.borrow().clone());
    for (origin, answers) in sites.iter().filter(|(origin, _)| address::secure(origin)) {
        for (permission, yes) in answers {
            tell_chromium(origin, *permission, Some(*yes));
        }
    }
}

/// Chromium counts the questions a site was answered no to, and after three asks no more for a week
/// without a word to the person. Their own no already holds for the visit, so the count starts afresh.
fn forget_closed_questions(origin: &str) {
    let Some(context) = request_context_get_global_context() else { return };
    let origin = text::cef(origin);
    context.set_website_setting(Some(&origin), Some(&origin), ContentSettingTypes::PERMISSION_AUTOBLOCKER_DATA, None);
}

/// Without an answer Chromium asks again.
fn tell_chromium(origin: &str, permission: Permission, answer: Option<bool>) {
    let kind = match permission {
        Permission::Camera => ContentSettingTypes::MEDIASTREAM_CAMERA,
        Permission::Microphone => ContentSettingTypes::MEDIASTREAM_MIC,
        // Its newer kind with options takes no plain answer: Chromium ends at one.
        Permission::Location => ContentSettingTypes::GEOLOCATION,
        Permission::Clipboard => ContentSettingTypes::CLIPBOARD_READ_WRITE,
    };
    let value = match answer {
        Some(true) => ContentSettingValues::ALLOW,
        Some(false) => ContentSettingValues::BLOCK,
        None => ContentSettingValues::DEFAULT,
    };
    let Some(context) = request_context_get_global_context() else { return };
    let origin = text::cef(origin);
    context.set_content_setting(Some(&origin), Some(&origin), kind, value);
}

#[cfg(test)]
mod tests {
    use super::*;
    use Permission::*;

    #[test]
    fn a_lasting_no_beats_a_yes_for_now_and_every_kind_needs_a_yes() {
        let lasting = Answers::from([(Camera, true), (Location, false)]);
        let visit = Answers::from([(Location, true), (Clipboard, true)]);
        let decide = |asked: &[Permission]| decide(asked, &lasting, &visit);
        assert_eq!(decide(&[Camera]), Some(true));
        assert_eq!(decide(&[Camera, Clipboard]), Some(true));
        assert_eq!(decide(&[Location]), Some(false));
        assert_eq!(decide(&[Microphone]), None);
        assert_eq!(decide(&[Camera, Microphone]), None);
        assert_eq!(decide(&[Microphone, Location]), Some(false));
        assert_eq!(decide(&[]), Some(false));
    }

    #[test]
    fn a_no_holds_for_the_visit() {
        let mut visit = Visit::default();
        visit.keep(&[Camera], false);
        visit.keep(&[Camera, Microphone], true);
        assert_eq!(decide(&[Camera], &Answers::new(), &visit.answers), Some(false));
        assert_eq!(decide(&[Camera], &Answers::from([(Camera, true)]), &visit.answers), Some(false));
        assert_eq!(decide(&[Microphone], &Answers::new(), &visit.answers), Some(true));
        assert_eq!(decide(&[Camera], &Answers::new(), &Answers::new()), None);
    }

    #[test]
    fn a_question_with_an_unknown_part_isnt_asked() {
        assert_eq!(asked_by_media(3), Some(vec![Camera, Microphone]));
        assert_eq!(asked_by_media(1), Some(vec![Microphone]));
        for screen in [4, 8, 1 | 4, 0] {
            assert_eq!(asked_by_media(screen), None);
        }
        assert_eq!(asked_by_prompt(LOCATION | CLIPBOARD), Some(vec![Location, Clipboard]));
        for unknown in [1 << 15, 1 << 13, CAMERA | 1 << 1, LOCATION | 1 << 25, 0] {
            assert_eq!(asked_by_prompt(unknown), None);
        }
    }
}
