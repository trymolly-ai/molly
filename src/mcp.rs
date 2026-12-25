//! MCP servers Molly passes to ACP agents (Antigravity, OpenCode, Copilot CLI) when it opens
//! their sessions. Claude Code and Codex keep reading the servers in their own settings.
//! Servers come from Settings › MCP servers, typed in or imported from Claude Code's config.

use std::path::{Path, PathBuf};

use rune::TextEdit;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::state::{Gone, JustNow, Molly};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct McpServer {
    pub name: String,
    #[serde(default = "on")]
    pub enabled: bool,
    pub transport: McpTransport,
}

fn on() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpTransport {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: Vec<(String, String)>,
    },
    Http {
        url: String,
        #[serde(default)]
        headers: Vec<(String, String)>,
    },
    Sse {
        url: String,
        #[serde(default)]
        headers: Vec<(String, String)>,
    },
}

impl McpServer {
    /// What the server runs or where it lives, for its settings row.
    pub fn target(&self) -> String {
        match &self.transport {
            McpTransport::Stdio { command, args, .. } => {
                std::iter::once(command.as_str()).chain(args.iter().map(String::as_str)).collect::<Vec<_>>().join(" ")
            }
            McpTransport::Http { url, .. } => url.clone(),
            McpTransport::Sse { url, .. } => format!("{url} (SSE)"),
        }
    }

    /// The server as an ACP `mcpServers` entry, if the agent supports its transport (every
    /// agent takes stdio; HTTP and SSE only when it says so).
    pub fn acp_entry(&self, http: bool, sse: bool) -> Option<Value> {
        let pairs = |list: &[(String, String)]| -> Vec<Value> {
            list.iter().map(|(name, value)| json!({ "name": name, "value": value })).collect()
        };
        match &self.transport {
            McpTransport::Stdio { command, args, env } => {
                Some(json!({ "name": self.name, "command": command, "args": args, "env": pairs(env) }))
            }
            McpTransport::Http { url, headers } if http => {
                Some(json!({ "type": "http", "name": self.name, "url": url, "headers": pairs(headers) }))
            }
            McpTransport::Sse { url, headers } if sse => {
                Some(json!({ "type": "sse", "name": self.name, "url": url, "headers": pairs(headers) }))
            }
            _ => None,
        }
    }
}

/// The servers in one Claude Code `mcpServers` object.
pub fn from_claude_config(servers: &Value) -> Vec<McpServer> {
    let pairs = |v: &Value| -> Vec<(String, String)> {
        v.as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_owned)))
            .collect()
    };
    servers
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, s)| {
            let url = s["url"].as_str().map(str::to_owned);
            let transport = match (s["type"].as_str(), url) {
                (Some("sse"), Some(url)) => McpTransport::Sse { url, headers: pairs(&s["headers"]) },
                (Some("http") | None, Some(url)) => McpTransport::Http { url, headers: pairs(&s["headers"]) },
                _ => McpTransport::Stdio {
                    command: s["command"].as_str()?.to_owned(),
                    args: s["args"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                    env: pairs(&s["env"]),
                },
            };
            Some(McpServer { name: name.clone(), enabled: true, transport })
        })
        .collect()
}

/// Claude Code's servers for `project`: the user's own (`~/.claude.json`), the ones it keeps
/// for that folder, and the project's shared `.mcp.json`. The shared ones come switched off.
pub fn claude_servers(home: &Path, project: Option<&Path>) -> Vec<McpServer> {
    let read = |p: PathBuf| std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let mut out = Vec::new();
    if let Some(cfg) = read(home.join(".claude.json")) {
        out.extend(from_claude_config(&cfg["mcpServers"]));
        if let Some(dir) = project {
            out.extend(from_claude_config(&cfg["projects"][dir.to_string_lossy().as_ref()]["mcpServers"]));
        }
    }
    if let Some(dir) = project
        && let Some(shared) = read(dir.join(".mcp.json"))
    {
        out.extend(from_claude_config(&shared["mcpServers"]).into_iter().map(|s| McpServer { enabled: false, ..s }));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|s| seen.insert(s.name.clone()));
    out
}

/// Words as a shell splits them: spaces separate, quotes group, backslash escapes.
pub fn split_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (None, '\\') | (Some('"'), '\\') => {
                // Paths on Windows are full of them: there one only escapes a quote or a space.
                let kept = match chars.clone().next() {
                    Some(n) => n != '"' && (quote.is_some() || n != '\'' && !n.is_whitespace()),
                    None => started,
                };
                if cfg!(windows) && kept {
                    cur.push(c);
                    started = true;
                } else if let Some(n) = chars.next() {
                    cur.push(n);
                    started = true;
                }
            }
            (None, c) if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            (_, c) => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

