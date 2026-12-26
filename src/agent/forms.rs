//! Forms an agent or an MCP server asks the user to fill in (MCP elicitations, which Claude
//! Code, Codex and ACP agents all pass on): the requested JSON schema as fields, the user's
//! draft, validation, and the `{action, content}` reply every protocol shares.

use std::collections::{BTreeMap, HashMap};

use rune::TextEdit;
use serde_json::{Map, Value, json};

use super::conn::Cmd;
use crate::state::Molly;
use crate::thread::{FieldKind, FieldOption, FieldValue, FormField, FormState, Item};

/// A form being filled in: text per text or number field, picks per choice field, and the
/// problems the last send found.
#[derive(Default)]
pub struct FormDraft {
    pub texts: HashMap<String, TextEdit>,
    pub values: HashMap<String, FieldValue>,
    pub errors: HashMap<String, String>,
}

/// The fields of an MCP `requestedSchema` (a flat object of primitive properties), in its order.
pub fn form_fields(schema: &Value) -> Vec<FormField> {
    let required: Vec<&str> = schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let Some(props) = schema["properties"].as_object() else {
        return Vec::new();
    };
    props
        .iter()
        .map(|(key, p)| {
            let title =
                p["title"].as_str().filter(|t| !t.trim().is_empty()).map_or_else(|| humanize(key), str::to_owned);
            let kind = field_kind(p);
            // A password or write-only value is a secret: masked, and never kept.
            let secret = p["writeOnly"].as_bool() == Some(true) || p["format"].as_str() == Some("password");
            let default = match (&kind, &p["default"]) {
                _ if secret => None,
                (_, Value::Null) => None,
                (FieldKind::Bool, Value::Bool(b)) => Some(FieldValue::Bool(*b)),
                (FieldKind::Multi { .. }, Value::Array(a)) => {
                    Some(FieldValue::List(a.iter().filter_map(Value::as_str).map(str::to_owned).collect()))
                }
                (_, Value::String(s)) => Some(FieldValue::Text(s.clone())),
                (_, Value::Number(n)) => Some(FieldValue::Text(n.to_string())),
                _ => None,
            };
            FormField {
                key: key.clone(),
                title,
                description: p["description"].as_str().unwrap_or("").to_owned(),
                kind,
                required: required.contains(&key.as_str()),
                default,
                secret,
                open: false,
            }
        })
        .collect()
}

fn field_kind(p: &Value) -> FieldKind {
    let titled = |list: &Value| -> Vec<FieldOption> {
        list.as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| {
                let value = o["const"].as_str()?.to_owned();
                let label = o["title"].as_str().unwrap_or(&value).to_owned();
                let description = o["description"].as_str().unwrap_or("").to_owned();
                Some(FieldOption { value, label, description, ..FieldOption::default() })
            })
            .collect()
    };
    let plain = |list: &Value, names: &Value| -> Vec<FieldOption> {
        list.as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(i, v)| {
                let value = v.as_str()?.to_owned();
                let label = names[i].as_str().unwrap_or(&value).to_owned();
                Some(FieldOption { value, label, ..FieldOption::default() })
            })
            .collect()
    };
    let bound = |k: &str| p[k].as_u64().map(|n| n as u32);
    match p["type"].as_str() {
        Some("boolean") => FieldKind::Bool,
        Some("number") | Some("integer") => FieldKind::Number {
            integer: p["type"] == "integer",
            min: p["minimum"].as_f64().map(|_| p["minimum"].to_string()),
            max: p["maximum"].as_f64().map(|_| p["maximum"].to_string()),
        },
        Some("array") => {
            let items = &p["items"];
            let options =
                if items["enum"].is_array() { plain(&items["enum"], &Value::Null) } else { titled(&items["anyOf"]) };
            FieldKind::Multi { options, min: bound("minItems"), max: bound("maxItems") }
        }
        _ if p["oneOf"].is_array() => FieldKind::Choice { options: titled(&p["oneOf"]) },
        _ if p["enum"].is_array() => FieldKind::Choice { options: plain(&p["enum"], &p["enumNames"]) },
        _ => FieldKind::Text {
            format: p["format"].as_str().map(str::to_owned),
            min_len: bound("minLength"),
            max_len: bound("maxLength"),
        },
    }
}

