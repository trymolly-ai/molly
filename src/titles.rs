//! Regenerate title: a short name for a chat, written as a one-shot prompt with no tools by
//! the chat's own agent and model - or by the model picked for titles in Settings › Models.
//! Without an agent to ask, the first line of the first message stands in.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::state::Molly;
use crate::thread::{ControlKind, Item, TITLE_CHARS, Thread, start_of, title_from_prompt};

/// What the model reads: the first message and the start of the first reply.
pub fn prompt(t: &Thread) -> Option<String> {
    let first = t.items.iter().find_map(|i| match i {
        Item::User { text, context, .. } => {
            let ctx = context.iter().map(|c| c.title.as_str()).collect::<Vec<_>>().join(", ");
            let said = if text.trim().is_empty() { ctx } else { text.clone() };
            (!said.trim().is_empty()).then_some(said)
        }
        _ => None,
    })?;
    let reply = t.items.iter().find_map(|i| match i {
        Item::Assistant { text } if !text.trim().is_empty() => Some(text.clone()),
        _ => None,
    });
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    let mut p = String::from(
        "Write a title for this coding chat: 3 to 8 words, under 40 characters, sentence case, \
         no quotes and no ending punctuation. Reply with the title only.\n\nFirst message:\n",
    );
    p.push_str(&cut(&first, 2000));
    if let Some(r) = reply {
        p.push_str("\n\nStart of the reply:\n");
        p.push_str(&cut(&r, 1000));
    }
    Some(p)
}

/// The model's answer as a title: its first non-empty line, unquoted, without a trailing
/// full stop, and no longer than a title made from a message.
pub fn clean(answer: &str) -> Option<String> {
    let line = answer.lines().map(str::trim).find(|l| !l.is_empty())?;
    let line = line.trim_start_matches(['#', '*', ' ']).trim_matches(['"', '\'', '`', '*', '“', '”']).trim();
    let line = line.strip_prefix("Title:").map_or(line, str::trim).trim_end_matches(['.', '!']);
    (!line.is_empty()).then(|| start_of(line, TITLE_CHARS).to_owned())
}

/// The first message's first line, for when no model can be asked.
fn fallback(t: &Thread) -> Option<String> {
    t.items.iter().find_map(|i| match i {
        Item::User { text, .. } if !text.trim().is_empty() => Some(title_from_prompt(text)),
        _ => None,
    })
}

/// The agent and model asked for a chat's title.
#[derive(Clone, Debug, PartialEq)]
pub struct Titler {
    pub provider: &'static str,
    pub model: Option<String>,
}

impl Molly {
    /// Who names a chat: the model set for titles in Settings, else the chat's own agent and
    /// model (an ACP chat's current model is in its session controls).
    pub fn titler(&self, t: &Thread) -> Option<Titler> {
        if let Some(m) = self.naming_model() {
            return Some(Titler { provider: m.provider, model: (!m.auto).then(|| m.id.clone()) });
        }
        let provider = match t.provider.is_empty() {
            false => crate::agent::spec(&t.provider)?.id,
            true => self.default_provider()?,
        };
        let model = t
            .control(ControlKind::Model)
            .map(|c| c.current.clone())
            .filter(|m| !m.is_empty())
            .or_else(|| t.model.clone());
        Some(Titler { provider, model })
    }
}

/// The agents that answer a one-shot prompt.
pub const ANSWERS_ONCE: [&str; 5] = ["claude", "codex", "antigravity", "opencode", "copilot"];