/// `KEY=value` pairs separated by spaces (quotes allowed); header lines may use `Name: value`.
fn split_pairs(s: &str) -> Result<Vec<(String, String)>, String> {
    split_words(s)
        .into_iter()
        .map(|w| {
            let (k, v) = w.split_once('=').ok_or_else(|| format!("Write “{w}” as NAME=value."))?;
            let k = k.trim();
            if k.is_empty() {
                return Err(format!("Give “{w}” a name before the =."));
            }
            Ok((k.to_owned(), v.to_owned()))
        })
        .collect()
}

/// The add-a-server form in Settings.
#[derive(Default)]
pub struct McpForm {
    pub name: TextEdit,
    pub target: TextEdit,
    pub args: TextEdit,
    pub env: TextEdit,
    pub error: Option<String>,
    /// Claude Code was asked for its servers and had none that aren't here.
    pub nothing_new: bool,
}

impl Molly {
    /// Adds the server the settings form describes, or says what to fix.
    pub fn add_mcp_server(&mut self) {
        let f = &self.mcp_form;
        let name = f.name.text.trim().to_owned();
        let target = f.target.text.trim().to_owned();
        let problem = if name.is_empty() {
            Some("Name the server.".to_owned())
        } else if self.mcp_servers.iter().any(|s| s.name == name) {
            Some(format!("A server named “{name}” is already in the list."))
        } else if target.is_empty() {
            Some("Enter the command that starts the server, or its URL.".to_owned())
        } else {
            None
        };
        if let Some(p) = problem {
            self.mcp_form.error = Some(p);
            return;
        }
        let pairs = match split_pairs(&f.env.text) {
            Ok(p) => p,
            Err(e) => {
                self.mcp_form.error = Some(e);
                return;
            }
        };
        let transport = if target.starts_with("https://") || target.starts_with("http://") {
            if target.trim_end_matches('/').ends_with("/sse") {
                McpTransport::Sse { url: target, headers: pairs }
            } else {
                McpTransport::Http { url: target, headers: pairs }
            }
        } else {
            let mut words = split_words(&target).into_iter();
            let Some(command) = words.next().filter(|command| !command.trim().is_empty()) else {
                self.mcp_form.error = Some("Enter the command that starts the server, or its URL.".into());
                return;
            };
            let args = words.chain(split_words(&f.args.text)).collect();
            McpTransport::Stdio { command, args, env: pairs }
        };
        self.forget_gone(|gone| matches!(gone, Gone::Server(s) if s.name == name));
        self.mcp_servers.push(McpServer { name, enabled: true, transport });
        self.mcp_form = McpForm::default();
        self.mcp_adding = false;
    }

    pub fn remove_mcp_server(&mut self, name: &str) {
        let Some(at) = listed(self).iter().position(|(s, gone)| !gone && s.name == name) else { return };
        let Some(i) = self.mcp_servers.iter().position(|s| s.name == name) else { return };
        let server = self.mcp_servers.remove(i);
        self.say(format!("Removed {}.", server.name));
        self.next_focus = Some(format!("mcp-undo-{name}"));
        self.just_now.push(JustNow::Gone(at, Gone::Server(server)));
    }

    /// Puts a server that was just removed back in its place.
    pub fn undo_remove_mcp_server(&mut self, name: &str) {
        let Some((at, Gone::Server(server))) = self.take_gone(|gone| matches!(gone, Gone::Server(s) if s.name == name))
        else {
            return;
        };
        self.mcp_servers.insert(at.min(self.mcp_servers.len()), server);
        self.next_focus = Some(format!("mcp-remove-{name}"));
    }

    pub fn toggle_mcp_server(&mut self, name: &str) {
        if let Some(s) = self.mcp_servers.iter_mut().find(|s| s.name == name) {
            s.enabled = !s.enabled;
        }
    }

    /// Copies in Claude Code's servers for the active project that aren't listed yet.
    pub fn import_claude_mcp(&mut self) {
        let Some(home) = rune::dirs::home() else { return };
        let project = self.current_project().map(|p| PathBuf::from(&p.path));
        let found = claude_servers(&home, project.as_deref());
        let before = self.mcp_servers.len();
        for s in found {
            if !self.mcp_servers.iter().any(|m| m.name == s.name) {
                self.forget_gone(|gone| matches!(gone, Gone::Server(m) if m.name == s.name));
                self.mcp_servers.push(s);
            }
        }
        let added = self.mcp_servers.len() - before;
        // Nothing found leaves the form there to fill in.
        if added > 0 {
            self.mcp_adding = false;
        }
        match added {
            0 => {
                self.mcp_form.nothing_new = true;
                self.say("Claude Code has no new servers.");
            }
            1 => self.say("Imported 1 server from Claude Code."),
            n => self.say(format!("Imported {n} servers from Claude Code.")),
        }
    }

    /// The servers a new ACP session gets.
    pub fn enabled_mcp_servers(&self) -> Vec<McpServer> {
        self.mcp_servers.iter().filter(|s| s.enabled).cloned().collect()
    }
}

