//! Chat threads and their timelines: what the user said, what the agent replied, the tools it
//! ran, and the approvals it asked for. Metadata persists in the workspace file; each
//! timeline persists in its own file so a long transcript never rewrites the others.

mod history;
pub(crate) use history::{History, Row, Rows, Tail, turn_start};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThreadStatus {
    #[default]
    Idle,
    Working,
    Waiting,
}

#[derive(Clone, Copy, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolState {
    Running,
    Done,
    Failed,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalState {
    Pending,
    Sending,
    Allowed,
    Denied,
    Expired,
}

#[derive(Clone, Debug, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    User {
        text: String,
        /// Files sent with the message.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Attachment>,
        /// Parts of web pages sent with the message, shown as chips (`browser_pick.rs`).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        context: Vec<ContextRef>,
        /// The chat's folder as it was before this message's turn (`checkpoints.rs`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checkpoint: Option<Checkpoint>,
    },
    Assistant {
        text: String,
    },
    /// The agent's visible reasoning, collapsed by default.
    Thought {
        text: String,
    },
    Tool {
        id: String,
        name: String,
        summary: String,
        state: ToolState,
        #[serde(default)]
        output: String,
        /// File edits the tool made or proposes, as line diffs.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        diffs: Vec<FileDiff>,
        /// What a sub-agent this tool started did, in order (Claude's Task/Agent tool).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        steps: Vec<ToolStep>,
    },
    /// Something an agent put in front of the person on its own: a picture, a file, a folder or
    /// a link, as a card (`shown.rs`).
    Shown {
        what: ShownKind,
        /// Where it is: a path on disk, the address of a link, or ids on the chat's board.
        target: String,
        name: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        caption: String,
        /// What the card says under the name: a picture's size, a file's weight, a link's address.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
        /// A picture's pixels, so its card keeps its shape while it loads.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<[u32; 2]>,
    },
    /// The agent's task list for the current turn (Claude's todos, Codex and ACP plans).
    Plan {
        entries: Vec<PlanEntry>,
    },
    Approval {
        request_id: String,
        tool: String,
        summary: String,
        detail: String,
        state: ApprovalState,
        /// The choices the agent offers, in its order.
        #[serde(default)]
        options: Vec<ApprovalOption>,
        #[serde(default)]
        diffs: Vec<FileDiff>,
        /// Label of the option the user picked.
        #[serde(default)]
        choice: Option<String>,
    },
    /// The agent needs the user to sign in with one of its own methods.
    SignIn {
        provider: String,
        methods: Vec<AuthMethod>,
        #[serde(default)]
        done: bool,
    },
    /// The chat moved to another model: a divider in the transcript saying from what to what.
    /// `handoff` is set when the agent changed too and the new one was given the conversation.
    Switch {
        from: String,
        to: String,
        #[serde(default)]
        handoff: bool,
    },
    Notice {
        text: String,
        error: bool,
        #[serde(default)]
        action: Option<NoticeAction>,
    },
    /// Details an MCP server or the agent asks the user to fill in (an elicitation), or a page
    /// it asks them to open (`url`).
    Form {
        request_id: String,
        /// Who asks: the MCP server's name, or the agent's.
        source: String,
        message: String,
        #[serde(default)]
        fields: Vec<FormField>,
        #[serde(default)]
        url: Option<String>,
        state: FormState,
        /// Sent answers or unsent edits on an expired request, with secrets omitted or masked.
        #[serde(default)]
        answers: Vec<(String, String)>,
    },
}

impl Item {
    /// A file, folder or link an agent showed without a word about it: several in a row are one list.
    pub fn is_listed(&self) -> bool {
        matches!(self, Item::Shown { what: ShownKind::File | ShownKind::Folder | ShownKind::Link, caption, .. } if caption.is_empty())
    }

    /// The questions of a form that is nothing else: each is asked on its own.
    pub fn questions(&self) -> Option<&[FormField]> {
        match self {
            Item::Form { fields, url: None, .. } if !fields.is_empty() && fields.iter().all(FormField::is_question) => {
                Some(fields)
            }
            _ => None,
        }
    }

    /// The person stopped the turn here.
    pub(crate) fn says_stopped(&self) -> bool {
        matches!(self, Item::Notice { text, error: false, .. } if text == "Stopped")
    }

    /// The first of them in its agent's words. A question that comes alone is the form's own message:
    /// its field can be called as little as "Choice".
    pub(crate) fn first_question(&self) -> Option<&str> {
        let Item::Form { message, .. } = self else { return None };
        match self.questions()? {
            [_] if !message.trim().is_empty() => Some(message),
            fields => fields.first().map(|field| field.title.as_str()),
        }
    }

    /// Whether the chat box asks it (`pages::ask`), so the conversation leaves it out. A plan is
    /// there to be read, so it stays in the conversation too.
    pub fn asked_on_box(&self) -> bool {
        match self {
            Item::Approval { state: ApprovalState::Pending, .. } => true,
            Item::Form { state: FormState::Pending, .. } => self.questions().is_some(),
            _ => false,
        }
    }
}

/// What a shown card holds.
#[derive(Clone, Copy, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShownKind {
    Image,
    File,
    Folder,
    Link,
    /// What the agent put on the chat's board (`board/told.rs`).
    Board,
}

#[derive(Clone, Copy, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormState {
    Pending,
    Sending,
    Sent,
    Declined,
    Expired,
}

