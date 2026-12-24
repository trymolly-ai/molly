//! Camera, microphone, location and reading the clipboard: who may ask, and what was answered.
//!
//! An answer holds for a visit: until the tab's page is of another site. Molly keeps the lasting ones
//! and gives them at the start. Chromium has a memory of its own, which gets the same answers so
//! that pages are told the truth, and nothing more.

use std::collections::BTreeSet;

use browser_shared::address;
use browser_shared::message::{Id, Permission, PermissionAnswer, SiteRule};
use cef::*;

use crate::asks::{Ask, Granting};
use crate::tabs::{self, SETTINGS, Tab};
use crate::{contexts, text};

/// What a site was answered during a visit.
#[derive(Default)]
pub struct Visit {
    origin: Option<String>,
    allowed: BTreeSet<Permission>,
    blocked: BTreeSet<Permission>,
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Allow,
    Refuse,
    Ask,
}

/// `rules` are the lasting answers. A no comes before a yes, and every kind asked for needs one.
fn decide(asked: &[Permission], origin: &str, rules: &[SiteRule], visit: &Visit) -> Verdict {
    let rule = |p: Permission| rules.iter().rev().find(|r| r.permission == p && r.origin == origin).map(|r| r.allow);
    if asked.is_empty() || asked.iter().any(|p| rule(*p) == Some(false) || visit.blocked.contains(p)) {
        return Verdict::Refuse;
    }
    if asked.iter().all(|p| rule(*p) == Some(true) || visit.allowed.contains(p)) {
        return Verdict::Allow;
    }
    Verdict::Ask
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
        (CLIPBOARD, Permission::ClipboardRead),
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
    let verdict = tabs::get(number).zip(asked).and_then(|(tab, asked)| {
        // It's always the site the person sees that asks. A frame of another can't, unless that site
        // lets it: then Chromium asks in the site's own name.
        let origin = address::origin(origin).filter(|o| tab.origin().as_ref() == Some(o) && address::secure(o))?;
        let verdict = SETTINGS.with(|s| decide(&asked, &origin, &s.sites.borrow(), &tab.visit.borrow()));
        Some((tab, asked, origin, verdict))
    });
    match verdict {
        Some((_, _, _, Verdict::Allow)) => granting.answer(true),
        Some((tab, permissions, origin, Verdict::Ask)) => tab.asks.permission(&tab, origin, permissions, granting),
        _ => granting.answer(false),
    }
}