/// The servers, with those just removed still in their places and marked.
pub fn listed(s: &Molly) -> Vec<(&McpServer, bool)> {
    s.with_gone(&s.mcp_servers, |gone| match gone {
        Gone::Server(server) => Some(server),
        _ => None,
    })
}

/// The stdio servers among `list` as Claude Code's `--mcp-config` document, or `None`.
pub fn claude_config(list: &[McpServer]) -> Option<Value> {
    let servers: serde_json::Map<String, Value> = list
        .iter()
        .filter_map(|s| {
            let McpTransport::Stdio { command, args, env } = &s.transport else { return None };
            let env: std::collections::BTreeMap<&str, &str> =
                env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            Some((s.name.clone(), json!({ "type": "stdio", "command": command, "args": args, "env": env })))
        })
        .collect();
    (!servers.is_empty()).then(|| json!({ "mcpServers": servers }))
}

/// Codex's `-c key=value` overrides for the stdio servers in `list` (TOML values).
pub fn codex_overrides(list: &[McpServer]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for s in list {
        let McpTransport::Stdio { command, args, env } = &s.transport else { continue };
        let base = format!("mcp_servers.{}", s.name);
        let quoted = |v: &str| serde_json::to_string(v).unwrap_or_else(|_| "\"\"".into());
        out.push((format!("{base}.command"), quoted(command)));
        let args: Vec<String> = args.iter().map(|a| quoted(a)).collect();
        out.push((format!("{base}.args"), format!("[{}]", args.join(", "))));
        if !env.is_empty() {
            let pairs: Vec<String> = env.iter().map(|(k, v)| format!("{k} = {}", quoted(v))).collect();
            out.push((format!("{base}.env"), format!("{{ {} }}", pairs.join(", "))));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_configs_become_acp_entries() {
        let cfg = json!({
            "fs": { "command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"], "env": { "DEBUG": "1" } },
            "docs": { "type": "http", "url": "https://mcp.example.com/mcp", "headers": { "Authorization": "Bearer x" } },
            "events": { "type": "sse", "url": "https://mcp.example.com/sse" },
            "broken": { "type": "stdio" },
        });
        let servers = from_claude_config(&cfg);
        let names: Vec<&str> = servers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["fs", "docs", "events"]);
        assert_eq!(
            servers[0].acp_entry(false, false).unwrap(),
            json!({ "name": "fs", "command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"], "env": [{ "name": "DEBUG", "value": "1" }] })
        );
        assert_eq!(servers[1].acp_entry(false, false), None, "HTTP only when the agent takes it");
        assert_eq!(
            servers[1].acp_entry(true, false).unwrap(),
            json!({ "type": "http", "name": "docs", "url": "https://mcp.example.com/mcp", "headers": [{ "name": "Authorization", "value": "Bearer x" }] })
        );
        assert!(servers[2].acp_entry(true, true).is_some());
    }

    #[test]
    fn adding_a_server_requires_an_executable_in_the_command_field() {
        for target in ["\\", "\"\"", "''"] {
            let mut m = crate::tests::hermetic();
            m.mcp_adding = true;
            m.mcp_form.name = TextEdit::new("Local server");
            m.mcp_form.target = TextEdit::new(target);
            m.add_mcp_server();
            assert!(m.mcp_servers.is_empty());
            assert!(m.mcp_adding);
            assert!(m.mcp_form.error.is_some());
        }
        let mut m = crate::tests::hermetic();
        m.mcp_form.name = TextEdit::new("Local server");
        m.mcp_form.target = TextEdit::new("\\");
        m.mcp_form.args = TextEdit::new("not-the-executable");
        m.add_mcp_server();
        assert!(m.mcp_servers.is_empty());
        assert!(m.mcp_form.error.is_some());
    }

    #[test]
    fn words_split_like_a_shell() {
        assert_eq!(split_words(r#"npx -y "my server" 'a b' c\ d"#), ["npx", "-y", "my server", "a b", "c d"]);
        assert_eq!(
            split_pairs("A=1 B='x y'").unwrap(),
            [("A".to_owned(), "1".to_owned()), ("B".to_owned(), "x y".to_owned())]
        );
        assert!(split_pairs("oops").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_server_keeps_the_backslashes_of_its_path() {
        let mut m = crate::tests::hermetic();
        m.mcp_form.name = TextEdit::new("Files");
        m.mcp_form.target = TextEdit::new(r#""C:\Program Files\@me\server.exe" --root \\nas\-shop\ü "say \"hi\"" D:\"#);
        m.add_mcp_server();
        let McpTransport::Stdio { command, args, .. } = &m.mcp_servers[0].transport else { panic!("a command") };
        assert_eq!(command, r"C:\Program Files\@me\server.exe");
        assert_eq!(args[..], ["--root", r"\\nas\-shop\ü", r#"say "hi""#, r"D:\"]);
    }
}