/// One field of a form, from the requester's JSON schema.
#[derive(Clone, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
pub struct FormField {
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub kind: FieldKind,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<FieldValue>,
    /// A password, token or PIN: masked as it's typed, and never kept in the chat.
    #[serde(default)]
    pub secret: bool,
    /// Answers in the person's own words are as good as the ones offered.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
}

impl FormField {
    /// Whether it can be asked on its own, as a question with its answers under it.
    fn is_question(&self) -> bool {
        self.required
            && !self.secret
            && match &self.kind {
                FieldKind::Choice { options } | FieldKind::Multi { options, .. } => !options.is_empty(),
                FieldKind::Text { .. } => self.open,
                FieldKind::Number { .. } | FieldKind::Bool => false,
            }
    }
}

#[derive(Clone, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FieldKind {
    Text {
        /// `email`, `uri`, `date` or `date-time`.
        #[serde(default)]
        format: Option<String>,
        #[serde(default)]
        min_len: Option<u32>,
        #[serde(default)]
        max_len: Option<u32>,
    },
    /// Bounds as the schema wrote them (decimal text).
    Number {
        integer: bool,
        #[serde(default)]
        min: Option<String>,
        #[serde(default)]
        max: Option<String>,
    },
    Bool,
    Choice {
        options: Vec<FieldOption>,
    },
    Multi {
        options: Vec<FieldOption>,
        #[serde(default)]
        min: Option<u32>,
        #[serde(default)]
        max: Option<u32>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Hash, Eq, Serialize, Deserialize)]
pub struct FieldOption {
    pub value: String,
    pub label: String,
    /// What choosing it means.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// What it would look like, drawn in plain characters.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preview: String,
}

#[derive(Clone, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldValue {
    Text(String),
    Bool(bool),
    List(Vec<String>),
}

/// A checkpoint commit and the folder it was taken in (`checkpoints.rs`). Older saves hold
/// only the commit; their folder is unknown, so they can't be restored.
#[derive(Clone, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
#[serde(from = "CheckpointSaved")]
pub struct Checkpoint {
    pub commit: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
}

/// A file that differs after a turn from how it was before, whatever changed it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Touched {
    pub path: String,
    /// Lines added and removed, unless it isn't text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<(usize, usize)>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum CheckpointSaved {
    Commit(String),
    Full {
        commit: String,
        #[serde(default)]
        dir: String,
    },
}

impl From<CheckpointSaved> for Checkpoint {
    fn from(saved: CheckpointSaved) -> Checkpoint {
        match saved {
            CheckpointSaved::Commit(commit) => Checkpoint { commit, dir: String::new() },
            CheckpointSaved::Full { commit, dir } => Checkpoint { commit, dir },
        }
    }
}

/// The next step a notice offers, so an error is never a dead end.
#[derive(Clone, Copy, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeAction {
    OpenProviders,
    ProviderUnavailable {
        newer_messages: usize,
    },
    Reconnect,
    /// Send the chat's last message to the agent again.
    SendAgain,
    /// A usage limit resets at `at` (Unix seconds): wait for it, then continue (`limits.rs`).
    ResumeAtReset {
        at: i64,
    },
    /// The chat is waiting for the reset at `at`.
    CancelResume {
        at: i64,
    },
    /// The chat's worktree couldn't be re-created and its messages wait (`worktrees.rs`).
    WorktreeFailed,
    /// The chat's folder is gone and its messages wait for the user to choose another.
    FolderMissing,
    CheckpointFailed,
}

/// A chat's notice when Molly quits with a message still waiting to go.
pub const NOT_SENT_YET: &str = "Not sent yet. Molly will try again on startup if the agent is ready.";
/// The one for a message the disk wouldn't take. It goes out once Molly can save again.
pub const NOT_SAVED: &str = "Couldn’t save the message. It hasn’t been sent.";

/// A file or folder the user attached to a message. A folder's path ends in a separator.
#[derive(Clone, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub path: String,
    pub name: String,
    /// The picture's type (`image/png`) when the agent can look at it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

impl Attachment {
    /// A file on disk (folders and missing files aren't attachments).
    pub fn from_path(path: &std::path::Path) -> Option<Attachment> {
        if !path.is_file() {
            return None;
        }
        let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let image = match ext.as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "gif" => Some("image/gif"),
            "webp" => Some("image/webp"),
            _ => None,
        };
        Some(Attachment {
            path: path.to_string_lossy().into_owned(),
            name: path.file_name()?.to_string_lossy().into_owned(),
            image: image.map(str::to_owned),
        })
    }

    /// A folder on disk, for the agent to look through.
    pub fn from_folder(path: &std::path::Path) -> Option<Attachment> {
        let name = path.file_name().filter(|_| path.is_dir())?.to_string_lossy().into_owned();
        let path = path.to_string_lossy();
        Some(Attachment {
            path: format!("{}{}", path.trim_end_matches(std::path::is_separator), std::path::MAIN_SEPARATOR),
            name,
            image: None,
        })
    }

    pub fn is_folder(&self) -> bool {
        self.path.ends_with(std::path::is_separator)
    }

    /// Whether it's still where it was.
    pub fn is_there(&self) -> bool {
        let path = std::path::Path::new(&self.path);
        if self.is_folder() { path.is_dir() } else { path.is_file() }
    }
}

/// A pull request or issue linked to a chat (`links.rs`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadLink {
    pub kind: LinkKind,
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    /// The state GitHub reports: `OPEN`, `CLOSED`, `MERGED`…
    #[serde(default)]
    pub state: String,
    /// A pull request's checks as one word: `pass`, `fail`, `pending`, when known.
    #[serde(default)]
    pub checks: Option<String>,
    /// It's in the repository the chat works in, so its number alone names it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own: bool,
    #[serde(skip)]
    pub refresh: crate::links::Refresh,
}

