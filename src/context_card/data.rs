//! What a chat's context holds, as its agent reports it, and the numbers worked out from that.
//! Nothing here is guessed: an agent that gives only a total has no parts.
use std::ops::Range;

use serde_json::Value;

use crate::thread::Usage;

/// Past this many turns the pace of the chat's start no longer says much about the next message.
const TURNS: usize = 8;
/// Fewer turns than this are no pace yet.
const ENOUGH: usize = 3;

/// One kind of thing the context holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub tokens: u64,
    /// What it's made of, when the agent says.
    pub note: Option<String>,
    /// Compacting replaces it with a summary.
    pub goes: bool,
}

impl Part {
    fn new(name: impl Into<String>, tokens: u64) -> Part {
        Part { name: name.into(), tokens, ..Default::default() }
    }
}

/// What an agent said fills its context.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Breakdown {
    pub parts: Vec<Part>,
    pub used: u64,
    pub size: u64,
    /// How full it gets before the agent compacts it on its own.
    pub compacts_at: Option<u64>,
}

/// What Molly has learned about one chat's context since it opened. Never saved: a chat has no
/// usage until its agent reports one again.
#[derive(Clone, Debug, Default)]
pub struct Context {
    breakdown: Option<Breakdown>,
    /// `Usage::used` when the breakdown arrived; what came after isn't in it.
    at: u64,
    /// What each finished turn added, newest last.
    turns: Vec<u64>,
    /// `Usage::used` when the last turn ended.
    mark: Option<u64>,
}

impl Context {
    pub fn landed(&mut self, breakdown: Breakdown, used: u64) {
        self.at = used;
        self.breakdown = Some(breakdown);
    }

    /// The agent reported `used`. A context that shrank by a quarter was compacted or replaced,
    /// so what was known about it is gone; a little less is only reasoning it let go of.
    pub fn moved(&mut self, used: u64) {
        let shrank = |was: u64| used.saturating_mul(4) < was.saturating_mul(3);
        if shrank(self.at) {
            self.breakdown = None;
        }
        if self.mark.is_some_and(shrank) {
            self.turns.clear();
            self.mark = None;
        }
    }

    /// The first turn also carried in the agent's instructions and tools, so it's no measure of
    /// a message.
    pub fn turn_ended(&mut self, used: u64) {
        if let Some(added) = self.mark.and_then(|mark| used.checked_sub(mark)).filter(|n| *n > 0) {
            self.turns.push(added);
            if self.turns.len() > TURNS {
                self.turns.remove(0);
            }
        }
        self.mark = Some(used);
    }

    /// Tokens one more turn adds, from this chat's own.
    fn pace(&self) -> Option<u64> {
        (self.turns.len() >= ENOUGH).then(|| (self.turns.iter().sum::<u64>() / self.turns.len() as u64).max(1))
    }

    /// What the running turn has added so far, or the last one did.
    fn added(&self, used: u64) -> u64 {
        match self.mark {
            Some(mark) if used > mark => used - mark,
            _ => self.turns.last().copied().unwrap_or(0),
        }
    }
}

/// The numbers one ring and its card show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub used: u64,
    /// 0 when the agent doesn't say how much fits.
    pub size: u64,
    /// Empty when the agent gave only a total.
    pub parts: Vec<Part>,
    /// Used since the parts were read.
    pub since: u64,
    /// The newest tokens, part of `used`.
    pub added: u64,
    pub compacts_at: Option<u64>,
    /// Tokens a message in this chat adds.
    pub pace: Option<u64>,
    pub cost: Option<(f64, String)>,
}

impl Reading {
    pub fn new(usage: &Usage, context: &Context) -> Reading {
        let breakdown = context.breakdown.as_ref();
        let size = if usage.size > 0 { usage.size } else { breakdown.map_or(0, |b| b.size) };
        Reading {
            used: usage.used,
            size,
            parts: breakdown.map(|b| b.parts.clone()).unwrap_or_default(),
            since: breakdown.map_or(0, |_| usage.used.saturating_sub(context.at)),
            added: context.added(usage.used).min(usage.used),
            compacts_at: breakdown.and_then(|b| b.compacts_at).filter(|at| *at < size),
            pace: context.pace(),
            cost: usage.cost.clone().filter(|(amount, _)| *amount > 0.0),
        }
    }

    pub fn share(&self) -> f32 {
        if self.size == 0 { 0.0 } else { self.used as f32 / self.size as f32 }
    }

    /// The same line `context_warning` speaks up at.
    pub fn near(&self) -> bool {
        self.share() >= crate::agent::CONTEXT_WARN
    }

    /// What the ring says: a share of the context, or a count when there's nothing to share.
    pub fn label(&self) -> String {
        if self.size == 0 {
            return amount(self.used);
        }
        // Something is always in there, and only a full context says 100%.
        let share = (self.share() * 100.0).round().max(1.0);
        let share = if self.used < self.size { share.min(99.0) } else { share };
        format!("{share:.0}%")
    }

