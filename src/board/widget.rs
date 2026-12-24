//! Something to use on a board, made of parts Molly draws itself: an agent describes it and can
//! run nothing. Numbers come from formulas over what the person sets (`eval`).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::model::cut;

pub const MAX_PARTS: usize = 24;
/// Every option, item and bar in one widget, so it stays the size of a card.
const MAX_ROWS: usize = 100;
/// A checklist is kept as one bit an item, and an `f64` counts exactly to 53 of them.
const MAX_ITEMS: usize = 50;
const MAX_OPTIONS: usize = 12;
const MAX_BARS: usize = 12;
/// Most characters in a title, a label, an option or an item.
const MAX_LABEL: usize = 120;
const MAX_UNIT: usize = 24;
const MAX_ID: usize = 40;
const MAX_WORDS: usize = 1_000;
const MAX_PROMPT: usize = 4_000;
const MAX_FORMULA: usize = 400;
/// How far a formula can nest: each level is a step of the reader's own stack.
const MAX_DEPTH: usize = 32;
/// The furthest a slider can go either way.
const MAX_NUMBER: f64 = 1e12;
/// Most stops on a slider: past this a step is finer than the slider's own `f32` can tell.
const MAX_STOPS: f64 = 1e6;
/// A slider's most decimals: a third has no end of them.
const MAX_PLACES: usize = 9;
/// Shown where a formula has no number just now.
const NO_NUMBER: &str = "–";
const FUNCTIONS: [&str; 9] = ["min", "max", "round", "floor", "ceil", "abs", "sqrt", "if", "sum"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Widget {
    pub title: String,
    #[serde(deserialize_with = "saved_parts")]
    pub parts: Vec<Part>,
    /// What the person has set, by the part's id. A switch is 0 or 1, a choice the place of its
    /// option, a checklist one bit an item (formulas read a checklist as how many are ticked:
    /// `Widget::value`).
    #[serde(deserialize_with = "saved_values")]
    pub values: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "part", rename_all = "lowercase")]
pub enum Part {
    /// Words, with each `{id}` or `{formula}` in them filled in.
    Text {
        #[serde(default)]
        text: String,
    },
    Slider {
        id: String,
        #[serde(default)]
        label: String,
        #[serde(default, deserialize_with = "saved")]
        min: f64,
        #[serde(default, deserialize_with = "saved")]
        max: f64,
        /// 0 picks one that suits the range.
        #[serde(default, deserialize_with = "saved")]
        step: f64,
        #[serde(default, deserialize_with = "saved")]
        value: f64,
        #[serde(default)]
        unit: String,
    },
    Switch {
        id: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        on: bool,
    },
    Choice {
        id: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        options: Vec<String>,
    },
    Checklist {
        id: String,
        #[serde(default)]
        items: Vec<String>,
    },
    Number {
        #[serde(default)]
        label: String,
        #[serde(default)]
        value: String,
        #[serde(default)]
        unit: String,
    },
    Bars {
        #[serde(default)]
        label: String,
        #[serde(default)]
        bars: Vec<Bar>,
        #[serde(default)]
        unit: String,
    },
    /// Puts `prompt` in the chat box, with each `{id}` or `{formula}` filled in. Never sends it.
    Button {
        #[serde(default)]
        label: String,
        #[serde(default)]
        prompt: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bar {
    pub label: String,
    pub value: String,
}

/// A number in a saved file. JSON has no NaN and writes `null`, which must not stop the rest of
/// the workspace from opening.
fn saved<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(Option::deserialize(d)?.unwrap_or_default())
}

/// A part nothing here can draw is left out, for the same reason.
fn saved_parts<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Part>, D::Error> {
    Ok(Vec::<Value>::deserialize(d)?.into_iter().filter_map(|p| serde_json::from_value(p).ok()).collect())
}

fn saved_values<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, f64>, D::Error> {
    let all = BTreeMap::<String, Option<f64>>::deserialize(d)?;
    Ok(all.into_iter().filter_map(|(id, v)| Some((id, v?))).collect())
}

/// Where a slider can stand: every `step` from `min`, and `max` itself wherever the steps fall.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stops {
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

impl Stops {
    /// The nearest sound range to what was asked for, whatever that was.
    pub fn new(min: f64, max: f64, step: f64) -> Stops {
        let sound = |v: f64| if v.is_finite() { v.clamp(-MAX_NUMBER, MAX_NUMBER) } else { 0.0 };
        let (a, b) = (sound(min), sound(max));
        let min = a.min(b);
        let max = if a == b { min + 1.0 } else { a.max(b) };
        let span = max - min;
        let step = if step.is_finite() && step > 0.0 {
            step
        } else {
            // 20 to 200 round stops, and whole numbers between whole ends.
            let round = 10f64.powf((span / 20.0).log10().floor());
            if span >= 3.0 && min.fract() == 0.0 && max.fract() == 0.0 { round.max(1.0) } else { round }
        };
        Stops { min, max, step: step.clamp(span / MAX_STOPS, span) }
    }

    /// How many steps there are from `min` to `max`, a shorter last one included.
    pub fn count(&self) -> f64 {
        ((self.max - self.min) / self.step - 1e-6).ceil().max(1.0)
    }

    /// The stop nearest `v`, counted from `min`.
    pub fn nearest(&self, v: f64) -> f64 {
        let v = v.clamp(self.min, self.max);
        let n = ((v - self.min) / self.step).round();
        if self.max - v < (v - (self.min + n * self.step)).abs() { self.count() } else { n.min(self.count()) }
    }

    /// The value at stop `n`, without what adding steps up leaves in the last decimals.
    pub fn at(&self, n: f64) -> f64 {
        if n >= self.count() {
            return self.max;
        }
        let whole = 10f64.powi(self.places() as i32);
        let v = self.min + n.max(0.0) * self.step;
        ((v * whole).round() / whole).clamp(self.min, self.max)
    }

    /// The decimals that tell every stop apart.
    fn places(&self) -> usize {
        (0..MAX_PLACES)
            .find(|&d| {
                [self.min, self.max, self.step].iter().all(|v| {
                    let v = v * 10f64.powi(d as i32);
                    (v - v.round()).abs() < 1e-6
                })
            })
            .unwrap_or(MAX_PLACES)
    }
}

impl Part {
    pub fn id(&self) -> Option<&str> {
        match self {
            Part::Slider { id, .. }
            | Part::Switch { id, .. }
            | Part::Choice { id, .. }
            | Part::Checklist { id, .. } => Some(id),
            Part::Text { .. } | Part::Number { .. } | Part::Bars { .. } | Part::Button { .. } => None,
        }
    }

    pub fn stops(&self) -> Option<Stops> {
        match self {
            Part::Slider { min, max, step, .. } => Some(Stops::new(*min, *max, *step)),
            _ => None,
        }
    }

    /// `v` as this part can hold it, or `None` for a part that holds nothing.
    fn sound(&self, v: f64) -> Option<f64> {
        if !v.is_finite() {
            return None;
        }
        let place = |n: usize| v.round().clamp(0.0, n.saturating_sub(1) as f64);
        match self {
            Part::Slider { .. } => self.stops().map(|s| s.at(s.nearest(v))),
            Part::Switch { .. } => Some(f64::from(u8::from(v != 0.0))),
            Part::Choice { options, .. } => Some(place(options.len())),
            Part::Checklist { items, .. } => Some((v.max(0.0) as u64 & ((1 << items.len().min(MAX_ITEMS)) - 1)) as f64),
            _ => None,
        }
    }