impl ThreadLink {
    /// How a pull request that's over ended. Its checks are no news then.
    pub(crate) fn ended(&self) -> Option<&'static str> {
        match (self.kind, self.state.as_str()) {
            (LinkKind::PullRequest, "MERGED") => Some("Merged"),
            (LinkKind::PullRequest, "CLOSED") => Some("Closed"),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    PullRequest,
    Issue,
}

impl LinkKind {
    pub fn noun(self) -> &'static str {
        match self {
            LinkKind::PullRequest => "pull request",
            LinkKind::Issue => "issue",
        }
    }
}

/// What kind of page context a chip carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextKind {
    /// An element picked on the page.
    Element,
    /// Text selected on the page.
    Selection,
    /// The page itself.
    Page,
    /// A pull request, from the Pull requests page.
    PullRequest,
    /// A screenshot of the page with a region or drawings marked on it.
    Annotation,
    Terminal,
    Diff,
    /// A line of a file open in the viewer.
    File,
    /// Things from a chat's board, with a picture of them.
    Board,
    /// A long paste, kept out of the message's own words.
    Pasted,
    /// The end of a failing check's log.
    Log,
}

impl ContextKind {
    /// What the agent is told the context is.
    pub(crate) fn noun(self) -> &'static str {
        match self {
            ContextKind::Element => "page element",
            ContextKind::Selection => "selected text",
            ContextKind::Page => "page",
            ContextKind::PullRequest => "pull request",
            ContextKind::Diff => "diff selection",
            ContextKind::File => "file line",
            ContextKind::Terminal => "terminal selection",
            ContextKind::Annotation => "marked-up screenshot",
            ContextKind::Board => "board",
            ContextKind::Pasted => "pasted text",
            ContextKind::Log => "check log",
        }
    }
}

/// Context sent along with a message. The chip shows `title`, `source` (the
/// page's host) and the person's `note` on it; the agent reads `body` with the note beside it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ContextRef {
    pub kind: ContextKind,
    pub title: String,
    pub source: String,
    pub body: String,
    /// What the person wants done about this piece, written on it in the browser.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The file with a picture of it, which goes to the agent too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

impl ContextRef {
    pub fn new(
        kind: ContextKind,
        title: impl Into<String>,
        source: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        ContextRef {
            kind,
            title: title.into(),
            source: source.into(),
            body: body.into(),
            note: String::new(),
            picture: None,
        }
    }

    /// The same piece of the page, whatever note is on it.
    pub fn same_target(&self, other: &ContextRef) -> bool {
        (self.kind, &self.title, &self.source, &self.body) == (other.kind, &other.title, &other.source, &other.body)
    }

    pub(crate) fn picture_file(&self) -> Option<Attachment> {
        let path = self.picture.clone()?;
        let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned();
        Some(Attachment { path, name, image: Some("image/png".into()) })
    }

    /// One block for the agent: what the piece is, where from, and the person's request about it.
    pub fn for_agent(&self) -> String {
        let mut out =
            format!("<context type=\"{}\" source=\"{}\">\n{}", self.kind.noun(), self.source, self.body.trim_end());
        if let Some(picture) = self.picture_file() {
            out.push_str(&format!("\nA picture of it is attached as {}.", picture.name));
        }
        if !self.note.is_empty() {
            out.push_str(&format!("\nThe person's request about this {}: {}", self.kind.noun(), self.note));
        }
        out.push_str("\n</context>");
        out
    }
}

/// The message as the agent reads it: each piece of context (with its note), then what the
/// person typed.
pub fn with_context(text: &str, context: &[ContextRef]) -> String {
    let mut parts: Vec<String> = context.iter().map(ContextRef::for_agent).collect();
    if !text.is_empty() {
        parts.push(text.to_owned());
    }
    parts.join("\n\n")
}

/// The files that go to the agent with a message: the pictures of its context, then its own.
pub(crate) fn with_pictures(files: &[Attachment], context: &[ContextRef]) -> Vec<Attachment> {
    context.iter().filter_map(ContextRef::picture_file).chain(files.iter().cloned()).collect()
}

/// What the user sends: their words and the files with them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Prompt {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Attachment>,
    /// Setup may finish after the user has changed modes in a different chat.
    #[serde(skip)]
    pub access: Option<(crate::state::Permission, bool)>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub workflow: bool,
    #[serde(default)]
    pub delivery: PromptDelivery,
    #[serde(skip)]
    pub recovering: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_message: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_message: Option<usize>,
    #[serde(skip)]
    pub skip_checkpoint: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptDelivery {
    #[default]
    Legacy,
    Unsent,
    Uncertain,
}

impl Prompt {
    pub fn new(text: impl Into<String>, files: Vec<Attachment>) -> Prompt {
        Prompt {
            text: text.into(),
            files,
            access: None,
            workflow: false,
            delivery: PromptDelivery::Unsent,
            recovering: false,
            provider_message: None,
            checkpoint_message: None,
            skip_checkpoint: false,
        }
    }

    /// A message as its agent gets it, with its context.
    pub(crate) fn of(text: &str, files: &[Attachment], context: &[ContextRef]) -> Prompt {
        Prompt::new(with_context(text, context), with_pictures(files, context))
    }
}