pub fn answer(tab: &Tab, id: Id, answer: PermissionAnswer) {
    let Some(Ask::Permission { origin, permissions, granting }) =
        tab.asks.take(id, |a| matches!(a, Ask::Permission { .. }))
    else {
        return;
    };
    let allow = matches!(answer, PermissionAnswer::AllowNow | PermissionAnswer::AllowAlways);
    match answer {
        PermissionAnswer::Dismiss => {}
        PermissionAnswer::Block => tab.visit.borrow_mut().blocked.extend(&permissions),
        PermissionAnswer::AllowNow => tab.visit.borrow_mut().allowed.extend(&permissions),
        PermissionAnswer::AllowAlways => SETTINGS.with(|s| {
            let rules = permissions.iter().map(|p| SiteRule { origin: origin.clone(), permission: *p, allow: true });
            s.sites.borrow_mut().extend(rules);
        }),
    }
    if allow {
        for permission in &permissions {
            tell_chromium(&origin, *permission, ContentSettingValues::ALLOW);
        }
    }
    for one in granting {
        one.answer(allow);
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
    for permission in visit.allowed {
        // Another tab may be on the same visit.
        if tabs::all().iter().any(|t| {
            let v = t.visit.borrow();
            v.origin.as_ref() == Some(&origin) && v.allowed.contains(&permission)
        }) {
            continue;
        }
        let rule = SETTINGS.with(|s| decide(&[permission], &origin, &s.sites.borrow(), &Visit::default()));
        tell_chromium(
            &origin,
            permission,
            match rule {
                Verdict::Allow => ContentSettingValues::ALLOW,
                Verdict::Refuse => ContentSettingValues::BLOCK,
                Verdict::Ask => ContentSettingValues::DEFAULT,
            },
        );
    }
}

/// Gives Chromium the lasting answers, once it and Molly's list are both there.
pub fn apply_rules() {
    if !contexts::ready() {
        return;
    }
    for rule in SETTINGS.with(|s| s.sites.borrow().clone()) {
        if !address::secure(&rule.origin) {
            continue;
        }
        tell_chromium(
            &rule.origin,
            rule.permission,
            if rule.allow { ContentSettingValues::ALLOW } else { ContentSettingValues::BLOCK },
        );
    }
}

/// Chromium counts the questions a site was answered no to, and after three asks no more for a week
/// without a word to the person. Their own no already holds for the visit, so the count starts afresh.
fn forget_closed_questions(origin: &str) {
    let Some(context) = request_context_get_global_context() else { return };
    let origin = text::cef(origin);
    context.set_website_setting(Some(&origin), Some(&origin), ContentSettingTypes::PERMISSION_AUTOBLOCKER_DATA, None);
}

fn tell_chromium(origin: &str, permission: Permission, value: ContentSettingValues) {
    let kinds: &[ContentSettingTypes] = match permission {
        Permission::Camera => &[ContentSettingTypes::MEDIASTREAM_CAMERA],
        Permission::Microphone => &[ContentSettingTypes::MEDIASTREAM_MIC],
        // Its newer kind with options takes no plain answer: Chromium ends at one.
        Permission::Location => &[ContentSettingTypes::GEOLOCATION],
        Permission::ClipboardRead => &[ContentSettingTypes::CLIPBOARD_READ_WRITE],
        // Molly can't show them, so none is ever allowed, whatever an older version kept.
        Permission::Notifications => return,
    };
    let Some(context) = request_context_get_global_context() else { return };
    let origin = text::cef(origin);
    for kind in kinds {
        context.set_content_setting(Some(&origin), Some(&origin), *kind, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Permission::*;

    fn rule(origin: &str, permission: Permission, allow: bool) -> SiteRule {
        SiteRule { origin: origin.into(), permission, allow }
    }

    #[test]
    fn a_lasting_no_beats_a_yes_for_now_and_every_kind_needs_a_yes() {
        let rules = [
            rule("https://a.com", Camera, true),
            rule("https://a.com", Location, false),
            rule("https://b.com", Microphone, true),
        ];
        let visit = Visit { allowed: [Location, ClipboardRead].into(), ..Visit::default() };
        let decide = |asked: &[Permission]| decide(asked, "https://a.com", &rules, &visit);
        assert_eq!(decide(&[Camera]), Verdict::Allow);
        assert_eq!(decide(&[ClipboardRead]), Verdict::Allow);
        assert_eq!(decide(&[Location]), Verdict::Refuse);
        assert_eq!(decide(&[Microphone]), Verdict::Ask);
        assert_eq!(decide(&[Camera, Microphone]), Verdict::Ask);
        assert_eq!(decide(&[Camera, Location]), Verdict::Refuse);
        assert_eq!(decide(&[]), Verdict::Refuse);
    }

    #[test]
    fn a_no_holds_for_the_visit_and_the_newest_rule_counts() {
        let visit = Visit { blocked: [Camera].into(), ..Visit::default() };
        assert_eq!(decide(&[Camera], "https://a.com", &[], &visit), Verdict::Refuse);
        assert_eq!(decide(&[Camera], "https://a.com", &[], &Visit::default()), Verdict::Ask);
        let rules = [rule("https://a.com", Camera, false), rule("https://a.com", Camera, true)];
        assert_eq!(decide(&[Camera], "https://a.com", &rules, &Visit::default()), Verdict::Allow);
    }

    #[test]
    fn a_question_with_an_unknown_part_isnt_asked() {
        assert_eq!(asked_by_media(3), Some(vec![Camera, Microphone]));
        assert_eq!(asked_by_media(1), Some(vec![Microphone]));
        for screen in [4, 8, 1 | 4, 0] {
            assert_eq!(asked_by_media(screen), None);
        }
        assert_eq!(asked_by_prompt(LOCATION | CLIPBOARD), Some(vec![Location, ClipboardRead]));
        for unknown in [1 << 15, 1 << 13, CAMERA | 1 << 1, LOCATION | 1 << 25, 0] {
            assert_eq!(asked_by_prompt(unknown), None);
        }
    }
}