/// `snake_case` or `camelCase` as words: "api_key" → "Api key".
fn humanize(key: &str) -> String {
    let mut out = String::new();
    for (i, ch) in key.chars().enumerate() {
        if ch == '_' || ch == '-' {
            out.push(' ');
        } else if ch.is_uppercase() && i > 0 {
            out.push(' ');
            out.extend(ch.to_lowercase());
        } else if i == 0 {
            out.extend(ch.to_uppercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// A filled-in draft as the reply's `content`, with what to show for each answer; or the
/// problem with each field that has one.
pub fn form_content(
    fields: &[FormField],
    draft: &FormDraft,
) -> Result<(Value, Vec<(String, String)>), HashMap<String, String>> {
    let mut content = Map::new();
    let mut shown = Vec::new();
    let mut errors = HashMap::new();
    for f in fields {
        let typed = match (draft.texts.get(&f.key), &f.default) {
            (Some(edit), _) => edit.text.as_str(),
            (None, Some(FieldValue::Text(default))) => default.as_str(),
            _ => "",
        };
        let typed = if f.secret { typed } else { typed.trim() }.to_owned();
        let picked = draft.values.get(&f.key).or(f.default.as_ref());
        let result: Result<Option<(Value, String)>, String> = match &f.kind {
            FieldKind::Text { format, min_len, max_len } => {
                // An open question's answer was typed in the chat box, not in a field of its own.
                let typed = match picked {
                    Some(FieldValue::Text(v)) if f.open => v.trim().to_owned(),
                    _ => typed,
                };
                if typed.is_empty() {
                    Ok(None)
                } else {
                    let n = typed.chars().count() as u32;
                    if min_len.is_some_and(|m| n < m) {
                        Err(format!("Use at least {} characters.", min_len.unwrap_or(0)))
                    } else if max_len.is_some_and(|m| n > m) {
                        Err(format!("Use at most {} characters.", max_len.unwrap_or(0)))
                    } else if let Some(problem) = format.as_deref().and_then(|f| format_problem(f, &typed)) {
                        Err(problem)
                    } else {
                        Ok(Some((Value::String(typed.clone()), typed)))
                    }
                }
            }
            FieldKind::Number { integer, min, max } => {
                if typed.is_empty() {
                    Ok(None)
                } else if *integer {
                    integer_content(&typed, min.as_deref(), max.as_deref()).map(Some)
                } else {
                    match typed.parse::<f64>() {
                        Err(_) => Err("Enter a number.".to_owned()),
                        Ok(v) if !v.is_finite() => Err("Enter a finite number.".to_owned()),
                        Ok(v) => {
                            let lo = min.as_deref().and_then(|m| m.parse::<f64>().ok());
                            let hi = max.as_deref().and_then(|m| m.parse::<f64>().ok());
                            if lo.is_some_and(|lo| v < lo) {
                                Err(format!("Enter {} or more.", min.as_deref().unwrap_or("")))
                            } else if hi.is_some_and(|hi| v > hi) {
                                Err(format!("Enter {} or less.", max.as_deref().unwrap_or("")))
                            } else {
                                Ok(Some((json!(v), typed.clone())))
                            }
                        }
                    }
                }
            }
            FieldKind::Bool => {
                let on = matches!(picked, Some(FieldValue::Bool(true)));
                Ok(Some((Value::Bool(on), if on { "Yes" } else { "No" }.to_owned())))
            }
            FieldKind::Choice { options } => match picked {
                Some(FieldValue::Text(v)) if options.iter().any(|o| &o.value == v) => {
                    let label = options.iter().find(|o| &o.value == v).map_or(v.clone(), |o| o.label.clone());
                    Ok(Some((Value::String(v.clone()), label)))
                }
                Some(FieldValue::Text(v)) if f.open && !v.trim().is_empty() => {
                    Ok(Some((Value::String(v.clone()), v.clone())))
                }
                _ => Ok(None),
            },
            FieldKind::Multi { options, min, max } => {
                let picks: &[String] = if let Some(FieldValue::List(l)) = picked { l } else { &[] };
                let known = |v: &String| options.iter().any(|o| &o.value == v);
                let own = picks.iter().filter(|v| f.open && !v.trim().is_empty() && !known(v));
                let list: Vec<String> =
                    options.iter().map(|o| &o.value).filter(|v| picks.contains(v)).chain(own).cloned().collect();
                let n = list.len() as u32;
                if !list.is_empty() && min.is_some_and(|m| n < m) {
                    Err(format!("Pick at least {}.", min.unwrap_or(0)))
                } else if max.is_some_and(|m| n > m) {
                    Err(format!("Pick at most {}.", max.unwrap_or(0)))
                } else if list.is_empty() {
                    Ok(None)
                } else {
                    let labels: Vec<&str> = list
                        .iter()
                        .map(|v| options.iter().find(|o| &o.value == v).map_or(v, |o| &o.label).as_str())
                        .collect();
                    Ok(Some((json!(list), labels.join(", "))))
                }
            }
        };
        match result {
            Err(e) => {
                errors.insert(f.key.clone(), e);
            }
            Ok(None) if f.required => {
                let what = match f.kind {
                    FieldKind::Choice { .. } | FieldKind::Multi { .. } => "Pick an option.",
                    _ => "Fill in this field.",
                };
                errors.insert(f.key.clone(), what.to_owned());
            }
            Ok(None) => {}
            Ok(Some((v, display))) => {
                content.insert(f.key.clone(), v);
                shown.push((f.title.clone(), if f.secret { "••••••".into() } else { display }));
            }
        }
    }
    if errors.is_empty() { Ok((Value::Object(content), shown)) } else { Err(errors) }
}

fn integer_content(typed: &str, min: Option<&str>, max: Option<&str>) -> Result<(Value, String), String> {
    let number = typed.parse::<f64>().map_err(|_| "Enter a number.".to_owned())?;
    if !number.is_finite() {
        return Err("Enter a finite number.".to_owned());
    }
    let whole = "Enter a whole number.";
    let range = "Enter a whole number within the supported range.";
    let unsigned = typed.trim_start_matches(['+', '-']);
    let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
    let (before, after) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = [before, after].concat();
    let digits = digits.trim_start_matches('0');
    let value = if digits.is_empty() {
        0
    } else {
        let exponent = exponent.parse::<i64>().map_err(|_| if exponent.starts_with('-') { whole } else { range })?;
        let scale = exponent.saturating_sub(after.len() as i64);
        let magnitude = if scale < 0 {
            let end = digits.len().checked_sub(scale.unsigned_abs() as usize).ok_or(whole)?;
            if digits[end..].bytes().any(|b| b != b'0') {
                return Err(whole.to_owned());
            }
            digits[..end].parse::<u64>().map_err(|_| range)?
        } else {
            let factor = u32::try_from(scale).ok().and_then(|n| 10_u64.checked_pow(n)).ok_or(range)?;
            digits.parse::<u64>().map_err(|_| range)?.checked_mul(factor).ok_or(range)?
        };
        if typed.starts_with('-') { -i128::from(magnitude) } else { i128::from(magnitude) }
    };
    let below = |bound: &str| {
        bound
            .parse::<i128>()
            .map_or_else(|_| bound.parse::<f64>().is_ok_and(|bound| number < bound), |bound| value < bound)
    };
    let above = |bound: &str| {
        bound
            .parse::<i128>()
            .map_or_else(|_| bound.parse::<f64>().is_ok_and(|bound| number > bound), |bound| value > bound)
    };
    if let Some(min) = min.filter(|bound| below(bound)) {
        return Err(format!("Enter {min} or more."));
    }
    if let Some(max) = max.filter(|bound| above(bound)) {
        return Err(format!("Enter {max} or less."));
    }
    let value = if value < 0 { json!(i64::try_from(value).map_err(|_| range)?) } else { json!(value as u64) };
    Ok((value, typed.to_owned()))
}

fn format_problem(format: &str, v: &str) -> Option<String> {
    let ok = match format {
        "email" => v.split_once('@').is_some_and(|(a, b)| !a.is_empty() && b.contains('.') && !v.contains(' ')),
        "uri" => v.split_once("://").is_some_and(|(scheme, rest)| !scheme.is_empty() && !rest.is_empty()),
        "date" => is_date(v),
        // `get` and not `[..10]`: typed text may put a multi-byte character across byte 10.
        "date-time" => v.get(..10).is_some_and(is_date) && matches!(v.as_bytes().get(10), Some(b'T' | b't' | b' ')),
        _ => true,
    };
    (!ok).then(|| {
        match format {
            "email" => "Enter an email address.",
            "uri" => "Enter a full address, like https://example.com.",
            "date" => "Enter a date as YYYY-MM-DD.",
            _ => "Enter a date and time, like 2026-12-09T14:30:00Z.",
        }
        .to_owned()
    })
}

fn is_date(v: &str) -> bool {
    let b = v.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
        && (1..=12).contains(&v[5..7].parse::<u32>().unwrap_or(0))
        && (1..=31).contains(&v[8..10].parse::<u32>().unwrap_or(0))
}

/// A form's draft key: forms are per chat, and request ids repeat across sessions.
pub fn draft_key(thread_id: usize, request_id: &str) -> String {
    format!("{thread_id}:{request_id}")
}

// Only the non-secret fields the user edited can cross the storage boundary.
// Retain their definitions so a recycled request ID cannot silently change a value's meaning.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Edits {
    source: String,
    fields: Vec<(FormField, FieldValue)>,
}

pub(crate) type SavedForms = BTreeMap<String, Edits>;

impl Edits {
    fn capture(source: &str, fields: &[FormField], draft: &FormDraft) -> Option<Self> {
        let fields: Vec<_> = fields
            .iter()
            .filter(|f| !f.secret)
            .filter_map(|f| {
                let value = match draft.texts.get(&f.key) {
                    Some(edit) => FieldValue::Text(edit.text.clone()),
                    None => draft.values.get(&f.key)?.clone(),
                };
                (f.default.as_ref() != Some(&value)).then(|| (f.clone(), value))
            })
            .collect();
        (!fields.is_empty()).then(|| Self { source: source.into(), fields })
    }

    fn matches(&self, source: &str, fields: &[FormField]) -> bool {
        self.source == source && self.fields.iter().all(|(f, _)| !f.secret && fields.contains(f))
    }

    pub(super) fn resume(self, source: &str, fields: &[FormField]) -> Option<FormDraft> {
        if !self.matches(source, fields) {
            return None;
        }
        let mut draft = FormDraft::default();
        for (f, value) in self.fields {
            match value {
                FieldValue::Text(text) if matches!(f.kind, FieldKind::Text { .. } | FieldKind::Number { .. }) => {
                    draft.texts.insert(f.key, TextEdit::new(text));
                }
                value => {
                    draft.values.insert(f.key, value);
                }
            }
        }
        Some(draft)
    }

    fn display(self) -> Vec<(String, String)> {
        self.fields
            .into_iter()
            .filter_map(|(f, value)| {
                let text = match value {
                    FieldValue::Text(text) => text,
                    FieldValue::Bool(on) => if on { "Yes" } else { "No" }.into(),
                    FieldValue::List(list) => list.join(", "),
                };
                (!text.is_empty()).then_some((f.title, text))
            })
            .collect()
    }
}

pub(crate) fn snapshot(t: &crate::thread::Thread, drafts: &HashMap<String, FormDraft>) -> SavedForms {
    let mut saved = t.remote.as_ref().map(|r| r.forms.clone()).unwrap_or_default();
    if drafts.is_empty() {
        return saved;
    }
    let prefix = format!("{}:", t.id);
    if !drafts.keys().any(|key| key.starts_with(&prefix)) {
        return saved;
    }
    for item in &t.items {
        let Item::Form { source, fields, request_id, state: FormState::Pending, .. } = item else { continue };
        if let Some(draft) = drafts.get(&draft_key(t.id, request_id))
            && let Some(edits) = Edits::capture(source, fields, draft)
        {
            saved.insert(request_id.clone(), edits);
        }
    }
    saved
}

pub(crate) fn recover(t: &mut crate::thread::Thread, saved: SavedForms) {
    if let Some(run) = &mut t.remote {
        run.forms = saved;
        return;
    }
    expire(t, saved);
}

fn expire(t: &mut crate::thread::Thread, mut saved: SavedForms) {
    let mut changed = false;
    for item in t.items.iter_mut().rev() {
        let Item::Form { source, fields, request_id, state, answers, .. } = item else { continue };
        if *state != FormState::Pending {
            continue;
        }
        if let Some(edits) = saved.remove(request_id).filter(|d| d.matches(source, fields)) {
            *answers = edits.display();
        }
        *state = FormState::Expired;
        changed = true;
    }
    if changed {
        t.touch();
    }
}

pub(super) fn release(t: &mut crate::thread::Thread, drafts: &mut HashMap<String, FormDraft>, reconnect: bool) {
    if drafts.is_empty() {
        return;
    }
    let prefix = format!("{}:", t.id);
    if !drafts.keys().any(|key| key.starts_with(&prefix)) {
        return;
    }
    let saved = snapshot(t, drafts);
    drafts.retain(|key, _| !key.starts_with(&prefix));
    if reconnect {
        recover(t, saved);
    } else {
        expire(t, saved);
    }
}

impl Molly {
    pub(crate) fn retire_form_drafts(&mut self) {
        for t in &mut self.threads {
            recover(t, snapshot(t, &self.form_drafts));
        }
        self.form_drafts.clear();
    }

    pub(crate) fn pending_form(&self, thread_id: usize, request_id: &str) -> Option<&Item> {
        self.threads
            .iter()
            .find(|t| t.id == thread_id)?
            .items
            .iter()
            .rev()
            .find(|i| matches!(i, Item::Form { request_id: r, state: FormState::Pending, .. } if r == request_id))
    }

    /// The text box for field `field` of a form, made on first use from the field's default.
    /// A secret field's box masks what's typed.
    pub fn form_text(&mut self, thread_id: usize, request_id: &str, field: &str) -> Option<&mut TextEdit> {
        let (default, secret) = match self.pending_form(thread_id, request_id) {
            Some(Item::Form { fields, .. }) => fields.iter().find(|f| f.key == field).map(|f| {
                let default = match &f.default {
                    Some(FieldValue::Text(t)) => t.clone(),
                    _ => String::new(),
                };
                (default, f.secret)
            }),
            _ => None,
        }?;
        let draft = self.form_drafts.entry(draft_key(thread_id, request_id)).or_default();
        draft.errors.remove(field);
        Some(draft.texts.entry(field.to_owned()).or_insert_with(|| {
            let mut edit = TextEdit::new(default);
            if secret {
                edit.set_secure(true);
            }
            edit
        }))
    }

    pub fn set_form_value(&mut self, thread_id: usize, request_id: &str, field: &str, value: FieldValue) {
        let draft = self.form_drafts.entry(draft_key(thread_id, request_id)).or_default();
        draft.errors.remove(field);
        draft.values.insert(field.to_owned(), value);
    }

    /// Adds or removes `option` from a multi-pick field.
    pub fn toggle_form_option(&mut self, thread_id: usize, request_id: &str, field: &str, option: &str) {
        let default = match self.pending_form(thread_id, request_id) {
            Some(Item::Form { fields, .. }) => fields.iter().find(|f| f.key == field).and_then(|f| f.default.clone()),
            _ => None,
        };
        let draft = self.form_drafts.entry(draft_key(thread_id, request_id)).or_default();
        draft.errors.remove(field);
        let entry =
            draft.values.entry(field.to_owned()).or_insert_with(|| default.unwrap_or(FieldValue::List(Vec::new())));
        if let FieldValue::List(list) = entry {
            if let Some(at) = list.iter().position(|v| v == option) {
                list.remove(at);
            } else {
                list.push(option.to_owned());
            }
        }
    }

    /// Sends the filled-in form, or marks the fields that need fixing.
    pub fn submit_form(&mut self, thread_id: usize, request_id: &str) {
        let Some(Item::Form { fields, source, .. }) = self.pending_form(thread_id, request_id) else {
            return;
        };
        let source = source.clone();
        let fields = fields.clone();
        let key = draft_key(thread_id, request_id);
        let draft = self.form_drafts.remove(&key).unwrap_or_default();
        match form_content(&fields, &draft) {
            Ok((content, shown)) => {
                let run = self.threads.iter_mut().find(|t| t.id == thread_id).and_then(|t| t.remote.as_mut());
                if let Some(run) = run
                    && let Some(edits) = Edits::capture(&source, &fields, &draft)
                {
                    run.forms.insert(request_id.to_owned(), edits);
                }
                self.finish_form(
                    thread_id,
                    request_id,
                    json!({ "action": "accept", "content": content }),
                    FormState::Sent,
                    shown,
                );
            }
            Err(errors) => {
                self.form_drafts.insert(key, FormDraft { errors, ..draft });
            }
        }
    }

    pub fn decline_form(&mut self, thread_id: usize, request_id: &str) {
        if self.pending_form(thread_id, request_id).is_none() {
            return;
        }
        self.form_drafts.remove(&draft_key(thread_id, request_id));
        self.finish_form(thread_id, request_id, json!({ "action": "decline" }), FormState::Declined, Vec::new());
    }

    /// A page form: opening the page is the answer; the requester hears when it's done.
    pub fn open_form_page(&mut self, thread_id: usize, request_id: &str, tx: &mut rune::Tx) {
        let Some(Item::Form { url: Some(url), .. }) = self.pending_form(thread_id, request_id) else {
            return;
        };
        let url = url.clone();
        if !(url.starts_with("https://") || url.starts_with("http://")) || tx.open_url(&url).is_err() {
            if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
                t.notice("Couldn’t open the page. Check the address or decline the request.", true);
            }
            return;
        }
        self.finish_form(thread_id, request_id, json!({ "action": "accept" }), FormState::Sent, Vec::new());
    }

    fn finish_form(
        &mut self,
        thread_id: usize,
        request_id: &str,
        reply: Value,
        done: FormState,
        shown: Vec<(String, String)>,
    ) {
        let delivered = self.agents.send(thread_id, Cmd::Form { request_id: request_id.to_owned(), reply });
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            t.only_its_task = false;
            for item in t.items.iter_mut().rev() {
                if let Item::Form { request_id: r, state, answers, .. } = item
                    && r == request_id
                    && *state == FormState::Pending
                {
                    *state = match (delivered, t.remote.is_some()) {
                        (false, _) => FormState::Expired,
                        (true, true) => FormState::Sending,
                        (true, false) => done,
                    };
                    *answers = shown;
                    break;
                }
            }
            t.touch();
        }
        self.refresh_thread_status(thread_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ebe4084. Reusing a form ID cannot carry edits to another source or changed field.
    proptest::proptest! {
        #[test]
        fn recovered_edits_belong_only_to_unchanged_public_fields(
            flags in proptest::collection::vec(proptest::bool::ANY, 1..24)
        ) {
            let mut props = serde_json::Map::new();
            let mut draft = FormDraft::default();
            for (i, secret) in flags.iter().enumerate() {
                let key = format!("field{i}");
                props.insert(key.clone(), json!({"type":"string","writeOnly":secret}));
                let value = if *secret { "private-value" } else { "public-value" };
                draft.texts.insert(key, TextEdit::new(value));
            }
            let mut fields = form_fields(&json!({"properties":props}));
            let saved = Edits::capture("one", &fields, &draft);
            let encoded = serde_json::to_string(&saved).unwrap();
            assert!(!encoded.contains("private-value"));
            assert_eq!(saved.is_some(), flags.contains(&false));
            if let Some(edits) = serde_json::from_str::<Option<Edits>>(&encoded).unwrap() {
                fields.reverse();
                assert!(edits.clone().resume("two", &fields).is_none());
                let restored = edits.clone().resume("one", &fields).unwrap();
                for field in &fields {
                    assert_eq!(restored.texts.contains_key(&field.key), !field.secret);
                }
                fields.iter_mut().find(|f| !f.secret).unwrap().secret = true;
                assert!(edits.resume("one", &fields).is_none());
            }
        }
    }

    #[test]
    fn schemas_become_fields_and_drafts_become_the_reply() {
        let schema = json!({
            "type": "object",
            "properties": {
                "repo_name": { "type": "string", "minLength": 2 },
                "email": { "type": "string", "format": "email", "title": "Email" },
                "count": { "type": "integer", "minimum": 1, "maximum": 5 },
                "private": { "type": "boolean", "default": true },
                "tier": { "type": "string", "oneOf": [{ "const": "free", "title": "Free" }, { "const": "pro", "title": "Pro" }] },
                "color": { "type": "string", "enum": ["r", "g"], "enumNames": ["Red", "Green"] },
                "tags": { "type": "array", "items": { "type": "string", "enum": ["a", "b", "c"] }, "maxItems": 2 },
            },
            "required": ["repo_name", "tier"],
        });
        let fields = form_fields(&schema);
        let titles: Vec<&str> = fields.iter().map(|f| f.title.as_str()).collect();
        assert_eq!(titles, ["Repo name", "Email", "Count", "Private", "Tier", "Color", "Tags"]);
        assert!(matches!(&fields[5].kind, FieldKind::Choice { options } if options[1].label == "Green"));

        let mut draft = FormDraft::default();
        let errors = form_content(&fields, &draft).unwrap_err();
        assert_eq!(errors["repo_name"], "Fill in this field.");
        assert_eq!(errors["tier"], "Pick an option.");

        let text = |s: &str| TextEdit::new(s.to_owned());
        draft.texts.insert("repo_name".into(), text("x"));
        draft.texts.insert("email".into(), text("nope"));
        draft.texts.insert("count".into(), text("2.5"));
        draft.values.insert("tags".into(), FieldValue::List(vec!["a".into(), "b".into(), "c".into()]));
        let errors = form_content(&fields, &draft).unwrap_err();
        assert_eq!(errors["repo_name"], "Use at least 2 characters.");
        assert_eq!(errors["email"], "Enter an email address.");
        assert_eq!(errors["count"], "Enter a whole number.");
        assert_eq!(errors["tags"], "Pick at most 2.");

        draft.texts.insert("repo_name".into(), text("molly"));
        draft.texts.insert("email".into(), text("me@example.com"));
        draft.texts.insert("count".into(), text("3"));
        draft.values.insert("tier".into(), FieldValue::Text("pro".into()));
        draft.values.insert("tags".into(), FieldValue::List(vec!["b".into()]));
        let (content, shown) = form_content(&fields, &draft).unwrap();
        assert_eq!(
            content,
            json!({ "repo_name": "molly", "email": "me@example.com", "count": 3, "private": true, "tier": "pro", "tags": ["b"] })
        );
        assert!(shown.contains(&("Tier".to_owned(), "Pro".to_owned())));
    }

    #[test]
    fn whole_number_form_fields_do_not_round_or_saturate() {
        let fields = form_fields(&json!({"properties": {"count": {"type": "integer"}}}));
        let mut draft = FormDraft::default();
        for (typed, expected) in [
            ("9007199254740993", json!(9007199254740993_i64)),
            ("18446744073709551615", json!(u64::MAX)),
            ("-9223372036854775808", json!(i64::MIN)),
            ("3.0", json!(3)),
            ("9.007199254740993e15", json!(9007199254740993_i64)),
        ] {
            draft.texts.insert("count".into(), TextEdit::new(typed.to_owned()));
            assert_eq!(form_content(&fields, &draft).unwrap().0["count"], expected, "{typed}");
        }
        draft.texts.insert("count".into(), TextEdit::new("18446744073709551616"));
        assert!(form_content(&fields, &draft).unwrap_err().contains_key("count"));
        draft.texts.insert("count".into(), TextEdit::new("9007199254740992.5"));
        assert_eq!(form_content(&fields, &draft).unwrap_err()["count"], "Enter a whole number.");
        let bounded =
            form_fields(&json!({"properties": {"count": {"type": "integer", "maximum": 9007199254740992_i64}}}));
        draft.texts.insert("count".into(), TextEdit::new("9007199254740993"));
        assert_eq!(form_content(&bounded, &draft).unwrap_err()["count"], "Enter 9007199254740992 or less.");
    }

    #[test]
    fn secret_fields_are_masked_in_the_chat_but_sent() {
        let fields = form_fields(&json!({
            "type": "object",
            "properties": {
                "token": { "type": "string", "format": "password", "default": "nope" },
                "key": { "type": "string", "writeOnly": true },
            },
            "required": ["token"],
        }));
        assert!(fields[0].secret && fields[1].secret, "password and write-only are secrets");
        assert_eq!(fields[0].default, None, "a secret is never pre-filled");
        let mut draft = FormDraft::default();
        let mut edit = TextEdit::new("hunter2".to_owned());
        edit.set_secure(true);
        draft.texts.insert("token".into(), edit);
        let (content, shown) = form_content(&fields, &draft).unwrap();
        assert_eq!(content["token"], "hunter2", "the agent gets the value");
        assert_eq!(shown, vec![("Token".to_owned(), "••••••".to_owned())], "the chat gets only a mask");
    }

    #[test]
    fn date_times_with_wide_characters_are_problems_not_panics() {
        for typed in [
            "2026-12-0\u{e9}1",
            "2026\u{2013}12\u{2013}09T10:00",
            "2026-12-\u{1F600}T10:00",
            "2026-12-09",
            "2026-12-09X10:00",
        ] {
            assert!(format_problem("date-time", typed).is_some(), "{typed}");
        }
        assert_eq!(format_problem("date-time", "2026-12-09T10:00:00Z"), None);
        assert_eq!(format_problem("date-time", "2026-12-09 10:00"), None);
        assert!(format_problem("date", "2026-12-\u{e9}").is_some());

        let fields = form_fields(&json!({
            "type": "object",
            "properties": { "when": { "type": "string", "format": "date-time" } },
        }));
        let mut draft = FormDraft::default();
        draft.texts.insert("when".into(), TextEdit::new("2026\u{2013}12\u{2013}09T10:00".to_owned()));
        let errors = form_content(&fields, &draft).unwrap_err();
        assert_eq!(errors["when"], "Enter a date and time, like 2026-12-09T14:30:00Z.");
    }
}
