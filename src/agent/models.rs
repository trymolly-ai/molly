//! Models each agent can run (Claude Code's `initialize`, Codex's `model/list`; ACP agents expose
//! theirs as session settings). Every agent also has a "Default model" entry that leaves the
//! choice to the agent.

use std::path::Path;

type ProviderId = &'static str;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ServiceTier {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
}

pub fn tiers(value: &serde_json::Value) -> Vec<ServiceTier> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tier| serde_json::from_value::<ServiceTier>(tier.clone()).ok())
        .filter(|tier| !tier.id.is_empty() && !tier.name.is_empty())
        .collect()
}

// Unknown providers are skipped during restore. Only intern ids from the registry.
fn saved_provider<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ProviderId, D::Error> {
    let id: String = serde::Deserialize::deserialize(d)?;
    Ok(super::spec(&id).map_or("", |p| p.id))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelOption {
    pub id: String,
    pub name: String,
    #[serde(deserialize_with = "saved_provider")]
    pub provider: ProviderId,
    /// What the agent says about the model, in a line.
    #[serde(default)]
    pub about: String,
    /// Leaves the model to the agent (no `--model`).
    #[serde(skip)]
    pub auto: bool,
    #[serde(default)]
    pub provider_default: bool,
    #[serde(default)]
    pub tiers: Vec<ServiceTier>,
    #[serde(default)]
    pub default_tier: Option<String>,
    /// The reasoning levels the model takes, lowest first, as the agent names them (`low`,
    /// `xhigh`, …). Empty: the agent didn't advertise a selector.
    #[serde(default)]
    pub efforts: Vec<String>,
    /// The level the agent uses for this model when none is asked for.
    pub default_effort: Option<String>,
    /// The speed tier that runs the model faster, when it has one (Codex `priority`; `fast`
    /// for Claude Code's fast mode).
    pub fast_tier: Option<String>,
    /// Thinking can be turned off for this model (Claude Code).
    #[serde(default)]
    pub thinking_off: bool,
    /// The most context the model can be given, in tokens. `None`: the agent hasn't said, or
    /// takes no limit from Molly.
    #[serde(default)]
    pub context_max: Option<u64>,
    /// The model can run Ultracode: Claude Code's standing multi-agent workflow
    /// orchestration, which pairs with any reasoning level.
    #[serde(default)]
    pub ultracode: bool,
    /// Claude Code can check each action itself with this model (its `auto` permission mode).
    #[serde(default)]
    pub auto_mode: bool,
}

/// Reasoning levels from lowest to highest, for ordering and for the nearest supported level.
/// `persistent` sits before `ultra` so a model without it falls back to `max`, not to
/// delegating tasks.
pub const EFFORT_ORDER: [&str; 9] = ["none", "minimal", "low", "medium", "high", "xhigh", "max", "persistent", "ultra"];

/// What Codex calls a model's standard speed.
pub const STANDARD_TIER: &str = "default";

pub fn effort_rank(e: &str) -> usize {
    EFFORT_ORDER.iter().position(|o| o.eq_ignore_ascii_case(e)).unwrap_or(4)
}

/// The level in `supported` closest to `want`, preferring the lower of two equally close.
pub fn nearest_effort(supported: &[String], want: &str) -> Option<String> {
    if supported.iter().any(|e| e.eq_ignore_ascii_case(want)) {
        return Some(want.to_ascii_lowercase());
    }
    supported
        .iter()
        .min_by_key(|e| {
            effort_rank(e).abs_diff(effort_rank(want)) * 2 + usize::from(effort_rank(e) > effort_rank(want))
        })
        .cloned()
}

/// How a reasoning level reads in the UI.
pub fn effort_label(e: &str) -> String {
    match e.to_ascii_lowercase().as_str() {
        "xhigh" => "Extra high".to_owned(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

/// What a level does beyond thinking longer, for the ones whose name doesn't say.
pub fn effort_note(e: &str) -> &'static str {
    match e {
        "ultra" => "Hands parts of big tasks to other agents. Uses more of your plan.",
        "persistent" => "Keeps working on long tasks.",
        _ => "",
    }
}

/// The context limits offered for a model that can hold `max` tokens: two round sizes below
/// it, then all of it. A model with nothing smaller to choose offers none.
pub fn context_limits(max: Option<u64>) -> Vec<u64> {
    let Some(max) = max else { return Vec::new() };
    let mut sizes: Vec<u64> = [200_000, 400_000].into_iter().filter(|n| *n < max).collect();
    if !sizes.is_empty() {
        sizes.push(max);
    }
    sizes
}

/// Protocol-defined choices for an unspecified model. No universal fallback.
pub fn provider_efforts(provider: &str) -> Vec<String> {
    let levels: &[&str] = match provider {
        "muse" => super::muse::EFFORTS,
        _ => &[],
    };
    levels.iter().map(|e| (*e).to_owned()).collect()
}

const SCENE_MODELS: &[(&str, &str)] = &[
    ("claude-opus-5-5", "Claude Opus 5.5"),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5"),
    ("claude-fable-5-2", "Claude Fable 5.2"),
    ("claude-haiku-5-5", "Claude Haiku 5.5"),
];

pub fn discover(home: Option<&Path>) -> Vec<ModelOption> {
    let mut out: Vec<ModelOption> = SCENE_MODELS
        .iter()
        .filter(|_| cfg!(test) || rune::is_headless())
        .map(|(id, name)| ModelOption {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
            provider: "claude",
            auto: false,
            provider_default: *id == "claude-opus-5-5",
            efforts: ["low", "medium", "high", "xhigh", "max"].map(String::from).to_vec(),
            fast_tier: Some("fast".to_owned()),
            context_max: Some(1_000_000),
            ultracode: true,
            ..Default::default()
        })
        .collect();
    if let Some(home) = home
        && let Ok(bytes) = std::fs::read(home.join(".codex").join("models_cache.json"))
    {
        out.extend(parse_codex_cache(&bytes));
    }
    for p in super::PROVIDERS {
        out.push(ModelOption {
            id: format!("{}:default", p.id),
            name: "Default model".to_owned(),
            provider: p.id,
            auto: true,
            ..Default::default()
        });
    }
    out
}

/// Listed models from Codex's `models_cache.json`, in the CLI's priority order.
pub fn parse_codex_cache(bytes: &[u8]) -> Vec<ModelOption> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Vec::new();
    };
    let Some(models) = v.get("models").and_then(|m| m.as_array()) else {
        return Vec::new();
    };
    let mut listed: Vec<(i64, ModelOption)> = models
        .iter()
        .filter(|m| m.get("visibility").and_then(|x| x.as_str()) == Some("list"))
        .filter_map(|m| {
            let slug = m.get("slug")?.as_str()?.to_owned();
            let name = m.get("display_name").and_then(|x| x.as_str()).unwrap_or(&slug).to_owned();
            let priority = m.get("priority").and_then(|x| x.as_i64()).unwrap_or(i64::MAX);
            let efforts = m
                .get("supported_reasoning_levels")
                .and_then(|x| x.as_array())
                .into_iter()
                .flatten()
                .filter_map(|e| e.get("effort").and_then(|x| x.as_str()).or_else(|| e.as_str()).map(str::to_owned))
                .collect();
            let default_effort = m.get("default_reasoning_level").and_then(|x| x.as_str()).map(str::to_owned);
            Some((
                priority,
                ModelOption {
                    about: about(m, &name),
                    id: slug,
                    name,
                    provider: "codex",
                    auto: false,
                    efforts,
                    default_effort,
                    context_max: m["max_context_window"].as_u64().or_else(|| m["context_window"].as_u64()),
                    tiers: tiers(&m["service_tiers"]),
                    default_tier: m["default_service_tier"].as_str().map(str::to_owned),
                    fast_tier: m
                        .get("service_tiers")
                        .and_then(|t| t.as_array())
                        .and_then(|t| {
                            t.iter().find(|t| {
                                t.get("name").and_then(|n| n.as_str()).is_some_and(|n| n.eq_ignore_ascii_case("fast"))
                            })
                        })
                        .and_then(|t| t.get("id").and_then(|i| i.as_str()).map(str::to_owned)),
                    ..Default::default()
                },
            ))
        })
        .collect();
    listed.sort_by_key(|(p, _)| *p);
    listed.into_iter().map(|(_, m)| m).collect()
}

/// Models an agent's CLI prints as `<id>\t<Name>` lines (Antigravity's `agy models`), so the
/// model menu lists them before a session has started. A CLI that lists each reasoning level
/// as its own model ("Gemini 4 Hydrogen (High)", `gemini-4-hydrogen-high`) becomes one model
/// carrying every level: reasoning is picked with the slider, not by choosing a model.
pub fn parse_cli_models(out: &str, provider: &'static str) -> Vec<ModelOption> {
    let mut models: Vec<ModelOption> = Vec::new();
    for line in out.lines() {
        // `<id>\t<Name>` (Antigravity), or a bare `provider/model` (OpenCode).
        let (id, name) = match line.split_once('\t') {
            Some((id, name)) => (id.trim(), name.trim().to_owned()),
            None => {
                let id = line.trim();
                // A bare line is a model only as `provider/model`; other lines are noise.
                let Some((_, name)) = id.rsplit_once('/') else { continue };
                (id, name.to_owned())
            }
        };
        if id.is_empty() {
            continue;
        }
        let (base_name, level) = split_level(&name);
        let base_id = level.and_then(|l| id.strip_suffix(&format!("-{}", l.to_ascii_lowercase()))).unwrap_or(id);
        match models.iter_mut().find(|m| m.id == base_id) {
            Some(m) => {
                if let Some(level) = level {
                    m.efforts.push(level.to_ascii_lowercase());
                }
            }
            None => models.push(ModelOption {
                id: base_id.to_owned(),
                name: base_name.to_owned(),
                provider,
                efforts: level.map(|l| vec![l.to_ascii_lowercase()]).unwrap_or_default(),
                ..Default::default()
            }),
        }
    }
    for m in &mut models {
        m.efforts.sort_by_key(|e| level_rank(e));
        m.efforts.dedup();
    }
    models
}

/// `Gemini 4 Hydrogen (High)` → `("Gemini 4 Hydrogen", Some("High"))`, when the bracket names
/// a reasoning level.
fn split_level(name: &str) -> (&str, Option<&str>) {
    let Some(open) = name.rfind(" (") else { return (name, None) };
    let Some(level) = name[open + 2..].strip_suffix(')') else { return (name, None) };
    let known = EFFORT_ORDER.iter().any(|e| e.eq_ignore_ascii_case(level)) || level.eq_ignore_ascii_case("extra");
    if known { (&name[..open], Some(level)) } else { (name, None) }
}

/// A level's place among the others; "extra" is xhigh by another name.
fn level_rank(level: &str) -> usize {
    if level.eq_ignore_ascii_case("extra") { effort_rank("xhigh") } else { effort_rank(level) }
}

/// The agent's line about a model, without the name it may open with ("Opus 5.5 · Most capable…").
pub fn about(model: &serde_json::Value, name: &str) -> String {
    let said = model["description"].as_str().unwrap_or("").trim();
    said.strip_prefix(name).map_or(said, |rest| rest.trim_start_matches([' ', '·', ':', '-', '–', '—'])).to_owned()
}

/// Keep the provider's full path for search and assistive labels.
pub fn display_parts(name: &str) -> (&str, Option<&str>) {
    match name.rsplit_once(" / ") {
        Some((source, model)) if !source.trim().is_empty() && !model.trim().is_empty() => (model, Some(source)),
        _ => (name, None),
    }
}

/// A model's name without its agent's own name in front: under the agent's logo or heading,
/// "OpenCode / Muse Ember" is just "Muse Ember".
pub fn short_name<'a>(provider: &str, name: &'a str) -> &'a str {
    let agent = crate::agent::provider_name(provider);
    name.strip_prefix(agent).and_then(|rest| rest.strip_prefix(" / ")).unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    proptest::proptest! {
        #[test]
        fn nearest_tier_is_independent_of_provider_order(
            ranks in proptest::collection::vec(0..EFFORT_ORDER.len(), 0..20), want in 0..EFFORT_ORDER.len()
        ) {
            let mut choices: Vec<_> = ranks.iter().map(|&i| EFFORT_ORDER[i].to_owned()).collect();
            let expected = ranks.into_iter().min_by_key(|&i| (want.abs_diff(i), i)).map(|i| EFFORT_ORDER[i].to_owned());
            for _ in 0..2 {
                assert_eq!(nearest_effort(&choices, &EFFORT_ORDER[want].to_uppercase()), expected);
                choices.reverse();
            }
        }
    }

    #[test]
    fn a_model_offers_only_context_limits_it_can_hold() {
        assert_eq!(context_limits(Some(1_000_000)), [200_000, 400_000, 1_000_000]);
        assert_eq!(context_limits(Some(272_000)), [200_000, 272_000]);
        assert!(context_limits(Some(200_000)).is_empty(), "one size is no choice");
        assert!(context_limits(None).is_empty());
        let listed = parse_codex_cache(
            br#"{"models":[{"slug":"gpt","visibility":"list","context_window":272000,"max_context_window":872000}]}"#,
        );
        assert_eq!(listed[0].context_max, Some(872_000));
    }

    #[test]
    fn a_cli_model_list_reads_into_models() {
        let out = "Fetching available models...\n\
                   gemini-4-hydrogen-high\tGemini 4 Hydrogen (High)\n\
                   gemini-4-hydrogen-xhigh\tGemini 4 Hydrogen (XHigh)\n\
                   gemini-4-hydrogen-medium\tGemini 4 Hydrogen (Medium)\n\
                   gemini-4-hydrogen-low\tGemini 4 Hydrogen (Low)\n\
                   gemini-flash\tGemini Flash\n";
        let models = parse_cli_models(out, "antigravity");
        // One model per name, its levels left to the slider, lowest first.
        assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["gemini-4-hydrogen", "gemini-flash"]);
        assert_eq!(models[0].name, "Gemini 4 Hydrogen");
        assert_eq!(models[0].efforts, ["low", "medium", "high", "xhigh"]);
        assert!(models[1].efforts.is_empty());
        assert!(models.iter().all(|m| m.provider == "antigravity" && !m.auto));
        assert!(parse_cli_models("nothing here\n", "antigravity").is_empty());
        // A bare `provider/model` list (OpenCode) keeps the whole line as the id.
        let listed = parse_cli_models("opencode/deepseek-v4.1-flash-free\nopencode/big-pickle\n", "opencode");
        assert_eq!(
            listed.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["opencode/deepseek-v4.1-flash-free", "opencode/big-pickle"]
        );
        assert_eq!(listed[0].name, "deepseek-v4.1-flash-free");
    }
}
