//! One run of the engine: started, talked to and watched on threads of its own, so the window
//! never waits for it. A new run gets a new [`Engine`], and what an old one still says is lost
//! with it.

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use browser_shared::message::{Carried, Frames, Layer, Tab, ToEngine, ToMolly};
use browser_shared::wire;

use crate::failure::{self, Failure, Why};
use crate::log::Log;
use crate::picture::{Frame, Sheet};
use crate::place::{self, Place};
use crate::{profile, system};

/// How long the engine before may still hold the profile. It ends itself at the latest 5 seconds after its
/// Molly is gone, and the system then takes its time to clear it. With less waiting the new one would
/// start on an empty profile, without the person's sign-ins. A second Molly beside the first waits this
/// long in vain.
const PROFILE_WAIT: Duration = Duration::from_secs(20);
/// How long an engine that was told to go, or whose channel closed, may take. With 12 tabs it took 170 ms.
const GOING: Duration = Duration::from_millis(500);

/// What a run needs to know before it starts.
pub(crate) struct Start {
    /// The folder Molly keeps what isn't the person's own in.
    pub state: PathBuf,
    pub language: Option<String>,
    /// The graphics card, `off`, or for the engine to choose.
    pub gpu: Option<String>,
    /// How the start before this one failed, when this is its second try.
    pub after: Option<String>,
    /// Another program than the engine, and what it's given.
    #[cfg(test)]
    pub instead: Option<(PathBuf, Vec<String>)>,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum End {
    Missing,
    Unsupported,
    /// As it was told to.
    Left,
    Failed(Failure),
}

type Said<M> = (M, Vec<u8>);

/// What the engine said that nobody has read yet.
#[derive(Default)]
struct Waiting {
    messages: VecDeque<Said<ToMolly>>,
    /// Only the newest picture of each: a slow Molly never gets a queue of old ones.
    frames: BTreeMap<(Tab, bool), Frame>,
    end: Option<End>,
}

/// What the engine may say before Molly has read it. No page needs that much, so then it's cut off. The
/// window takes in thousands at a time, and three of the biggest pictures there are fit in the bytes.
const MOST_WAITING: usize = 20_000;
const MOST_BYTES_WAITING: usize = 512 << 20;

impl Waiting {
    /// Of what a tab says about how it is now, only the last counts. A page can change that without end.
    fn hear(&mut self, message: ToMolly, bytes: Vec<u8>) {
        use ToMolly::{At, Caret, Cursor};
        let passing = |message: &ToMolly| match message {
            At { tab, .. } | Cursor { tab, .. } | Caret { tab, .. } => Some(*tab),
            _ => None,
        };
        let same = |one: &ToMolly| std::mem::discriminant(one) == std::mem::discriminant(&message);
        if let Some(tab) = passing(&message) {
            // Not past anything else, which may have come of what was said before it.
            let before = self
                .messages
                .iter_mut()
                .rev()
                .take_while(|(one, _)| passing(one).is_some())
                .find(|(one, _)| passing(one) == Some(tab) && same(one));
            if let Some((before, _)) = before {
                return *before = message;
            }
        }
        self.messages.push_back((message, bytes));
    }

    fn bytes(&self) -> usize {
        self.messages.iter().map(|(_, bytes)| bytes.len()).sum()
    }
}

pub(crate) struct Inbox {
    waiting: Mutex<Waiting>,
    wake: rune::Waker,
}

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut Waiting)) {
        change(&mut self.lock());
        (self.wake)();
    }

    pub fn put(&self, message: ToMolly, bytes: Vec<u8>) {
        let ToMolly::Frame { tab, n, w, h, layer, carried } = message else {
            return self.change(|waiting| waiting.hear(message, bytes));
        };
        let sheet = match carried {
            Carried::Bytes => Some(Sheet::Bytes(bytes)),
            #[cfg(windows)]
            Carried::Texture { name, fence } => Some(Sheet::texture(name, fence, n, (w, h))),
            _ => None,
        };
        if let Some(frame) = sheet.and_then(|sheet| Frame::checked(n, (w, h), sheet)) {
            self.put_frame(tab, layer, frame);
        }
    }

    pub fn put_frame(&self, tab: Tab, layer: Layer, frame: Frame) {
        self.change(|waiting| {
            let place = (tab, layer == Layer::List);
            if waiting.frames.get(&place).is_none_or(|kept| kept.n < frame.n) {
                waiting.frames.insert(place, frame);
            }
        });
    }

    pub fn finish(&self, end: End) {
        self.change(|waiting| waiting.end = Some(end));
    }

    /// The oldest message. The engine's end comes after all it said.
    pub fn next(&self) -> Option<Said<ToMolly>> {
        self.lock().messages.pop_front()
    }

    pub fn frames(&self) -> BTreeMap<(Tab, bool), Frame> {
        std::mem::take(&mut self.lock().frames)
    }

    pub fn end(&self) -> Option<End> {
        let mut waiting = self.lock();
        if waiting.messages.is_empty() { waiting.end.take() } else { None }
    }

    fn too_much(&self, heavy: bool) -> bool {
        let waiting = self.lock();
        waiting.messages.len() > MOST_WAITING || heavy && waiting.bytes() > MOST_BYTES_WAITING
    }

    pub fn is_empty(&self) -> bool {
        let waiting = self.lock();
        waiting.messages.is_empty() && waiting.frames.is_empty() && waiting.end.is_none()
    }
}

