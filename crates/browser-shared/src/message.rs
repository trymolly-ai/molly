//! Everything Molly and the engine say to each other.
//!
//! Molly numbers the tabs and its questions; the engine numbers what it asks Molly. A number is
//! never used twice while the engine runs. Whoever gets a message about a tab or a question that's
//! gone ignores it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub type Tab = u64;
pub type Id = u64;

/// In points from the page's top left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub w: u32,
    pub h: u32,
    pub scale: f64,
}

/// From Molly to the engine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ToEngine {
    /// First, before anything else.
    Hello {
        revision: u32,
        dark: bool,
        rate: u32,
        sites: SiteAnswers,
        frames: Frames,
    },
    Open {
        tab: Tab,
        source: Source,
        size: Size,
        zoom: f64,
        shown: bool,
    },
    Close {
        tab: Tab,
    },
    Go {
        tab: Tab,
        url: String,
    },
    Back {
        tab: Tab,
    },
    Forward {
        tab: Tab,
    },
    /// `fresh` asks the servers again for everything.
    Reload {
        tab: Tab,
        fresh: bool,
    },
    Stop {
        tab: Tab,
    },
    Resize {
        tab: Tab,
        size: Size,
    },
    /// A tab that isn't shown draws nothing.
    Show {
        tab: Tab,
        shown: bool,
    },
    /// Stops the page's scripts and timers, or lets them go on.
    Freeze {
        tab: Tab,
        frozen: bool,
    },
    /// Whether the page has the keyboard.
    Focus {
        tab: Tab,
        focused: bool,
    },
    Zoom {
        tab: Tab,
        factor: f64,
    },
    Dark {
        dark: bool,
    },
    /// The screen's pictures a second.
    Rate {
        rate: u32,
    },
    Pointer {
        tab: Tab,
        x: f64,
        y: f64,
        what: Pointer,
        held: Held,
    },
    Key {
        tab: Tab,
        key: Key,
        down: bool,
        held: Held,
    },
    Edit {
        tab: Tab,
        edit: Edit,
    },
    /// Text an input method is still putting together. Empty when it gave up.
    Compose {
        tab: Tab,
        text: String,
    },
    /// Text for where the caret is: from an input method, or pasted by Molly.
    Insert {
        tab: Tab,
    },
    Find {
        tab: Tab,
        text: String,
        forward: bool,
        again: bool,
    },
    StopFind {
        tab: Tab,
    },
    AnswerDialog {
        tab: Tab,
        id: Id,
        answer: DialogAnswer,
    },
    AnswerPermission {
        tab: Tab,
        id: Id,
        answer: PermissionAnswer,
    },
    /// `None` cancels.
    AnswerSignIn {
        tab: Tab,
        id: Id,
        with: Option<SignIn>,
    },
    /// `None` cancels.
    AnswerDownload {
        tab: Tab,
        id: Id,
        to: Option<PathBuf>,
    },
    /// `None` closes the menu.
    AnswerMenu {
        tab: Tab,
        id: Id,
        choice: Option<MenuChoice>,
    },
    /// Opens the last pop-up that was blocked.
    OpenBlocked {
        tab: Tab,
    },
    /// Calls `function`, JavaScript source, in the page's main document. Its answer is JSON.
    Run {
        tab: Tab,
        id: Id,
        function: String,
    },
    /// A PNG of the page, or of `part`, at `scale` pixels a point.
    Picture {
        tab: Tab,
        id: Id,
        part: Option<Rect>,
        scale: f64,
    },
    /// Molly no longer wants the answer to `Run` or `Picture`.
    Forget {
        id: Id,
    },
    /// The HTML of a `Source::Held` tab, in the bytes. Without `found` there's none.
    HeldPage {
        tab: Tab,
        id: Id,
        found: bool,
    },
    /// Answered with `Pong` at once, so Molly knows the engine hasn't hung.
    Ping,
    Quit,
}