    /// What it holds before anyone touches it.
    fn start(&self) -> f64 {
        match self {
            Part::Slider { min, value, .. } => self.sound(*value).or_else(|| self.sound(*min)).unwrap_or(0.0),
            Part::Switch { on, .. } => f64::from(u8::from(*on)),
            _ => 0.0,
        }
    }
}

impl Widget {
    /// How an agent makes one: every part, once, in the shape `from_json` takes.
    pub const GUIDE: &str = r#"{"title":"Pricing","parts":[
{"part":"slider","id":"price","label":"Price","min":5,"max":99,"value":49,"unit":"$"},
{"part":"switch","id":"yearly"},
{"part":"choice","id":"plan","options":["Solo","Team"]},
{"part":"checklist","id":"done","items":["[x] Name","Ship"]},
{"part":"number","label":"Monthly","value":"price*if(yearly,0.8,1)","unit":"$"},
{"part":"bars","bars":[{"label":"Now","value":"price"}]},
{"part":"text","text":"{done} done"},
{"part":"button","label":"Write","prompt":"Sell at {price}"}]}
Formulas take ids, + - * / % ^, comparisons, min max round floor ceil abs sqrt sum if(test,a,b). A choice counts from 0; a checklist is how many are ticked. A button only fills the chat box."#;

    pub fn part(&self, id: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.id() == Some(id))
    }

    /// What a part holds as it's kept: `value`, but for a checklist its bits.
    fn held(&self, id: &str) -> Option<f64> {
        let part = self.part(id)?;
        Some(self.values.get(id).and_then(|v| part.sound(*v)).unwrap_or_else(|| part.start()))
    }

    /// A part's value as formulas read it: a slider's number, a switch's 0 or 1, the place of a
    /// choice's option from 0, and how many of a checklist's items are ticked.
    pub fn value(&self, id: &str) -> Option<f64> {
        let held = self.held(id)?;
        Some(if matches!(self.part(id), Some(Part::Checklist { .. })) {
            f64::from((held as u64).count_ones())
        } else {
            held
        })
    }

    /// Sets a slider, a switch or a choice, to the nearest value it can have.
    pub fn set(&mut self, id: &str, v: f64) {
        if let Some(v) = self.part(id).and_then(|p| p.sound(v)) {
            self.values.insert(id.to_owned(), v);
        }
    }

    pub fn ticked(&self, id: &str, item: usize) -> bool {
        item < MAX_ITEMS && self.held(id).is_some_and(|v| v as u64 >> item & 1 == 1)
    }

    pub fn tick(&mut self, id: &str, item: usize, on: bool) {
        let Some(held) = self.held(id).filter(|_| item < MAX_ITEMS) else { return };
        let bits = held as u64;
        self.set(id, if on { bits | 1 << item } else { bits & !(1 << item) } as f64);
    }

    /// Every part's value, for its formulas.
    pub fn numbers(&self) -> BTreeMap<String, f64> {
        self.parts.iter().filter_map(|p| Some((p.id()?.to_owned(), self.value(p.id()?)?))).collect()
    }

    /// What a part holds, in words: `$49`, `on`, an option, how many items are ticked.
    pub fn said(&self, part: &Part) -> String {
        let Some(v) = part.id().and_then(|id| self.held(id)) else { return String::new() };
        match part {
            // Always as many decimals, so the number doesn't shift about as it's dragged.
            Part::Slider { unit, .. } => written(v, part.stops().map(|s| s.places()).filter(|&p| p < MAX_PLACES), unit),
            Part::Switch { .. } => if v == 0.0 { "off" } else { "on" }.into(),
            Part::Choice { options, .. } => options.get(v as usize).cloned().unwrap_or_default(),
            Part::Checklist { .. } => (v as u64).count_ones().to_string(),
            _ => String::new(),
        }
    }

    /// What it says now, a line a part: for screen readers, Copy, and the agent. Buttons aren't
    /// something it says.
    pub fn plain(&self) -> String {
        let numbers = self.numbers();
        let named = |label: &str, said: String| if label.is_empty() { said } else { format!("{label}: {said}") };
        let mut lines = vec![self.title.clone()];
        for p in &self.parts {
            match p {
                Part::Text { text } => lines.push(fill(text, self)),
                Part::Slider { label, .. } | Part::Switch { label, .. } | Part::Choice { label, .. } => {
                    lines.push(named(label, self.said(p)))
                }
                Part::Checklist { id, items } => lines.extend(
                    items
                        .iter()
                        .enumerate()
                        .map(|(i, item)| format!("[{}] {item}", if self.ticked(id, i) { 'x' } else { ' ' })),
                ),
                Part::Number { label, value, unit } => lines.push(named(label, shown(value, unit, &numbers))),
                Part::Bars { label, bars, unit } => lines.push(named(
                    label,
                    bars.iter()
                        .map(|b| format!("{} {}", b.label, shown(&b.value, unit, &numbers)).trim().to_owned())
                        .collect::<Vec<_>>()
                        .join(", "),
                )),
                Part::Button { .. } => {}
            }
        }
        lines.retain(|l| !l.trim().is_empty());
        lines.join("\n")
    }

    /// Takes over what the person had set in `old`, the widget this one replaces, unless this one
    /// says otherwise. Ticks and choices follow their words, which may have moved.
    pub fn keep(&mut self, old: &Widget) {
        for i in 0..self.parts.len() {
            let Some(id) = self.parts[i].id().map(str::to_owned) else { continue };
            if self.values.contains_key(&id) || !old.values.contains_key(&id) {
                continue;
            }
            match (&self.parts[i], old.part(&id)) {
                (Part::Checklist { items, .. }, Some(Part::Checklist { items: was, .. })) => {
                    let still: Vec<usize> = (0..items.len())
                        .filter(|&i| was.iter().position(|w| *w == items[i]).is_some_and(|at| old.ticked(&id, at)))
                        .collect();
                    for i in still {
                        self.tick(&id, i, true);
                    }
                }
                (Part::Choice { options, .. }, Some(was @ Part::Choice { .. })) => {
                    let said = old.said(was);
                    if let Some(at) = options.iter().position(|o| *o == said) {
                        self.set(&id, at as f64);
                    }
                }
                (Part::Slider { .. }, Some(Part::Slider { .. })) | (Part::Switch { .. }, Some(Part::Switch { .. })) => {
                    self.set(&id, old.held(&id).unwrap_or(0.0))
                }
                _ => {}
            }
        }
    }

    /// Leaves only what can be drawn, saved and evaluated.
    pub fn tidy(&mut self) {
        line(&mut self.title, MAX_LABEL);
        for p in &mut self.parts {
            if let Part::Slider { id, .. }
            | Part::Switch { id, .. }
            | Part::Choice { id, .. }
            | Part::Checklist { id, .. } = p
            {
                cut(id, MAX_ID);
            }
        }
        // The first of two parts with one id is the one its value belongs to.
        let mut ids = BTreeSet::new();
        self.parts.retain(|p| p.id().is_none_or(|id| ids.insert(id.to_owned())));
        self.parts.truncate(MAX_PARTS);
        let mut room = MAX_ROWS;
        for p in &mut self.parts {
            match p {
                Part::Text { text } => cut(text, MAX_WORDS),
                Part::Slider { label, min, max, step, value, unit, .. } => {
                    line(label, MAX_LABEL);
                    line(unit, MAX_UNIT);
                    let s = Stops::new(*min, *max, *step);
                    (*min, *max) = (s.min, s.max);
                    // A step nobody chose stays that way, so it still suits a range that changes.
                    *step = if step.is_finite() && *step > 0.0 { s.step } else { 0.0 };
                    *value = if value.is_finite() { s.at(s.nearest(*value)) } else { s.min };
                }
                Part::Switch { label, .. } => line(label, MAX_LABEL),
                Part::Choice { label, options, .. } => {
                    line(label, MAX_LABEL);
                    rows(options, MAX_OPTIONS, &mut room);
                }
                Part::Checklist { items, .. } => rows(items, MAX_ITEMS, &mut room),
                Part::Number { label, value, unit } => {
                    line(label, MAX_LABEL);
                    line(unit, MAX_UNIT);
                    cut(value, MAX_FORMULA);
                }
                Part::Bars { label, bars, unit } => {
                    line(label, MAX_LABEL);
                    line(unit, MAX_UNIT);
                    bars.truncate(MAX_BARS.min(room));
                    room -= bars.len();
                    for b in bars {
                        line(&mut b.label, MAX_LABEL);
                        cut(&mut b.value, MAX_FORMULA);
                    }
                }
                Part::Button { label, prompt } => {
                    line(label, MAX_LABEL);
                    cut(prompt, MAX_PROMPT);
                }
            }
        }
        self.parts.retain(|p| match p {
            Part::Text { text } => !text.trim().is_empty(),
            Part::Choice { options, .. } => !options.is_empty(),
            Part::Checklist { items, .. } => !items.is_empty(),
            Part::Bars { bars, .. } => !bars.is_empty(),
            Part::Button { label, .. } => !label.is_empty(),
            Part::Slider { .. } | Part::Switch { .. } | Part::Number { .. } => true,
        });
        for (id, v) in std::mem::take(&mut self.values) {
            self.set(&id, v);
        }
    }

    /// Reads what an agent sent. Whatever can be guessed is; for the rest, the error says which
    /// part is wrong and what to write instead.
    pub fn from_json(v: &Value) -> Result<Widget, String> {
        // Some agents send a nested object as the text of one.
        let read;
        let v = match v.as_str() {
            Some(text) => {
                read = serde_json::from_str::<Value>(text).map_err(|e| format!("That isn't JSON: {e}."))?;
                &read
            }
            None => v,
        };
        let Some(parts) = v.get("parts").unwrap_or(v).as_array().filter(|p| !p.is_empty()) else {
            return Err(r#"It needs "parts": a list like [{"part":"text","text":"Hello"}]."#.into());
        };
        if parts.len() > MAX_PARTS {
            return Err(format!("At most {MAX_PARTS} parts; this has {}.", parts.len()));
        }
        let mut w = Widget { title: v.get("title").and_then(scalar).unwrap_or_default(), ..Widget::default() };
        let long = w.title.chars().count();
        if long > MAX_LABEL {
            return Err(format!("The title is {long} characters; at most {MAX_LABEL}."));
        }
        let mut ids: BTreeMap<String, usize> = BTreeMap::new();
        let mut rows = 0;
        for (i, given) in parts.iter().enumerate() {
            let part = Given::new(i + 1, given)?.read(&mut ids, &mut w.values)?;
            rows += match &part {
                Part::Choice { options: list, .. } | Part::Checklist { items: list, .. } => list.len(),
                Part::Bars { bars, .. } => bars.len(),
                _ => 0,
            };
            w.parts.push(part);
        }
        if rows > MAX_ROWS {
            return Err(format!("At most {MAX_ROWS} options, items and bars in all; this has {rows}."));
        }
        w.check()?;
        w.tidy();
        Ok(w)
    }

    /// Whether every formula can be worked out, and what's wrong with the first that can't.
    fn check(&self) -> Result<(), String> {
        let numbers = self.numbers();
        for (i, p) in self.parts.iter().enumerate() {
            let at = |what: &str| format!("Part {} ({}): {what}", i + 1, p.name());
            let formula = |f: &str| {
                eval_open(f, &numbers).map(|_| ()).map_err(|e| at(&format!("“{f}” can't be worked out: {e}.")))
            };
            match p {
                Part::Number { value, .. } => formula(value)?,
                Part::Bars { bars, .. } => {
                    for b in bars {
                        formula(&b.value)?;
                    }
                }
                Part::Text { text: words } | Part::Button { prompt: words, .. } => {
                    for slot in pieces(words).filter_map(Result::err) {
                        if let Err(Fault::Unknown(e)) = read(slot, &numbers) {
                            return Err(at(&format!("“{{{slot}}}” can't be filled in: {e}.")));
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl Part {
    /// What agents call it.
    fn name(&self) -> &'static str {
        match self {
            Part::Text { .. } => "text",
            Part::Slider { .. } => "slider",
            Part::Switch { .. } => "switch",
            Part::Choice { .. } => "choice",
            Part::Checklist { .. } => "checklist",
            Part::Number { .. } => "number",
            Part::Bars { .. } => "bars",
            Part::Button { .. } => "button",
        }
    }
}

/// `text` on one line, `max` characters long at most.
fn line(text: &mut String, max: usize) {
    if text.trim() != text || text.contains(char::is_control) || text.contains("  ") {
        *text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    cut(text, max);
    text.truncate(text.trim_end().len());
}

/// Keeps the first lines of `list` that say something, while there's `room` for them.
fn rows(list: &mut Vec<String>, max: usize, room: &mut usize) {
    for l in list.iter_mut() {
        line(l, MAX_LABEL);
    }
    list.retain(|l| !l.is_empty());
    list.truncate(max.min(*room));
    *room -= list.len();
}

// ── What an agent sends ──

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// One part as an agent sent it, and what to call it in an error.
struct Given<'a> {
    n: usize,
    at: String,
    name: String,
    map: &'a Map<String, Value>,
}

impl<'a> Given<'a> {
    fn new(n: usize, v: &'a Value) -> Result<Given<'a>, String> {
        let map = v
            .as_object()
            .ok_or_else(|| format!(r#"Part {n} isn't an object like {{"part":"text","text":"Hello"}}."#))?;
        let name = map.get("part").or_else(|| map.get("type")).and_then(scalar).unwrap_or_default().to_lowercase();
        Ok(Given { n, at: if name.is_empty() { format!("Part {n}") } else { format!("Part {n} ({name})") }, name, map })
    }

    fn wrong<T>(&self, what: impl std::fmt::Display) -> Result<T, String> {
        Err(format!("{}: {what}.", self.at))
    }

    fn text(&self, field: &str, max: usize) -> Result<String, String> {
        let text = self.map.get(field).and_then(scalar).unwrap_or_default();
        self.fits(field, text, max)
    }

    fn fits(&self, field: &str, text: String, max: usize) -> Result<String, String> {
        let long = text.chars().count();
        if long > max {
            return self.wrong(format!(r#""{field}" is {long} characters; at most {max}"#));
        }
        Ok(text)
    }

    /// Text the part is nothing without.
    fn needed(&self, field: &str, max: usize, like: &str) -> Result<String, String> {
        let text = self.text(field, max)?;
        if text.is_empty() { self.wrong(format!(r#"it needs "{field}", like {like}"#)) } else { Ok(text) }
    }

    fn number(&self, field: &str) -> Result<Option<f64>, String> {
        let Some(given) = self.map.get(field).filter(|v| !v.is_null()) else { return Ok(None) };
        let read = given.as_f64().or_else(|| {
            scalar(given)?.replace([',', '_'], "").trim_start_matches('$').trim_end_matches('%').parse().ok()
        });
        match read.filter(|v: &f64| v.is_finite()) {
            Some(v) if v.abs() <= MAX_NUMBER => Ok(Some(v)),
            Some(_) => self.wrong(format!(r#""{field}" is {given}; at most {MAX_NUMBER}"#)),
            None => self.wrong(format!(r#""{field}" is {given}; it has to be a number"#)),
        }
    }

    fn list(&self, field: &str, max: usize, like: &str) -> Result<&'a [Value], String> {
        match self.map.get(field).and_then(Value::as_array) {
            Some(list) if list.len() > max => {
                self.wrong(format!(r#"at most {max} in "{field}"; this has {}"#, list.len()))
            }
            Some(list) if !list.is_empty() => Ok(list),
            _ => self.wrong(format!(r#"it needs "{field}", like {like}"#)),
        }
    }

    /// A list of words, none of them blank.
    fn words(&self, field: &str, max: usize, like: &str) -> Result<Vec<String>, String> {
        self.list(field, max, like)?
            .iter()
            .map(|v| match scalar(v) {
                Some(t) if !t.is_empty() => self.fits(field, t, MAX_LABEL),
                _ => self.wrong(format!(r#""{field}" is a list of words, like {like}"#)),
            })
            .collect()
    }

    /// The part's own id, or one made from its label when none was given.
    fn id(&self, label: &str, ids: &mut BTreeMap<String, usize>) -> Result<String, String> {
        let id = self.map.get("id").and_then(scalar).unwrap_or_default();
        let usable = |id: &str| {
            id.len() <= MAX_ID
                && id.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        if !id.is_empty() {
            if !usable(&id) {
                return self.wrong(format!(
                    "the id “{id}” can't go in a formula; use letters, digits and _, starting with a letter"
                ));
            }
            if FUNCTIONS.contains(&id.as_str()) {
                return self.wrong(format!("“{id}” is a function in formulas; call it something like “{id}_value”"));
            }
            if let Some(first) = ids.get(&id) {
                return self.wrong(format!("the id “{id}” is part {first}'s already; give each its own"));
            }
            ids.insert(id.clone(), self.n);
            return Ok(id);
        }
        let words: String =
            label.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' }).collect();
        let mut base = words.split_whitespace().collect::<Vec<_>>().join("_");
        base.truncate(32);
        if !usable(&base) {
            base = self.name.clone();
        }
        let free = (1..)
            .map(|i| if i == 1 { base.clone() } else { format!("{base}_{i}") })
            .find(|id| !ids.contains_key(id) && !FUNCTIONS.contains(&id.as_str()))
            .unwrap_or(base.clone());
        ids.insert(free.clone(), self.n);
        Ok(free)
    }

    /// The label, or the id in words for a part that came with only that.
    fn labelled(&self, label: String, id: &str) -> String {
        if !label.is_empty() || !self.map.contains_key("id") {
            return label;
        }
        let words = id.replace('_', " ");
        let words = words.trim();
        words.chars().next().map_or_else(String::new, |c| c.to_uppercase().chain(words.chars().skip(1)).collect())
    }

    fn read(&self, ids: &mut BTreeMap<String, usize>, values: &mut BTreeMap<String, f64>) -> Result<Part, String> {
        let label = self.text("label", MAX_LABEL)?;
        let unit = self.text("unit", MAX_UNIT)?;
        let part = match self.name.as_str() {
            "text" => Part::Text { text: self.needed("text", MAX_WORDS, r#""Ready when you are.""#)? },
            "slider" => {
                let (min, max) = (self.number("min")?.unwrap_or(0.0), self.number("max")?);
                let Some(max) = max else { return self.wrong(r#"it needs "max", like 100"#) };
                if min >= max {
                    return self.wrong(format!(r#""min" is {min} and "max" is {max}; min has to be the smaller"#));
                }
                let step = self.number("step")?.unwrap_or(0.0);
                if step < 0.0 {
                    return self.wrong(format!(r#""step" is {step}; it has to be more than 0"#));
                }
                let value = self.number("value")?.unwrap_or(min);
                let id = self.id(&label, ids)?;
                Part::Slider {
                    label: self.labelled(label, &id),
                    id,
                    min,
                    max,
                    step: if step > 0.0 { step } else { step_onto(min, max, value) },
                    value,
                    unit,
                }
            }
            "switch" => {
                let on = self.map.get("on").or_else(|| self.map.get("value")).and_then(scalar);
                let id = self.id(&label, ids)?;
                Part::Switch {
                    label: self.labelled(label, &id),
                    id,
                    on: on.is_some_and(|v| matches!(v.to_lowercase().as_str(), "true" | "on" | "yes" | "1")),
                }
            }
            "choice" => {
                let options = self.words("options", MAX_OPTIONS, r#"["Solo","Team"]"#)?;
                let id = self.id(&label, ids)?;
                let first = self.map.get("value").and_then(scalar);
                let first = first.and_then(|v| options.iter().position(|o| *o == v).or_else(|| v.parse().ok()));
                if let Some(at) = first.filter(|&at| at < options.len()) {
                    values.insert(id.clone(), at as f64);
                }
                Part::Choice { label: self.labelled(label, &id), id, options }
            }
            "checklist" => {
                let mut items = self.words("items", MAX_ITEMS, r#"["Write it","[x] Name it"]"#)?;
                let id = self.id("", ids)?;
                // One box drawn, ticked or not, speaks for the whole list.
                let (mut bits, mut drawn) = (0u64, false);
                for (i, item) in items.iter_mut().enumerate() {
                    let ticked = item.starts_with("[x]") || item.starts_with("[X]");
                    if !ticked && !item.starts_with("[ ]") {
                        continue;
                    }
                    drawn = true;
                    bits |= u64::from(ticked) << i;
                    *item = item[3..].trim().to_owned();
                    if item.is_empty() {
                        return self.wrong(format!("item {} has no words", i + 1));
                    }
                }
                if drawn {
                    values.insert(id.clone(), bits as f64);
                }
                Part::Checklist { id, items }
            }
            "number" => Part::Number { label, value: self.needed("value", MAX_FORMULA, r#""price * seats""#)?, unit },
            "bars" => {
                const LIKE: &str = r#"[{"label":"Now","value":"price * 12"}]"#;
                let bars = self
                    .list("bars", MAX_BARS, LIKE)?
                    .iter()
                    .map(|b| {
                        let field = |f: &str| b.get(f).and_then(scalar).unwrap_or_default();
                        let value = self.fits("value", field("value"), MAX_FORMULA)?;
                        if value.is_empty() {
                            return self.wrong(format!(r#"each of "bars" needs a value, like {LIKE}"#));
                        }
                        Ok(Bar { label: self.fits("label", field("label"), MAX_LABEL)?, value })
                    })
                    .collect::<Result<_, _>>()?;
                Part::Bars { label, bars, unit }
            }
            "button" => Part::Button {
                label: self.needed("label", MAX_LABEL, r#""Write the page""#)?,
                prompt: self.needed("prompt", MAX_PROMPT, r#""Write a page that sells at {price}.""#)?,
            },
            other => {
                let what =
                    if other.is_empty() { r#"it has no "part""#.to_owned() } else { "there is no such part".into() };
                return self
                    .wrong(format!("{what}; use text, slider, switch, choice, checklist, number, bars or button"));
            }
        };
        Ok(part)
    }
}

/// The step for a slider that came without one: 0, its own, unless that would miss `value`.
fn step_onto(min: f64, max: f64, value: f64) -> f64 {
    let own = Stops::new(min, max, 0.0);
    let on = |s: &Stops| s.at(s.nearest(value)) == value.clamp(min, max);
    if on(&own) {
        return 0.0;
    }
    [10.0, 100.0, 1_000.0]
        .map(|finer| Stops::new(min, max, own.step / finer))
        .iter()
        .find(|s| on(s))
        .map_or(0.0, |s| s.step)
}

// ── Numbers in words ──

/// A formula's number with its unit, or a dash where it has none just now.
pub fn shown(formula: &str, unit: &str, numbers: &BTreeMap<String, f64>) -> String {
    eval(formula, numbers).map_or_else(|_| NO_NUMBER.into(), |v| written(v, None, unit))
}

/// A number as people write it: `$1,234.50`, `12.5%`, `1 hour`. `places` keeps that many
/// decimals; without it there are as many as say something.
fn written(v: f64, places: Option<usize>, unit: &str) -> String {
    let unit = unit.trim();
    let lead = unit.chars().next().filter(|c| "$€£¥₹₩₽₺₫฿₴₪₱₦".contains(*c)).map_or("", |c| &unit[..c.len_utf8()]);
    let size = v.abs();
    let digits = if size >= 1e15 {
        format!("{size:.2e}")
    } else {
        // Two decimals, or below 1 two figures: 0.0034 isn't 0.
        let fine = if (1e-9..1.0).contains(&size) { (1.0 - size.log10().floor()) as usize } else { 2 };
        let mut n = format!("{size:.*}", places.unwrap_or(fine));
        if places.is_none() && n.contains('.') {
            n.truncate(n.trim_end_matches('0').trim_end_matches('.').len());
        }
        // Money has cents or it has none, never one decimal.
        let point = n.find('.').unwrap_or(n.len());
        if !lead.is_empty() && n.len() - point == 2 {
            n.push('0');
        }
        for at in (1..point).rev().skip(2).step_by(3) {
            n.insert(at, ',');
        }
        n
    };
    let mut trail = unit[lead.len()..].trim().to_owned();
    // "1 hours" reads wrong.
    if digits == "1"
        && trail.len() > 3
        && trail.is_ascii()
        && trail.ends_with('s')
        && !["ss", "us", "is", "ies"].iter().any(|end| trail.ends_with(end))
    {
        trail.pop();
    }
    let close = trail.is_empty()
        || trail.starts_with(['%', '‰', '°', '×', '/', '\'', '"'])
        || matches!(trail.as_str(), "x" | "k" | "K" | "M" | "B" | "bn");
    let sign = if v < 0.0 && digits.contains(|c: char| ('1'..='9').contains(&c)) { "-" } else { "" };
    format!("{sign}{lead}{digits}{}{trail}", if close { "" } else { " " })
}

/// `words` with each `{id}` as its part says it, and each `{formula}` as a number. Braces that
/// hold neither, such as code, stay as they are.
pub fn fill(words: &str, w: &Widget) -> String {
    let numbers = w.numbers();
    pieces(words)
        .map(|piece| match piece {
            Ok(words) => words.to_owned(),
            Err(slot) => match (w.part(slot.trim()), read(slot, &numbers)) {
                (Some(part), _) => w.said(part),
                (None, Ok(Read { value, named: true })) => {
                    if value.is_finite() {
                        written(value, None, "")
                    } else {
                        NO_NUMBER.into()
                    }
                }
                _ => format!("{{{slot}}}"),
            },
        })
        .collect()
}

/// `words` in order: plain ones as `Ok`, and what's between two braces as `Err`.
fn pieces(words: &str) -> impl Iterator<Item = Result<&str, &str>> {
    let mut rest = words;
    let mut slot = None;
    std::iter::from_fn(move || {
        if let Some(slot) = slot.take() {
            return Some(Err(slot));
        }
        if rest.is_empty() {
            return None;
        }
        let mut from = 0;
        while let Some(end) = rest[from..].find('}').map(|at| from + at) {
            if let Some(start) = rest[..end].rfind('{').filter(|&start| start >= from) {
                let before = &rest[..start];
                slot = Some(&rest[start + 1..end]);
                rest = &rest[end + 1..];
                return Some(Ok(before));
            }
            from = end + 1;
        }
        Some(Ok(std::mem::take(&mut rest)))
    })
}

// ── Formulas ──

/// Works out a formula: numbers, `+ - * / % ^`, comparisons (1 or 0), the functions in
/// `FUNCTIONS`, and `values` by name. It has no loops, and its length and depth are capped. A
/// result that isn't a finite number is an error.
pub fn eval(expr: &str, values: &BTreeMap<String, f64>) -> Result<f64, String> {
    let v = eval_open(expr, values)?;
    if v.is_finite() { Ok(v) } else { Err("it has no number just now: it divides by zero, or grows too large".into()) }
}

/// `eval`, but NaN where there's no number just now: an error is a formula that never has one.
fn eval_open(expr: &str, values: &BTreeMap<String, f64>) -> Result<f64, String> {
    read(expr, values).map(|r| r.value).map_err(|e| match e {
        Fault::Unknown(e) | Fault::Shape(e) => e,
    })
}

struct Read {
    /// NaN where there's no number just now.
    value: f64,
    /// It names a part.
    named: bool,
}

enum Fault {
    /// It reads as a formula, but names something that isn't there.
    Unknown(String),
    Shape(String),
}

fn read(expr: &str, values: &BTreeMap<String, f64>) -> Result<Read, Fault> {
    if expr.chars().nth(MAX_FORMULA).is_some() {
        return Err(Fault::Shape(format!("it's longer than {MAX_FORMULA} characters")));
    }
    let mut r = Reader { rest: expr.trim_start(), values, depth: 0, named: false, unknown: None };
    let value =
        r.level(0).and_then(|v| if r.rest.is_empty() { Ok(v) } else { Err(r.stray()) }).map_err(Fault::Shape)?;
    let Some(name) = r.unknown else { return Ok(Read { value, named: r.named }) };
    let ids: Vec<&str> = values.keys().map(String::as_str).collect();
    let ids = if ids.is_empty() { "no part here has an id".into() } else { format!("the ids are {}", ids.join(", ")) };
    Err(Fault::Unknown(format!("no part is called “{name}”; {ids}")))
}

struct Reader<'a> {
    rest: &'a str,
    values: &'a BTreeMap<String, f64>,
    depth: usize,
    named: bool,
    /// The first name that isn't a part. Reading goes on past it, to tell a formula from braces
    /// that hold something else.
    unknown: Option<&'a str>,
}

/// Each sign and how tight it binds. A sign that starts with another comes before it.
const OPERATORS: [(&str, u8); 15] = [
    ("<=", 1),
    (">=", 1),
    ("==", 1),
    ("!=", 1),
    ("<", 1),
    (">", 1),
    ("=", 1),
    ("+", 2),
    ("-", 2),
    ("−", 2),
    ("**", POWER),
    ("*", 3),
    ("/", 3),
    ("%", 3),
    ("^", POWER),
];
const POWER: u8 = 4;

impl<'a> Reader<'a> {
    fn skip(&mut self, bytes: usize) {
        self.rest = self.rest[bytes..].trim_start();
    }

    fn take(&mut self, sign: &str) -> bool {
        let there = self.rest.starts_with(sign);
        if there {
            self.skip(sign.len());
        }
        there
    }

    fn stray(&self) -> String {
        let word: String = self.rest.chars().take_while(|c| c.is_alphanumeric()).take(20).collect();
        match self.rest.chars().next() {
            Some(c) => format!("“{}” can't go there", if word.is_empty() { c.to_string() } else { word }),
            None => "it stops short".into(),
        }
    }

    /// Reads everything that binds at least as tight as `least`.
    fn level(&mut self, least: u8) -> Result<f64, String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("it's nested too deep".into());
        }
        let mut a = self.operand()?;
        while let Some(&(sign, bind)) =
            OPERATORS.iter().find(|(sign, _)| self.rest.starts_with(sign)).filter(|(_, bind)| *bind >= least)
        {
            self.skip(sign.len());
            // 20% * price and 100 - 20% + 5 mean a share, not what's left of a division.
            let ends = self.rest.is_empty()
                || self.rest.starts_with(['*', '/', '%', '^', ')', ',', '<', '>', '=', '!'])
                || self.rest.starts_with("+ ")
                || self.rest.starts_with("- ");
            if sign == "%" && ends {
                return Err("% is the remainder of a division; write 20% as 0.2".into());
            }
            // 2^3^2 is 2^(3^2); everything else goes left to right.
            let b = self.level(if bind == POWER { bind } else { bind + 1 })?;
            a = apply(sign, a, b);
        }
        self.depth -= 1;
        Ok(a)
    }

    fn operand(&mut self) -> Result<f64, String> {
        // -2^2 is -(2^2), and -a*b is (-a)*b.
        if self.take("-") || self.take("−") {
            return Ok(-self.level(POWER)?);
        }
        if self.take("+") {
            return self.level(POWER);
        }
        if self.take("(") {
            let v = self.level(0)?;
            return if self.take(")") {
                Ok(v)
            } else if self.rest.is_empty() {
                Err("a ) is missing".into())
            } else {
                Err(self.stray())
            };
        }
        if self.rest.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            return self.number();
        }
        let name =
            &self.rest[..self.rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(self.rest.len())];
        if name.is_empty() {
            return Err(self.stray());
        }
        self.skip(name.len());
        if self.take("(") {
            return self.call(name);
        }
        if let Some(v) = self.values.get(name) {
            self.named = true;
            return Ok(if v.is_finite() { *v } else { f64::NAN });
        }
        if FUNCTIONS.contains(&name) {
            return Err(format!("{name} needs its numbers in ( )"));
        }
        self.unknown.get_or_insert(name);
        Ok(f64::NAN)
    }

    fn number(&mut self) -> Result<f64, String> {
        let digits = |s: &str| s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        let mut end = digits(self.rest);
        if self.rest[end..].starts_with('.') {
            end += 1 + digits(&self.rest[end + 1..]);
        }
        // 1e3, but not the start of a name.
        if let Some(e) = self.rest[end..].strip_prefix(['e', 'E']) {
            let sign = usize::from(e.starts_with(['+', '-']));
            let power = digits(&e[sign..]);
            if power > 0 {
                end += 1 + sign + power;
            }
        }
        let Ok(v) = self.rest[..end].parse::<f64>() else { return Err(self.stray()) };
        self.skip(end);
        Ok(finite(v))
    }

    /// A function's numbers, its first ( already read, and what it makes of them.
    fn call(&mut self, name: &str) -> Result<f64, String> {
        if !FUNCTIONS.contains(&name) {
            return Err(format!("there's no function “{name}”; there are {}", FUNCTIONS.join(", ")));
        }
        let mut given = Vec::new();
        if !self.take(")") {
            loop {
                given.push(self.level(0)?);
                if self.take(")") {
                    break;
                }
                if !self.take(",") {
                    return Err(if self.rest.is_empty() { "a ) is missing".into() } else { self.stray() });
                }
            }
        }
        // Only the side `if` takes has to have a number, so it can guard against dividing by zero.
        if let ("if", [test, yes, no]) = (name, given.as_slice()) {
            return Ok(if test.is_nan() {
                f64::NAN
            } else if *test != 0.0 {
                *yes
            } else {
                *no
            });
        }
        let any = given.iter().any(|v| v.is_nan());
        let v = match (name, given.as_slice()) {
            ("min", [first, rest @ ..]) => rest.iter().fold(*first, |a, b| a.min(*b)),
            ("max", [first, rest @ ..]) => rest.iter().fold(*first, |a, b| a.max(*b)),
            ("sum", [_, ..]) => given.iter().sum(),
            ("abs", [v]) => v.abs(),
            ("sqrt", [v]) => v.sqrt(),
            ("floor", [v]) => settled(*v).floor(),
            ("ceil", [v]) => settled(*v).ceil(),
            ("round", [v]) => settled(*v).round(),
            ("round", [v, places]) => {
                let tens = 10f64.powi(places.round().clamp(-12.0, 12.0) as i32);
                settled(v * tens).round() / tens
            }
            _ => {
                return Err(match name {
                    "if" => "if needs three: if(test, then, else)".into(),
                    "round" => "round takes a number, and how many decimals if you like".into(),
                    "abs" | "sqrt" | "floor" | "ceil" => format!("{name} takes one number"),
                    _ => format!("{name} needs at least one number"),
                });
            }
        };
        Ok(if any { f64::NAN } else { finite(v) })
    }
}

fn finite(v: f64) -> f64 {
    if v.is_finite() { v } else { f64::NAN }
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

/// 4.35 * 100 is 434.99999999999994, which is 435 to everyone but `floor`.
fn settled(v: f64) -> f64 {
    if same(v, v.round()) { v.round() } else { v }
}

fn apply(sign: &str, a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    let truth = |t: bool| f64::from(u8::from(t));
    finite(match sign {
        "+" => a + b,
        "-" | "−" => a - b,
        "*" => a * b,
        "/" => a / b,
        "%" => a % b,
        "^" | "**" => a.powf(b),
        "<" => truth(a < b && !same(a, b)),
        ">" => truth(a > b && !same(a, b)),
        "<=" => truth(a <= b || same(a, b)),
        ">=" => truth(a >= b || same(a, b)),
        "!=" => truth(!same(a, b)),
        _ => truth(same(a, b)),
    })
}

// ── Samples, for scenes and tests ──

fn sample(json: &str) -> Widget {
    serde_json::from_str(json).map_err(|e| e.to_string()).and_then(|v| Widget::from_json(&v)).expect("a sample reads")
}

/// Sliders and a switch over what they come to.
pub(crate) fn sample_pricing() -> Widget {
    sample(
        r#"{"title":"Pro plan pricing","parts":[
        {"part":"slider","id":"price","label":"Price a month","min":5,"max":99,"value":29,"unit":"$"},
        {"part":"slider","id":"teams","label":"Paying teams","min":0,"max":2000,"step":10,"value":420},
        {"part":"switch","id":"yearly","label":"Billed yearly, 20% off"},
        {"part":"number","label":"Revenue a year","value":"price * teams * 12 * if(yearly, 0.8, 1)","unit":"$"},
        {"part":"bars","label":"Left after costs","unit":"$","bars":[
            {"label":"Now","value":"round(price * teams * 12 * if(yearly, 0.8, 1) * 0.72)"},
            {"label":"Twice the teams","value":"round(price * teams * 24 * if(yearly, 0.8, 1) * 0.78)"}]},
        {"part":"button","label":"Write the pricing page","prompt":"Write a pricing page for the Pro plan at {price} a month, billed yearly {yearly}."}]}"#,
    )
}

/// A list to tick off, and how far along it is.
pub(crate) fn sample_launch() -> Widget {
    sample(
        r#"{"title":"Launch day","parts":[
        {"part":"checklist","id":"done","items":["[x] Sign and notarize the Mac build","[x] Write the release notes","Update the download page","Post the changelog, then answer the first replies","Watch crash reports for an hour"]},
        {"part":"text","text":"{done} of 5 done"},
        {"part":"button","label":"Draft the post","prompt":"Draft a short launch post from the release notes."},
        {"part":"button","label":"Check the build","prompt":"Check that the Mac build is signed and opens."}]}"#,
    )
}

/// Every part once, and a choice of each kind.
#[cfg(test)]
pub(crate) fn sample_every_part() -> Widget {
    sample(
        r#"{"title":"Trip to Lisbon","parts":[
        {"part":"text","text":"What a long weekend costs, for the two of you."},
        {"part":"slider","id":"nights","label":"Nights","min":1,"max":10,"value":4,"unit":"nights"},
        {"part":"choice","id":"stay","label":"Stay","options":["Hostel","Flat","Hotel"],"value":"Flat"},
        {"part":"choice","id":"travel","label":"Getting there","options":["Night train by Madrid","Direct flight in the morning","Drive, with a stop in Salamanca"]},
        {"part":"switch","id":"dinners","label":"Eat out every evening","on":true},
        {"part":"checklist","id":"packed","items":["[x] Passports","Chargers","Rain jackets"]},
        {"part":"number","label":"All in","value":"nights * (if(stay == 0, 60, if(stay == 1, 110, 190)) + if(dinners, 70, 25)) + if(travel == 1, 320, 180)","unit":"€"},
        {"part":"bars","label":"By part","unit":"€","bars":[
            {"label":"Stay","value":"nights * if(stay == 0, 60, if(stay == 1, 110, 190))"},
            {"label":"Food","value":"nights * if(dinners, 70, 25)"},
            {"label":"Travel","value":"if(travel == 1, 320, 180)"}]},
        {"part":"button","label":"Plan the days","prompt":"Plan {nights} in Lisbon, staying in a {stay}."}]}"#,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn with(values: &[(&str, f64)]) -> BTreeMap<String, f64> {
        values.iter().map(|(id, v)| ((*id).to_owned(), *v)).collect()
    }

    fn slider(id: &str, min: f64, max: f64, step: f64, value: f64, unit: &str) -> Part {
        Part::Slider { id: id.into(), label: id.into(), min, max, step, value, unit: unit.into() }
    }

    fn wrong(v: Value) -> String {
        Widget::from_json(&v).expect_err("it should be refused")
    }

    #[test]
    fn formulas_work_out() {
        let v = with(&[("price", 49.0), ("seats", 3.0), ("yearly", 1.0), ("e1", 7.0), ("_x", 2.0), ("minimum", 5.0)]);
        for (expr, want) in [
            ("1", 1.0),
            (" 1 + 2 * 3 ", 7.0),
            ("(1 + 2) * 3", 9.0),
            ("10 - 4 - 3", 3.0),
            ("24 / 4 / 2", 3.0),
            ("7 % 4", 3.0),
            ("-7 % 4", -3.0),
            ("2 ^ 3 ^ 2", 512.0),
            ("2 ** 3", 8.0),
            ("-2 ^ 2", -4.0),
            ("(-2) ^ 2", 4.0),
            ("2 ^ -1", 0.5),
            ("-2 * -3", 6.0),
            ("--2", 2.0),
            ("+2 - +1", 1.0),
            ("5−2", 3.0),
            (".5 + 1.", 1.5),
            ("1e3", 1000.0),
            ("2.5E-1", 0.25),
            ("1e1 + e1", 17.0),
            ("price * seats", 147.0),
            ("price*if(yearly,0.8,1)", 39.2),
            ("_x + minimum", 7.0),
            ("1 < 2", 1.0),
            ("2 < 2", 0.0),
            ("2 <= 2", 1.0),
            ("3 > 2", 1.0),
            ("2 >= 3", 0.0),
            ("2 == 2", 1.0),
            ("2 = 2", 1.0),
            ("2 != 2", 0.0),
            ("1 + 1 == 2", 1.0),
            ("0.1 + 0.2 == 0.3", 1.0),
            ("0.1 + 0.2 > 0.3", 0.0),
            ("min(3, 1, 2)", 1.0),
            ("max(3)", 3.0),
            ("sum(1, 2, 3)", 6.0),
            ("abs(-2)", 2.0),
            ("sqrt(9)", 3.0),
            ("floor(-1.5)", -2.0),
            ("ceil(1.2)", 2.0),
            ("round(2.5)", 3.0),
            ("round(2.71828, 1)", 2.7),
            ("round(1234, -2)", 1200.0),
            ("floor(4.35 * 100)", 435.0),
            ("ceil(0.1 * 3 * 10)", 3.0),
            ("if(1 > 2, 10, 20)", 20.0),
            ("if (seats == 3, 1, 0)", 1.0),
            ("0 ^ 0", 1.0),
        ] {
            let got = eval(expr, &v).unwrap_or_else(|e| panic!("{expr}: {e}"));
            assert!((got - want).abs() < 1e-9, "{expr} is {got}, not {want}");
        }
    }

    #[test]
    fn formulas_that_cant_be_read_say_why() {
        let v = with(&[("price", 49.0), ("seats", 3.0)]);
        for (expr, why) in [
            ("", "stops short"),
            ("   ", "stops short"),
            ("1 +", "stops short"),
            ("(1 + 2", "a ) is missing"),
            ("min(1", "a ) is missing"),
            ("1)", "“)” can't"),
            ("()", "“)” can't"),
            ("2x", "“x” can't"),
            ("price seats", "“seats” can't"),
            ("1.2.3", "“.” can't"),
            (".", "“.” can't"),
            ("price && 1", "“&” can't"),
            ("1 ? 2 : 3", "“?” can't"),
            ("“1”", "““” can't"),
            ("prce * 2", "no part is called “prce”; the ids are price, seats"),
            ("Price", "no part is called “Price”"),
            ("20%", "write 20% as 0.2"),
            ("price * 20% * 2", "write 20% as 0.2"),
            ("100 - 20% + 5", "write 20% as 0.2"),
            ("(20%)", "write 20% as 0.2"),
            ("min", "min needs its numbers in ( )"),
            ("min()", "at least one"),
            ("sum()", "at least one"),
            ("abs(1, 2)", "takes one number"),
            ("if(1, 2)", "if(test, then, else)"),
            ("round(1, 2, 3)", "how many decimals"),
            ("log(2)", "no function “log”"),
            ("system(1)", "no function “system”"),
            ("min(1,,2)", "“,” can't"),
            ("min(1,)", "“)” can't"),
        ] {
            let e = eval(expr, &v).expect_err(expr);
            assert!(e.contains(why), "{expr}: {e}");
        }
        assert!(eval("a", &BTreeMap::new()).unwrap_err().contains("no part here has an id"));
    }

    #[test]
    fn a_formula_with_no_number_is_an_error_and_never_a_nan() {
        let v = with(&[("n", 0.0), ("nan", f64::NAN), ("inf", f64::INFINITY)]);
        for expr in [
            "1 / 0",
            "1 / n",
            "0 / 0",
            "5 % 0",
            "sqrt(-1)",
            "10 ^ 999",
            "1e999",
            "-1e999",
            "(-8) ^ 0.5",
            "1e308 * 10",
            "sum(1e308, 1e308)",
            "nan",
            "inf",
            "inf - inf",
            // A missing number stays missing, whatever is done with it.
            "min(1 / 0, 5)",
            "max(5, 0 / 0)",
            "1 / 0 > 3",
            "nan == nan",
            "if(1 / 0, 1, 2)",
            "abs(0/0)",
            "round(0/0, 2)",
            "1 / (1 / 0)",
            "0 * (1 / 0)",
            "(1 / 0) ^ 0",
        ] {
            let e = eval(expr, &v).expect_err(expr);
            assert!(e.contains("no number just now"), "{expr}: {e}");
            assert_eq!(shown(expr, "$", &v), "–");
        }
        // `if` only needs the side it takes.
        assert_eq!(eval("if(n > 0, 100 / n, 0)", &v), Ok(0.0));
        assert_eq!(eval("if(n == 0, 1, 1 / n)", &v), Ok(1.0));
        assert!(eval("if(n > 0, oops, 0)", &v).unwrap_err().contains("“oops”"), "a wrong name is wrong on either side");
    }

    #[test]
    fn a_formula_cant_hang_or_run_out_of_stack() {
        let v = with(&[("a", 1.0)]);
        for (long, why) in [
            ("(".repeat(300), "too deep"),
            ("-".repeat(300), "too deep"),
            ("min(".repeat(90), "too deep"),
            ("2^".repeat(150), "too deep"),
            (format!("{}1{}", "(".repeat(40), ")".repeat(40)), "too deep"),
            ("1+".repeat(5_000), "longer than"),
            ("(".repeat(1_000_000), "longer than"),
            ("é".repeat(401), "longer than"),
        ] {
            let e = eval(&long, &v).unwrap_err();
            assert!(e.contains(why), "{}…: {e}", long.chars().take(8).collect::<String>());
        }
        assert_eq!(eval(&format!("{}1{}", "(".repeat(20), ")".repeat(20)), &v), Ok(1.0));
        assert_eq!(eval(&format!("1{}", "+1".repeat(199)), &v), Ok(200.0));
    }

    /// Whatever anyone writes, it's a finite number or an error.
    #[test]
    fn any_formula_is_a_number_or_an_error() {
        let v = with(&[("a", 1.5), ("b", -3.0), ("c", 0.0)]);
        let bits = [
            "a", "b", "c", "zz", "1", "0", ".5", "2e3", "1e308", "+", "-", "*", "/", "%", "^", "**", "(", ")", ",",
            "min(", "round(", "if(", "sqrt(", "<", ">=", "==", "!", " ", "é", "{", "–", "\0", "∞",
        ];
        let w = sample_every_part();
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut read = 0;
        for _ in 0..20_000 {
            let mut expr = String::new();
            for _ in 0..1 + seed % 9 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                expr.push_str(bits[(seed >> 20) as usize % bits.len()]);
            }
            if let Ok(n) = eval(&expr, &v) {
                assert!(n.is_finite(), "{expr} is {n}");
                read += 1;
            }
            // Neither do braces around it upset what fills them in.
            let _ = fill(&format!("a {{{expr}}} b"), &w);
        }
        assert!(read > 500, "only {read} of them read, so this says little");
    }

    #[test]
    fn numbers_read_as_people_write_them() {
        for (v, unit, want) in [
            (0.0, "", "0"),
            (-0.0, "", "0"),
            (7.0, "", "7"),
            (999.0, "", "999"),
            (1000.0, "", "1,000"),
            (1_234_567.0, "", "1,234,567"),
            (-1234.5, "", "-1,234.5"),
            (0.1 + 0.2, "", "0.3"),
            (0.1 + 0.2 - 0.3, "", "0"),
            (1.0 / 3.0, "", "0.33"),
            (2.0 / 3.0, "", "0.67"),
            (0.0034, "", "0.0034"),
            (0.05, "", "0.05"),
            (0.999, "", "1"),
            (99.999, "", "100"),
            (1.005, "", "1"),
            (49.0, "$", "$49"),
            (49.5, "$", "$49.50"),
            (49.99, "$", "$49.99"),
            (0.5, "$", "$0.50"),
            (0.0034, "$", "$0.0034"),
            (-5.0, "$", "-$5"),
            (1_234.5, "€", "€1,234.50"),
            (-0.001, "$", "-$0.001"),
            (49.0, "$/mo", "$49/mo"),
            (49.0, "$ per seat", "$49 per seat"),
            (49.0, "$k", "$49k"),
            (12.5, "%", "12.5%"),
            (3.0, "hours", "3 hours"),
            (1.0, "hours", "1 hour"),
            (-1.0, "days", "-1 day"),
            (1.0, "ms", "1 ms"),
            (1.0, "business", "1 business"),
            (1.0, "series", "1 series"),
            (2.0, "x", "2x"),
            (21.0, "°C", "21°C"),
            (5.0, " kg ", "5 kg"),
            (1e15, "", "1.00e15"),
            (1.5e300, "$", "$1.50e300"),
        ] {
            assert_eq!(written(v, None, unit), want, "{v} {unit}");
        }
        // A slider keeps its decimals as it moves.
        assert_eq!(written(2.0, Some(2), ""), "2.00");
        assert_eq!(written(12.5, Some(1), "$"), "$12.50");
        assert_eq!(written(1234.0, Some(0), "$"), "$1,234");
    }

    #[test]
    fn a_slider_stops_where_its_steps_say() {
        for (given, count, places) in [
            ((5.0, 99.0, 0.0), 94.0, 0),
            ((0.0, 1.0, 0.0), 100.0, 2),
            ((0.0, 5.0, 0.0), 5.0, 0),
            ((1.0, 10.0, 0.0), 9.0, 0),
            ((0.0, 2.0, 0.0), 20.0, 1),
            ((0.5, 5.0, 0.0), 45.0, 1),
            ((0.0, 1e6, 0.0), 100.0, 0),
            ((0.0, 100.0, 25.0), 4.0, 0),
            ((5.0, 99.0, 10.0), 10.0, 0),
            ((0.0, 1.0, 0.1), 10.0, 1),
            ((0.0, 9.99, 1.0), 10.0, 2),
            ((0.0, 10.0, 50.0), 1.0, 0),
            ((0.0, 1e12, 1.0), 1e6, 0),
            ((1e9, 1e9 + 100.0, 1.0), 100.0, 0),
            ((-1.0, 1.0, 0.5), 4.0, 1),
            // Nonsense comes out as something that can be drawn.
            ((9.0, 1.0, 1.0), 8.0, 0),
            ((3.0, 3.0, 1.0), 1.0, 0),
            ((f64::NAN, f64::NAN, f64::NAN), 100.0, 2),
            ((f64::NEG_INFINITY, f64::INFINITY, -4.0), 100.0, 2),
        ] {
            let s = Stops::new(given.0, given.1, given.2);
            assert!(
                s.min < s.max && s.step > 0.0 && [s.min, s.max, s.step].iter().all(|v| v.is_finite()),
                "{given:?}: {s:?}"
            );
            assert_eq!((s.count(), s.places()), (count, places), "{given:?}: {s:?}");
            assert_eq!((s.at(0.0), s.at(s.count())), (s.min, s.max), "{given:?}: both ends can be reached");
            for n in 0..=(s.count() as usize).min(1_000) {
                assert_eq!(s.nearest(s.at(n as f64)), n as f64, "{given:?}: stop {n} is itself");
            }
        }
        let s = Stops::new(0.0, 1.0, 0.1);
        assert_eq!(s.at(3.0), 0.3, "no dust from adding tenths");
        let s = Stops::new(5.0, 99.0, 10.0);
        assert_eq!(
            [94.0, 96.0, 97.5, 98.0, 200.0, -7.0].map(|v| s.at(s.nearest(v))),
            [95.0, 95.0, 99.0, 99.0, 99.0, 5.0]
        );
    }

    #[test]
    fn parts_have_values_before_anyone_touches_them() {
        let w = Widget {
            parts: vec![
                slider("a", 0.0, 100.0, 5.0, 52.0, ""),
                slider("b", 10.0, 20.0, 0.0, 0.0, ""),
                slider("c", 1.0, 2.0, 0.0, f64::NAN, ""),
                Part::Switch { id: "on".into(), label: String::new(), on: true },
                Part::Switch { id: "off".into(), label: String::new(), on: false },
                Part::Choice { id: "pick".into(), label: String::new(), options: vec!["One".into(), "Two".into()] },
                Part::Checklist { id: "list".into(), items: vec!["x".into(), "y".into()] },
            ],
            ..Widget::default()
        };
        assert_eq!(
            ["a", "b", "c", "on", "off", "pick", "list"].map(|id| w.value(id)),
            [50.0, 10.0, 1.0, 1.0, 0.0, 0.0, 0.0].map(Some)
        );
        assert_eq!(w.value("nobody"), None);
        assert_eq!(w.numbers().len(), 7);
    }

    #[test]
    fn values_land_on_what_a_part_can_have() {
        let mut w = sample_every_part();
        for (id, set, want) in [
            ("nights", 7.4, 7.0),
            ("nights", 99.0, 10.0),
            ("nights", -4.0, 1.0),
            ("stay", 1.0, 1.0),
            ("stay", 9.0, 2.0),
            ("stay", -1.0, 0.0),
            ("dinners", 0.0, 0.0),
            ("dinners", 7.0, 1.0),
        ] {
            w.set(id, set);
            assert_eq!(w.value(id), Some(want), "{id} set to {set}");
        }
        for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            w.set("nights", v);
        }
        assert_eq!(w.value("nights"), Some(1.0), "what isn't a number changes nothing");
        w.set("nobody", 3.0);
        assert!(!w.values.contains_key("nobody"));
        // A value kept from before its slider's range changed is drawn within it.
        w.values.insert("nights".into(), 1e9);
        assert_eq!(w.value("nights"), Some(10.0));
    }

    #[test]
    fn a_checklist_counts_for_formulas_and_keeps_each_tick() {
        let items: Vec<String> = (0..MAX_ITEMS).map(|i| format!("Item {i}")).collect();
        let mut w = Widget { parts: vec![Part::Checklist { id: "all".into(), items }], ..Widget::default() };
        for i in (0..MAX_ITEMS).step_by(7) {
            w.tick("all", i, true);
        }
        w.tick("all", MAX_ITEMS - 1, true);
        w.tick("all", 7, false);
        w.tick("all", MAX_ITEMS, true);
        w.tick("all", 9_999, true);
        w.tick("nobody", 0, true);
        let ticked: Vec<usize> = (0..70).filter(|&i| w.ticked("all", i)).collect();
        assert_eq!(ticked, [0, 14, 21, 28, 35, 42, 49], "the last item survives being an f64");
        assert_eq!(w.value("all"), Some(7.0));
        assert_eq!(fill("{all} done, {all / 50 * 100} percent", &w), "7 done, 14 percent");
        // Saved and read back, and through tidy.
        w.tidy();
        let mut back: Widget = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
        back.tidy();
        assert_eq!(back, w);
        // Fewer items: the ticks past the end go.
        if let Part::Checklist { items, .. } = &mut w.parts[0] {
            items.truncate(3);
        }
        w.tidy();
        assert_eq!((w.value("all"), w.values["all"]), (Some(1.0), 1.0));
    }

    #[test]
    fn what_an_agent_sends_is_read_generously() {
        let w = Widget::from_json(&json!({"title": "  Two\n lines ", "colour": "red", "parts": [
            {"part": "Slider", "label": "Monthly price ($)", "min": "5", "max": "1,000", "value": "$49", "step": null, "unit": "$", "icon": "x"},
            {"type": "slider", "id": "head_count", "max": 20},
            {"part": "switch", "label": "Yearly", "on": "true"},
            {"part": "switch", "label": "Yearly"},
            {"part": "choice", "label": "Sum", "options": [1, 2, 5], "value": 5},
            {"part": "choice", "id": "plan", "options": ["Solo", "Team"], "value": "Team"},
            {"part": "checklist", "items": ["[x] One", "[ ] Two", "Three"]},
            {"part": "number", "value": 42},
            {"part": "number", "label": "Total", "value": "monthly_price * head_count * sum_2 + checklist"},
            {"part": "button", "label": "Go", "prompt": "css a{b: 1} {2} {plan}"},
        ]})).unwrap();
        assert_eq!(w.title, "Two lines");
        assert_eq!(
            w.parts.iter().filter_map(Part::id).collect::<Vec<_>>(),
            ["monthly_price", "head_count", "yearly", "yearly_2", "sum_2", "plan", "checklist"]
        );
        assert_eq!(w.value("monthly_price"), Some(49.0), "a slider that picks its own step picks one its value is on");
        assert!(
            matches!(&w.parts[1], Part::Slider { label, min, value, .. } if label == "Head count" && *min == 0.0 && *value == 0.0)
        );
        assert_eq!((w.value("yearly"), w.value("yearly_2")), (Some(1.0), Some(0.0)));
        assert_eq!((w.value("sum_2"), w.value("plan")), (Some(2.0), Some(1.0)));
        assert_eq!((w.ticked("checklist", 0), w.ticked("checklist", 1)), (true, false));
        assert!(matches!(&w.parts[6], Part::Checklist { items, .. } if items == &["One", "Two", "Three"]));
        assert!(matches!(&w.parts[7], Part::Number { value, .. } if value == "42"));
        assert_eq!(fill("css a{b: 1} {2} {plan}", &w), "css a{b: 1} {2} Team");
        // As text, and as a bare list of parts.
        let text = Value::String(json!({"parts": [{"part": "text", "text": "Hi"}]}).to_string());
        assert_eq!(Widget::from_json(&text), Widget::from_json(&json!([{"part": "text", "text": "Hi"}])));
        assert!(Widget::from_json(&text).is_ok());
    }

    #[test]
    fn what_cant_be_read_says_what_to_write_instead() {
        let part = |v: Value| wrong(json!({"parts": [{"part": "text", "text": "Hi"}, v]}));
        for (got, want) in [
            (wrong(json!({"title": "Nothing"})), "It needs \"parts\""),
            (wrong(json!({"parts": []})), "It needs \"parts\""),
            (wrong(json!(null)), "It needs \"parts\""),
            (wrong(json!(3)), "It needs \"parts\""),
            (wrong(json!("{oops")), "That isn't JSON"),
            (wrong(json!("\"{}\"")), "It needs \"parts\""),
            (
                wrong(json!({"title": "x".repeat(121), "parts": [{"part": "text", "text": "Hi"}]})),
                "The title is 121 characters; at most 120.",
            ),
            (
                wrong(json!({"parts": vec![json!({"part": "text", "text": "Hi"}); 25]})),
                "At most 24 parts; this has 25.",
            ),
            (part(json!("text")), "Part 2 isn't an object"),
            (
                part(json!({"part": "dial"})),
                "Part 2 (dial): there is no such part; use text, slider, switch, choice, checklist, number, bars or button.",
            ),
            (part(json!({"text": "Hi"})), "Part 2: it has no \"part\"; use text"),
            (part(json!({"part": "text"})), "Part 2 (text): it needs \"text\""),
            (part(json!({"part": "slider", "id": "a"})), "it needs \"max\", like 100."),
            (
                part(json!({"part": "slider", "id": "a", "min": 9, "max": 3})),
                "\"min\" is 9 and \"max\" is 3; min has to be the smaller.",
            ),
            (part(json!({"part": "slider", "id": "a", "min": 3, "max": 3})), "min has to be the smaller."),
            (
                part(json!({"part": "slider", "id": "a", "max": 3, "step": -1})),
                "\"step\" is -1; it has to be more than 0.",
            ),
            (part(json!({"part": "slider", "id": "a", "max": "lots"})), "\"max\" is \"lots\"; it has to be a number."),
            (part(json!({"part": "slider", "id": "a", "max": "NaN"})), "it has to be a number."),
            (part(json!({"part": "slider", "id": "a", "max": "inf"})), "it has to be a number."),
            (part(json!({"part": "slider", "id": "a", "max": 1e300})), "at most 1000000000000."),
            (
                part(json!({"part": "slider", "id": "my price", "max": 3})),
                "the id “my price” can't go in a formula; use letters, digits and _",
            ),
            (part(json!({"part": "slider", "id": "2nd", "max": 3})), "the id “2nd” can't"),
            (part(json!({"part": "slider", "id": "prix_é", "max": 3})), "can't go in a formula"),
            (part(json!({"part": "slider", "id": "a".repeat(41), "max": 3})), "can't go in a formula"),
            (
                part(json!({"part": "slider", "id": "max", "max": 3})),
                "“max” is a function in formulas; call it something like “max_value”.",
            ),
            (part(json!({"part": "choice", "id": "a"})), "it needs \"options\", like [\"Solo\",\"Team\"]."),
            (part(json!({"part": "choice", "id": "a", "options": []})), "it needs \"options\""),
            (part(json!({"part": "choice", "id": "a", "options": ["x", ""]})), "\"options\" is a list of words"),
            (part(json!({"part": "choice", "id": "a", "options": [{"label": "x"}]})), "\"options\" is a list of words"),
            (
                part(json!({"part": "choice", "id": "a", "options": vec!["x"; 13]})),
                "at most 12 in \"options\"; this has 13.",
            ),
            (part(json!({"part": "checklist", "items": vec!["x"; 51]})), "at most 50 in \"items\"; this has 51."),
            (part(json!({"part": "checklist", "items": ["One", "[x]"]})), "item 2 has no words."),
            (part(json!({"part": "number", "label": "Total"})), "it needs \"value\", like \"price * seats\"."),
            (
                part(json!({"part": "number", "label": "Total", "value": "a * 2"})),
                "Part 2 (number): “a * 2” can't be worked out: no part is called “a”; no part here has an id.",
            ),
            (part(json!({"part": "bars", "bars": [{"label": "x"}]})), "each of \"bars\" needs a value"),
            (part(json!({"part": "bars", "bars": ["x"]})), "each of \"bars\" needs a value"),
            (
                part(json!({"part": "bars", "bars": [{"label": "x", "value": "1 +"}]})),
                "“1 +” can't be worked out: it stops short.",
            ),
            (part(json!({"part": "button", "label": "Go"})), "it needs \"prompt\""),
            (part(json!({"part": "button", "prompt": "Go"})), "it needs \"label\""),
            (
                part(json!({"part": "button", "label": "Go", "prompt": "At {cost * 2}"})),
                "“{cost * 2}” can't be filled in: no part is called “cost”",
            ),
            (
                part(json!({"part": "button", "label": "Go", "prompt": "x".repeat(4_001)})),
                "\"prompt\" is 4001 characters; at most 4000.",
            ),
        ] {
            assert!(got.contains(want), "said: {got}\nwanted: {want}");
        }
        let twice = wrong(
            json!({"parts": [{"part": "switch", "id": "a"}, {"part": "text", "text": "Hi"}, {"part": "slider", "id": "a", "max": 3}]}),
        );
        assert_eq!(twice, "Part 3 (slider): the id “a” is part 1's already; give each its own.");
        let full = json!({"part": "checklist", "items": vec!["x"; 50]});
        assert_eq!(
            wrong(json!({"parts": [full, full, {"part": "choice", "options": ["y"]}]})),
            "At most 100 options, items and bars in all; this has 101."
        );
        // Dividing by zero is only so for now: the slider moves.
        assert!(
            Widget::from_json(
                &json!({"parts": [{"part": "slider", "id": "n", "max": 9}, {"part": "number", "value": "10 / n"}]})
            )
            .is_ok()
        );
    }

    #[test]
    fn the_guide_is_short_and_true() {
        assert!(Widget::GUIDE.chars().count() < 700, "{} characters", Widget::GUIDE.chars().count());
        let example = &Widget::GUIDE[..=Widget::GUIDE.rfind("}]}").unwrap() + 2];
        let w = Widget::from_json(&serde_json::from_str(example).unwrap()).unwrap();
        let mut names: Vec<&str> = w.parts.iter().map(Part::name).collect();
        names.sort_unstable();
        assert_eq!(names, ["bars", "button", "checklist", "choice", "number", "slider", "switch", "text"]);
        assert_eq!(
            w.plain(),
            "Pricing\nPrice: $49\nYearly: off\nPlan: Solo\n[x] Name\n[ ] Ship\nMonthly: $49\nNow 49\n1 done"
        );
        for name in FUNCTIONS {
            assert!(Widget::GUIDE.contains(name), "{name}");
        }
    }

    #[test]
    fn a_prompt_is_filled_in_with_what_it_says_now() {
        let mut w = sample_every_part();
        w.set("nights", 1.0);
        assert_eq!(
            fill("{nights}, {nights*2}, { stay }, {dinners}, {packed}, {1/(nights-1)}", &w),
            "1 night, 2, Flat, on, 1, –"
        );
        for as_is in [
            "",
            "no braces",
            "{",
            "}",
            "{}",
            "}{",
            "{{",
            "a { b } c",
            "{\"a\": 1}",
            "{2}",
            "{nights",
            "nights}",
            "{ return nights; }",
            "{unknown}",
            "é{ü}é",
        ] {
            assert_eq!(fill(as_is, &w), as_is);
        }
        assert_eq!(fill("{{nights}}", &w), "{1 night}");
        assert_eq!(fill("} {nights} {", &w), "} 1 night {");
        assert_eq!(fill("{a {nights}", &w), "{a 1 night");
    }

    #[test]
    fn it_reads_as_plain_words() {
        assert_eq!(
            sample_launch().plain(),
            "Launch day\n[x] Sign and notarize the Mac build\n[x] Write the release notes\n[ ] Update the download page\n[ ] Post the changelog, then answer the first replies\n[ ] Watch crash reports for an hour\n2 of 5 done"
        );
        assert_eq!(
            sample_pricing().plain(),
            "Pro plan pricing\nPrice a month: $29\nPaying teams: 420\nBilled yearly, 20% off: off\nRevenue a year: $146,160\nLeft after costs: Now $105,235, Twice the teams $228,010"
        );
        assert_eq!(Widget::default().plain(), "");
        let bare = Widget {
            parts: vec![Part::Number { label: String::new(), value: "1/0".into(), unit: "$".into() }],
            ..Widget::default()
        };
        assert_eq!(bare.plain(), "–");
    }

    #[test]
    fn a_new_version_keeps_what_the_person_set() {
        let make = |items: Value, options: Value, max: f64| {
            Widget::from_json(&json!({"parts": [
            {"part": "slider", "id": "n", "max": max}, {"part": "switch", "id": "s"}, {"part": "choice", "id": "c", "options": options}, {"part": "checklist", "id": "l", "items": items}]})).unwrap()
        };
        let mut old = make(json!(["One", "Two", "Three"]), json!(["Red", "Blue"]), 100.0);
        old.set("n", 80.0);
        old.set("s", 1.0);
        old.set("c", 1.0);
        old.tick("l", 1, true);
        old.tick("l", 2, true);
        let mut new = make(json!(["Zero", "Two", "One", "Three!"]), json!(["Blue", "Green", "Red"]), 50.0);
        new.keep(&old);
        assert_eq!(["n", "s", "c", "l"].map(|id| new.value(id)), [50.0, 1.0, 0.0, 1.0].map(Some));
        assert!(new.ticked("l", 1), "the tick followed its words");
        // The agent drew the boxes itself.
        let mut new = make(json!(["[x] One", "Two"]), json!(["Green"]), 50.0);
        new.keep(&old);
        assert_eq!((new.ticked("l", 0), new.ticked("l", 1), new.value("c")), (true, false, Some(0.0)));
        // An id that means something else now starts again.
        let mut other = Widget::from_json(
            &json!({"parts": [{"part": "switch", "id": "n"}, {"part": "slider", "id": "s", "max": 9}]}),
        )
        .unwrap();
        other.keep(&old);
        assert!(other.values.is_empty());
        // Nothing was set, so what a new version starts at counts.
        let mut fresh =
            Widget::from_json(&json!({"parts": [{"part": "slider", "id": "n", "max": 9, "value": 4}]})).unwrap();
        fresh.keep(&make(json!(["One"]), json!(["Red"]), 9.0));
        assert_eq!(fresh.value("n"), Some(4.0));
    }

    #[test]
    fn tidy_leaves_only_what_can_be_drawn_and_saved() {
        let long = || "wörd ".repeat(3_000);
        let mut w = Widget {
            title: long(),
            parts: vec![
                Part::Text { text: long() },
                Part::Text { text: " \n ".into() },
                slider("a", f64::NAN, f64::INFINITY, f64::NAN, f64::NEG_INFINITY, &long()),
                slider("a", 0.0, 1.0, 0.0, 0.0, ""),
                slider("b", 9.0, -9.0, 0.5, 4.2, "$"),
                slider("tiny", 0.0, 1.0, 1e-300, 1.0, ""),
                slider("huge", -1e300, 1e300, 1e300, 1e300, ""),
                Part::Switch { id: "i".repeat(9_000), label: "Long id".into(), on: false },
                Part::Switch { id: "s".into(), label: "two\nlines\tand  spaces".into(), on: true },
                Part::Choice {
                    id: "c".into(),
                    label: long(),
                    options: (0..40).map(|i| format!(" Option {i} ")).collect(),
                },
                Part::Choice { id: "none".into(), label: "Gone".into(), options: vec![" ".into()] },
                Part::Checklist { id: "l1".into(), items: vec![long(); 80] },
                Part::Checklist { id: "l2".into(), items: vec!["x".into(); 80] },
                Part::Checklist { id: "l3".into(), items: vec!["x".into()] },
                Part::Number { label: long(), value: "1+".repeat(9_000), unit: long() },
                Part::Bars { label: long(), bars: vec![Bar { label: long(), value: long() }; 40], unit: long() },
                Part::Button { label: long(), prompt: long() },
                Part::Button { label: String::new(), prompt: "x".into() },
            ],
            values: with(&[
                ("a", f64::NAN),
                ("b", 1e9),
                ("s", 0.4),
                ("c", 99.0),
                ("l1", f64::MAX),
                ("l2", -4.0),
                ("gone", 1.0),
                ("none", 1.0),
            ]),
        };
        w.tidy();
        assert_eq!(
            w.parts.iter().filter_map(Part::id).collect::<Vec<_>>(),
            ["a", "b", "tiny", "huge", &"i".repeat(MAX_ID), "s", "c", "l1", "l2"],
            "one of each id, and nothing empty"
        );
        assert_eq!(w.values.keys().collect::<Vec<_>>(), ["b", "c", "l1", "l2", "s"]);
        assert_eq!(
            (w.value("b"), w.value("s"), w.value("c"), w.value("l1"), w.value("l2")),
            (Some(9.0), Some(1.0), Some(11.0), Some(50.0), Some(0.0))
        );
        assert!(matches!(&w.parts[6], Part::Switch { label, .. } if label == "two lines and spaces"));
        let rows: usize = w
            .parts
            .iter()
            .map(|p| match p {
                Part::Choice { options: l, .. } | Part::Checklist { items: l, .. } => l.len(),
                Part::Bars { bars, .. } => bars.len(),
                _ => 0,
            })
            .sum();
        assert_eq!(rows, MAX_ROWS);
        let saved = serde_json::to_string(&w).unwrap();
        assert!(!saved.contains("null"), "{saved}");
        assert!(saved.len() < 60_000, "{} bytes", saved.len());
        let once = w.clone();
        w.tidy();
        assert_eq!(w, once, "tidying a tidy one changes nothing");
        assert_eq!(serde_json::from_str::<Widget>(&saved).unwrap(), once);

        let mut many = Widget { parts: vec![Part::Text { text: "x".into() }; 500], ..Widget::default() };
        many.tidy();
        assert_eq!(many.parts.len(), MAX_PARTS);
        for mut w in [sample_pricing(), sample_launch(), sample_every_part(), Widget::default()] {
            let before = w.clone();
            w.tidy();
            assert_eq!(w, before, "a good one is left alone");
        }
    }

    #[test]
    fn a_file_with_holes_in_it_still_opens() {
        let mut w: Widget = serde_json::from_str(r#"{"parts":[{"part":"slider","id":"a","min":null,"max":null,"value":null},{"part":"switch","id":"s"},{"part":"choice","id":"c"},{"part":"checklist","id":"l"},
            {"part":"number"},{"part":"dial","id":"d"},{"part":"slider"},7,{"part":"bars","bars":[{}]},{"part":"button"},{"part":"text"}],"values":{"a":null,"s":1}}"#).unwrap();
        w.tidy();
        assert_eq!((w.value("a"), w.value("s")), (Some(0.0), Some(1.0)));
        assert_eq!(w.parts.iter().map(Part::name).collect::<Vec<_>>(), ["slider", "switch", "number", "bars"]);
        assert_eq!(serde_json::from_str::<Widget>("{}").unwrap(), Widget::default());
    }
}
