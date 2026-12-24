//! Skills and custom commands: reusable instructions the composer offers to every agent.
//! A skill is a folder with a `SKILL.md` (in Molly's own `skills` folder or Claude Code's);
//! a command is one markdown file whose `/name` expands to its text when sent.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// One skill from a `SKILL.md`: its name, when to use it, and where its instructions are.
/// The instructions stay in the file: an agent reads them when it uses the skill, so picking
/// one never puts a page of text in the message.
#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// Empty for the one that comes with Molly.
    pub path: PathBuf,
}

const DESIGN_TEXT: &str = include_str!("design/guide.md");

/// The skill that comes with Molly, for designs on the board. It's on offer once the person adds
/// it (`SettingsState::design`). An agent reads it with a tool of Molly's: some ask the person
/// before they open a file outside the project.
pub static DESIGN: LazyLock<Skill> = LazyLock::new(|| Skill::read(DESIGN_TEXT, String::new(), PathBuf::new()));

/// With `DESIGN` added its name is Molly's, whoever else has a skill or a command by it.
pub fn taken(name: &str, design: bool) -> bool {
    design && name == DESIGN.name
}

impl Skill {
    fn read(text: &str, folder: String, path: PathBuf) -> Skill {
        let (meta, body) = split_front(text);
        Skill {
            name: meta_line(&meta, "name").unwrap_or(folder),
            description: meta_line(&meta, "description").unwrap_or_else(|| first_line(&body)),
            path,
        }
    }
}

/// One custom command: `/name` expands to its body, `$ARGUMENTS` and all.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub name: String,
    pub description: String,
    pub body: String,
}

/// Everything found under the user's folders.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Book {
    pub skills: Vec<Skill>,
    pub commands: Vec<Command>,
    /// The person's own text for `DESIGN`, used instead of Molly's.
    own_design: Option<PathBuf>,
}

impl Book {
    pub fn load(home: Option<&Path>) -> Book {
        let own_design =
            home.map(|home| homes(home, "skills")[0].join("design/SKILL.md")).filter(|path| path.is_file());
        Book { skills: discover(home), commands: custom_commands(home), own_design }
    }

    /// The skills on offer, `DESIGN` first when it's added.
    pub fn offered(&self, design: bool) -> impl Iterator<Item = &Skill> {
        design.then(|| &*DESIGN).into_iter().chain(self.skills.iter().filter(move |s| !taken(&s.name, design)))
    }

    /// The instructions of the skill that comes with Molly, for an agent that asks for them.
    pub(crate) fn guide(&self, name: &str) -> Option<String> {
        if name != DESIGN.name {
            return None;
        }
        let body = |text: &str| split_front(text).1;
        let own = self.own_design.as_ref().and_then(|path| std::fs::read_to_string(path).ok()).map(|text| body(&text));
        Some(own.filter(|text| !text.trim().is_empty()).unwrap_or_else(|| body(DESIGN_TEXT)))
    }
}

/// `text` split into its frontmatter (between `---` lines) and the rest.
fn split_front(text: &str) -> (String, String) {
    if let Some(rest) = text.strip_prefix("---")
        && let Some(end) = rest.find("\n---")
    {
        let body = rest[end + 4..].trim_start_matches(['\n', '\r']).to_owned();
        return (rest[..end].to_owned(), body);
    }
    (String::new(), text.to_owned())
}

/// One `key: value` from frontmatter.
fn meta_line(meta: &str, key: &str) -> Option<String> {
    meta.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == key).then(|| v.trim().trim_matches(['"', '\'']).to_owned()).filter(|v| !v.is_empty())
    })
}

/// The first non-empty line, for a description when none is written.
fn first_line(body: &str) -> String {
    body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().chars().take(120).collect()
}

/// The folders a kind of file comes from, Molly's first (so its own wins a shared name).
fn homes(home: &Path, folder: &str) -> [PathBuf; 3] {
    [home.join(".molly").join(folder), home.join(".claude").join(folder), home.join(".agents").join(folder)]
}