/// Ends a run whatever it's at.
#[derive(Default)]
struct Stop {
    asked: AtomicBool,
    cut: Mutex<Option<system::Cut>>,
}

impl Stop {
    fn asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }

    fn now(&self) {
        self.asked.store(true, Ordering::SeqCst);
        if let Some(cut) = &*self.cut.lock().unwrap_or_else(PoisonError::into_inner) {
            cut.cut();
        }
    }

    /// From here on `now` cuts this. It does so at once when it was asked for before.
    fn arm(&self, cut: system::Cut) {
        *self.cut.lock().unwrap_or_else(PoisonError::into_inner) = Some(cut);
        if self.asked() {
            self.now();
        }
    }
}

pub(crate) struct Engine {
    to: Option<Sender<Said<ToEngine>>>,
    pub inbox: Arc<Inbox>,
    stop: Arc<Stop>,
    /// Closes when the run is over.
    over: Receiver<()>,
    #[cfg(target_os = "macos")]
    port: Option<crate::macos::FramePort>,
}

impl Engine {
    pub fn start(start: Start, wake: rune::Waker) -> Engine {
        let (engine, said, running) = Engine::new(wake);
        let (inbox, stop) = (engine.inbox.clone(), engine.stop.clone());
        thread::spawn(move || {
            let end = run(start, said, &inbox, &stop).unwrap_or_else(|why| End::Failed(why.into()));
            inbox.finish(end);
            drop(running);
        });
        engine
    }

    /// One that somebody else plays, who hears what's sent and puts the answers in the inbox.
    pub fn played(wake: rune::Waker) -> (Engine, Receiver<Said<ToEngine>>) {
        let (engine, said, _) = Engine::new(wake);
        (engine, said)
    }

    fn new(wake: rune::Waker) -> (Engine, Receiver<Said<ToEngine>>, Sender<()>) {
        let (to, said) = mpsc::channel();
        let (running, over) = mpsc::channel();
        let engine = Engine {
            to: Some(to),
            inbox: Arc::new(Inbox { waiting: Mutex::default(), wake }),
            stop: Arc::default(),
            over,
            #[cfg(target_os = "macos")]
            port: None,
        };
        (engine, said, running)
    }

    /// How this run hands its pictures over: without a copy where the system can. `plain` asks for
    /// the way that works everywhere.
    pub fn frames(&mut self, plain: bool) -> Frames {
        if plain {
            return Frames::Bytes;
        }
        #[cfg(target_os = "macos")]
        {
            self.port = crate::macos::FramePort::open(self.inbox.clone());
            if let Some(port) = &self.port {
                return Frames::Port(port.name.clone());
            }
        }
        if cfg!(windows) { Frames::Textures } else { Frames::Bytes }
    }

    /// Never waits: a thread does the writing.
    pub fn send(&self, message: ToEngine, bytes: Vec<u8>) {
        if let Some(to) = &self.to {
            let _ = to.send((message, bytes));
        }
    }

    /// Asks it to go. What it was told before still reaches it.
    pub fn leave(&mut self) {
        self.send(ToEngine::Quit, Vec::new());
        self.to = None;
    }