    /// Tokens until the context is full, or until the agent compacts it.
    pub fn left(&self) -> u64 {
        self.compacts_at.unwrap_or(self.size).saturating_sub(self.used)
    }

    /// About how many more messages fit, at this chat's pace.
    pub fn messages(&self) -> Option<u64> {
        let fits = self.left() / self.pace?;
        Some(match fits {
            0..20 => fits,
            20..100 => fits / 5 * 5,
            100..1000 => fits / 50 * 50,
            _ => return None,
        })
    }

    /// The lengths to draw: each part, then what came since. The parts are the agent's own
    /// estimates and needn't add up to its total, so they share the total between them.
    pub fn lengths(&self) -> Vec<f64> {
        let sum: u64 = self.parts.iter().map(|p| p.tokens).sum();
        if sum == 0 {
            return vec![self.used as f64];
        }
        let known = self.used.saturating_sub(self.since) as f64;
        let mut out: Vec<f64> = self.parts.iter().map(|p| p.tokens as f64 / sum as f64 * known).collect();
        if self.since > 0 {
            out.push(self.since as f64);
        }
        out
    }
}

/// A run of parts drawn as one piece, and where it lies.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub parts: Range<usize>,
    pub from: f32,
    pub to: f32,
}

/// Lays `lengths` out along a line `line` points long that `total` fills, `gap` apart. A part too
/// short to see joins the next one, so what's drawn always ends where the total does.
pub fn pieces(lengths: &[f64], total: f64, line: f32, gap: f32) -> Vec<Piece> {
    let used: f64 = lengths.iter().sum();
    if used <= 0.0 || total <= 0.0 {
        return Vec::new();
    }
    let scale = f64::from(line) / total.max(used);
    // Enough to be seen as a mark of its own.
    let least = 2.0f32;
    let mut out: Vec<Piece> = Vec::new();
    let (mut start, mut first, mut sum) = (0.0f32, 0, 0.0);
    for (i, length) in lengths.iter().enumerate() {
        sum += length;
        let end = (sum * scale) as f32;
        let last = i + 1 == lengths.len();
        if !last {
            if end - start < least + gap {
                continue;
            }
            out.push(Piece { parts: first..i + 1, from: start, to: end - gap });
            (start, first) = (end, i + 1);
        } else if end - start >= least || out.is_empty() {
            out.push(Piece { parts: first..i + 1, from: start, to: end.max(start + least).min(line) });
        } else if let Some(p) = out.last_mut() {
            (p.parts.end, p.to) = (i + 1, end);
        }
    }
    out
}

/// A token count to read at a glance: "640", "2.7k", "153k", "1.2M".
pub fn amount(n: u64) -> String {
    let short = |v: f64, unit: &str| {
        let text = if v < 9.95 { format!("{v:.1}") } else { format!("{v:.0}") };
        format!("{}{unit}", text.trim_end_matches(".0"))
    };
    match n {
        0..1_000 => n.to_string(),
        1_000..999_500 => short(n as f64 / 1e3, "k"),
        _ => format!("{}M", format!("{:.1}", n as f64 / 1e6).trim_end_matches(".0")),
    }
}

/// Money as the agent counts it, in its own currency.
pub fn money((amount, currency): &(f64, String)) -> String {
    let figure = if *amount < 0.01 { "<0.01".to_owned() } else { format!("{amount:.2}") };
    match currency.as_str() {
        "" | "USD" => match figure.strip_prefix('<') {
            Some(least) => format!("<${least}"),
            None => format!("${figure}"),
        },
        code => format!("{figure} {code}"),
    }
}

/// The names of the largest few of `items`, largest first.
fn largest(mut items: Vec<(String, u64)>) -> Option<String> {
    items.retain(|(name, tokens)| !name.is_empty() && *tokens > 0);
    items.sort_by_key(|item| std::cmp::Reverse(item.1));
    let rest = items.len().saturating_sub(4);
    let mut said: Vec<String> = items.into_iter().take(4).map(|(name, n)| format!("{name} {}", amount(n))).collect();
    if rest > 0 {
        said.push(format!("{rest} more"));
    }
    (!said.is_empty()).then(|| said.join(", "))
}