/// One tool call a sub-agent made, shown inside the tool that started it.
#[derive(Clone, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
pub struct ToolStep {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub state: ToolState,
}

/// One file's change, as display lines prefixed `+`, `-` or a space (`…` marks skipped lines).
#[derive(Clone, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
pub struct FileDiff {
    pub path: String,
    pub patch: String,
}

impl FileDiff {
    pub fn stats(&self) -> (usize, usize) {
        let added = self.patch.lines().filter(|l| l.starts_with('+')).count();
        let removed = self.patch.lines().filter(|l| l.starts_with('-')).count();
        (added, removed)
    }

    /// Whether it writes the whole file, as for one that wasn't there: every line is added.
    pub fn is_new(&self) -> bool {
        !self.patch.is_empty() && self.patch.lines().all(|l| l.starts_with(['+', '…']))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Clone, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
pub struct PlanEntry {
    pub content: String,
    pub status: PlanStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
}

impl OptionKind {
    pub fn allows(self) -> bool {
        matches!(self, OptionKind::AllowOnce | OptionKind::AllowAlways)
    }
}

#[derive(Clone, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
pub struct ApprovalOption {
    pub id: String,
    /// The agent's own words for it. Empty for Molly's.
    pub label: String,
    pub kind: OptionKind,
    /// What an answer that lasts goes on allowing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
}

impl ApprovalOption {
    pub fn new(id: &str, label: &str, kind: OptionKind) -> ApprovalOption {
        ApprovalOption { id: id.to_owned(), label: label.to_owned(), kind, rule: None }
    }

    /// An answer that lasts, and what it goes on allowing.
    pub fn always(id: &str, covers: &str) -> ApprovalOption {
        ApprovalOption { rule: Some(covers.to_owned()), ..ApprovalOption::new(id, "", OptionKind::AllowAlways) }
    }
}

/// A sign-in method an agent offers. `terminal` methods run the agent's own login in Terminal;
/// the others ask the agent to sign in by itself (it opens the browser). Molly never sees
/// credentials either way.
#[derive(Clone, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
pub struct AuthMethod {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub terminal: Option<TerminalLogin>,
}

/// A sign-in the agent runs in a terminal. With `command`, that program (the older
/// `terminal-auth` metadata); without, the agent's own invocation plus `args`.
#[derive(Clone, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
pub struct TerminalLogin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// A slash command the agent accepts in prompts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    pub hint: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlKind {
    Mode,
    Model,
    Effort,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub value: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
}

/// A session setting the agent exposes (ACP modes, models and config options).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Control {
    pub id: String,
    pub name: String,
    pub kind: ControlKind,
    pub current: String,
    #[serde(default)]
    pub choices: Vec<Choice>,
    #[serde(default)]
    pub boolean: bool,
}

impl Control {
    pub fn current_name(&self) -> &str {
        self.choices.iter().find(|c| c.value == self.current).map(|c| c.name.as_str()).unwrap_or(&self.current)
    }
}