/// Skills in Molly's folder, Claude Code's and the shared agents folder, each one's `SKILL.md`.
pub fn discover(home: Option<&Path>) -> Vec<Skill> {
    let Some(home) = home else { return Vec::new() };
    let mut out = Vec::new();
    for dir in homes(home, "skills") {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path().join("SKILL.md");
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            out.push(Skill::read(&text, entry.file_name().to_string_lossy().into_owned(), path));
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}

/// Custom commands: `<name>.md` in Molly's folder or Claude Code's.
pub fn custom_commands(home: Option<&Path>) -> Vec<Command> {
    let Some(home) = home else { return Vec::new() };
    let mut out = Vec::new();
    for dir in homes(home, "commands") {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let (meta, body) = split_front(&text);
            let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let description = meta_line(&meta, "description").unwrap_or_else(|| first_line(&body));
            out.push(Command { name, description, body });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}

/// The skill a message starts with (`/name` then the rest), if Molly knows one by that name.
pub fn leading<'a>(text: &'a str, skills: impl IntoIterator<Item = &'a Skill>) -> Option<(&'a Skill, &'a str)> {
    let rest = text.strip_prefix('/')?;
    let (name, rest) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    skills.into_iter().find(|s| s.name == name).map(|s| (s, rest.trim()))
}

/// How an agent that doesn't know a skill is pointed at it: the instructions are read from
/// the file when needed, as a skill is meant to be used. Molly's own isn't called a skill, as an
/// agent can have one of its own by that name and would use that.
pub fn pointer(skill: &Skill, rest: &str) -> String {
    let head = if skill.path.as_os_str().is_empty() {
        format!(
            "Make this on Molly's board. First call Molly's board_read tool with {{\"guide\":\"{}\"}} and follow what it says.",
            skill.name
        )
    } else {
        format!("Use the “{}” skill: read {} and follow its instructions.", skill.name, skill.path.display())
    };
    if rest.is_empty() { head } else { format!("{head}\n\n{rest}") }
}

/// A command's body with its arguments filled in: `$ARGUMENTS` where it says so, else
/// appended after the text.
pub fn expand(body: &str, args: &str) -> String {
    let args = args.trim();
    if body.contains("$ARGUMENTS") {
        return body.replace("$ARGUMENTS", args);
    }
    if args.is_empty() { body.to_owned() } else { format!("{}\n\n{args}", body.trim_end()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("molly-skills-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn skills_and_commands_come_from_molly_and_claude_folders() {
        let home = home("load");
        std::fs::create_dir_all(home.join(".molly/skills/review")).unwrap();
        std::fs::write(
            home.join(".molly/skills/review/SKILL.md"),
            "---\nname: careful-review\ndescription: Check a diff closely\n---\nRead the diff twice.\n",
        )
        .unwrap();
        std::fs::create_dir_all(home.join(".claude/skills/deploy")).unwrap();
        std::fs::write(home.join(".claude/skills/deploy/SKILL.md"), "Ship it safely.\nCheck the tag first.\n").unwrap();
        std::fs::create_dir_all(home.join(".molly/commands")).unwrap();
        std::fs::write(home.join(".molly/commands/fix.md"), "Fix the failing test in $ARGUMENTS.\n").unwrap();
        std::fs::create_dir_all(home.join(".claude/commands")).unwrap();
        std::fs::write(
            home.join(".claude/commands/note.md"),
            "---\ndescription: Leave a note\n---\nWrite a short note.\n",
        )
        .unwrap();
        // Not markdown files or folders: ignored.
        std::fs::write(home.join(".molly/commands/readme.txt"), "nope").unwrap();

        let book = Book::load(Some(&home));
        let skills: Vec<&str> = book.skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(skills, ["careful-review", "deploy"]);
        assert_eq!(book.skills[0].description, "Check a diff closely");
        assert_eq!(book.skills[1].description, "Ship it safely.");
        assert!(
            book.skills[1].path.ends_with(".claude/skills/deploy/SKILL.md"),
            "it keeps where the instructions are, not the text"
        );
        let commands: Vec<(&str, &str)> =
            book.commands.iter().map(|c| (c.name.as_str(), c.description.as_str())).collect();
        assert_eq!(commands, [("fix", "Fix the failing test in $ARGUMENTS."), ("note", "Leave a note")]);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_skill_is_found_by_its_leading_name_and_pointed_at_by_path() {
        let skills = vec![Skill {
            name: "trim".into(),
            description: String::new(),
            path: "/h/.agents/skills/trim/SKILL.md".into(),
        }];
        let (skill, rest) = leading("/trim the AGENTS.md  ", &skills).unwrap();
        assert_eq!((skill.name.as_str(), rest), ("trim", "the AGENTS.md"));
        assert_eq!(leading("/trim", &skills).map(|(_, r)| r), Some(""));
        assert!(
            leading("/trimmed x", &skills).is_none()
                && leading("trim x", &skills).is_none()
                && leading("/other", &skills).is_none()
        );
        assert_eq!(
            pointer(&skills[0], ""),
            "Use the “trim” skill: read /h/.agents/skills/trim/SKILL.md and follow its instructions."
        );
        assert!(pointer(&skills[0], "the AGENTS.md").ends_with("instructions.\n\nthe AGENTS.md"));
    }

    #[test]
    fn design_comes_with_molly_and_its_name_is_mollys_while_its_added() {
        let theirs = Skill {
            name: "design".into(),
            description: "Theirs".into(),
            path: "/h/.claude/skills/design/SKILL.md".into(),
        };
        let trim =
            Skill { name: "trim".into(), description: String::new(), path: "/h/.claude/skills/trim/SKILL.md".into() };
        let book = Book { skills: vec![theirs.clone(), trim.clone()], ..Book::default() };
        assert_eq!(book.offered(false).collect::<Vec<_>>(), [&theirs, &trim]);
        assert_eq!(book.offered(true).collect::<Vec<_>>(), [&*DESIGN, &trim]);
        assert_eq!(
            (DESIGN.name.as_str(), DESIGN.description.as_str()),
            ("design", "Make a page or an app screen on the board, to try and change by hand")
        );

        let (skill, rest) = leading("/design a checkout", book.offered(true)).unwrap();
        let text = pointer(skill, rest);
        assert!(
            text.contains(r#"board_read tool with {"guide":"design"}"#) && text.ends_with("\n\na checkout"),
            "{text}"
        );
        assert!(!text.contains("skill"), "an agent with a design skill of its own would use that: {text}");
    }

    #[test]
    fn the_design_guide_is_short_and_a_persons_own_replaces_it() {
        let home = home("design");
        let built_in = Book::load(Some(&home)).guide("design").unwrap();
        assert!(
            built_in.starts_with("A design is") && built_in.chars().count() < 3_200,
            "each use pays for it: {}",
            built_in.chars().count()
        );
        assert!(Book::default().guide("trim").is_none());

        let own = home.join(".molly/skills/design/SKILL.md");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, "---\nname: design\n---\nOnly in our blue.\n").unwrap();
        let book = Book::load(Some(&home));
        assert_eq!(book.guide("design").unwrap().trim(), "Only in our blue.");
        assert_eq!(book.offered(true).collect::<Vec<_>>(), [&*DESIGN], "still one, still read through Molly");
        std::fs::write(&own, "---\nname: design\n---\n\n").unwrap();
        assert_eq!(book.guide("design").unwrap(), built_in, "an empty one says nothing");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn no_folders_is_no_skills() {
        assert_eq!(Book::load(None), Book::default());
        let home = home("empty");
        assert_eq!(Book::load(Some(&home)), Book::default());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn arguments_fill_a_command() {
        assert_eq!(expand("Fix $ARGUMENTS now.", " the build "), "Fix the build now.");
        assert_eq!(expand("Look around.", "src/main.rs"), "Look around.\n\nsrc/main.rs");
        assert_eq!(expand("Look around.", " "), "Look around.");
    }
}