/// Claude Code's `get_context_usage` answer. The categories are its own estimates.
pub fn claude(v: &Value) -> Option<Breakdown> {
    let list = |key: &str| v[key].as_array().map(Vec::as_slice).unwrap_or_default();
    let count = |v: &Value, key: &str| v[key].as_u64().unwrap_or(0);
    let mut parts: Vec<Part> = Vec::new();
    let mut messages = None;
    for c in list("categories") {
        let id = c["id"].as_str().unwrap_or("");
        // Room it keeps, room that's free, and tools it hasn't loaded aren't in the context.
        let held = match c["kind"].as_str() {
            Some(kind) => kind == "used",
            None => {
                c["isDeferred"] != true && id != "free_space" && !id.ends_with("_buffer") && !id.ends_with("_deferred")
            }
        };
        let tokens = count(c, "tokens");
        if !held || tokens == 0 {
            continue;
        }
        let name = match id {
            "system_prompt" => "System prompt",
            "system_tools" => "Built-in tools",
            "mcp_tools" | "mcp_instructions" => "MCP servers",
            "custom_agents" => "Agents",
            "memory_files" => "Memory files",
            "skills" => "Skills",
            "messages" => {
                let b = &v["messageBreakdown"];
                let kinds = [
                    ("tool results", "toolResultTokens"),
                    ("tool calls", "toolCallTokens"),
                    ("replies", "assistantMessageTokens"),
                    ("your messages", "userMessageTokens"),
                    ("attachments", "attachmentTokens"),
                ];
                let note = largest(kinds.into_iter().map(|(name, key)| (name.to_owned(), count(b, key))).collect())
                    .map(|note| note[..1].to_uppercase() + &note[1..]);
                messages = Some(Part { note, goes: true, ..Part::new("Messages", tokens) });
                continue;
            }
            _ => match c["name"].as_str().map(str::trim).filter(|n| !n.is_empty()) {
                Some(name) => name,
                None => continue,
            },
        };
        match parts.iter_mut().find(|p| p.name == name) {
            Some(part) => part.tokens += tokens,
            None => parts.push(Part::new(name, tokens)),
        }
    }
    parts.extend(messages);
    let used = count(v, "totalTokens");
    if parts.is_empty() || used == 0 {
        return None;
    }
    for part in &mut parts {
        part.note = match part.name.as_str() {
            "Memory files" => largest(
                list("memoryFiles")
                    .iter()
                    .map(|f| {
                        // They're all CLAUDE.md; the folder tells them apart.
                        let mut names: Vec<&str> = f["path"]
                            .as_str()
                            .unwrap_or("")
                            .rsplit(['/', '\\'])
                            .take(2)
                            .filter(|n| !n.is_empty())
                            .collect();
                        names.reverse();
                        (names.join("/"), count(f, "tokens"))
                    })
                    .collect(),
            ),
            "MCP servers" => {
                let mut servers: Vec<(String, u64)> = Vec::new();
                for t in list("mcpTools").iter().filter(|t| t["isLoaded"] != false) {
                    let name = t["serverName"].as_str().unwrap_or("");
                    match servers.iter_mut().find(|(n, _)| n == name) {
                        Some((_, n)) => *n += count(t, "tokens"),
                        None => servers.push((name.to_owned(), count(t, "tokens"))),
                    }
                }
                largest(servers)
            }
            _ => part.note.take(),
        };
    }
    let compacts_at = v["autoCompactThreshold"].as_u64().filter(|at| *at > 0 && v["isAutoCompactEnabled"] == true);
    Some(Breakdown {
        parts,
        used,
        size: v["rawMaxTokens"].as_u64().unwrap_or_else(|| count(v, "maxTokens")),
        compacts_at,
    })
}

/// Codex splits its latest request by how the model took it in, not by what it holds. Nothing
/// when the counts don't add up to its total (it sends a bare total after compacting).
pub fn codex(usage: &Value) -> Option<Breakdown> {
    let last = &usage["last"];
    let n = |key: &str| last[key].as_u64();
    let (input, cached, output, reasoning) =
        (n("inputTokens")?, n("cachedInputTokens")?, n("outputTokens")?, n("reasoningOutputTokens")?);
    let used = n("totalTokens")?;
    let (fresh, reply) = (input.checked_sub(cached)?, output.checked_sub(reasoning)?);
    if used == 0 || input + output != used {
        return None;
    }
    let note = |name: &str, tokens, note: &str| Part { note: Some(note.into()), ..Part::new(name, tokens) };
    let parts = [
        note("Reused from cache", cached, "The chat so far, kept from the request before"),
        note("Read new", fresh, "What this request added: your message and tool results"),
        note("Reasoning", reasoning, "What Codex thought through before replying"),
        note("Reply", reply, "What Codex wrote"),
    ]
    .into_iter()
    .filter(|p| p.tokens > 0)
    .collect();
    Some(Breakdown { parts, used, size: usage["modelContextWindow"].as_u64().unwrap_or(0), compacts_at: None })
}

/// Pi's `get_session_stats` answer. Right after compacting it doesn't know the count yet.
pub fn pi(data: &Value) -> Option<Usage> {
    let context = &data["contextUsage"];
    Some(Usage {
        used: context["tokens"].as_u64().filter(|n| *n > 0)?,
        size: context["contextWindow"].as_u64().unwrap_or(0),
        cost: data["cost"].as_f64().map(|cost| (cost, "USD".to_owned())),
    })
}

/// Muse's `session/contextUsage` notification.
pub fn muse(params: &Value) -> Option<Usage> {
    Some(Usage {
        used: params["usedTokens"].as_u64().filter(|n| *n > 0)?,
        size: params["windowTokens"].as_u64().unwrap_or(0),
        cost: None,
    })
}