    /// Ends it now, and returns once it's gone or won't go.
    pub fn end(mut self, gently: bool) {
        if gently {
            self.leave();
            if self.over.recv_timeout(GOING) != Err(mpsc::RecvTimeoutError::Timeout) {
                return;
            }
        }
        self.stop.now();
        if gently {
            let _ = self.over.recv_timeout(GOING);
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.leave();
    }
}

/// The whole run, on a thread of its own.
fn run(start: Start, said: Receiver<Said<ToEngine>>, inbox: &Arc<Inbox>, stop: &Arc<Stop>) -> Result<End, Why> {
    let found = place::find(Some(&start.state));
    #[cfg(test)]
    let found = start
        .instead
        .as_ref()
        .map_or(found, |(program, _)| Place::Here { program: program.clone(), folder: PathBuf::from(".") });
    let (program, folder) = match found {
        Place::Here { program, folder } => (program, folder),
        Place::Missing => return Ok(End::Missing),
        Place::Unsupported => return Ok(End::Unsupported),
        Place::Damaged => return Err(Why::Damaged),
    };
    let molly = std::env::current_exe().map_err(|_| Why::CouldntStart)?;
    let profile = profile::folder(&start.state, &molly, std::env::var_os("MOLLY_BROWSER_PROFILE"));
    profile::make(&profile).map_err(|e| failure::of_saving(&e))?;
    profile::let_the_last_one_leave(&profile, PROFILE_WAIT, || stop.asked());
    if stop.asked() {
        return Ok(End::Left);
    }
    let mut log = Log::begin(&profile);
    if let Some(failure) = &start.after {
        log.note(&format!("a second start, since {failure}"));
    }
    let mut command = std::process::Command::new(&program);
    #[cfg(test)]
    command.args(start.instead.iter().flat_map(|(_, args)| args));
    command.current_dir(&profile).env("MOLLY_BROWSER_PROFILE", &profile);
    for (name, value) in [("MOLLY_BROWSER_LANGUAGE", &start.language), ("MOLLY_BROWSER_GPU", &start.gpu)] {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    for (name, _) in
        std::env::vars_os().filter(|(name, value)| is_secret(&name.to_string_lossy(), &value.to_string_lossy()))
    {
        command.env_remove(name);
    }

    let started = match system::start(command, &folder) {
        Ok(started) => started,
        Err(e) => {
            log.finish(&format!("couldn't start the engine: {e}"));
            return Err(failure::of_start(&e));
        }
    };
    log.note("started the engine");
    let system::Started { read, write, errors, mut process, cut } = started;
    stop.arm(cut);
    let (log, listener) = listen(errors, log);
    let quit = Arc::new(AtomicBool::new(false));
    {
        let (stop, quit) = (stop.clone(), quit.clone());
        thread::spawn(move || write_all(said, write, &quit, &stop));
    }
    let answered = read_all(read, inbox);
    let exit = process.end(GOING, &folder);
    // Its children may hold the pipe a little longer. What they say no longer matters.
    let _ = listener.recv_timeout(Duration::from_millis(200));
    let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
    if quit.load(Ordering::SeqCst) || stop.asked() {
        log.finish("the engine left");
        return Ok(End::Left);
    }
    let why = failure::of_end(exit, answered);
    let failure = Failure { why, said: log.last() };
    log.finish(&format!("{} (code {:x?}, signal {:?})", Failure::from(why), exit.code, exit.signal));
    Ok(End::Failed(failure))
}

/// Whether a variable is a key or a password, which people start Molly with for their agents. A
/// proxy's stays, since nothing loads without it.
fn is_secret(name: &str, value: &str) -> bool {
    const WORDS: [&str; 15] = [
        "AUTH",
        "COOKIE",
        "CREDENTIAL",
        "CREDENTIALS",
        "DSN",
        "KEY",
        "KEYS",
        "PASS",
        "PASSPHRASE",
        "PASSWD",
        "PASSWORD",
        "PAT",
        "PWD",
        "SECRET",
        "TOKEN",
    ];
    let name = name.to_ascii_uppercase();
    if matches!(&*name, "PWD" | "OLDPWD") || name.ends_with("_PROXY") {
        return false;
    }
    // An address can hold a password, as a database's does.
    let signs_in = value
        .split_once("://")
        .is_some_and(|(_, rest)| rest.split(['/', '?', '#']).next().is_some_and(|host| host.contains('@')));
    signs_in
        || name.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| WORDS.contains(&word))
        || ["APIKEY", "PASSWORD", "SECRET", "TOKEN"].iter().any(|word| name.contains(word))
}

/// Takes in all the engine writes to its standard error: a pipe nobody empties would stop it.
fn listen(mut errors: Box<dyn Read + Send>, log: Log) -> (Arc<Mutex<Log>>, Receiver<()>) {
    let log = Arc::new(Mutex::new(log));
    let (listening, done) = mpsc::channel();
    let kept = log.clone();
    // For working on the engine: what it says goes to the terminal as well.
    let trace = std::env::var_os("MOLLY_BROWSER_ENGINE_TRACE").is_some();
    thread::spawn(move || {
        let mut said = [0; 8192];
        while let Ok(n @ 1..) = errors.read(&mut said) {
            if trace {
                let _ = io::stderr().write_all(&said[..n]);
            }
            kept.lock().unwrap_or_else(PoisonError::into_inner).take(&said[..n]);
        }
        drop(listening);
    });
    (log, done)
}

/// Writes until Molly has nothing more to say, then closes the channel, which ends the engine.
fn write_all(said: Receiver<Said<ToEngine>>, mut to: Box<dyn Write + Send>, quit: &AtomicBool, stop: &Stop) {
    for (message, bytes) in said {
        if message == ToEngine::Quit {
            quit.store(true, Ordering::SeqCst);
        }
        match wire::write(&mut to, &message, &bytes) {
            Err(e) if e.kind() != io::ErrorKind::InvalidInput => return,
            _ => {}
        }
    }
    quit.store(true, Ordering::SeqCst);
    drop(to);
    thread::sleep(4 * GOING);
    stop.now();
}

/// Reads until the channel closes. Whether the engine ever said a word.
fn read_all(mut from: Box<dyn Read + Send>, inbox: &Inbox) -> bool {
    let mut answered = false;
    while let Ok(message) = wire::read(&mut from) {
        let Some((message, bytes)) = message else { continue };
        answered |= matches!(message, ToMolly::Hello { .. });
        let heavy = !bytes.is_empty();
        inbox.put(message, bytes);
        if inbox.too_much(heavy) {
            break;
        }
    }
    answered
}

#[cfg(test)]
#[path = "engine_tests.rs"]
pub(crate) mod tests;