/// How the engine hands over pictures, where the system can share them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Frames {
    /// In the message's bytes.
    Bytes,
    /// macOS: to the Mach port Molly registered under this name.
    Port(String),
    /// Windows: in textures that both open by name.
    Textures,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    /// A web page, or `about:blank`.
    Web(String),
    /// A file and what it loads from the folder it's in. Isolated from the web and the person's sign-ins.
    File { folder: PathBuf, name: String },
    /// HTML that Molly gives when asked (`ToMolly::WantsPage`), as isolated. `address` is only shown.
    Held { address: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Pointer {
    Move,
    Leave,
    Down {
        button: Button,
        clicks: u8,
    },
    Up {
        button: Button,
        clicks: u8,
    },
    /// In points. Positive moves the content right and down.
    Wheel {
        dx: f64,
        dy: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// The keys and buttons held during an event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Command, or the Windows key.
    pub meta: bool,
    pub left: bool,
    pub middle: bool,
    pub right: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    pub key: KeyName,
    /// What it types, when it types.
    pub text: Option<String>,
    pub again: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyName {
    /// The character on the key without Shift.
    Char(char),
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Space,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edit {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    PastePlain,
    SelectAll,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DialogAnswer {
    /// With what was typed, for a prompt.
    Yes(String),
    No,
    /// No, and to every other until another page loads.
    NoMore,
}

/// What Molly can ask the person about for a site. The engine refuses the rest by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Permission {
    Camera,
    Microphone,
    /// Where the computer is.
    Location,
    /// Reading what the person copied. A page writes there without asking, when it's pressed.
    Clipboard,
}

/// What the person said for one site: a yes or a no to each. The rest wasn't asked, or was only waved
/// off.
pub type Answers = BTreeMap<Permission, bool>;

/// The answers that last, by the site's origin.
pub type SiteAnswers = BTreeMap<String, Answers>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionAnswer {
    /// Until the tab leaves the site.
    Block,
    /// Until the tab leaves the site.
    AllowNow,
    /// Molly also keeps it for next time.
    AllowAlways,
    /// No to this one, and it may ask again.
    Dismiss,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignIn {
    pub user: String,
    pub password: String,
}

/// So a password never ends up in a log.
impl std::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SignIn")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MenuChoice {
    Edit(Edit),
    Spelling(String),
    CopyImage,
    SaveImage,
}

/// From the engine to Molly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ToMolly {
    /// Its answer to Molly's hello.
    Hello {
        revision: u32,
    },
    /// Where a tab is, on every change.
    At {
        tab: Tab,
        at: At,
    },
    /// The page didn't load. The words are Chromium's.
    LoadFailed {
        tab: Tab,
        url: String,
        why: String,
    },
    /// An address wasn't one Molly opens, so the page before stays.
    Refused {
        tab: Tab,
    },
    /// The page's process ended. The tab stays until it's loaded again or closed.
    Crashed {
        tab: Tab,
    },
    /// A new picture. A lower `n` than the last is out of date.
    Frame {
        tab: Tab,
        n: u64,
        w: u32,
        h: u32,
        layer: Layer,
        carried: Carried,
    },
    /// Where a list the page opened is drawn above it. `None` when it closed.
    List {
        tab: Tab,
        at: Option<Rect>,
    },
    Cursor {
        tab: Tab,
        cursor: Cursor,
    },
    /// Where the text being put together ends, for the input method's window.
    Caret {
        tab: Tab,
        at: Rect,
    },
    AsksDialog {
        tab: Tab,
        id: Id,
        dialog: Dialog,
    },
    AsksPermission {
        tab: Tab,
        id: Id,
        origin: String,
        permissions: Vec<Permission>,
    },
    AsksSignIn {
        tab: Tab,
        id: Id,
        origin: String,
        realm: String,
        tries: u8,
    },
    /// A question needs no answer any more.
    Withdrawn {
        tab: Tab,
        id: Id,
    },
    AsksDownload {
        tab: Tab,
        id: Id,
        name: String,
    },
    /// A download ended, whole or not.
    Downloaded {
        tab: Tab,
        id: Id,
        whole: bool,
    },
    /// The tab only ever held a download, so there's nothing to show in it.
    OnlyDownloaded {
        tab: Tab,
    },
    AsksMenu {
        tab: Tab,
        id: Id,
        menu: Menu,
    },
    /// The page opened another in a new tab.
    OpensTab {
        from: Tab,
        url: String,
        behind: bool,
    },
    /// The pop-ups blocked since the page loaded.
    Blocked {
        tab: Tab,
        count: u32,
    },
    /// The person pressed a link for another app. It passed `address::app_link`.
    AppLink {
        tab: Tab,
        url: String,
    },
    /// For the clipboard.
    CopiedText,
    /// A PNG for the clipboard, in the bytes.
    CopiedPicture,
    Found {
        tab: Tab,
        current: u32,
        total: u32,
    },
    /// The answer to `Run`: JSON, or why not.
    Ran {
        id: Id,
        answer: Result<String, String>,
    },
    /// The answer to `Picture`, a PNG in the bytes, or why not.
    Pictured {
        id: Id,
        error: Option<String>,
    },
    WantsPage {
        tab: Tab,
        id: Id,
    },
    Pong,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct At {
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub back: bool,
    pub forward: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layer {
    Page,
    List,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Carried {
    /// BGRA rows without gaps, in the message's bytes.
    Bytes,
    /// It came, or comes, to Molly's Mach port under the same tab, layer and `n`.
    Port,
    /// A texture of this name, free again once the fence of that name reaches `n`.
    Texture { name: String, fence: String },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cursor {
    #[default]
    Arrow,
    Hand,
    Text,
    Cross,
    Column,
    Row,
    Grab,
    Grabbing,
    Move,
    No,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dialog {
    pub kind: DialogKind,
    /// The site that asks. Empty for a page that has none.
    pub origin: String,
    pub text: String,
    /// What a prompt starts with.
    pub typed: String,
    /// The page keeps asking, so it can be told to stop.
    pub can_stop: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DialogKind {
    Alert,
    Confirm,
    Prompt,
    Leave,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Menu {
    pub x: f64,
    pub y: f64,
    /// Only a web address, and only up to a length a person could mean.
    pub link: Option<String>,
    /// There's a picture there that can be copied.
    pub image: bool,
    /// Where it came from, when that's a web address: it can be saved then.
    pub image_address: Option<String>,
    pub selection: String,
    pub editable: bool,
    pub cut: bool,
    pub copy: bool,
    pub paste: bool,
    pub select_all: bool,
    pub misspelled: String,
    pub spellings: Vec<String>,
}