/// Runs `provider`'s CLI once, non-interactively, and returns what it wrote.
pub fn ask(provider: &str, bin: &Path, model: Option<&str>, prompt: &str) -> Result<String, String> {
    // npm's agents on Windows are `.cmd` files, which can't be given more than one line.
    let script = cfg!(windows) && bin.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("cmd"));
    let line = script.then(|| prompt.replace(['\r', '\n'], " "));
    let prompt = line.as_deref().unwrap_or(prompt);
    let mut cmd = crate::desktop::command(bin);
    match provider {
        "claude" => {
            cmd.args(["-p", prompt, "--tools", "", "--no-session-persistence", "--output-format", "text"]);
            cmd.args(["--model", model.unwrap_or("haiku")]);
        }
        "codex" => {
            cmd.args(["exec", "--skip-git-repo-check"]);
            if let Some(m) = model {
                cmd.args(["--model", m]);
            }
            cmd.arg(prompt);
        }
        "antigravity" => {
            cmd.args(["-p", prompt, "--output-format", "text"]);
            if let Some(m) = model {
                cmd.args(["--model", m]);
            }
        }
        "opencode" => {
            cmd.arg("run");
            if let Some(m) = model {
                cmd.args(["--model", m]);
            }
            cmd.arg(prompt);
        }
        "copilot" => {
            cmd.args(["-p", prompt]);
            if let Some(m) = model {
                cmd.args(["--model", m]);
            }
        }
        other => return Err(format!("{} can't name chats", crate::agent::provider_name(other))),
    }
    let empty = crate::agent::conn::ProbeDir::new("ask").map_err(|e| e.to_string())?;
    cmd.current_dir(empty.path()).stdin(Stdio::null());
    let out = output_within(PATIENCE, &mut cmd, provider)?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let name = crate::agent::provider_name(provider);
        return Err(err.lines().find(|l| !l.trim().is_empty()).unwrap_or(name).to_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// How long an agent has to write a few words. One that's offline or waits for a sign-in may never.
const PATIENCE: Duration = Duration::from_secs(120);

/// All `cmd` writes until it ends, which it has `limit` to do. Quitting Molly ends it too.
fn output_within(limit: Duration, cmd: &mut Command, provider: &str) -> Result<Output, String> {
    let mut child = crate::agent::conn::ProbeChild::spawn(cmd.stdout(Stdio::piped()).stderr(Stdio::piped()))
        .map_err(|e| e.to_string())?;
    // Read as it writes: a full pipe would hold it up for good.
    let (stdout, stderr) = (child.0.stdout.take().map(all_of), child.0.stderr.take().map(all_of));
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.0.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                return Err(format!("{} took too long to answer", crate::agent::provider_name(provider)));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    // What it started goes with it, and lets go of what's being read.
    drop(child);
    let read = |pipe: Option<JoinHandle<Vec<u8>>>| pipe.and_then(|pipe| pipe.join().ok()).unwrap_or_default();
    Ok(Output { status, stdout: read(stdout), stderr: read(stderr) })
}

/// Reads `pipe` to its end on a thread of its own.
fn all_of(mut pipe: impl Read + Send + 'static) -> JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut all = Vec::new();
        let _ = pipe.read_to_end(&mut all);
        all
    })
}