/// Context use the agent reported for its session.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub used: u64,
    pub size: u64,
    pub cost: Option<(f64, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RunPanel {
    Queue,
    /// The plan and the agents at work, over the box (`pages::progress`).
    Progress,
}

const STARTING: &str = "Starting";
/// Preparation shorter than this goes by without being named.
const MOMENT: std::time::Duration = std::time::Duration::from_secs(2);
/// An agent silent for longer than this is working on something, not starting.
const AGENT_STARTS_SECS: i64 = 10;

/// What Molly does before the agent can start, in words for the person waiting.
#[derive(Clone, Debug)]
pub struct Preparing {
    pub what: String,
    since: std::time::Instant,
}

impl Preparing {
    /// What is being prepared, once it takes longer than a moment.
    pub(crate) fn slow(&self) -> Option<&str> {
        (self.since.elapsed() >= MOMENT).then_some(self.what.as_str())
    }

    /// The same, already under way for a while.
    pub(crate) fn been_going(mut self) -> Preparing {
        self.since = self.since.checked_sub(MOMENT).unwrap_or(self.since);
        self
    }
}

impl From<&str> for Preparing {
    fn from(what: &str) -> Preparing {
        Preparing { what: what.into(), since: std::time::Instant::now() }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Thread {
    #[serde(skip)]
    pub panel: Option<RunPanel>,
    pub id: usize,
    pub title: String,
    pub project: Option<usize>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    /// Provider id (`claude`, `codex`) that owns this thread's agent session.
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: Option<String>,
    /// The account of that provider this chat runs as, by id, or empty for the provider's own
    /// sign-in. `None` until it first runs: it goes with the account new chats use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The provider's own session id, used to resume after a restart.
    #[serde(default)]
    pub session_id: Option<String>,
    /// The chat of the person's own, outside Molly, that this one was brought in from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brought_from: Option<crate::bring_in::Origin>,
    /// Parked sessions only, by `accounts::session_key`. The active provider owns session_id.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub sessions: std::collections::BTreeMap<String, String>,
    /// The agent this chat switched away from, as a session key; the next message carries the
    /// conversation so far to the new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_from: Option<String>,
    /// The agent (as a session key) and what it ran, as the last message was sent: the next one
    /// with another model starts under a divider saying so.
    #[serde(default)]
    pub ran: Option<(String, String)>,
    /// The model that last message ran, by id (`ran` names it as it read then).
    #[serde(default)]
    pub ran_model: Option<String>,
    /// Folder the agent runs in.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Persist the isolation request before Git starts. No folder is authorized until it succeeds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_title: Option<String>,
    /// Branch of the Git worktree Molly created for this thread (Worktree mode).
    #[serde(default)]
    pub worktree_branch: Option<String>,
    /// The worktree (its folder and branch) of the chat this one was copied from: what its messages
    /// say was done was done there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) copied_from: Option<(String, String)>,
    /// Molly removed the worktree (archived, or removed in Settings) and keeps the branch;
    /// it is re-created from the branch before the chat's next turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree_parked: bool,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
    #[serde(skip)]
    pub status: ThreadStatus,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unread: bool,
    #[serde(skip)]
    pub items: Vec<Item>,
    /// Assistant text still arriving (not yet a finished block).
    #[serde(skip)]
    pub streaming: String,
    /// Reasoning still arriving.
    #[serde(skip)]
    pub thinking: String,
    /// What the agent is doing beside working, while it lasts (retrying a request). Never saved.
    #[serde(skip)]
    pub agent_status: Option<String>,
    /// What Molly says for an agent that keeps trying, and what the agent said. Never saved.
    #[serde(skip)]
    pub trying: Option<(String, String)>,
    /// The agent's sign-in Molly is waiting on (the method's name), while it lasts. Never saved.
    #[serde(skip)]
    pub signing_in: Option<String>,
    /// Slash commands the live session accepts.
    #[serde(skip)]
    pub commands: Vec<SlashCommand>,
    /// Session settings the agent last showed (ACP agents). Saved so a reopened chat still
    /// lists its models and levels before a session starts; a fresh session replaces them.
    #[serde(default)]
    pub controls: Vec<Control>,
    #[serde(skip)]
    pub usage: Option<Usage>,
    /// What fills the context `usage` counts, as far as the agent says (`context_card.rs`).
    #[serde(skip)]
    pub context: crate::context_card::Context,
    /// Setup still running before the agent can start (a worktree being created).
    #[serde(skip)]
    pub preparing: Option<Preparing>,
    /// Messages held before dispatch; they go to the agent once setup finishes, or when
    /// Molly opens again if it quit first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<Prompt>,
    /// Delivery intents saved before handing messages to the adapter, until it goes idle.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued: Vec<Prompt>,
    /// Editable until dispatched. Restoring a chat never authorizes new work.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub followups: Vec<crate::drafts::Draft>,
    /// Messages archiving moved to `followups`: which message in the chat each one was (counted
    /// like `Prompt::checkpoint_message`), and the draft it became.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paused: Vec<(usize, crate::drafts::Draft)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<crate::workflow::Workflow>,
    /// The message that stood in the chat, waiting, before it was sent: it takes its place at once.
    #[serde(skip)]
    pub waited: Option<usize>,
    /// Stop was pressed and the agent hasn't ended its turn yet.
    #[serde(skip)]
    pub stopping: bool,
    /// When this chat's agent asks (`asks.rs`). `None`: as the chat that started it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<crate::state::Permission>,
    #[serde(skip)]
    pub queue_access: Option<(crate::state::Permission, bool)>,
    #[serde(skip)]
    pub turn_access: Option<(crate::state::Permission, bool)>,
    /// Bumped when Stop cancels setup, so a job that finishes late no longer sends `held`.
    #[serde(skip)]
    pub prep_gen: u64,
    /// When this chat continues on its own after a usage limit resets (`limits.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_at: Option<i64>,
    /// How that wait came about, and what goes on after it.
    #[serde(default, skip_serializing_if = "crate::limits::Wait::is_default")]
    pub limit_wait: crate::limits::Wait,
    /// Waiting for a dropped connection, to go on by itself (`reconnect.rs`).
    #[serde(skip)]
    pub reconnect: Option<crate::reconnect::Wait>,
    /// Pull requests and issues linked to this chat as context (`links.rs`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<ThreadLink>,
    /// A reasoning level an agent picked for this chat (`delegate_task`, `chat_set`). The slider's
    /// own level applies while it's `None`; moving the slider on this chat clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The chat's board (`board/`).
    #[serde(default, skip_serializing_if = "crate::board::model::Board::is_blank")]
    pub board: crate::board::model::Board,
    /// Compacting met a usage limit with messages queued behind it: what the chat was allowed to do,
    /// and when they go. Never saved, as a relaunch pauses every queue.
    #[serde(skip)]
    pub(crate) queue_later: Option<((crate::state::Permission, bool), i64)>,
    /// The chat that delegated this one (its answer goes back as a tool result).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegated_from: Option<usize>,
    /// Nobody has said anything here since that chat asked its task. Not known after a relaunch,
    /// which takes it that somebody has.
    #[serde(skip)]
    pub(crate) only_its_task: bool,
    /// Pin the original answer so continuing this chat cannot change an earlier task result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate_result: Option<Result<usize, String>>,
    /// The paired machine this chat runs on (`hosts.rs`); `None` is this Mac.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<crate::agent::remote::Run>,
    /// When the running turn started (seconds since the epoch), for the sidebar timer.
    #[serde(skip)]
    pub turn_since: Option<i64>,
    /// When the answer now arriving began, so a turn's time stops where its work did. Never saved.
    #[serde(skip)]
    pub answering: Option<i64>,
    /// How many seconds each turn worked, by the message it followed (counted from 1).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub worked: std::collections::BTreeMap<usize, u32>,
    /// Done for now: listed under Settled, out of Recent, until it's used again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub settled: bool,
    /// Out of Recent until this time (seconds since the epoch), then back as unread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_until: Option<i64>,
    /// Files that changed during a turn that ran commands, by the checkpoint before it.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub touched: std::collections::HashMap<String, Vec<Touched>>,
    /// Bumped whenever `items` changes so the store knows to save the timeline.
    #[serde(skip)]
    pub rev: u64,
    #[serde(skip)]
    history: std::sync::OnceLock<std::sync::Arc<history::History>>,
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Thread {
    /// Molly used to cut a title after 41 characters, often inside a word, and end it with "…".
    /// Such a title is made again from its message, or loses its broken end.
    pub(crate) fn mend_title(&mut self) {
        let Some(cut) = self.title.strip_suffix('…').filter(|cut| cut.chars().count() == 41) else { return };
        let asked = self.items.iter().find_map(|i| match i {
            Item::User { text, .. } => Some(title_from_prompt(text)),
            _ => None,
        });
        self.title = asked.filter(|title| title.starts_with(cut)).unwrap_or_else(|| start_of(cut, 40).to_owned());
    }

    /// A folder decision belongs to the user even across a quit and relaunch.
    pub fn waiting_for_folder(&self) -> bool {
        self.items.iter().any(|item| {
            matches!(
                item,
                Item::Notice { action: Some(NoticeAction::FolderMissing | NoticeAction::WorktreeFailed), .. }
            )
        })
    }

    /// The same words the notice in the chat has, short enough for a row.
    pub(crate) fn folder_trouble(&self) -> &'static str {
        let copy = self.items.iter().rev().find_map(|item| match item {
            Item::Notice {
                action: Some(action @ (NoticeAction::FolderMissing | NoticeAction::WorktreeFailed)),
                ..
            } => Some(*action == NoticeAction::WorktreeFailed),
            _ => None,
        });
        if copy == Some(true) { "Couldn’t open its copy" } else { "Its folder is gone" }
    }

    pub(crate) fn waiting_for_checkpoint(&self) -> bool {
        !self.held.is_empty()
            && self
                .items
                .iter()
                .any(|item| matches!(item, Item::Notice { action: Some(NoticeAction::CheckpointFailed), .. }))
    }

    pub(crate) fn clear_checkpoint_failure(&mut self) {
        for item in &mut self.items {
            if let Item::Notice { action: action @ Some(NoticeAction::CheckpointFailed), .. } = item {
                *action = None;
            }
        }
    }

    /// What the chat says between sending a message and the agent's first sign of work.
    pub(crate) fn starting(&self) -> Option<&str> {
        if let Some(p) = &self.preparing {
            return Some(p.slow().unwrap_or(STARTING));
        }
        let silent = self.thinking.trim().is_empty()
            && self.streaming.trim().is_empty()
            && matches!(self.items.last(), Some(Item::User { .. }));
        let fresh = self.turn_since.is_some_and(|since| crate::clock::now() - since < AGENT_STARTS_SECS);
        (silent && fresh).then_some(STARTING)
    }

    /// Whether the chat works in a worktree, or in one still being made.
    pub fn in_worktree(&self) -> bool {
        self.worktree_pending
            || self.worktree_branch.is_some()
            || self.preparing.as_ref().is_some_and(|p| p.what.contains("own copy"))
    }

    pub fn new(id: usize, title: String, project: Option<usize>) -> Thread {
        let now = now_secs();
        Thread {
            panel: None,
            id,
            title,
            project,
            pinned: false,
            archived: false,
            provider: String::new(),
            model: None,
            account: None,
            session_id: None,
            brought_from: None,
            sessions: std::collections::BTreeMap::new(),
            handoff_from: None,
            ran: None,
            ran_model: None,
            cwd: None,
            worktree_pending: false,
            worktree_title: None,
            worktree_branch: None,
            copied_from: None,
            worktree_parked: false,
            created_at: now,
            updated_at: now,
            status: ThreadStatus::Idle,
            unread: false,
            items: Vec::new(),
            streaming: String::new(),
            thinking: String::new(),
            agent_status: None,
            trying: None,
            signing_in: None,
            commands: Vec::new(),
            controls: Vec::new(),
            usage: None,
            context: Default::default(),
            preparing: None,
            held: Vec::new(),
            queued: Vec::new(),
            followups: Vec::new(),
            paused: Vec::new(),
            workflow: None,
            waited: None,
            stopping: false,
            asks: None,
            queue_access: None,
            turn_access: None,
            prep_gen: 0,
            resume_at: None,
            limit_wait: Default::default(),
            reconnect: None,
            touched: Default::default(),
            links: Vec::new(),
            effort: None,
            board: Default::default(),
            delegated_from: None,
            only_its_task: false,
            queue_later: None,
            delegate_result: None,
            host: None,
            remote: None,
            turn_since: None,
            answering: None,
            worked: Default::default(),
            settled: false,
            snoozed_until: None,
            rev: 1,
            history: Default::default(),
        }
    }

    /// Whether the session is still the person's own outside Molly. Molly never writes to that one:
    /// the first message here carries on in a copy, which has an id of its own.
    pub(crate) fn is_theirs(&self) -> bool {
        self.brought_from.as_ref().is_some_and(|o| o.agent == self.provider && Some(&o.id) == self.session_id.as_ref())
    }

    /// Works in `cwd` from now on. Agents find their sessions by folder, so one from the old folder
    /// won't open here, and the next message carries the conversation instead. Codex takes the
    /// folder as it opens a session, and keeps its own. `key`: the chat's agent, as a session key.
    pub(crate) fn move_to(&mut self, cwd: String, key: String) {
        if self.cwd.as_deref() == Some(cwd.as_str()) {
            return;
        }
        self.cwd = Some(cwd);
        let keeps = |key: &str| crate::accounts::key_provider(key) == "codex";
        self.sessions.retain(|key, _| keeps(key));
        if !keeps(&key) && self.session_id.take().is_some() {
            self.handoff_from.get_or_insert(key);
        }
    }

    pub fn notice(&mut self, text: impl Into<String>, error: bool) {
        self.push(Item::Notice { text: text.into(), error, action: None });
    }

    pub fn push(&mut self, item: Item) {
        self.items.push(item);
        self.touch();
    }

    /// Marks the timeline changed (for saving) and the thread recently active (for sorting). Trying
    /// a lost connection again is no activity, or the chats that do would keep changing places.
    pub fn touch(&mut self) {
        self.history.take();
        self.rev += 1;
        if !self.reconnecting() {
            self.updated_at = now_secs();
        }
    }

    /// The agent is waiting on the user: an approval or a form is open.
    pub fn has_pending_approval(&self) -> bool {
        self.items.iter().any(|i| {
            matches!(
                i,
                Item::Approval { state: ApprovalState::Pending, .. } | Item::Form { state: FormState::Pending, .. }
            )
        })
    }

    #[cfg(all(test, unix))]
    pub fn tool(&self, tool_id: &str) -> Option<&Item> {
        self.items.iter().rev().find(|i| matches!(i, Item::Tool { id, .. } if id == tool_id))
    }

    pub fn tool_mut(&mut self, start: usize, tool_id: &str) -> Option<&mut Item> {
        self.items.get_mut(start..)?.iter_mut().rev().find(|i| matches!(i, Item::Tool { id, .. } if id == tool_id))
    }

    /// Nothing is running any more (a restart, or a turn that ended): running tools stop and
    /// open approvals expire. Returns whether anything changed.
    pub fn settle_live_items(&mut self) -> bool {
        let mut changed = false;
        for item in &mut self.items {
            match item {
                Item::Tool { state, steps, .. } => {
                    for step in steps.iter_mut().filter(|s| s.state == ToolState::Running) {
                        step.state = ToolState::Stopped;
                        changed = true;
                    }
                    if *state == ToolState::Running {
                        *state = ToolState::Stopped;
                        changed = true;
                    }
                }
                Item::Approval { state, .. } if matches!(state, ApprovalState::Pending | ApprovalState::Sending) => {
                    *state = ApprovalState::Expired;
                    changed = true;
                }
                Item::Form { state, .. } if matches!(state, FormState::Pending | FormState::Sending) => {
                    *state = FormState::Expired;
                    changed = true;
                }
                _ => {}
            }
        }
        changed
    }

    /// Archiving revokes automatic send. Keep ordinary waiting messages
    /// editable in dispatch order, including queues saved by older versions.
    pub(crate) fn pause_queue(&mut self) {
        self.queue_access = None;
        self.queue_later = None;
        self.clear_checkpoint_failure();
        self.review_dispatched();
        let mut drafts = Vec::new();
        for p in self.held.drain(..).chain(self.queued.drain(..)).filter(|p| !p.workflow) {
            let draft = crate::drafts::Draft {
                thread: Some(self.id),
                text: p.text,
                attachments: p.files,
                ..Default::default()
            };
            if let Some(message) = p.checkpoint_message {
                self.paused.push((message, draft.clone()));
            }
            drafts.push(draft);
        }
        self.followups.splice(..0, drafts);
    }

    /// The held message `prompt` reached its agent: the notices offering to send it are done.
    pub(crate) fn settle_unsent_notices(&mut self, prompt: &Prompt) {
        let Some(message) = prompt.checkpoint_message else { return };
        self.settle_send_again(message, "Sent when Molly opened again.");
        // One that archiving turned into a draft goes out as a new message.
        let sent = self.items.iter().filter(|i| matches!(i, Item::User { .. })).nth(message);
        let Some(Item::User { text, attachments, .. }) = sent else { return };
        let Some(at) = self.paused.iter().position(|(_, d)| d.text == *text && d.attachments == *attachments) else {
            return;
        };
        let (original, _) = self.paused.remove(at);
        self.settle_send_again(original, "Sent later in this chat.");
    }

    fn settle_send_again(&mut self, message: usize, sent: &str) {
        let mut users = 0;
        for item in &mut self.items {
            match item {
                Item::User { .. } => users += 1,
                Item::Notice { text, action, .. }
                    if users == message + 1 && *action == Some(NoticeAction::SendAgain) =>
                {
                    *action = None;
                    if text == NOT_SENT_YET {
                        *text = sent.into();
                    }
                }
                Item::Notice { text, error, .. } if users == message + 1 && text == NOT_SAVED => {
                    *text = "Sent once Molly could save again.".into();
                    *error = false;
                }
                _ => {}
            }
        }
    }

    /// Lets go of messages that may have been sent as Molly closed, and says which.
    pub(crate) fn review_dispatched(&mut self) {
        // The turn that was cut short already says so, with the way to send its message again.
        let cut = matches!(self.items.last(), Some(Item::Notice { action: Some(NoticeAction::SendAgain), .. }));
        let mut cut = self
            .items
            .iter()
            .rev()
            .find_map(|i| match i {
                Item::User { text, context, .. } => Some(with_context(text, context)),
                _ => None,
            })
            .filter(|_| cut);
        // The message at the very end, on its way or just gone when Molly closed.
        let last = match self.items.last() {
            Some(Item::User { text, context, .. }) => Some(with_context(text, context)),
            _ => None,
        };
        let mut unheard = false;
        let mut review = Vec::new();
        let mut settle = |p: &Prompt, uncertain: bool| {
            if uncertain && !p.workflow && cut.take_if(|sent| *sent == p.text).is_none() {
                if !unheard && last.as_ref() == Some(&p.text) {
                    unheard = true;
                    return false;
                }
                // What went with it is the agent's to read: here it's what the person typed.
                let sent = self.items.iter().rev().find_map(|i| match i {
                    Item::User { text, context, .. }
                        if !context.is_empty() && with_context(text, context) == p.text =>
                    {
                        Some((text, context))
                    }
                    _ => None,
                });
                let line = crate::agent::first_line(sent.map_or(&p.text, |(typed, _)| typed));
                let with = sent.map(|(_, context)| &context[0].title).or_else(|| p.files.first().map(|f| &f.name));
                review.push(match with {
                    _ if !line.is_empty() => format!("“{line}”"),
                    Some(name) => format!("Your message with {name}"),
                    None => "An interrupted message".into(),
                });
            }
            !uncertain
        };
        self.held.retain(|p| settle(p, p.delivery == PromptDelivery::Uncertain));
        self.queued.retain(|p| settle(p, p.delivery != PromptDelivery::Unsent));
        if !review.is_empty() {
            let them = if review.len() == 1 { "it" } else { "them" };
            self.push(Item::Notice {
                text: format!("{} may already have been sent when Molly closed. Look over this chat and its folder before you send {them} again.", review.join(", ")),
                error: true,
                action: None,
            });
        }
        if unheard {
            self.push(Item::Notice {
                text: format!(
                    "{} Part of it may already be done, so look over this chat’s folder before you send it again.",
                    crate::trouble::CLOSED
                ),
                error: true,
                action: Some(NoticeAction::SendAgain),
            });
        }
    }

    /// Ends the current turn: keeps any half-streamed reply and settles live items.
    pub fn settle_turn(&mut self) {
        let stopped = std::mem::take(&mut self.stopping);
        let mut changed = self.settle_live_items();
        changed |= self.flush_streams();
        changed |= self.board_after_work();
        // Agents can report a turn's end more than once; only the first one counts.
        if let Some(since) = self.turn_since.take() {
            // Work ends as the answer starts, unless the person stopped it: that ends as it stops.
            let ended = self.answering.take().filter(|_| !stopped).unwrap_or_else(crate::clock::now);
            let turn = self.items.iter().filter(|i| matches!(i, Item::User { .. })).count();
            let secs = u32::try_from((ended - since).max(0)).unwrap_or(u32::MAX);
            let worked = self.worked.entry(turn).or_default();
            *worked = worked.saturating_add(secs);
            changed = true;
        }
        if changed {
            self.touch();
        }
    }

    /// What a turn put on the board goes under its work, which can then fold into one line.
    fn board_after_work(&mut self) -> bool {
        let is_board = |i: &Item| matches!(i, Item::Shown { what: ShownKind::Board, .. });
        let from = history::turn_start(&self.items, self.items.len());
        let Some(last) = self.items[from..].iter().rposition(crate::trail::is_work) else { return false };
        let work = &mut self.items[from..=from + last];
        let moves = work.iter().any(is_board);
        if moves {
            work.sort_by_key(is_board);
        }
        moves
    }

    /// Turns half-streamed reasoning and reply text into timeline items.
    pub fn flush_streams(&mut self) -> bool {
        let mut changed = false;
        if !self.thinking.trim().is_empty() {
            let text = std::mem::take(&mut self.thinking);
            self.items.push(Item::Thought { text: text.trim().to_owned() });
            changed = true;
        }
        self.thinking.clear();
        if !self.streaming.trim().is_empty() {
            let text = std::mem::take(&mut self.streaming);
            self.items.push(Item::Assistant { text });
            changed = true;
        }
        self.streaming.clear();
        changed
    }

    pub fn control(&self, kind: ControlKind) -> Option<&Control> {
        self.controls.iter().find(|c| c.kind == kind)
    }
}

/// A short title from the first line of a prompt. A design is named after what was asked for.
pub fn title_from_prompt(body: &str) -> String {
    let line = body.lines().next().unwrap_or("New chat").trim();
    let wish = crate::skills::leading(line, [&*crate::skills::DESIGN])
        .map(|(_, wish)| wish.trim())
        .filter(|wish| !wish.is_empty());
    let named = wish.map(|wish| {
        let mut rest = wish.chars();
        rest.next().map_or(String::new(), |first| first.to_uppercase().chain(rest).collect())
    });
    let title = named.as_deref().unwrap_or(line);
    if title.is_empty() { "New chat".to_owned() } else { start_of(title, TITLE_CHARS).to_owned() }
}

/// The most characters in a chat's title. Where that's still too long, the title fades out.
pub(crate) const TITLE_CHARS: usize = 60;

/// The whole words at the start of `text` that fit in `most` characters, with no mark for the rest.
pub(crate) fn start_of(text: &str, most: usize) -> &str {
    let text = text.trim();
    let Some((cut, next)) = text.char_indices().nth(most) else { return text };
    let head = &text[..cut];
    // A first word longer than that is cut inside.
    let whole =
        if next.is_whitespace() { head } else { head.rfind(char::is_whitespace).map_or(head, |at| &head[..at]) };
    whole.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | ':' | ';' | '(' | '-' | '–' | '—'))
}