impl Molly {
    /// Asks for a new title for a chat in the background; the chat keeps its name until one
    /// arrives.
    pub fn regenerate_title(&mut self, id: usize) {
        self.overlay = None;
        let Some(t) = self.threads.iter().find(|t| t.id == id) else { return };
        let Some(prompt) = prompt(t) else {
            self.notify("This chat has no messages to name it from yet.");
            return;
        };
        let fallback = fallback(t);
        let original = t.title.clone();
        if !self.titling.insert(id) {
            return;
        }
        // Tests never start a real agent; production asks the chat's model, or the title model.
        let asker = if cfg!(test) {
            None
        } else {
            self.titler(t).and_then(|titler| {
                let bin = self.provider_bin(titler.provider)?;
                Some((titler, bin))
            })
        };
        self.spawn_job(move || {
            let answer = match asker {
                Some((titler, bin)) => ask(titler.provider, &bin, titler.model.as_deref(), &prompt).and_then(|a| {
                    clean(&a).ok_or_else(|| format!("{} gave no title", crate::agent::provider_name(titler.provider)))
                }),
                None => fallback.ok_or_else(|| "No coding agent is set up".to_owned()),
            };
            Box::new(move |s: &mut Molly| {
                s.titling.remove(&id);
                let Some(t) = s.threads.iter_mut().find(|t| t.id == id && t.title == original) else { return };
                match answer {
                    Ok(title) => t.title = title,
                    Err(why) => s.notify(format!("Couldn't regenerate the title: {why}")),
                }
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::hermetic;

    /// A folder with a stand-in agent that runs `script`.
    #[cfg(unix)]
    fn stand_in(name: &str, script: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("molly-titles-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("claude");
        std::fs::write(&bin, format!("#!/bin/sh\ncd '{}'\n{script}\n", dir.display())).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, bin)
    }

    /// One that never answers would otherwise work on after Molly has quit, and nothing could end it.
    #[cfg(unix)]
    #[test]
    fn an_agent_asked_for_a_title_is_one_molly_ends_when_it_quits() {
        let (dir, bin) = stand_in("hang", "echo $$ > pid\nexec sleep 20");
        let asking = std::thread::spawn(move || ask("claude", &bin, None, "Name this chat"));
        let deadline = Instant::now() + Duration::from_secs(10);
        let pid: u32 = loop {
            if let Some(pid) = std::fs::read_to_string(dir.join("pid")).ok().and_then(|p| p.trim().parse().ok()) {
                break pid;
            }
            assert!(Instant::now() < deadline, "the stand-in agent never started");
            std::thread::sleep(Duration::from_millis(10));
        };
        let known = crate::agent::conn::probes().contains(&pid);
        // SAFETY: the stand-in this test started, still being waited for by `ask`.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        assert!(asking.join().unwrap().is_err());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(known, "quitting ends the agents Molly knows of, and it doesn't know this one");
    }

    #[cfg(unix)]
    #[test]
    fn an_agent_that_never_names_a_chat_is_given_up_on_and_a_wordy_one_is_heard_out() {
        let (dir, bin) = stand_in("slow", "exec sleep 20");
        let asked = Instant::now();
        let answer = output_within(Duration::from_millis(300), &mut Command::new(&bin), "claude");
        assert_eq!(answer.unwrap_err(), "Claude Code took too long to answer");
        assert!(asked.elapsed() < Duration::from_secs(10));
        std::fs::remove_dir_all(&dir).unwrap();

        // More on both than a pipe holds.
        let much = "head -c 300000 /dev/zero | tr '\\0' 'e' >&2\nhead -c 300000 /dev/zero | tr '\\0' 'o'";
        let (dir, bin) = stand_in("wordy", much);
        assert_eq!(ask("claude", &bin, None, "Name this chat").map(|a| a.len()), Ok(300_000));
        std::fs::write(&bin, "#!/bin/sh\necho 'Sign in first' >&2\nexit 1\n").unwrap();
        assert_eq!(ask("claude", &bin, None, "Name this chat"), Err("Sign in first".into()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_design_is_named_after_what_was_asked_for() {
        assert_eq!(title_from_prompt("/design a tide page\n\nPut it in design 1."), "A tide page");
        assert_eq!(title_from_prompt("/design"), "/design");
        assert_eq!(title_from_prompt("/designs of old"), "/designs of old");
    }

    #[test]
    fn a_long_message_names_its_chat_in_whole_words() {
        let asked = "Make the sidebar remember which folders were open, and put new chats at the top";
        assert_eq!(title_from_prompt(asked), "Make the sidebar remember which folders were open, and put");
        assert_eq!(
            title_from_prompt("Look at the export button in Safari, where a press does nothing"),
            "Look at the export button in Safari, where a press does"
        );
        let word = "a".repeat(80);
        assert_eq!(title_from_prompt(&word), word[..TITLE_CHARS]);
        assert_eq!(clean(asked).as_deref(), Some("Make the sidebar remember which folders were open, and put"));

        // As it was saved before: made again from the message, or left with its whole words.
        let mut t = Thread::new(1, "Make the sidebar remember which folders w…".into(), None);
        t.items.push(Item::User { text: asked.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
        t.mend_title();
        assert_eq!(t.title, title_from_prompt(asked));
        let mut t = Thread::new(1, "Make the sidebar remember which folders w…".into(), None);
        t.mend_title();
        assert_eq!(t.title, "Make the sidebar remember which folders");
        // A name someone typed stays theirs.
        let mut t = Thread::new(1, "Later…".into(), None);
        t.mend_title();
        assert_eq!(t.title, "Later…");
    }

    #[test]
    fn answers_clean_into_titles() {
        assert_eq!(clean("\n\"Fix the login redirect.\"\n").as_deref(), Some("Fix the login redirect"));
        assert_eq!(clean("Title: Add retry backoff").as_deref(), Some("Add retry backoff"));
        assert_eq!(clean("**Speed up the build**").as_deref(), Some("Speed up the build"));
        assert_eq!(clean("  \n "), None);
    }

    #[test]
    fn without_claude_the_first_line_names_the_chat() {
        let mut s = hermetic();
        let mut t = Thread::new(1, "x".into(), None);
        t.push(Item::User {
            text: "Make the sidebar remember its width\nand more".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        s.threads.push(t);
        s.regenerate_title(1);
        assert_eq!(s.threads[0].title, "Make the sidebar remember its width");
        assert!(s.titling.is_empty());
        assert!(prompt(&s.threads[0]).unwrap().contains("First message:\nMake the sidebar"));
    }

    #[test]
    fn a_generated_title_does_not_overwrite_a_manual_rename() {
        let mut s = hermetic();
        let mut t = Thread::new(1, "Original title".into(), None);
        t.push(Item::User {
            text: "Generated title".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        s.threads.push(t);
        s.defer_jobs();
        s.regenerate_title(1);
        s.begin_rename(1);
        s.rename_input = rune::TextEdit::new("Manual title");
        s.commit_rename();
        s.finish_jobs();
        assert_eq!(s.threads[0].title, "Manual title");
        assert!(s.titling.is_empty());
    }

    #[test]
    fn the_chat_names_itself_unless_settings_pick_a_title_model() {
        use crate::agent::models::ModelOption;
        use crate::thread::{Control, ControlKind};
        let mut s = hermetic();
        let mut t = Thread::new(1, "x".into(), None);
        t.provider = "antigravity".into();
        t.model = Some("saved-model".into());
        s.threads.push(t);
        let thread = &s.threads[0];
        // The chat's own agent and model.
        assert_eq!(s.titler(thread), Some(Titler { provider: "antigravity", model: Some("saved-model".into()) }));
        // An ACP chat's current model lives in its session controls, which win over the saved one.
        s.threads[0].controls.push(Control {
            id: "model".into(),
            name: "Model".into(),
            kind: ControlKind::Model,
            current: "live-model".into(),
            choices: Vec::new(),
            boolean: false,
        });
        assert_eq!(s.titler(&s.threads[0]), Some(Titler { provider: "antigravity", model: Some("live-model".into()) }));
        // A model picked for titles in Settings replaces the chat's.
        s.models.push(ModelOption {
            id: "cheap".into(),
            name: "Cheap".into(),
            provider: "codex",
            ..Default::default()
        });
        s.title_model = Some("cheap".into());
        assert_eq!(s.titler(&s.threads[0]), Some(Titler { provider: "codex", model: Some("cheap".into()) }));
    }

    #[test]
    #[cfg(unix)]
    fn an_agent_names_a_chat_from_an_empty_folder_of_molly_s() {
        use std::os::unix::fs::PermissionsExt;
        let bin = std::env::temp_dir().join(format!("molly-titler-{}", std::process::id()));
        std::fs::write(&bin, "#!/bin/sh\npwd -P\nls -A\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        for agent in ANSWERS_ONCE {
            let said = ask(agent, &bin, None, "Name it").unwrap();
            let mut lines = said.lines();
            let folder = Path::new(lines.next().unwrap());
            assert!(folder.parent().unwrap().to_string_lossy().contains("molly-test-empty-"), "{agent}: {said}");
            assert_eq!(lines.next(), None, "{agent}: nothing is in it");
            assert!(!folder.exists(), "{agent}: it goes again");
        }
        std::fs::remove_file(&bin).unwrap();
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    #[test]
    fn an_agent_npm_installed_can_name_a_chat() {
        let dir = std::env::temp_dir().join(format!("molly-title-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&dir).unwrap();
        let (bin, heard) = (dir.join("claude.cmd"), dir.join("heard.txt"));
        std::fs::write(&bin, "@echo %*> \"%~dp0heard.txt\"\r\n@echo Fix the login\r\n").unwrap();
        let asked = "Write a title.\n\nFirst message:\r\nThe login is broken & slow";
        for agent in super::ANSWERS_ONCE {
            assert_eq!(super::ask(agent, &bin, None, asked).as_deref().map(str::trim), Ok("Fix the login"), "{agent}");
            let heard = std::fs::read_to_string(&heard).unwrap();
            assert!(heard.contains("Write a title.  First message:  The login is broken & slow"), "{agent}: {heard}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
