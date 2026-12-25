//! The workspace rail's terminal: the user's login shell on a pseudo-terminal, emulated by
//! alacritty_terminal (the emulator Alacritty and Zed run on) and drawn as one Rune grid.
//! Keys, paste, scrollback, selection and resizing behave as they do in a desktop terminal.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use alacritty_terminal::event::OnResize;
use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
pub use alacritty_terminal::vte::ansi::CursorShape;
use alacritty_terminal::vte::ansi::{ClearMode, Color as Ansi, Handler, NamedColor, Processor, Rgb};
#[cfg(target_os = "linux")]
use polling::{PollMode, Poller};
use rune::{Color, Drag, GridRow, Key, KeyEvent, LineCap, Mods, Phase, Shape, Span, TextStyle, Tx, Waker, WheelEvent};
use skrifa::instance::LocationRef;
use skrifa::{FontRef, MetadataProvider};

use crate::jobs::{Apply, deliver};
use crate::state::{Molly, RailTab, Route};
use crate::theme::{self, TermPalette};

/// The find field over the terminal.
pub const TERM_FIND_KEY: &str = "terminal-find";

const SCROLLBACK: usize = 10_000;
/// Shells kept alive at once across folders; never evict another project’s running shell.
const MAX_SHELLS: usize = 16;
/// Terminal tabs one folder can have.
pub const MAX_FOLDER_SHELLS: usize = 8;
/// The mono face at the UI's code size.
const FONT_SIZE: f32 = 13.0;

/// The terminal's grid size in cells.
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// How the terminal's cells fit the space it has: their count, their size in points (whole
/// device pixels, so the grid stays crisp) and the face drawn in them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub cols: u16,
    pub rows: u16,
    pub cell_w: f32,
    pub cell_h: f32,
    pub style: TextStyle,
    /// The middle of the line struck through a row's text, down from its top.
    strike: f32,
    px: (u16, u16),
}

/// What the grid takes from Geist Mono, the face the terminal is set in: every size in ems.
struct Face {
    /// How wide each of its characters is. They're all the same.
    advance: f32,
    ascent: f32,
    descent: f32,
    /// How far over the baseline its strike line has its middle.
    strike: f32,
    /// A bit for each character it has a glyph of that width for.
    letters: Vec<u64>,
}

static FACE: LazyLock<Face> = LazyLock::new(|| Face::read(crate::MONO_FACES[0]));

impl Face {
    fn read(file: &[u8]) -> Face {
        let font = FontRef::new(file).expect("Molly's own font");
        let (size, place) = (skrifa::instance::Size::unscaled(), LocationRef::default());
        let (all, glyphs) = (font.metrics(size, place), font.glyph_metrics(size, place));
        let em = f32::from(all.units_per_em);
        let width = |glyph| glyphs.advance_width(glyph).unwrap_or_default();
        let advance = font.charmap().map('0').map(width).expect("a digit in Molly's own font");
        let mut letters = Vec::new();
        for (code, glyph) in font.charmap().mappings() {
            // Spaces and line ends in other forms stand by themselves, so none can break a row's text.
            if width(glyph) != advance || char::from_u32(code).is_none_or(|c| c.is_whitespace() || c.is_control()) {
                continue;
            }
            let (word, bit) = (code as usize / 64, code % 64);
            if letters.len() <= word {
                letters.resize(word + 1, 0);
            }
            letters[word] |= 1 << bit;
        }
        // The font gives the top of its line.
        let strike = all.strikeout.map_or(advance / 2.0, |line| line.offset - line.thickness / 2.0);
        Face {
            advance: advance / em,
            ascent: all.ascent / em,
            descent: -all.descent / em,
            strike: strike / em,
            letters,
        }
    }

    /// It draws this character, one cell wide.
    fn has(&self, c: char) -> bool {
        let code = c as usize;
        self.letters.get(code / 64).is_some_and(|word| word >> (code % 64) & 1 == 1)
    }
}

thread_local! {
    /// What each shell last showed: every row as it looked and what was drawn for it.
    static SHOWN: RefCell<HashMap<u64, Shown>> = RefCell::new(HashMap::new());
}

impl Fit {
    /// The grid for an area of `w` × `h` points on a display of `scale` pixels a point.
    pub fn new(w: f32, h: f32, scale: f32) -> Fit {
        let scale = if scale > 0.0 { scale } else { 2.0 };
        let face = &*FACE;
        // A cell is a whole number of the display's pixels each way, and the letters are spaced to fill it.
        let pixels = |points: f32| (points * scale).round() as u16;
        let px = (pixels(face.advance * FONT_SIZE), pixels(FONT_SIZE * 1.4));
        let (cell_w, cell_h) = (f32::from(px.0) / scale, f32::from(px.1) / scale);
        let style = TextStyle::new(FONT_SIZE, 400.0).mono().tracking(cell_w - face.advance * FONT_SIZE).lh(cell_h);
        // The line's upper edge is on a pixel too, and it's a point thick.
        let baseline = (cell_h + (face.ascent - face.descent) * FONT_SIZE) / 2.0;
        let strike = f32::from(pixels(baseline - face.strike * FONT_SIZE - 0.5)) / scale + 0.5;
        let cols = (w / cell_w).floor().clamp(20.0, 500.0) as u16;
        let rows = (h / cell_h).floor().clamp(4.0, 300.0) as u16;
        Fit { cols, rows, cell_w, cell_h, style, strike, px }
    }

    fn window_size(&self) -> WindowSize {
        WindowSize { num_lines: self.rows, num_cols: self.cols, cell_width: self.px.0, cell_height: self.px.1 }
    }

    /// The cell under a point in the grid's own points, and which half of it.
    fn cell_at(&self, x: f32, y: f32) -> (usize, usize, Side) {
        let col = (x / self.cell_w).floor().clamp(0.0, f32::from(self.cols) - 1.0);
        let row = (y / self.cell_h).floor().clamp(0.0, f32::from(self.rows) - 1.0);
        let side = if x - col * self.cell_w < self.cell_w / 2.0 { Side::Left } else { Side::Right };
        (col as usize, row as usize, side)
    }
}

/// What the emulator tells the app, from the PTY reader thread.
#[derive(Clone)]
struct Listener {
    id: u64,
    jobs: Sender<Apply>,
    waker: Option<Waker>,
    /// A redraw is already on its way.
    pending: Arc<AtomicBool>,
    writer: Arc<OnceLock<EventLoopSender>>,
    palette: Arc<Mutex<theme::TermPalette>>,
    size: Arc<Mutex<WindowSize>>,
}

impl Listener {
    fn write(&self, bytes: Vec<u8>) {
        if let Some(w) = self.writer.get() {
            let _ = w.send(Msg::Input(bytes.into()));
        }
    }

    fn apply(&self, f: impl FnOnce(&mut Molly) + Send + 'static) {
        deliver(&self.jobs, &self.waker, Box::new(f));
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let id = self.id;
        match event {
            Event::Wakeup => {
                // One redraw in flight at a time, however fast the program writes.
                if !self.pending.swap(true, Ordering::AcqRel) {
                    let pending = self.pending.clone();
                    self.apply(move |s| {
                        pending.store(false, Ordering::Release);
                        s.term_epoch = s.term_epoch.wrapping_add(1);
                        if let Some(shell) = s.shells.iter().find(|sh| sh.id == id) {
                            shell.matches.borrow_mut().take();
                        }
                        // The folder's shell wrote: git is read again once it's quiet.
                        if s.visible_shell().is_some_and(|sh| sh.id == id) {
                            s.auto_refresh.shell_output = true;
                        }
                    });
                }
            }
            Event::PtyWrite(text) => self.write(text.into_bytes()),
            Event::ColorRequest(index, format) => {
                let palette = *self.palette.lock().unwrap_or_else(|e| e.into_inner());
                let [r, g, b] = palette_rgb(&palette, index);
                self.write(format(Rgb { r, g, b }).into_bytes());
            }
            Event::TextAreaSizeRequest(format) => {
                let size = *self.size.lock().unwrap_or_else(|e| e.into_inner());
                self.write(format(size).into_bytes());
            }
            Event::Title(title) => self.apply(move |s| {
                if let Some(sh) = s.shells.iter_mut().find(|sh| sh.id == id) {
                    sh.title = Some(title);
                }
            }),
            Event::ResetTitle => self.apply(move |s| {
                if let Some(sh) = s.shells.iter_mut().find(|sh| sh.id == id) {
                    sh.title = None;
                }
            }),
            Event::ClipboardStore(_, text) => self.apply(move |s| s.term_clipboard = Some(text)),
            Event::ChildExit(status) => {
                let code = status.code();
                self.apply(move |s| {
                    if let Some(sh) = s.shells.iter_mut().find(|sh| sh.id == id) {
                        sh.exited = true;
                        sh.exit_code = code;
                        s.finish_account_login(id, code == Some(0));
                    }
                });
            }
            Event::Exit => self.apply(move |s| {
                if let Some(sh) = s.shells.iter_mut().find(|sh| sh.id == id) {
                    sh.exited = true;
                    s.finish_account_login(id, false);
                }
            }),
            _ => {}
        }
    }
}

/// A colour by its xterm index (0–255, then foreground, background and cursor).
fn palette_rgb(p: &TermPalette, index: usize) -> [u8; 3] {
    match index {
        0..=15 => p.ansi[index],
        16..=255 => theme::term_indexed(index as u8),
        i if i == NamedColor::Background as usize => p.bg,
        i if i == NamedColor::Cursor as usize => p.cursor,
        _ => p.fg,
    }
}

/// One shell in one folder.
pub struct Shell {
    pub id: u64,
    pub cwd: String,
    /// What the shell or the program in it calls itself (OSC 0/2).
    pub title: Option<String>,
    pub exited: bool,
    pub exit_code: Option<i32>,
    /// The input method's marked text: drawn at the caret until it commits.
    pub preedit: String,
    term: Arc<FairMutex<Term<Listener>>>,
    writer: Option<EventLoopSender>,
    #[cfg(unix)]
    shutdown: Option<PtyShutdown>,
    /// The shell, and the terminal to ask what is running in front of it.
    #[cfg(unix)]
    front: Option<(libc::pid_t, std::fs::File)>,
    palette: Arc<Mutex<theme::TermPalette>>,
    size: Arc<Mutex<WindowSize>>,
    grid: std::cell::Cell<(u16, u16)>,
    matches: RefCell<Option<(String, Rc<Vec<Found>>)>>,
}

impl Drop for Shell {
    fn drop(&mut self) {
        #[cfg(not(unix))]
        if let Some(w) = &self.writer {
            let _ = w.send(Msg::Shutdown);
        }
        #[cfg(unix)]
        self.shutdown.take();
        SHOWN.with_borrow_mut(|shown| shown.remove(&self.id));
    }
}

#[cfg(unix)]
const PTY_GRACE: Duration = Duration::from_millis(250);
#[cfg(unix)]
const PTY_REAP: Duration = Duration::from_millis(500);
#[cfg(unix)]
const PTY_POLL: Duration = Duration::from_millis(10);

/// The shell's terminal, for the event loop. Linux says a program has closed it with an error, on
/// which alacritty_terminal 0.26 drops what it has read but not yet shown. It holds that back while
/// anything else has the screen, such as a redraw, so a program's last words could be lost. Here the
/// output ends instead, as it does on macOS, and the event loop waits for the screen.
#[cfg(target_os = "linux")]
struct Pty {
    pty: tty::Pty,
    output: Output,
    /// The program's side, held open too. Once every program had closed it, though one ran on, Linux
    /// woke the event loop without end, and it passed over what was still to read.
    _side: Option<std::os::fd::OwnedFd>,
}

#[cfg(target_os = "linux")]
struct Output(std::fs::File);

#[cfg(target_os = "linux")]
impl std::io::Read for Output {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.0.read(buf) {
            Err(e) if e.raw_os_error() == Some(libc::EIO) => Ok(0),
            read => read,
        }
    }
}

#[cfg(target_os = "linux")]
impl Pty {
    fn new(pty: tty::Pty) -> std::io::Result<Self> {
        let output = Output(pty.file().try_clone()?);
        let side = programs_side(pty.file());
        Ok(Self { pty, output, _side: side })
    }
}

/// Opens the program's side of a terminal: for no program Molly starts, and not as Molly's own
/// terminal. `None` where Linux can't, before 4.13.
#[cfg(target_os = "linux")]
fn programs_side(terminal: &std::fs::File) -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    #[cfg(test)]
    if tests::REFUSED.get() {
        return None;
    }
    let flags = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
    // SAFETY: asks for a new descriptor, which nothing else owns.
    unsafe {
        let side = libc::ioctl(terminal.as_raw_fd(), libc::TIOCGPTPEER, flags);
        (side >= 0).then(|| OwnedFd::from_raw_fd(side))
    }
}

#[cfg(target_os = "linux")]
impl tty::EventedReadWrite for Pty {
    type Reader = Output;
    type Writer = std::fs::File;

    unsafe fn register(&mut self, poll: &Arc<Poller>, interest: polling::Event, mode: PollMode) -> std::io::Result<()> {
        #[cfg(test)]
        // SAFETY: only asks for this thread's number.
        tests::READERS.lock().unwrap().push((self.pty.child().id(), unsafe { libc::gettid() }));
        // SAFETY: the caller keeps `self`, and so the terminal, until it's deregistered.
        unsafe { self.pty.register(poll, interest, mode) }
    }

    fn reregister(&mut self, poll: &Arc<Poller>, interest: polling::Event, mode: PollMode) -> std::io::Result<()> {
        self.pty.reregister(poll, interest, mode)
    }

    fn deregister(&mut self, poll: &Arc<Poller>) -> std::io::Result<()> {
        self.pty.deregister(poll)
    }

    fn reader(&mut self) -> &mut Output {
        &mut self.output
    }

    fn writer(&mut self) -> &mut std::fs::File {
        self.pty.writer()
    }
}

#[cfg(target_os = "linux")]
impl tty::EventedPty for Pty {
    fn next_child_event(&mut self) -> Option<tty::ChildEvent> {
        self.pty.next_child_event()
    }
}

#[cfg(target_os = "linux")]
impl OnResize for Pty {
    fn on_resize(&mut self, size: WindowSize) {
        self.pty.on_resize(size);
    }
}

#[cfg(unix)]
struct PtyShutdown {
    request: Sender<()>,
    stopped: std::sync::mpsc::Receiver<()>,
}

#[cfg(unix)]
struct PtySession {
    leader: libc::pid_t,
    master: std::fs::File,
}

#[cfg(unix)]
impl PtySession {
    fn groups(&self) -> std::collections::HashSet<libc::pid_t> {
        use std::os::fd::AsRawFd;

        let mut groups = std::collections::HashSet::new();
        // SAFETY: the cloned master keeps this PTY open throughout shutdown.
        let foreground = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        if foreground > 1 {
            groups.insert(foreground);
        }
        for pid in std::iter::once(self.leader).chain(all_pids()) {
            // SAFETY: both calls only look up the supplied PID's session/group.
            unsafe {
                if pid > 1 && libc::getsid(pid) == self.leader {
                    let pgid = libc::getpgid(pid);
                    if pgid > 1 {
                        groups.insert(pgid);
                    }
                }
            }
        }
        groups
    }

    fn watch<T: Send + 'static>(self, writer: EventLoopSender, reader: std::thread::JoinHandle<T>) -> PtyShutdown {
        use std::sync::mpsc::{self, RecvTimeoutError};

        let (request, requested) = mpsc::channel();
        let (done, stopped) = mpsc::channel();
        std::thread::spawn(move || {
            while !reader.is_finished() && requested.recv_timeout(PTY_POLL * 5) == Err(RecvTimeoutError::Timeout) {}

            let groups = self.groups();
            let _ = writer.send(Msg::Shutdown);
            for &group in &groups {
                signal_terminal_group(group, libc::SIGHUP);
                signal_terminal_group(group, libc::SIGTERM);
            }
            let grace = Instant::now() + PTY_GRACE;
            while groups.iter().any(|&group| signal_terminal_group(group, 0)) && Instant::now() < grace {
                std::thread::sleep(PTY_POLL);
            }
            // Jobs can change group during shutdown, and the PTY may no longer have a foreground job.
            for group in self.groups() {
                signal_terminal_group(group, libc::SIGKILL);
            }
            drop(self);
            // The returned Alacritty event loop still owns the child. Its PTY Drop reaps it.
            drop(reader.join());
            drop(done);
        });
        PtyShutdown { request, stopped }
    }
}

#[cfg(unix)]
fn signal_terminal_group(group: libc::pid_t, signal: libc::c_int) -> bool {
    // SAFETY: only positive group IDs from our child's terminal session are passed in.
    group > 1 && unsafe { libc::killpg(group, signal) == 0 }
}

/// Every process id on this computer.
#[cfg(target_os = "macos")]
pub(crate) fn all_pids() -> Vec<libc::pid_t> {
    // SAFETY: a null buffer asks for the process count; the second call fills initialized PID slots.
    unsafe {
        let count = libc::proc_listallpids(std::ptr::null_mut(), 0);
        if count <= 0 {
            return Vec::new();
        }
        let mut pids = vec![0; count as usize + 64];
        let count = libc::proc_listallpids(pids.as_mut_ptr().cast(), size_of_val(pids.as_slice()) as libc::c_int);
        pids.truncate(count.max(0) as usize);
        pids
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn all_pids() -> Vec<libc::pid_t> {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect()
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
pub(crate) fn all_pids() -> Vec<libc::pid_t> {
    Vec::new()
}

/// The user's login shell, run as a login shell so their profile sets up PATH and prompt.
fn login_shell() -> (String, Vec<String>) {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(passwd_shell)
        .unwrap_or_else(|| "/bin/zsh".into());
    (shell, vec!["-l".into()])
}

fn passwd_shell() -> Option<String> {
    #[cfg(unix)]
    {
        // SAFETY: getpwuid returns a pointer into static storage (or null); it is read at once.
        unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if pw.is_null() || (*pw).pw_shell.is_null() {
                return None;
            }
            let s = std::ffi::CStr::from_ptr((*pw).pw_shell).to_string_lossy().into_owned();
            (!s.is_empty()).then_some(s)
        }
    }
    #[cfg(not(unix))]
    {
        std::env::var("COMSPEC").ok().filter(|s| !s.is_empty())
    }
}

impl Shell {
    fn parts(
        id: u64,
        fit: &Fit,
        dark: bool,
        jobs: (Sender<Apply>, Option<Waker>),
    ) -> (Listener, Arc<FairMutex<Term<Listener>>>) {
        let listener = Listener {
            id,
            jobs: jobs.0,
            waker: jobs.1,
            pending: Arc::new(AtomicBool::new(false)),
            writer: Arc::new(OnceLock::new()),
            palette: Arc::new(Mutex::new(theme::term_palette(dark))),
            size: Arc::new(Mutex::new(fit.window_size())),
        };
        let config = Config { scrolling_history: SCROLLBACK, ..Config::default() };
        let size = Size { cols: fit.cols.into(), rows: fit.rows.into() };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, listener.clone())));
        (listener, term)
    }

    /// Starts `program` (the login shell when `None`) in `cwd` on a new pseudo-terminal.
    pub fn spawn(
        id: u64,
        cwd: &str,
        program: Option<(String, Vec<String>)>,
        fit: &Fit,
        dark: bool,
        jobs: (Sender<Apply>, Option<Waker>),
    ) -> std::io::Result<Shell> {
        let (program, args) = program.unwrap_or_else(login_shell);
        let mut env = HashMap::new();
        env.insert("TERM".to_owned(), "xterm-256color".to_owned());
        env.insert("COLORTERM".to_owned(), "truecolor".to_owned());
        env.insert("TERM_PROGRAM".to_owned(), "Molly".to_owned());
        if std::env::var_os("LANG").is_none() {
            env.insert("LANG".to_owned(), "en_US.UTF-8".to_owned());
        }
        let options = tty::Options {
            shell: Some(tty::Shell::new(program, args)),
            working_directory: Some(cwd.into()),
            drain_on_exit: true,
            env,
            #[cfg(target_os = "windows")]
            escape_args: false,
        };
        let pty = tty::new(&options, fit.window_size(), id)?;
        #[cfg(unix)]
        let session = PtySession { leader: pty.child().id() as libc::pid_t, master: pty.file().try_clone()? };
        #[cfg(unix)]
        let front = pty.file().try_clone().ok().map(|tty| (session.leader, tty));
        #[cfg(target_os = "linux")]
        let pty = Pty::new(pty)?;
        let (listener, term) = Shell::parts(id, fit, dark, jobs);
        let event_loop = EventLoop::new(term.clone(), listener.clone(), pty, true, false)?;
        let writer = event_loop.channel();
        let _ = listener.writer.set(writer.clone());
        let reader = event_loop.spawn();
        #[cfg(unix)]
        let shutdown = Some(session.watch(writer.clone(), reader));
        #[cfg(not(unix))]
        drop(reader);
        Ok(Shell {
            id,
            cwd: cwd.to_owned(),
            title: None,
            exited: false,
            preedit: String::new(),
            exit_code: None,
            term,
            writer: Some(writer),
            #[cfg(unix)]
            shutdown,
            #[cfg(unix)]
            front,
            palette: listener.palette.clone(),
            size: listener.size.clone(),
            grid: std::cell::Cell::new((fit.cols, fit.rows)),
            matches: Default::default(),
        })
    }

    /// A screen that shows `output` and runs nothing: headless snapshots and tests.
    pub fn fixture(
        id: u64,
        cwd: &str,
        output: &[u8],
        fit: &Fit,
        dark: bool,
        jobs: (Sender<Apply>, Option<Waker>),
    ) -> Shell {
        let (listener, term) = Shell::parts(id, fit, dark, jobs);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut *term.lock(), output);
        Shell {
            id,
            cwd: cwd.to_owned(),
            title: None,
            exited: false,
            preedit: String::new(),
            exit_code: None,
            term,
            writer: None,
            #[cfg(unix)]
            shutdown: None,
            #[cfg(unix)]
            front: None,
            palette: listener.palette.clone(),
            size: listener.size.clone(),
            grid: std::cell::Cell::new((fit.cols, fit.rows)),
            matches: Default::default(),
        }
    }

    /// Nothing runs in it: the last command has ended, or the shell itself has.
    pub(crate) fn at_prompt(&self) -> bool {
        #[cfg(unix)]
        if let Some((shell, tty)) = &self.front {
            use std::os::fd::AsRawFd;
            // SAFETY: the file keeps the terminal open for the call.
            return self.exited || unsafe { libc::tcgetpgrp(tty.as_raw_fd()) } == *shell;
        }
        self.exited
    }

    /// Matches the grid to the space it's drawn in; the program hears the new size.
    pub fn fit(&self, fit: &Fit) {
        if self.grid.get() == (fit.cols, fit.rows) {
            return;
        }
        self.matches.borrow_mut().take();
        self.grid.set((fit.cols, fit.rows));
        self.term.lock().resize(Size { cols: fit.cols.into(), rows: fit.rows.into() });
        *self.size.lock().unwrap_or_else(|e| e.into_inner()) = fit.window_size();
        if let Some(w) = &self.writer {
            let _ = w.send(Msg::Resize(fit.window_size()));
        }
    }

    /// Bytes for the program, as typed: the view returns to the prompt and drops its selection.
    pub fn input(&self, bytes: impl Into<Vec<u8>>) {
        {
            let mut t = self.term.lock();
            t.selection = None;
            t.scroll_display(Scroll::Bottom);
        }
        self.send(bytes.into());
    }

    fn send(&self, bytes: Vec<u8>) {
        if let Some(w) = &self.writer {
            let _ = w.send(Msg::Input(bytes.into()));
        }
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn scroll(&self, scroll: Scroll) {
        self.term.lock().scroll_display(scroll);
    }

    pub fn has_selection(&self) -> bool {
        let t = self.term.lock();
        t.selection.as_ref().and_then(|s| s.to_range(&*t)).is_some()
    }

    pub fn selection_text(&self) -> Option<String> {
        let t = self.term.lock();
        t.selection.as_ref()?;
        t.selection_to_string().filter(|s| !s.is_empty())
    }

    /// The screen's text, one line per row with trailing spaces dropped.
    /// The last `max` non-blank lines of everything the shell printed, scrollback included, each
    /// trimmed on the right. What an agent reads to learn why a command failed.
    pub fn tail(&self, max: usize) -> String {
        let t = self.term.lock();
        let grid = t.grid();
        let bottom = t.screen_lines() as i32 - 1;
        let top = grid.topmost_line().0.max(bottom - (max as i32 + t.screen_lines() as i32));
        let mut lines: Vec<String> = (top..=bottom)
            .map(|r| {
                let row = &grid[Line(r)];
                (0..t.columns()).map(|c| row[Column(c)].c).collect::<String>().trim_end().to_owned()
            })
            .collect();
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        let from = lines.len().saturating_sub(max);
        lines.split_off(from).join("\n")
    }

    pub fn text(&self) -> String {
        let t = self.term.lock();
        let grid = t.grid();
        let mut out = Vec::new();
        for r in 0..t.screen_lines() {
            let row = &grid[Line(r as i32 - grid.display_offset() as i32)];
            let line: String = (0..t.columns()).map(|c| row[Column(c)].c).collect();
            out.push(line.trim_end().to_owned());
        }
        out.join("\n")
    }

    /// The rows to draw, the cursor's mark when the rows don't draw it, and the cell a screen
    /// reader follows.
    pub fn screen(&self, fit: &Fit, dark: bool, focused: bool) -> Screen {
        let p = theme::term_palette(dark);
        *self.palette.lock().unwrap_or_else(|e| e.into_inner()) = p;
        let t = self.term.lock();
        let grid = t.grid();
        let offset = grid.display_offset() as i32;
        let rows = t.screen_lines();
        let colors = t.colors();
        let selection = t.selection.as_ref().and_then(|s| s.to_range(&*t));
        let cursor = t.renderable_content().cursor;
        let cursor_row = cursor.point.line.0 + offset;
        let cursor_on = cursor.shape != CursorShape::Hidden && (0..rows as i32).contains(&cursor_row);
        let block_in_row = cursor_on && focused && cursor.shape == CursorShape::Block;
        let wide = grid[cursor.point].flags.contains(Flags::WIDE_CHAR);

        let looks = (0..rows).map(|r| {
            let line = Line(r as i32 - offset);
            RowLook::read(&grid[line], &p, colors, |c| {
                if block_in_row && cursor.point == Point::new(line, Column(c)) {
                    Over::Cursor
                } else if selection.as_ref().is_some_and(|s: &SelectionRange| s.contains(Point::new(line, Column(c)))) {
                    Over::Selection
                } else {
                    Over::Nothing
                }
            })
        });
        let built = SHOWN.with_borrow_mut(|shown| shown.entry(self.id).or_default().draw(looks, fit));

        let caret = cursor_on.then_some((cursor.point.column.0 as u16, cursor_row as u16));
        let preedit = caret.and_then(|(col, row)| (!self.preedit.is_empty()).then(|| (col, row, self.preedit.clone())));
        let mark = (cursor_on && !block_in_row).then_some(CursorMark {
            col: cursor.point.column.0 as u16,
            row: cursor_row as u16,
            shape: if focused { cursor.shape } else { CursorShape::HollowBlock },
            wide,
        });
        Screen { rows: built, mark, caret, color: theme::term_color(p.cursor), preedit }
    }

    /// Starts, extends or ends a selection from a pointer drag over the grid.
    fn select(&self, d: &Drag, fit: &Fit) {
        let mut t = self.term.lock();
        let offset = t.grid().display_offset() as i32;
        let (col, row, side) = fit.cell_at(d.x, d.y);
        let point = Point::new(Line(row as i32 - offset), Column(col));
        match d.phase {
            Phase::Down => {
                let ty = match d.clicks {
                    2 => SelectionType::Semantic,
                    n if n >= 3 => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                t.selection = Some(Selection::new(ty, point, side));
            }
            Phase::Move => {
                if let Some(s) = t.selection.as_mut() {
                    s.update(point, side);
                }
            }
            Phase::Up => {
                // A plain click selects nothing.
                if d.clicks <= 1 && d.dx.abs() < 3.0 && d.dy.abs() < 3.0 {
                    t.selection = None;
                }
            }
        }
    }

    /// Input method events while this terminal has the keyboard: the marked text shows at the
    /// caret, and what it commits is typed into the program.
    pub fn ime(&mut self, ime: &rune::Ime) {
        use rune::Ime;
        match ime {
            Ime::Preedit(text, ..) => self.preedit = text.clone(),
            Ime::Commit(text) => {
                self.preedit.clear();
                if !text.is_empty() {
                    self.input(text.clone().into_bytes());
                }
            }
            Ime::Select(_) => {}
            Ime::Enabled | Ime::Disabled => self.preedit.clear(),
        }
    }

    /// The web link under a point in the grid's own points: a program's hyperlink, or an
    /// address written out, followed across rows the terminal wrapped.
    pub fn link_at(&self, fit: &Fit, x: f32, y: f32) -> Option<TermLink> {
        let t = self.term.lock();
        let grid = t.grid();
        let offset = grid.display_offset() as i32;
        let (cols, rows) = (t.columns(), t.screen_lines() as i32);
        let (col, row, _) = fit.cell_at(x, y);
        let line = Line(row as i32 - offset);
        let mut spans: Vec<(u16, u16, u16)> = Vec::new();
        let mut cover = |r: i32, c: usize| {
            if !(0..rows).contains(&r) {
                return;
            }
            let (r, c) = (r as u16, c as u16);
            match spans.last_mut() {
                Some((sr, _, e)) if *sr == r && *e == c => *e += 1,
                _ => spans.push((r, c, c + 1)),
            }
        };

        if let Some(link) = grid[line][Column(col)].hyperlink() {
            if !is_web(link.uri()) {
                return None;
            }
            for r in (row as i32 - LINK_ROWS).max(0)..(row as i32 + LINK_ROWS + 1).min(rows) {
                let l = Line(r - offset);
                for c in 0..cols {
                    if grid[l][Column(c)].hyperlink().as_ref() == Some(&link) {
                        cover(r, c);
                    }
                }
            }
            return Some(TermLink { shell: self.id, url: link.uri().to_owned(), spans });
        }

        let wraps = |l: Line| grid[l][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        let (mut first, mut last) = (line, line);
        while first > grid.topmost_line() && line.0 - first.0 < LINK_ROWS && wraps(Line(first.0 - 1)) {
            first = Line(first.0 - 1);
        }
        while last < grid.bottommost_line() && last.0 - line.0 < LINK_ROWS && wraps(last) {
            last = Line(last.0 + 1);
        }
        let mut chars = Vec::new();
        let mut cells = Vec::new();
        for l in first.0..=last.0 {
            for c in 0..cols {
                let cell = &grid[Line(l)][Column(c)];
                if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    chars.push(cell.c);
                    cells.push((l, c));
                }
            }
        }
        let at = cells.iter().position(|&(l, c)| l == line.0 && c == col)?;
        let (start, end) = url_around(&chars, at)?;
        for &(l, c) in &cells[start..end] {
            cover(l + offset, c);
        }
        Some(TermLink { shell: self.id, url: chars[start..end].iter().collect(), spans })
    }
}

/// A web link on the terminal's screen: where it goes and the cells it covers.
#[derive(Clone, Debug, PartialEq)]
pub struct TermLink {
    pub shell: u64,
    pub url: String,
    /// Screen row and the columns `[start, end)` the link covers on it, one per row it spans.
    pub spans: Vec<(u16, u16, u16)>,
}

/// Rows a written-out link is followed across when the terminal wrapped it.
const LINK_ROWS: i32 = 8;

fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// The web address written out around `at` in `chars`, as a `[start, end)` range: from its
/// scheme to the end of its run of address characters, less punctuation that ends a sentence
/// and a closing bracket it didn't open.
fn url_around(chars: &[char], at: usize) -> Option<(usize, usize)> {
    let ok = |c: char| c.is_ascii_graphic() && !matches!(c, '<' | '>' | '"' | '`' | '{' | '}' | '|' | '\\' | '^');
    if !ok(*chars.get(at)?) {
        return None;
    }
    let mut start = at;
    while start > 0 && ok(chars[start - 1]) {
        start -= 1;
    }
    let mut end = at + 1;
    while end < chars.len() && ok(chars[end]) {
        end += 1;
    }
    let starts = |i: usize, scheme: &str| chars[i..end].iter().take(scheme.len()).copied().eq(scheme.chars());
    let (begin, scheme) = (start..=at)
        .rev()
        .find_map(|i| ["https://", "http://"].into_iter().find(|sc| starts(i, sc)).map(|sc| (i, sc.len())))?;
    let count = |c: char, e: usize| chars[begin..e].iter().filter(|&&x| x == c).count();
    while end > begin + scheme {
        let trim = match chars[end - 1] {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' => true,
            ')' => count('(', end) < count(')', end),
            ']' => count('[', end) < count(']', end),
            _ => false,
        };
        if !trim {
            break;
        }
        end -= 1;
    }
    (end > begin + scheme && at < end).then_some((begin, end))
}

/// A colour as the program set it, with its palette overrides (OSC 4/10/11) honoured.
fn resolve(c: Ansi, p: &TermPalette, colors: &Colors) -> [u8; 3] {
    let index = match c {
        Ansi::Spec(Rgb { r, g, b }) => return [r, g, b],
        Ansi::Indexed(i) => usize::from(i),
        Ansi::Named(n) => n as usize,
    };
    if let Some(Rgb { r, g, b }) = colors[index] {
        return [r, g, b];
    }
    match c {
        Ansi::Named(n) if (n as usize) >= NamedColor::DimBlack as usize => {
            // Dim colours sit between their bright selves and the ground.
            let base = n as usize - NamedColor::DimBlack as usize;
            if base < 8 { mix(p.ansi[base], p.bg, 0.35) } else { mix(p.fg, p.bg, 0.35) }
        }
        _ => palette_rgb(p, index),
    }
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])]
}

/// A character programs draw with rather than write: blocks and shapes, dots of a graph, and the
/// arrows between the parts of a prompt, whose color has to match the part beside them.
fn is_picture(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{25FF}' | '\u{2800}'..='\u{28FF}' | '\u{E000}'..='\u{F8FF}' | '\u{1FB00}'..='\u{1FBFF}' | '\u{F0000}'..)
}

/// What lies over a cell.
enum Over {
    Nothing,
    Selection,
    /// The focused block cursor, which the cell is drawn inside out for.
    Cursor,
}

/// What a cell has in it, by how it's drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    /// Nothing, or the second half of a wide character.
    Blank,
    /// A character the mono face sets on the grid by itself, so it goes in the row's one line of text.
    Letter(char),
    /// A line or block drawn as a shape, so it joins its neighbours.
    Art(char),
    /// Anything else, set by itself on its cells: wide characters, those from another face, and
    /// those with accents of their own (`CellLook::accents`).
    Alone(char),
}

/// One cell as it looks, with every color worked out: two cells that look the same are equal.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CellLook {
    mark: Mark,
    /// The accents written over its character, which few have.
    accents: Option<Box<[char]>>,
    /// The cells it takes: 2 for a wide character, 0 for that one's second half.
    width: u8,
    ink: [u8; 3],
    /// The color behind it, when that isn't the terminal's own.
    ground: Option<[u8; 3]>,
    bold: bool,
    italic: bool,
    underlined: bool,
    struck: bool,
}

impl CellLook {
    fn read(cell: &Cell, p: &TermPalette, colors: &Colors, over: Over) -> CellLook {
        let has = |f: Flags| cell.flags.intersects(f);
        let (mut ink, mut ground) = (resolve(cell.fg, p, colors), resolve(cell.bg, p, colors));
        if has(Flags::INVERSE) {
            (ink, ground) = (ground, ink);
        }
        if has(Flags::DIM) {
            ink = mix(ink, ground, 0.35);
        }
        let hidden = has(Flags::HIDDEN);
        if hidden {
            ink = ground;
        }
        match over {
            Over::Nothing => {}
            Over::Selection => ground = p.selection,
            Over::Cursor => (ink, ground) = (p.bg, p.cursor),
        }
        let second_half = has(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
        let wide = has(Flags::WIDE_CHAR);
        let accents = cell.zerowidth().unwrap_or_default();
        let mark = match cell.c {
            _ if second_half || hidden => Mark::Blank,
            ' ' | '\0' => Mark::Blank,
            c if ('\u{2500}'..='\u{259F}').contains(&c)
                && cell_art(Shape::new(), c, 0.0, 1.0, 1.0, Color::TRANSPARENT).1 =>
            {
                Mark::Art(c)
            }
            c if !wide && accents.is_empty() && FACE.has(c) => Mark::Letter(c),
            c => Mark::Alone(c),
        };
        if ground != p.bg && matches!(mark, Mark::Letter(c) | Mark::Alone(c) if !is_picture(c)) {
            ink = theme::term_ink(ink, ground);
        }
        CellLook {
            accents: (!accents.is_empty() && matches!(mark, Mark::Alone(_))).then(|| accents.into()),
            mark,
            width: if second_half {
                0
            } else if wide {
                2
            } else {
                1
            },
            ink,
            ground: (ground != p.bg && !second_half).then_some(ground),
            bold: has(Flags::BOLD),
            italic: has(Flags::ITALIC),
            underlined: has(Flags::ALL_UNDERLINES),
            struck: has(Flags::STRIKEOUT) && !second_half,
        }
    }

    /// Most of how it looks in one number, to find a row by.
    fn number(&self) -> u64 {
        let rgb = |[r, g, b]: [u8; 3]| u64::from(u32::from_be_bytes([0, r, g, b]));
        let (kind, c) = match self.mark {
            Mark::Blank => (0, ' '),
            Mark::Letter(c) => (1, c),
            Mark::Art(c) => (2, c),
            Mark::Alone(c) => (3, c),
        };
        let style = [self.bold, self.italic, self.underlined, self.struck, self.ground.is_some()]
            .into_iter()
            .fold(kind, |n, on| n << 1 | u64::from(on));
        let color = rgb(self.ink) | rgb(self.ground.unwrap_or_default()) << 24;
        (color | style << 48).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(23) ^ u64::from(u32::from(c))
    }
}

/// A row as it looks. It's also what the drawn row is remembered by.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RowLook {
    /// Its cells' numbers taken together, worked out once: rows are looked up on every frame.
    number: u64,
    cells: Vec<CellLook>,
    /// It goes on in the next row.
    wraps: bool,
}

impl std::hash::Hash for RowLook {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        h.write_u64(self.number);
    }
}

impl RowLook {
    fn read(
        row: &alacritty_terminal::grid::Row<Cell>,
        p: &TermPalette,
        colors: &Colors,
        over: impl Fn(usize) -> Over,
    ) -> RowLook {
        let cells: Vec<CellLook> =
            (0..row.len()).map(|c| CellLook::read(&row[Column(c)], p, colors, over(c))).collect();
        let number =
            cells.iter().fold(0u64, |n, cell| (n.rotate_left(5) ^ cell.number()).wrapping_mul(0xbf58_476d_1ce4_e5b9));
        RowLook { number, cells, wraps: row.last().is_some_and(|cell| cell.flags.contains(Flags::WRAPLINE)) }
    }

    /// The row drawn: the colors behind it, its letters as one line of text, and what stands by
    /// itself or is drawn as a shape on the cells it has.
    fn draw(&self, fit: &Fit) -> GridRow {
        let mut line = String::with_capacity(self.cells.len());
        let mut words = Runs::default();
        let mut grounds = Runs::default();
        let mut shape = Shape::new();
        let mut alone = Vec::new();
        for (at, cell) in self.cells.iter().enumerate() {
            let (x, end) = (at as f32 * fit.cell_w, (at + usize::from(cell.width)).min(self.cells.len()));
            if let Some(ground) = cell.ground {
                grounds.add(at, end, ground);
            }
            if cell.struck {
                shape = shape.line(
                    [x, fit.strike],
                    [x + fit.cell_w * f32::from(cell.width), fit.strike],
                    1.0,
                    LineCap::Butt,
                    theme::term_color(cell.ink),
                );
            }
            // Only letters are in the line; a space keeps the place of everything else.
            let from = line.len();
            line.push(if let Mark::Letter(letter) = cell.mark { letter } else { ' ' });
            match cell.mark {
                Mark::Blank => {}
                Mark::Letter(_) => words.add(from, line.len(), (cell.ink, cell.bold, cell.italic, cell.underlined)),
                Mark::Art(art) => {
                    shape = cell_art(shape, art, x, fit.cell_w, fit.cell_h, theme::term_color(cell.ink)).0
                }
                Mark::Alone(c) => {
                    let text: String = std::iter::once(c).chain(cell.accents.iter().flatten().copied()).collect();
                    let mut style = fit.style;
                    if cell.bold {
                        style.weight = 700.0;
                    }
                    style.italic = cell.italic;
                    alone.push((at as u16, u16::from(cell.width), text, style, theme::term_color(cell.ink)));
                }
            }
        }
        line.truncate(line.trim_end_matches(' ').len());
        let spans = words
            .0
            .into_iter()
            .map(|(from, to, (ink, bold, italic, underlined))| {
                let ink = theme::term_color(ink);
                let mut span = Span::new(from, to).color(ink);
                span.weight = bold.then_some(700.0);
                span.italic = italic;
                span.underline = underlined.then_some(ink);
                span
            })
            .collect();
        let row = GridRow::new(line, spans, fit.style).wraps(self.wraps);
        let row = grounds
            .0
            .into_iter()
            .fold(row, |row, (from, to, ground)| row.fill(from as u16, to as u16, theme::term_color(ground)));
        alone
            .into_iter()
            .fold(row, |row, (c, width, text, style, ink)| row.cell(c, width, text, style, ink))
            .shape(shape)
    }
}

/// Stretches that look alike, each joined to the one before when they touch.
struct Runs<T>(Vec<(usize, usize, T)>);

impl<T> Default for Runs<T> {
    fn default() -> Self {
        Runs(Vec::new())
    }
}

impl<T: PartialEq> Runs<T> {
    fn add(&mut self, from: usize, to: usize, look: T) {
        match self.0.last_mut() {
            Some((_, end, last)) if *end == from && *last == look => *end = to,
            _ => self.0.push((from, to, look)),
        }
    }
}

/// The rows on screen, by how they look. One that looks as a row did a frame ago, wherever it was
/// then, is handed back as it was drawn, so output and scrolling only shape the rows that are new.
#[derive(Default)]
struct Shown {
    /// The cells they were drawn for.
    fit: Option<Fit>,
    rows: HashMap<RowLook, Rc<GridRow>>,
}

impl Shown {
    fn draw(&mut self, looks: impl Iterator<Item = RowLook>, fit: &Fit) -> Vec<Rc<GridRow>> {
        let mut before = std::mem::take(&mut self.rows);
        if self.fit.replace(*fit) != Some(*fit) {
            before.clear();
        }
        looks
            .map(|look| match self.rows.entry(look) {
                Entry::Occupied(same) => same.get().clone(),
                Entry::Vacant(new) => {
                    let row = before.remove(new.key()).unwrap_or_else(|| Rc::new(new.key().draw(fit)));
                    new.insert(row).clone()
                }
            })
            .collect()
    }
}

/// Box drawing and block elements drawn to the cell's edges, so borders and bars join with
/// no gaps between rows, whatever the font's line height.
fn cell_art(s: Shape, ch: char, x: f32, w: f32, h: f32, ink: Color) -> (Shape, bool) {
    let code = ch as u32;
    // Blocks: eighths from the bottom, eighths from the left, halves, shades.
    let block = match code {
        0x2580 => Some(([x, 0.0, w, (h / 2.0).round()], ink)),
        0x2581..=0x2588 => {
            let part = (h * (code - 0x2580) as f32 / 8.0).round();
            Some(([x, h - part, w, part], ink))
        }
        0x2589..=0x258F => Some(([x, 0.0, w * (0x2590 - code) as f32 / 8.0, h], ink)),
        0x2590 => Some(([x + w / 2.0, 0.0, w / 2.0, h], ink)),
        0x2591..=0x2593 => Some(([x, 0.0, w, h], ink.alpha((code - 0x2590) as f32 * 0.25))),
        0x2594 => Some(([x, 0.0, w, (h / 8.0).round().max(1.0)], ink)),
        0x2595 => Some(([x + w * 7.0 / 8.0, 0.0, w / 8.0, h], ink)),
        _ => None,
    };
    if let Some((rect, color)) = block {
        return (s.rect(rect, color), true);
    }
    // Lines: which arms (up, right, down, left) leave the centre, light (1) or heavy (2).
    let arms: [u8; 4] = match code {
        0x2500 => [0, 1, 0, 1],
        0x2501 => [0, 2, 0, 2],
        0x2502 => [1, 0, 1, 0],
        0x2503 => [2, 0, 2, 0],
        0x250C | 0x256D => [0, 1, 1, 0],
        0x250F => [0, 2, 2, 0],
        0x2510 | 0x256E => [0, 0, 1, 1],
        0x2513 => [0, 0, 2, 2],
        0x2514 | 0x2570 => [1, 1, 0, 0],
        0x2517 => [2, 2, 0, 0],
        0x2518 | 0x256F => [1, 0, 0, 1],
        0x251B => [2, 0, 0, 2],
        0x251C => [1, 1, 1, 0],
        0x2523 => [2, 2, 2, 0],
        0x2524 => [1, 0, 1, 1],
        0x252B => [2, 0, 2, 2],
        0x252C => [0, 1, 1, 1],
        0x2533 => [0, 2, 2, 2],
        0x2534 => [1, 1, 0, 1],
        0x253B => [2, 2, 0, 2],
        0x253C => [1, 1, 1, 1],
        0x254B => [2, 2, 2, 2],
        0x2574 => [0, 0, 0, 1],
        0x2575 => [1, 0, 0, 0],
        0x2576 => [0, 1, 0, 0],
        0x2577 => [0, 0, 1, 0],
        _ => return (s, false),
    };
    let (cx, cy) = ((x + w / 2.0).floor() + 0.5, (h / 2.0).floor() + 0.5);
    let mut s = s;
    let thick = |a: u8| if a == 2 { 2.0 } else { 1.0 };
    // Each arm runs past the centre by half the crossing stroke, so corners close.
    let reach = |horizontal: bool| {
        let cross = if horizontal { arms[0].max(arms[2]) } else { arms[1].max(arms[3]) };
        if cross == 0 { 0.0 } else { thick(cross) / 2.0 }
    };
    if arms[0] > 0 {
        s = s.line([cx, 0.0], [cx, cy + reach(false)], thick(arms[0]), LineCap::Butt, ink);
    }
    if arms[2] > 0 {
        s = s.line([cx, cy - reach(false)], [cx, h], thick(arms[2]), LineCap::Butt, ink);
    }
    if arms[3] > 0 {
        s = s.line([x, cy], [cx + reach(true), cy], thick(arms[3]), LineCap::Butt, ink);
    }
    if arms[1] > 0 {
        s = s.line([cx - reach(true), cy], [x + w, cy], thick(arms[1]), LineCap::Butt, ink);
    }
    (s, true)
}

/// What the view draws for one frame of the terminal.
pub struct Screen {
    pub rows: Vec<Rc<GridRow>>,
    /// The cursor, when the rows don't draw it themselves (a bar, an underline, or the outline
    /// shown while the terminal isn't focused).
    pub mark: Option<CursorMark>,
    pub caret: Option<(u16, u16)>,
    pub color: Color,
    /// The input method's marked text, at the caret.
    pub preedit: Option<(u16, u16, String)>,
}

pub struct CursorMark {
    pub col: u16,
    pub row: u16,
    pub shape: CursorShape,
    pub wide: bool,
}

/// The control byte Ctrl and a key make.
fn ctrl_byte(c: char) -> Option<u8> {
    match c.to_ascii_lowercase() {
        c @ 'a'..='z' => Some(c as u8 - b'a' + 1),
        '@' | ' ' | '2' => Some(0),
        '[' | '3' => Some(27),
        '\\' | '4' => Some(28),
        ']' | '5' => Some(29),
        '^' | '6' => Some(30),
        '_' | '-' | '7' => Some(31),
        '?' | '8' => Some(127),
        _ => None,
    }
}

/// The bytes an xterm sends for a key.
pub fn encode(ev: &KeyEvent, mode: TermMode) -> Option<Vec<u8>> {
    let m: Mods = ev.mods;
    let app = mode.contains(TermMode::APP_CURSOR);
    let n = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
    let csi = |f: char| {
        if n > 1 {
            format!("\x1b[1;{n}{f}")
        } else if app {
            format!("\x1bO{f}")
        } else {
            format!("\x1b[{f}")
        }
    };
    let tilde = |code: u8| if n > 1 { format!("\x1b[{code};{n}~") } else { format!("\x1b[{code}~") };
    let esc = |s: &str| if m.alt { format!("\x1b{s}") } else { s.to_owned() };
    let out = match &ev.key {
        Key::Text(t) => {
            let mut chars = t.chars();
            let single = match (chars.next(), chars.next()) {
                (Some(c), None) => Some(c),
                _ => None,
            };
            if m.ctrl
                && let Some(b) = single.and_then(ctrl_byte)
            {
                let mut out = if m.alt { vec![0x1b] } else { Vec::new() };
                out.push(b);
                return Some(out);
            }
            return Some(t.as_bytes().to_vec());
        }
        Key::Command(c) if m.ctrl && !m.cmd => return ctrl_byte(*c).map(|b| vec![b]),
        Key::Enter => esc("\r"),
        Key::Backspace if m.ctrl => "\x08".to_owned(),
        Key::Backspace => esc("\x7f"),
        Key::Tab if m.shift => "\x1b[Z".to_owned(),
        Key::Tab => "\t".to_owned(),
        Key::Escape => "\x1b".to_owned(),
        // Option+←/→ move by word, as in Terminal.
        Key::Left if m.alt && !m.ctrl && !m.shift => "\x1bb".to_owned(),
        Key::Right if m.alt && !m.ctrl && !m.shift => "\x1bf".to_owned(),
        Key::Up => csi('A'),
        Key::Down => csi('B'),
        Key::Right => csi('C'),
        Key::Left => csi('D'),
        Key::Home => csi('H'),
        Key::End => csi('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::Function(f @ 1..=4) => {
            let f = ['P', 'Q', 'R', 'S'][usize::from(*f) - 1];
            if n > 1 { format!("\x1b[1;{n}{f}") } else { format!("\x1bO{f}") }
        }
        Key::Function(f) => match f {
            5 => tilde(15),
            6 => tilde(17),
            7 => tilde(18),
            8 => tilde(19),
            9 => tilde(20),
            10 => tilde(21),
            11 => tilde(23),
            12 => tilde(24),
            _ => return None,
        },
        _ => return None,
    };
    Some(out.into_bytes())
}

/// Pasted text as the program expects it: line breaks as Return, and fenced when the program
/// asked for bracketed paste (so a pasted command never runs by itself).
/// A mouse event for a terminal program that asked for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mouse {
    Press,
    Release,
    SecondaryPress,
    SecondaryRelease,
    Drag,
    Move,
    WheelUp,
    WheelDown,
}

/// The bytes a terminal program gets for a mouse event at 0-based `(col, row)`, or `None` when
/// it didn't ask for that kind (`mode` comes from its escape sequences: X10 or SGR, click,
/// drag or motion).
pub fn mouse_bytes(mode: TermMode, m: Mouse, col: usize, row: usize, mods: Mods) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    let extra = u8::from(mods.shift) * 4 + u8::from(mods.alt) * 8 + u8::from(mods.ctrl) * 16;
    let (button, motion, release) = match m {
        Mouse::Press => (0, false, false),
        Mouse::Release => (0, false, true),
        Mouse::SecondaryPress => (2, false, false),
        Mouse::SecondaryRelease => (2, false, true),
        Mouse::Drag if mode.contains(TermMode::MOUSE_DRAG) => (0, true, false),
        Mouse::Move if mode.contains(TermMode::MOUSE_MOTION) => (3, true, false),
        Mouse::WheelUp => (64, false, false),
        Mouse::WheelDown => (65, false, false),
        _ => return None,
    };
    let code = button + extra + if motion { 32 } else { 0 };
    let (x, y) = (col + 1, row + 1);
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    // X10: the button byte, then 1-based coordinates, each with 32 added, in one byte.
    let (bx, by) = ((x + 32).min(255) as u8, (y + 32).min(255) as u8);
    Some(vec![0x1b, b'[', b'M', 32 + if release { 3 + extra } else { code }, bx, by])
}

pub fn paste_bytes(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        let clean: String = text.chars().filter(|&c| c != '\x1b').collect();
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

fn default_terminal_dir() -> Option<String> {
    // The home folder (`USERPROFILE` on Windows, which sets no `HOME`), else the root.
    rune::dirs::home()
        .map(|h| h.to_string_lossy().into_owned())
        .or_else(|| Some(if cfg!(windows) { "C:\\" } else { "/" }.to_owned()))
}

impl Molly {
    /// The folder the terminal opens in: the chat's worktree or project, else home.
    pub fn terminal_cwd(&self) -> Option<String> {
        let root = self.workspace_root();
        // Never the home folder in place of one that is only away.
        if self.tools_away().is_some() {
            return None;
        }
        if self.current_thread().is_some_and(|t| t.in_worktree()) {
            return root;
        }
        root.or_else(default_terminal_dir)
    }

    /// The folder in view's shells, in tab order.
    pub fn folder_shells(&self) -> Vec<&Shell> {
        let Some(cwd) = self.terminal_cwd() else {
            return Vec::new();
        };
        self.shells.iter().filter(|s| s.cwd == cwd).collect()
    }

    pub fn attach_terminal_selection(&mut self, tx: &mut rune::Tx) {
        use crate::thread::{ContextKind, ContextRef};
        let Some(shell) = self.visible_shell() else { return };
        let Some(body) = shell.selection_text() else { return };
        let count = body.lines().count();
        let title = if count == 1 { "Terminal · 1 line".into() } else { format!("Terminal · {count} lines") };
        let source = format!("Terminal {}", shell.id);
        self.sync_draft();
        self.add_to_composer(ContextRef::new(ContextKind::Terminal, title, source, body), "", tx);
    }

    /// The shell on screen: the folder's chosen tab, else its last.
    pub fn visible_shell(&self) -> Option<&Shell> {
        if let Some(id) = self.step_terminal() {
            return self.shells.iter().find(|s| s.id == id);
        }
        let cwd = self.terminal_cwd()?;
        let chosen = self.term_active.get(&cwd).copied();
        let mut last = None;
        for sh in self.shells.iter().filter(|s| s.cwd == cwd) {
            if Some(sh.id) == chosen {
                return Some(sh);
            }
            last = Some(sh);
        }
        last
    }

    pub(crate) fn terminal_shown(&self) -> bool {
        if self.onboarding.is_open() || self.step_terminal_shown() {
            return self.step_terminal_shown();
        }
        matches!(self.route, Route::Chat) && self.rail.is_open() && self.rail_tab == RailTab::Terminal
    }

    /// Starts a shell for a folder the first time the Terminal tab shows it. A folder whose
    /// tabs were all closed stays closed until asked for one.
    pub fn sync_terminal(&mut self) -> bool {
        if !self.terminal_shown() || self.onboarding.is_open() || cfg!(test) {
            return false;
        }
        let Some(cwd) = self.terminal_cwd() else {
            return false;
        };
        if self.term_started.contains(&cwd) || self.term_error.as_ref().is_some_and(|(dir, _)| *dir == cwd) {
            return false;
        }
        self.term_started.insert(cwd);
        self.new_terminal();
        true
    }
}

/// One find-in-scrollback match: its grid line and inclusive cell bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub line: i32,
    pub start: usize,
    pub end: usize,
}

impl Shell {
    /// Every match of `query` in the screen and scrollback, case-insensitive, oldest first.
    pub fn find(&self, query: &str) -> Rc<Vec<Found>> {
        if let Some((last, hits)) = self.matches.borrow().as_ref()
            && last == query
        {
            return hits.clone();
        }
        let hits = Rc::new(self.scan(query));
        *self.matches.borrow_mut() = Some((query.into(), hits.clone()));
        hits
    }

    fn scan(&self, query: &str) -> Vec<Found> {
        let needle: Vec<char> = query.chars().map(|c| c.to_ascii_lowercase()).collect();
        if needle.is_empty() {
            return Vec::new();
        }
        let t = self.term.lock();
        let grid = t.grid();
        let cols = t.columns();
        let mut out = Vec::new();
        let mut chars = Vec::with_capacity(cols);
        let mut at = Vec::with_capacity(cols);
        for line in grid.topmost_line().0..=grid.bottommost_line().0 {
            let row = &grid[Line(line)];
            // Each cell's column, skipping the spacer half of a wide character.
            chars.clear();
            at.clear();
            for c in 0..cols {
                let cell = &row[Column(c)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                chars.push(cell.c.to_ascii_lowercase());
                at.push(c);
            }
            while chars.last() == Some(&' ') {
                chars.pop();
                at.pop();
            }
            let mut i = 0;
            while i + needle.len() <= chars.len() {
                if chars[i..i + needle.len()] == needle[..] {
                    out.push(Found { line, start: at[i], end: at[i + needle.len() - 1] });
                    i += needle.len();
                } else {
                    i += 1;
                }
            }
        }
        out
    }

    /// Scrolls a match into view and selects it, so it stands out on the grid.
    pub fn show_match(&self, m: &Found) {
        let mut t = self.term.lock();
        let rows = t.screen_lines() as i32;
        let bottom = t.grid().bottommost_line().0;
        let want = (bottom - m.line - rows / 2).clamp(0, t.grid().history_size() as i32);
        let now = t.grid().display_offset() as i32;
        t.scroll_display(Scroll::Delta(want - now));
        let mut sel = Selection::new(SelectionType::Simple, Point::new(Line(m.line), Column(m.start)), Side::Left);
        sel.update(Point::new(Line(m.line), Column(m.end)), Side::Right);
        t.selection = Some(sel);
    }
}

impl Molly {
    fn shell_failure(&mut self, cwd: &str, why: String) {
        // A failed new tab must never cover an existing session with an in-place restart.
        if self.shells.iter().any(|sh| sh.cwd == cwd) {
            self.notify(why);
        } else {
            self.term_error = Some((cwd.to_owned(), why));
        }
    }

    fn spawn_shell(&mut self, cwd: &str, program: Option<(String, Vec<String>)>) -> Option<Shell> {
        let fit = self.term_fit.get().unwrap_or_else(|| Fit::new(560.0, 520.0, self.ui_scale));
        let dark = self.term_dark.get();
        let id = self.next_shell_id;
        self.next_shell_id += 1;
        self.term_error = None;
        if !std::path::Path::new(cwd).is_dir() {
            self.shell_failure(
                cwd,
                "This terminal’s folder can’t be found. Put it back, or open another project.".into(),
            );
            return None;
        }
        // Snapshots and tests show a fixture screen instead of starting the user's shell.
        if rune::is_headless() || cfg!(test) {
            return Some(Shell::fixture(id, cwd, FIXTURE, &fit, dark, self.jobs.sender()));
        }
        match Shell::spawn(id, cwd, program, &fit, dark, self.jobs.sender()) {
            Ok(shell) => Some(shell),
            Err(e) => {
                self.shell_failure(cwd, format!("Couldn’t start the shell. {e}"));
                None
            }
        }
    }

    /// Opens another terminal tab in the folder in view and shows it.
    pub fn new_terminal(&mut self) {
        self.open_terminal_tab(None);
    }

    fn show_terminal_beside_chat(&mut self) {
        self.route = Route::Chat;
        if !self.rail.is_open() {
            self.rail.toggle();
        }
        self.rail_tab = RailTab::Terminal;
    }

    /// Shows a terminal that is open already.
    pub(crate) fn show_shell_beside_chat(&mut self, id: u64) {
        let Some(cwd) = self.shells.iter().find(|shell| shell.id == id).map(|shell| shell.cwd.clone()) else { return };
        self.term_active.insert(cwd, id);
        self.show_terminal_beside_chat();
    }

    /// Runs a program in a tab of its own, in place of a shell.
    #[cfg(windows)]
    pub(crate) fn run_beside_chat(&mut self, program: (String, Vec<String>)) -> bool {
        self.show_terminal_beside_chat();
        self.open_terminal_tab(Some(program)).is_some()
    }

    /// A failed launch must never send a command to an existing tab.
    pub(crate) fn run_in_new_terminal(&mut self, command: impl Into<Vec<u8>>) -> bool {
        self.show_terminal_beside_chat();
        let Some(shell) = self.open_terminal_tab(None) else { return false };
        shell.input(command);
        true
    }

    pub(crate) fn open_terminal_tab(&mut self, program: Option<(String, Vec<String>)>) -> Option<&Shell> {
        self.open_terminal_in(self.terminal_cwd()?, program)
    }

    /// Runs a program in the home folder, whatever is open. It isn't that folder's first shell.
    pub(crate) fn open_home_terminal(&mut self, program: (String, Vec<String>)) -> Option<u64> {
        let home = default_terminal_dir()?;
        let started = self.term_started.contains(&home);
        let id = self.open_terminal_in(home.clone(), Some(program)).map(|shell| shell.id);
        if !started {
            self.term_started.remove(&home);
        }
        id
    }

    fn open_terminal_in(&mut self, cwd: String, program: Option<(String, Vec<String>)>) -> Option<&Shell> {
        self.term_started.insert(cwd.clone());
        if self.shells.iter().filter(|s| s.cwd == cwd).count() >= MAX_FOLDER_SHELLS {
            self.notify(format!("A folder can have {MAX_FOLDER_SHELLS} terminals; close one to open another"));
            return None;
        }
        if self.shells.len() >= MAX_SHELLS {
            self.notify(format!("Molly has {MAX_SHELLS} terminals open. Close a tab before opening another."));
            return None;
        }
        let shell = self.spawn_shell(&cwd, program)?;
        self.term_find_at = 0;
        self.term_active.insert(cwd, shell.id);
        self.shells.push(shell);
        self.shells.last()
    }

    /// Starts the tab on screen again in place (after its shell ended), or a first one.
    pub fn start_terminal(&mut self) {
        let Some(id) = self.visible_shell().map(|s| s.id) else {
            self.new_terminal();
            return;
        };
        let Some(cwd) = self.terminal_cwd() else {
            return;
        };
        if let Some(shell) = self.spawn_shell(&cwd, None) {
            self.finish_account_login(id, false);
            self.term_find_at = 0;
            self.term_active.insert(cwd, shell.id);
            if let Some(slot) = self.shells.iter_mut().find(|s| s.id == id) {
                *slot = shell;
            }
        }
    }

    pub fn select_terminal(&mut self, id: u64) {
        if let Some(sh) = self.shells.iter().find(|s| s.id == id) {
            self.term_find_at = 0;
            self.term_active.insert(sh.cwd.clone(), id);
            self.term_epoch = self.term_epoch.wrapping_add(1);
        }
    }

    /// Ends a terminal tab; its neighbour shows.
    pub fn close_terminal(&mut self, id: u64) {
        let Some(i) = self.shells.iter().position(|s| s.id == id) else { return };
        let cwd = self.shells[i].cwd.clone();
        let siblings: Vec<u64> = self.shells.iter().filter(|s| s.cwd == cwd).map(|s| s.id).collect();
        let at = siblings.iter().position(|&s| s == id).unwrap_or(0);
        self.term_find_at = 0;
        #[cfg(unix)]
        if let Some(shutdown) = self.shells[i].shutdown.take() {
            self.track_terminal_stop(shutdown);
        }
        self.shells.remove(i);
        self.finish_account_login(id, false);
        if self.term_active.get(&cwd) == Some(&id) {
            match siblings.get(at + 1).or_else(|| at.checked_sub(1).and_then(|p| siblings.get(p))) {
                Some(&next) => {
                    self.term_active.insert(cwd, next);
                }
                None => {
                    self.term_active.remove(&cwd);
                }
            }
        }
    }

    /// Shows the next (`forward`) or previous terminal tab, wrapping around.
    pub fn cycle_terminal(&mut self, forward: bool) {
        let ids: Vec<u64> = self.folder_shells().iter().map(|s| s.id).collect();
        let Some(cur) = self.visible_shell().map(|s| s.id) else { return };
        let Some(at) = ids.iter().position(|&i| i == cur) else { return };
        let Some(next) = crate::navigation::adjacent(Some(at), ids.len(), forward) else { return };
        self.select_terminal(ids[next]);
    }

    /// What a terminal tab says: the program's own title, else the shell's name; tabs that
    /// would read the same are numbered.
    pub fn terminal_labels(&self) -> Vec<(u64, String)> {
        labels_of(&self.folder_shells())
    }

    /// The terminal folder a chat works in: its worktree, else its project, else home.
    pub fn chat_terminal_dir(&self, thread: usize) -> Option<String> {
        if self.chat_away(Some(thread)).is_some() {
            return None;
        }
        let t = self.threads.iter().find(|t| t.id == thread)?;
        if t.in_worktree() {
            return (!t.worktree_pending && !t.worktree_parked)
                .then(|| t.cwd.clone())
                .flatten()
                .filter(|p| std::path::Path::new(p).is_dir());
        }
        t.project
            .and_then(|id| self.projects.iter().find(|p| p.id == id))
            .map(|p| p.path.clone())
            .or_else(default_terminal_dir)
    }

    /// The terminals open in a chat's folder, with the names their tabs show.
    pub fn chat_shells(&self, thread: usize) -> Vec<(&Shell, String)> {
        let Some(dir) = self.chat_terminal_dir(thread) else { return Vec::new() };
        let shells: Vec<&Shell> = self.shells.iter().filter(|s| s.cwd == dir).collect();
        let names = labels_of(&shells);
        shells.into_iter().zip(names).map(|(s, (_, label))| (s, label)).collect()
    }

    /// The input method composed something in the terminal tab on screen.
    pub fn terminal_ime(&mut self, ime: &rune::Ime) -> bool {
        let Some(cwd) = self.terminal_cwd() else {
            return false;
        };
        let Some(id) = self.term_active.get(&cwd).copied() else { return false };
        let Some(shell) = self.shells.iter_mut().find(|s| s.id == id) else { return false };
        shell.ime(ime);
        self.term_epoch = self.term_epoch.wrapping_add(1);
        true
    }

    /// Opens or closes find in the terminal tab on screen (⌘F); closing drops the search.
    pub fn toggle_terminal_find(&mut self) {
        self.term_find_open = !self.term_find_open;
        if !self.term_find_open {
            self.term_find = rune::TextEdit::new("");
            self.term_find_at = 0;
        }
    }

    pub(crate) fn toggle_terminal_find_with_focus(&mut self, tx: &mut Tx) {
        self.toggle_terminal_find();
        tx.focus(if self.term_find_open { TERM_FIND_KEY } else { "terminal-screen" }, false);
    }

    /// How many matches the find text has in the shell on screen (the bar's count).
    pub fn terminal_find_count(&self) -> usize {
        self.visible_shell().map(|s| s.find(&self.term_find.text).len()).unwrap_or(0)
    }

    /// Goes to the next (`forward`) or previous match, wrapping: it's selected and scrolled to.
    pub fn terminal_find_step(&mut self, forward: bool) {
        let Some(found) = self.visible_shell().map(|s| s.find(&self.term_find.text)) else { return };
        let Some(i) = crate::navigation::adjacent(self.term_find_at.checked_sub(1), found.len(), forward) else {
            self.term_find_at = 0;
            return;
        };
        self.term_find_at = i + 1;
        if let Some(shell) = self.visible_shell() {
            shell.show_match(&found[i]);
        }
        self.term_epoch = self.term_epoch.wrapping_add(1);
    }

    /// Terminal chords while the Terminal tab shows: ⌘T opens a tab, ⌘W closes the one on screen,
    /// ⌘⇧[ and ⌘⇧] move between them, ⌘F finds in the output.
    pub fn terminal_chord(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.terminal_shown() || self.overlay.is_some() {
            return false;
        }
        if ev.key == Key::Escape && self.term_find_open && tx.focus_within(TERM_FIND_KEY) {
            self.toggle_terminal_find();
            tx.focus("terminal-screen", false);
            return true;
        }
        let Key::Command(c) = ev.key else { return false };
        let mac = cfg!(target_os = "macos");
        if ev.mods.alt || (mac && ev.mods.ctrl) {
            return false;
        }
        // Off macOS plain Ctrl+T, W and F are the shell's: the terminal's own keys take Shift,
        // as in GNOME Terminal and Konsole.
        let own = ev.mods.shift != mac;
        match (c.to_ascii_lowercase(), ev.mods.shift) {
            ('t', _) if own => self.new_terminal(),
            // Taken even when there's none left to close: given back, it would close the window on a Mac.
            ('w', _) if own => {
                if let Some(id) = self.visible_shell().map(|s| s.id) {
                    self.close_terminal(id)
                }
            }
            ('[' | '{', true) => self.cycle_terminal(false),
            (']' | '}', true) => self.cycle_terminal(true),
            ('f', _) if own => {
                self.toggle_terminal_find_with_focus(tx);
                return true;
            }
            _ => return false,
        }
        tx.focus("terminal-screen", false);
        true
    }

    /// A key typed into the terminal. ⌘ shortcuts stay the app's, except the terminal's own
    /// (copy, paste, line start and end).
    pub fn terminal_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(shell) = self.visible_shell().filter(|s| !s.exited) else {
            return false;
        };
        let m = ev.mods;
        // Off macOS Ctrl is the terminal's control key (Ctrl+C interrupts, Ctrl+D ends input);
        // copying and pasting take Shift, as in GNOME Terminal and Konsole.
        if !cfg!(target_os = "macos")
            && m.ctrl
            && !m.alt
            && let Key::Command(c) = ev.key
        {
            match (c.to_ascii_lowercase(), m.shift) {
                ('c', true) => {
                    if let Some(text) = shell.selection_text() {
                        tx.copy(text);
                    }
                    return true;
                }
                ('v', true) => {
                    tx.read_clipboard(|s: &mut Molly, content: &rune::ClipboardContent, _| {
                        s.terminal_paste(content.text())
                    });
                    return true;
                }
                (_, true) => return false,
                (c, false) => match ctrl_byte(c) {
                    Some(b) => {
                        shell.input(vec![b]);
                        return true;
                    }
                    None => return false,
                },
            }
        }
        if m.cmd && cfg!(target_os = "macos") {
            let bytes: &[u8] = match ev.key {
                Key::Left => b"\x01",
                Key::Right => b"\x05",
                Key::Backspace => b"\x15",
                Key::Up | Key::Home if !m.shift => {
                    shell.scroll(Scroll::Top);
                    return true;
                }
                Key::Down | Key::End if !m.shift => {
                    shell.scroll(Scroll::Bottom);
                    return true;
                }
                _ if ev.is_command('c') && !m.shift && !m.alt => {
                    return match shell.selection_text() {
                        Some(text) => {
                            tx.copy(text);
                            true
                        }
                        None => false,
                    };
                }
                _ if ev.is_command('v') && !m.alt => {
                    tx.read_clipboard(|s: &mut Molly, content: &rune::ClipboardContent, _| {
                        s.terminal_paste(content.text())
                    });
                    return true;
                }
                _ => return false,
            };
            shell.input(bytes.to_vec());
            return true;
        }
        let mode = shell.mode();
        if m.shift && !mode.contains(TermMode::ALT_SCREEN) {
            let scroll = match ev.key {
                Key::PageUp => Some(Scroll::PageUp),
                Key::PageDown => Some(Scroll::PageDown),
                Key::Home => Some(Scroll::Top),
                Key::End => Some(Scroll::Bottom),
                _ => None,
            };
            if let Some(scroll) = scroll {
                shell.scroll(scroll);
                return true;
            }
        }
        match encode(ev, mode) {
            Some(bytes) => {
                shell.input(bytes);
                true
            }
            None => false,
        }
    }

    pub fn terminal_secondary(&mut self, p: rune::PointerEvent, tx: &mut Tx) {
        let Some(shell) = self.visible_shell() else { return };
        let id = shell.id;
        let mode = shell.mode();
        if !shell.exited && mode.intersects(TermMode::MOUSE_MODE) {
            if let Some(fit) = self.term_fit.get() {
                let (col, row, _) = fit.cell_at(p.x, p.y);
                for event in [Mouse::SecondaryPress, Mouse::SecondaryRelease] {
                    if let Some(bytes) = mouse_bytes(mode, event, col, row, tx.mods()) {
                        shell.input(bytes);
                    }
                }
            }
            return;
        }
        let menu = rune::PopupMenu::new()
            .item(rune::PopupItem::new("copy", "Copy").enabled(shell.selection_text().is_some()))
            .item(rune::PopupItem::new("paste", "Paste").enabled(!shell.exited))
            .item(rune::PopupItem::new("clear", "Clear"));
        tx.popup_menu(menu, (p.window_x, p.window_y), move |s: &mut Molly, picked, tx| {
            let Some(shell) = s.visible_shell().filter(|shell| shell.id == id) else { return };
            match picked {
                Some("copy") => {
                    if let Some(text) = shell.selection_text() {
                        tx.copy(text);
                    }
                }
                Some("paste") => tx.read_clipboard(move |s: &mut Molly, content: &rune::ClipboardContent, _| {
                    if s.visible_shell().is_some_and(|shell| shell.id == id) {
                        s.terminal_paste(content.text());
                    }
                }),
                Some("clear") => {
                    let mut term = shell.term.lock();
                    term.clear_screen(ClearMode::All);
                    term.clear_screen(ClearMode::Saved);
                    drop(term);
                    shell.matches.borrow_mut().take();
                    s.term_epoch = s.term_epoch.wrapping_add(1);
                }
                _ => {}
            }
        });
    }

    pub fn terminal_paste(&mut self, text: &str) {
        if let Some(shell) = self.visible_shell().filter(|s| !s.exited)
            && !text.is_empty()
        {
            shell.input(paste_bytes(text, shell.mode()));
        }
    }

    pub fn terminal_focus(&mut self, focused: bool) {
        self.term_focused = focused;
        if let Some(shell) = self.visible_shell().filter(|s| !s.exited)
            && shell.mode().contains(TermMode::FOCUS_IN_OUT)
        {
            shell.send(if focused { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
        }
    }

    /// Scrolls the history, or (in a full-screen program that asked for it) sends the arrows.
    pub fn terminal_wheel(&mut self, e: WheelEvent) -> bool {
        let Some(fit) = self.term_fit.get() else {
            return false;
        };
        let Some(shell) = self.visible_shell() else {
            return false;
        };
        let mut acc = self.term_scroll + e.dy;
        let lines = (acc / fit.cell_h).trunc();
        acc -= lines * fit.cell_h;
        let lines = lines as i32;
        if lines != 0 {
            let mode = shell.mode();
            // A program that asked for the mouse gets wheel buttons, not scrollback.
            if mode.intersects(TermMode::MOUSE_MODE) && !shell.exited {
                let (col, row) =
                    self.term_hover_at.map(|(x, y)| fit.cell_at(x, y)).map(|(c, r, _)| (c, r)).unwrap_or((0, 0));
                let button = if lines > 0 { Mouse::WheelUp } else { Mouse::WheelDown };
                if let Some(bytes) = mouse_bytes(mode, button, col, row, e.mods) {
                    shell.send(bytes.repeat(lines.unsigned_abs() as usize));
                    self.term_scroll = acc;
                    return true;
                }
            }
            if mode.contains(TermMode::ALT_SCREEN) {
                if mode.contains(TermMode::ALTERNATE_SCROLL) && !shell.exited {
                    // What the arrow keys themselves send, so a program can't tell the two apart.
                    let key = if lines > 0 { Key::Up } else { Key::Down };
                    if let Some(arrow) = encode(&KeyEvent { key, mods: Mods::default() }, mode) {
                        shell.send(arrow.repeat(lines.unsigned_abs() as usize));
                    }
                }
            } else {
                shell.scroll(Scroll::Delta(lines));
            }
        }
        self.term_scroll = acc;
        true
    }

    pub fn terminal_drag(&mut self, d: &Drag, tx: &mut Tx) {
        if d.phase == Phase::Down {
            tx.focus("terminal-screen", false);
        }
        // ⌘-click on a link opens it (`Molly::open_link`) instead of selecting.
        if d.press_mods().cmd {
            let link = match (self.term_fit.get(), self.visible_shell()) {
                (Some(fit), Some(shell)) => shell.link_at(&fit, d.start_x, d.start_y),
                _ => None,
            };
            if let Some(link) = link {
                if d.phase == Phase::Up && d.dx.abs() < 4.0 && d.dy.abs() < 4.0 {
                    self.term_link = None;
                    self.open_link(&link.url, tx);
                }
                return;
            }
        }
        if let (Some(fit), Some(shell)) = (self.term_fit.get(), self.visible_shell()) {
            let mode = shell.mode();
            if mode.intersects(TermMode::MOUSE_MODE) {
                let (col, row, _) = fit.cell_at(d.x, d.y);
                let event = match d.phase {
                    Phase::Down => Mouse::Press,
                    Phase::Move => Mouse::Drag,
                    Phase::Up => Mouse::Release,
                };
                if let Some(bytes) = mouse_bytes(mode, event, col, row, d.press_mods()) {
                    shell.input(bytes);
                    self.term_dragging = d.phase != Phase::Up;
                    return;
                }
            }
            shell.select(d, &fit);
            self.term_epoch = self.term_epoch.wrapping_add(1);
        }
    }

    /// The pointer over the terminal moved (`None` when it left) or ⌘ changed: with ⌘ held,
    /// the link under it is underlined and the pointer turns to a hand.
    pub fn terminal_hover(&mut self, at: Option<(f32, f32)>, cmd: bool, tx: &mut Tx) {
        self.term_hover_at = at;
        // A program tracking the pointer hears every move (a drag already sent its own).
        if let (Some((x, y)), Some(fit), Some(shell)) =
            (at.filter(|_| !self.term_dragging), self.term_fit.get(), self.visible_shell())
        {
            let mode = shell.mode();
            if mode.contains(TermMode::MOUSE_MOTION) {
                let (col, row, _) = fit.cell_at(x, y);
                if let Some(bytes) = mouse_bytes(mode, Mouse::Move, col, row, tx.mods()) {
                    shell.input(bytes);
                }
            }
        }
        let link = match (at, cmd, self.term_fit.get(), self.visible_shell()) {
            (Some((x, y)), true, Some(fit), Some(shell)) if self.terminal_shown() => shell.link_at(&fit, x, y),
            _ => None,
        };
        if link == self.term_link {
            tx.live_only();
            return;
        }
        self.term_link = link;
    }

    /// Shows the rail's browser.
    pub fn show_browser(&mut self) {
        if !self.rail.is_open() {
            self.rail.toggle();
        }
        self.rail_tab = RailTab::Browser;
    }

    /// Opens `url` in a new tab of the rail's browser and shows it.
    pub fn open_in_browser(&mut self, url: &str) {
        self.show_browser();
        if self.browser.new_tab() {
            self.browser.go(url);
        } else {
            self.notify(crate::browser::TAB_LIMIT);
        }
    }

    /// Ends every shell (the app is quitting).
    pub fn stop_terminals(&mut self) {
        #[cfg(unix)]
        {
            for shell in &mut self.shells {
                if let Some(PtyShutdown { request, stopped }) = shell.shutdown.take() {
                    let _ = request.send(());
                    self.terminal_stops.push(stopped);
                }
            }
            let deadline = Instant::now() + PTY_GRACE + PTY_REAP;
            for stopped in self.terminal_stops.drain(..) {
                if stopped.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                {
                    eprintln!("Molly could not confirm a terminal PTY was reaped before quit.");
                }
            }
        }
        self.shells.clear();
    }

    #[cfg(unix)]
    fn track_terminal_stop(&mut self, PtyShutdown { request, stopped }: PtyShutdown) {
        let _ = request.send(());
        self.terminal_stops.retain(|stop| stop.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty));
        self.terminal_stops.push(stopped);
    }
}

/// What a headless snapshot's terminal shows: a prompt, a coloured listing and a box.
const FIXTURE: &[u8] = b"\x1b[1;32mmolly\x1b[0m \x1b[34m~/molly\x1b[0m % ls\r\n\
\x1b[1;34msrc\x1b[0m  Cargo.toml  \x1b[32mrun.sh\x1b[0m  README.md\r\n\
\x1b[1;32mmolly\x1b[0m \x1b[34m~/molly\x1b[0m % cargo test\r\n\
\x1b[2m   Compiling\x1b[0m molly v0.2.0\r\n\
test result: \x1b[32mok\x1b[0m. 27 passed; \x1b[31m0 failed\x1b[0m\r\n\
\x1b[1;32mmolly\x1b[0m \x1b[34m~/molly\x1b[0m % bun run dev\r\n\
\x20\x20\x1b[32m\xe2\x9e\x9c\x1b[0m  Local:   \x1b[36mhttp://localhost:5173/\x1b[0m\r\n\
\xe2\x94\x8c\xe2\x94\x80\xe2\x94\x80\xe2\x94\x80\xe2\x94\x80\xe2\x94\x80\xe2\x94\x80\xe2\x94\x90\r\n\
\xe2\x94\x82 \xe2\x96\x88\xe2\x96\x88\xe2\x96\x88\xe2\x96\x91 \xe2\x94\x82 \xe4\xbd\xa0\xe5\xa5\xbd\r\n\
\xe2\x94\x94\xe2\x94\x80\xe2\x94\x80\xe2\x94\x80\xe2\x94\x80\xe2\x94\x80\xe2\x94\x80\xe2\x94\x98\r\n\
\x1b[1;32mmolly\x1b[0m \x1b[34m~/molly\x1b[0m % ";

/// What terminal tabs say: each program's own title, else the shell's name; tabs that would
/// read the same are numbered.
fn labels_of(shells: &[&Shell]) -> Vec<(u64, String)> {
    let shell_name = login_shell().0.rsplit('/').next().unwrap_or("shell").to_owned();
    let base: Vec<(u64, String)> = shells
        .iter()
        .map(|s| (s.id, s.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| shell_name.clone())))
        .collect();
    base.iter()
        .enumerate()
        .map(|(i, (id, label))| {
            let before = base[..i].iter().filter(|(_, l)| l == label).count();
            let total = base.iter().filter(|(_, l)| l == label).count();
            (*id, if total > 1 && before > 0 { format!("{label} {}", before + 1) } else { label.clone() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::time::{Duration, Instant};

    use super::*;

    fn key(key: Key, mods: Mods) -> KeyEvent {
        KeyEvent { key, mods }
    }

    fn fit() -> Fit {
        Fit::new(400.0, 200.0, 2.0)
    }

    #[test]
    #[cfg(unix)]
    fn ime_composition_shows_at_the_caret_and_commits_to_the_program() {
        let s = crate::tests::hermetic();
        let f = fit();
        let mut shell =
            Shell::spawn(9, "/", Some(("/bin/sh".into(), vec!["-c".into(), "cat".into()])), &f, false, s.jobs.sender())
                .expect("a pty");
        shell.ime(&rune::Ime::Preedit("にほ".into(), None, Vec::new()));
        assert_eq!(shell.preedit, "にほ");
        assert!(shell.screen(&f, true, true).preedit.is_some(), "the marked text shows at the caret");
        shell.ime(&rune::Ime::Commit("日本".into()));
        assert!(shell.preedit.is_empty(), "the commit ends the composition");
        let deadline = Instant::now() + Duration::from_secs(10);
        // Wide characters take two cells, so the grid reads them with a spacer between.
        while !shell.text().replace(' ', "").contains("日本") {
            assert!(Instant::now() < deadline, "timed out waiting for the commit: {}", shell.text());
            std::thread::sleep(Duration::from_millis(10));
        }
        // Turning the input method off drops an unfinished composition.
        shell.ime(&rune::Ime::Preedit("か".into(), None, Vec::new()));
        shell.ime(&rune::Ime::Disabled);
        assert!(shell.preedit.is_empty());
    }

    proptest::proptest! {
        #[test]
        fn selecting_a_match_excludes_adjacent_cells(
            before in "[a-z]{0,8}", after in "[A-Z]{1,8}", wide in proptest::bool::ANY,
            rows in 1..55usize
        ) {
            let (tx, _rx) = std::sync::mpsc::channel();
            let word = if wide { "字" } else { "42" };
            let output = format!("界{before}{word}{after}\r\n").repeat(rows);
            let shell = Shell::fixture(1, "/", output.as_bytes(), &fit(), true, (tx, None));
            let hits = shell.find(word);
            proptest::prop_assert_eq!(hits.len(), rows);
            for hit in [hits.first().unwrap(), hits.last().unwrap()] {
                shell.show_match(hit);
                proptest::prop_assert_eq!(shell.selection_text(), Some(word.to_owned()));
            }
        }
    }

    #[test]
    fn find_searches_the_whole_grid_and_jumps_to_a_match() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let f = fit();
        let long: Vec<u8> = (0..40).map(|i| format!("line {i} needle\r\n")).collect::<String>().into_bytes();
        let shell = Shell::fixture(1, "/", &long, &f, true, (tx, None));
        let found = shell.find("needle");
        assert_eq!(found.len(), 40, "every line, screen and scrollback");
        assert!(found[0].line < found[39].line, "oldest first");
        assert_eq!(shell.find("NEEDLE").len(), 40, "case-insensitive");
        assert!(shell.find("").is_empty());
        assert!(shell.find("no such text").is_empty());
        // A match in the scrollback is scrolled to and selected.
        shell.show_match(&found[0]);
        assert!(shell.term.lock().grid().display_offset() > 0, "scrolled up to it");
        assert_eq!(shell.selection_text().as_deref(), Some("needle"));
    }

    #[test]
    fn long_scrollback_reuses_matches_and_changes_direction() {
        let mut s = crate::tests::hermetic();
        let output = "marker\r\n".repeat(9500);
        let sh = Shell::fixture(1, &s.terminal_cwd().unwrap(), output.as_bytes(), &fit(), true, s.jobs.sender());
        let hits = sh.find("marker");
        assert_eq!(hits.len(), 9500);
        assert!(Rc::ptr_eq(&hits, &sh.find("marker")));
        s.shells.push(sh);
        s.term_find = rune::TextEdit::new("marker");
        s.terminal_find_step(false);
        assert_eq!(s.term_find_at, 9500);
        s.terminal_find_step(true);
        assert_eq!(s.term_find_at, 1);
        s.terminal_find_step(false);
        assert_eq!(s.term_find_at, 9500);
    }

    /// On a Mac a ⌘W that nothing takes goes on to the window's close button, and closing the main
    /// window quits Molly with every agent in it.
    #[test]
    fn the_key_that_closes_a_terminal_never_goes_on_to_the_window() {
        let mac = cfg!(target_os = "macos");
        let mut s = crate::tests::hermetic();
        s.rail.toggle();
        s.rail_tab = crate::state::RailTab::Terminal;
        s.new_terminal();
        let mods = Mods { cmd: true, ctrl: !mac, shift: !mac, ..Mods::default() };
        let close = KeyEvent { key: Key::Command('w'), mods };
        assert!(s.terminal_chord(&close, &mut Tx::default()) && s.visible_shell().is_none(), "the last one closes");
        assert!(s.terminal_chord(&close, &mut Tx::default()), "pressed once more, Molly stays open");
    }

    #[test]
    fn global_terminal_limit_preserves_other_projects() {
        let mut s = crate::tests::hermetic();
        for i in 0..MAX_SHELLS {
            s.new_terminal();
            s.shells.last_mut().unwrap().cwd = format!("/project-{i}");
        }
        let first = s.shells[0].id;
        s.new_terminal();
        assert_eq!(s.shells[0].id, first);
        assert!(s.visible_shell().is_none());
        assert!(s.toast.is_some());
    }

    #[test]
    #[cfg(unix)]
    fn the_wheel_presses_the_arrow_keys_in_a_full_screen_program() {
        let f = fit();
        // `cat -v` shows what it gets. Cursor keys start as usual, then in the program's own mode.
        for (cursor_keys, up, down) in [("l", "^[[A^[[A", "^[[B"), ("h", "^[OA^[OA", "^[OB")] {
            let mut s = crate::tests::hermetic();
            let program = format!("stty raw -echo; printf '\\033[?1049h\\033[?1{cursor_keys}ready'; exec cat -v");
            let command = Some(("/bin/sh".into(), vec!["-c".into(), program]));
            let shell =
                Shell::spawn(1, &s.terminal_cwd().unwrap(), command, &f, false, s.jobs.sender()).expect("a pty");
            s.shells.push(shell);
            s.term_fit.set(Some(f));
            let shows = |s: &Molly, text: &str| {
                let deadline = Instant::now() + Duration::from_secs(10);
                while !s.shells[0].text().contains(text) {
                    assert!(Instant::now() < deadline, "no {text:?} in {:?}", s.shells[0].text());
                    std::thread::sleep(Duration::from_millis(10));
                }
            };
            shows(&s, "ready");
            let mut wheel = WheelEvent::default();
            wheel.dy = f.cell_h * 2.0;
            assert!(s.terminal_wheel(wheel));
            shows(&s, &format!("ready{up}"));
            wheel.dy = -f.cell_h;
            assert!(s.terminal_wheel(wheel));
            shows(&s, &format!("ready{up}{down}"));
        }
    }

    #[test]
    fn mouse_events_encode_for_programs_that_asked() {
        let none = Mods::default();
        let off = TermMode::empty();
        assert_eq!(mouse_bytes(off, Mouse::Press, 3, 4, none), None, "a program that didn't ask hears nothing");
        // SGR press and release (release keeps the button, with a lowercase end).
        let sgr = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(mouse_bytes(sgr, Mouse::Press, 3, 4, none).unwrap(), b"\x1b[<0;4;5M");
        assert_eq!(mouse_bytes(sgr, Mouse::Release, 3, 4, none).unwrap(), b"\x1b[<0;4;5m");
        assert_eq!(mouse_bytes(sgr, Mouse::SecondaryPress, 3, 4, none).unwrap(), b"\x1b[<2;4;5M");
        assert_eq!(mouse_bytes(sgr, Mouse::SecondaryRelease, 3, 4, none).unwrap(), b"\x1b[<2;4;5m");
        // X10: button and 1-based coordinates, each +32.
        let x10 = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(mouse_bytes(x10, Mouse::Press, 0, 0, none).unwrap(), vec![0x1b, b'[', b'M', 32, 33, 33]);
        assert_eq!(mouse_bytes(x10, Mouse::Release, 0, 0, none).unwrap(), vec![0x1b, b'[', b'M', 35, 33, 33]);
        // Motion only when asked for it; modifiers add to the button.
        assert_eq!(mouse_bytes(x10, Mouse::Drag, 1, 1, none), None);
        let drag = TermMode::MOUSE_DRAG | TermMode::SGR_MOUSE;
        assert_eq!(mouse_bytes(drag, Mouse::Drag, 1, 1, none).unwrap(), b"\x1b[<32;2;2M");
        let motion = TermMode::MOUSE_MOTION | TermMode::SGR_MOUSE;
        assert_eq!(mouse_bytes(motion, Mouse::Move, 1, 1, none).unwrap(), b"\x1b[<35;2;2M");
        let shift = Mods { shift: true, ..Mods::default() };
        assert_eq!(mouse_bytes(motion, Mouse::Press, 1, 1, shift).unwrap(), b"\x1b[<4;2;2M");
        // Wheel buttons are 64 and 65.
        assert_eq!(mouse_bytes(sgr, Mouse::WheelUp, 0, 0, none).unwrap(), b"\x1b[<64;1;1M");
        assert_eq!(mouse_bytes(sgr, Mouse::WheelDown, 0, 0, none).unwrap(), b"\x1b[<65;1;1M");
    }

    #[test]
    fn keys_encode_as_an_xterm_sends_them() {
        let none = Mods::default();
        let ctrl = Mods { ctrl: true, ..none };
        let alt = Mods { alt: true, ..none };
        let shift = Mods { shift: true, ..none };
        let plain = TermMode::empty();
        let enc = |k: Key, m: Mods, mode: TermMode| encode(&key(k, m), mode).unwrap();
        assert_eq!(enc(Key::Text("c".into()), ctrl, plain), [3]);
        assert_eq!(enc(Key::Text("[".into()), ctrl, plain), [27]);
        assert_eq!(enc(Key::Text("é".into()), none, plain), "é".as_bytes());
        assert_eq!(enc(Key::Enter, none, plain), b"\r");
        assert_eq!(enc(Key::Backspace, none, plain), b"\x7f");
        assert_eq!(enc(Key::Backspace, alt, plain), b"\x1b\x7f");
        assert_eq!(enc(Key::Tab, shift, plain), b"\x1b[Z");
        assert_eq!(enc(Key::Up, none, plain), b"\x1b[A");
        assert_eq!(enc(Key::Up, none, TermMode::APP_CURSOR), b"\x1bOA");
        assert_eq!(enc(Key::Right, ctrl, plain), b"\x1b[1;5C");
        assert_eq!(enc(Key::Left, alt, plain), b"\x1bb");
        assert_eq!(enc(Key::Delete, none, plain), b"\x1b[3~");
        assert_eq!(enc(Key::Function(1), none, plain), b"\x1bOP");
        assert_eq!(enc(Key::Function(5), shift, plain), b"\x1b[15;2~");
        assert_eq!(paste_bytes("a\nb", plain), b"a\rb");
        assert_eq!(paste_bytes("rm -rf x\n\x1b", TermMode::BRACKETED_PASTE), b"\x1b[200~rm -rf x\n\x1b[201~");
    }

    #[test]
    fn a_screen_reuses_rows_that_did_not_change() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let f = fit();
        let out = b"\x1b[31mred\x1b[0m plain\r\n\xe2\x94\x8c\xe2\x94\x80\xe2\x94\x90 \xe4\xbd\xa0\r\n";
        let shell = Shell::fixture(1, "/", out, &f, true, (tx, None));
        assert_eq!(shell.text().lines().take(2).collect::<Vec<_>>(), ["red plain", "┌─┐ 你"]);
        let first = shell.screen(&f, true, true);
        assert_eq!(first.rows.len(), usize::from(f.rows));
        assert_eq!(first.caret, Some((0, 2)), "the cursor waits on the third row");
        assert!(first.mark.is_none(), "a focused block cursor is drawn in its row");
        let again = shell.screen(&f, true, false);
        assert!(Rc::ptr_eq(&first.rows[0], &again.rows[0]), "an unchanged row keeps its shaped layout");
        assert!(!Rc::ptr_eq(&first.rows[2], &again.rows[2]), "the cursor's row changes when focus leaves");
        assert!(matches!(again.mark, Some(CursorMark { shape: CursorShape::HollowBlock, .. })));

        // Resizing reflows the grid to the new width.
        let narrow = Fit::new(200.0, 200.0, 2.0);
        shell.fit(&narrow);
        assert_eq!(shell.screen(&narrow, true, true).rows.len(), usize::from(narrow.rows));
        assert_eq!(shell.term.lock().columns(), usize::from(narrow.cols));
    }

    #[test]
    fn the_grid_is_made_for_the_terminals_font() {
        for file in crate::MONO_FACES {
            rune::text::add_font(file);
            let face = Face::read(file);
            assert_eq!(face.advance, FACE.advance, "bold letters are as wide");
            assert!(face.letters == FACE.letters, "bold has the same letters");
        }
        assert!((' '..='~').skip(1).chain("é¿żЖẾ→“…".chars()).all(|c| FACE.has(c)));
        assert!(!" \t\u{a0}\u{ad}\u{301}\u{2028}你🙂\u{e0b0}".chars().any(|c| FACE.has(c)));
        for scale in [1.0, 1.25, 1.5, 2.0, 3.0] {
            let f = Fit::new(400.0, 400.0, scale);
            let text = "The quick brown fox, żółw → “Жук”…";
            let wide = rune::text::advance(text, f.style.family(rune::Family::Named(crate::MONO)))
                / text.chars().count() as f32;
            assert!((wide - f.cell_w).abs() < 0.01, "a letter fills its cell at {scale}: {wide} in {}", f.cell_w);
            for whole in [f.cell_w * scale, f.cell_h * scale, (f.strike - 0.5) * scale] {
                assert!((whole - whole.round()).abs() < 0.001, "it's on a pixel at {scale}: {whole}");
            }
            assert!(f.strike > f.cell_h * 0.4 && f.strike < f.cell_h * 0.7, "the line goes through the letters");
        }
    }

    #[test]
    fn rows_are_the_same_only_when_everything_seen_in_them_is() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let f = Fit::new(400.0, 400.0, 2.0);
        // Rows 1 to 11 each look different from the first and row 12 looks the same. Rows 11 and
        // 13 have different accents over the same letter.
        let out = [
            "a",
            "\x1b[1ma",
            "\x1b[2ma",
            "\x1b[3ma",
            "\x1b[4ma",
            "\x1b[7ma",
            "\x1b[8ma",
            "\x1b[9ma",
            "\x1b[31ma",
            "\x1b[41ma",
            "b",
            "a\u{301}",
            "a",
            "a\u{308}",
        ]
        .map(|row| format!("{row}\x1b[0m\r\n"))
        .concat();
        let shell = Shell::fixture(3, "/", out.as_bytes(), &f, true, (tx, None));
        let rows = shell.screen(&f, true, true).rows;
        let same = |a: usize, b: usize| Rc::ptr_eq(&rows[a], &rows[b]);
        assert!((1..12).all(|r| !same(0, r)));
        assert!(same(0, 12), "two rows that look alike are drawn once");
        assert!(!same(11, 13), "accents count");
        // Rows drawn for other cells aren't used again.
        let larger = Fit { cell_w: f.cell_w + 1.0, ..f };
        assert!(!Rc::ptr_eq(&rows[0], &shell.screen(&larger, true, true).rows[0]));
    }

    #[test]
    fn terminal_rows_redraw_when_a_program_changes_its_palette() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let f = fit();
        let shell = Shell::fixture(1, "/", b"\x1b[31mred\x1b[0m\r\nplain", &f, true, (tx, None));
        let first = shell.screen(&f, true, true);
        Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new()
            .advance(&mut *shell.term.lock(), b"\x1b]4;1;#123456\x07");
        let after = shell.screen(&f, true, true);
        assert!(!Rc::ptr_eq(&first.rows[0], &after.rows[0]));
        assert!(Rc::ptr_eq(&first.rows[1], &after.rows[1]));
    }

    /// What a program wrote reads on whatever lies under it: the terminal's own ground, a selection,
    /// and a color of the program's own. What it draws, and what it hides, keeps its colors.
    #[test]
    fn colored_words_read_on_every_ground_and_while_selected() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let f = Fit::new(900.0, 400.0, 2.0);
        let words: String = (31..=37)
            .chain(90..=97)
            .map(|ink| format!("\x1b[{ink}mw\x1b[0m"))
            // Highlighted lines in `less` and `git add -p`, and labels: words on a color.
            .chain(["\x1b[7mi\x1b[0m".to_owned()])
            .chain((41..=46).map(|ground| format!("\x1b[{ground}ml\x1b[0m")))
            .collect();
        // An arrow between two parts of a prompt, a block, a graph, and words in their own ground.
        let drawn = "\x1b[31;41m\u{E0B0}\x1b[33;41m\u{E0B0}\u{2588}\u{28FF}\x1b[38;2;9;9;9;48;2;9;9;9mx\x1b[0m";
        let shell = Shell::fixture(1, "/", format!("{words}\r\n{drawn}").as_bytes(), &f, true, (tx, None));
        let apart = |a: [u8; 3], b: [u8; 3]| {
            let [a, b] = [a, b].map(|c| theme::term_color(c).luminance() + 0.05);
            a.max(b) / a.min(b)
        };
        let mut faint = Vec::new();
        for dark in [true, false] {
            let p = theme::term_palette(dark);
            let t = shell.term.lock();
            let row = |line, selected| {
                let over = move |_| if selected { Over::Selection } else { Over::Nothing };
                RowLook::read(&t.grid()[Line(line)], &p, t.colors(), over)
            };
            for selected in [false, true] {
                for (at, cell) in row(0, selected).cells.iter().enumerate().filter(|(_, c)| c.mark != Mark::Blank) {
                    let ratio = apart(cell.ink, cell.ground.unwrap_or(p.bg));
                    if ratio < 4.5 {
                        faint.push(format!("dark={dark} selected={selected} cell {at} {:?}: {ratio:.2}:1", cell.mark));
                    }
                }
            }
            let inks: Vec<_> = row(1, false).cells[..5].iter().map(|cell| cell.ink).collect();
            let [red, yellow] = [p.ansi[1], p.ansi[3]];
            assert_eq!(inks, [red, yellow, yellow, yellow, [9; 3]], "dark={dark}: what's drawn or hidden");
        }
        assert!(faint.is_empty(), "{} can't be read:\n{}", faint.len(), faint.join("\n"));
    }

    #[test]
    fn links_are_found_where_they_are_written() {
        let around = |text: &str, at: &str| {
            let chars: Vec<char> = text.chars().collect();
            url_around(&chars, text.find(at).unwrap()).map(|(a, b)| chars[a..b].iter().collect::<String>())
        };
        assert_eq!(around("see https://example.com/a.", "example").as_deref(), Some("https://example.com/a"));
        assert_eq!(around("(http://localhost:5173/)", "local").as_deref(), Some("http://localhost:5173/"));
        assert_eq!(
            around("https://en.wikipedia.org/wiki/Rust_(lang)", "wiki").as_deref(),
            Some("https://en.wikipedia.org/wiki/Rust_(lang)")
        );
        assert_eq!(around("a <https://x.dev/p>, b", "x.dev").as_deref(), Some("https://x.dev/p"));
        assert_eq!(around("Local:   http://localhost:5173/", "Local"), None);
        assert_eq!(around("just http:// here", "http"), None);

        let (tx, _rx) = std::sync::mpsc::channel();
        let f = fit();
        let long = format!("https://example.com/{}", "a".repeat(usize::from(f.cols)));
        let out = format!(
            "  > Local:   http://localhost:5173/\r\n{long}\r\n\x1b]8;;https://molly.dev/docs\x1b\\docs\x1b]8;;\x1b\\ here\r\n"
        );
        let shell = Shell::fixture(7, "/", out.as_bytes(), &f, true, (tx, None));
        let at =
            |col: usize, row: usize| shell.link_at(&f, (col as f32 + 0.5) * f.cell_w, (row as f32 + 0.5) * f.cell_h);
        let local = at(20, 0).expect("the dev server's address");
        assert_eq!(local.url, "http://localhost:5173/");
        assert_eq!(local.spans, vec![(0, 13, 35)]);
        assert_eq!(at(5, 0), None, "the label beside it isn't a link");
        let wrapped = at(3, 2).expect("the wrapped half of a long address");
        assert_eq!(wrapped.url, long);
        assert_eq!(wrapped.spans, vec![(1, 0, f.cols), (2, 0, 20)]);
        let docs = at(1, 3).expect("a program's own hyperlink");
        assert_eq!(docs.url, "https://molly.dev/docs");
        assert_eq!(docs.spans, vec![(3, 0, 4)]);
        assert_eq!(at(6, 3), None);
    }

    #[test]
    fn the_find_bar_searches_the_shown_shell_and_closes_clean() {
        let mut s = crate::tests::hermetic();
        s.new_terminal();
        s.term_find_open = true;
        s.term_find = rune::TextEdit::new("molly");
        assert!(s.terminal_find_count() > 1, "the fixture mentions molly");
        s.terminal_find_step(true);
        assert_eq!(s.term_find_at, 1, "the next press goes to the second match");
        assert!(s.visible_shell().unwrap().selection_text().is_some(), "the match is selected");
        s.toggle_terminal_find();
        assert!(!s.term_find_open);
        assert!(s.term_find.text.is_empty(), "closing drops the search");
    }

    #[test]
    fn a_failed_new_terminal_does_not_cover_a_running_shell_or_fall_back_to_home() {
        let mut s = crate::tests::hermetic();
        s.new_terminal();
        let id = s.visible_shell().unwrap().id;
        let cwd = s.terminal_cwd().unwrap();
        s.shell_failure(&cwd, "Shell failed".into());
        assert!(s.term_error.is_none() && s.toast.is_some());
        assert_eq!(s.visible_shell().unwrap().id, id);
        let missing = std::env::temp_dir()
            .join(format!("missing-molly-terminal-{}", std::process::id()))
            .to_string_lossy()
            .into_owned();
        s.projects.push(crate::state::Project { id: 1, name: "Missing".into(), path: missing.clone() });
        s.active_project = Some(1);
        assert!(!s.run_in_new_terminal("echo unexpected\r"));
        assert_eq!(s.term_error.as_ref().unwrap().0, missing);
        assert!(s.visible_shell().is_none());
        assert_eq!(s.shells.len(), 1);
    }

    #[test]
    fn a_parked_worktree_has_no_chat_terminal_even_if_its_tab_is_still_open() {
        let mut s = crate::tests::hermetic();
        let cwd = std::env::temp_dir().to_string_lossy().into_owned();
        let mut thread = crate::thread::Thread::new(1, "Worktree".into(), None);
        thread.cwd = Some(cwd);
        thread.worktree_branch = Some("molly/test".into());
        s.threads.push(thread);
        s.open_chat(1);
        s.new_terminal();
        assert_eq!(s.chat_shells(1).len(), 1);

        s.threads[0].worktree_parked = true;
        assert!(s.visible_shell().is_none());
        assert!(s.chat_shells(1).is_empty());
    }

    #[test]
    fn terminal_tabs_open_cycle_restart_and_close_in_order() {
        let mut s = crate::tests::hermetic();
        let shown = |s: &Molly| s.visible_shell().map(|sh| sh.id);
        for _ in 0..3 {
            s.new_terminal();
        }
        let ids: Vec<u64> = s.folder_shells().iter().map(|sh| sh.id).collect();
        assert_eq!(ids.len(), 3);
        assert_eq!(shown(&s), Some(ids[2]), "a new tab shows");
        let labels: Vec<String> = s.terminal_labels().into_iter().map(|(_, l)| l).collect();
        assert_eq!(labels[1], format!("{} 2", labels[0]));
        assert_eq!(labels[2], format!("{} 3", labels[0]));

        s.cycle_terminal(true);
        assert_eq!(shown(&s), Some(ids[0]), "cycling wraps");
        s.cycle_terminal(false);
        assert_eq!(shown(&s), Some(ids[2]));

        // Restarting keeps the tab's place.
        s.select_terminal(ids[0]);
        s.start_terminal();
        let after: Vec<u64> = s.folder_shells().iter().map(|sh| sh.id).collect();
        assert_ne!(after[0], ids[0]);
        assert_eq!(&after[1..], &ids[1..]);
        assert_eq!(shown(&s), Some(after[0]));

        // Closing shows the neighbour to the right, else the left.
        s.select_terminal(ids[1]);
        s.close_terminal(ids[1]);
        assert_eq!(shown(&s), Some(ids[2]));
        s.close_terminal(ids[2]);
        assert_eq!(shown(&s), Some(after[0]));
        s.close_terminal(after[0]);
        assert_eq!(shown(&s), None);
        assert!(s.term_started.contains(&s.terminal_cwd().unwrap()), "closing every tab doesn't start a new one");

        for _ in 0..MAX_FOLDER_SHELLS + 2 {
            s.new_terminal();
        }
        assert_eq!(s.folder_shells().len(), MAX_FOLDER_SHELLS);
    }

    #[test]
    #[cfg(unix)]
    fn a_shell_runs_on_a_real_pty_and_hears_what_is_typed() {
        let mut s = crate::tests::hermetic();
        let f = fit();
        let script = r#"printf '\033[32mready\033[0m\n'; read line; echo "got $line"; exit 3"#;
        let shell = Shell::spawn(
            9,
            "/",
            Some(("/bin/sh".into(), vec!["-c".into(), script.into()])),
            &f,
            false,
            s.jobs.sender(),
        )
        .expect("a pty");
        let wait = |shell: &Shell, what: &str| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !shell.text().contains(what) {
                assert!(Instant::now() < deadline, "timed out waiting for {what:?}: {}", shell.text());
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait(&shell, "ready");
        shell.input("yo\r");
        wait(&shell, "got yo");
        s.shells.push(shell);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !s.shells[0].exited {
            assert!(Instant::now() < deadline, "the shell's exit never arrived");
            s.drain_jobs();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(s.shells[0].exit_code, Some(3));
        assert!(s.term_epoch > 0, "output asked for a redraw");
    }

    /// The word typed before arrives too: a program that answers and ends closes the terminal at once.
    #[test]
    #[cfg(unix)]
    fn a_programs_last_words_show_when_the_screen_was_busy_as_it_ended() {
        last_words_show_when_the_screen_was_busy();
        // Linux reports the closed terminal as an error only when Molly doesn't hold that side too.
        #[cfg(target_os = "linux")]
        {
            REFUSED.set(true);
            last_words_show_when_the_screen_was_busy();
        }
    }

    #[cfg(unix)]
    fn last_words_show_when_the_screen_was_busy() {
        let s = crate::tests::hermetic();
        let script = "printf ready; read line; echo \"got $line\"";
        let program = Some(("/bin/sh".into(), vec!["-c".into(), script.into()]));
        let shell = Shell::spawn(9, "/", program, &fit(), false, s.jobs.sender()).expect("a pty");
        let shows = |what: &str| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !shell.text().contains(what) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(shell.text().contains(what), "{what:?} never showed: {}", shell.text());
        };
        shows("ready");
        // Nothing more comes until it hears a word, so Molly isn't waiting for the screen already.
        // This holds it as a redraw does, but until the program has ended and all it wrote could be read.
        let busy = shell.term.lock();
        shell.send(b"yo\r".to_vec());
        let pid = shell.front.as_ref().unwrap().0;
        let ended = || {
            // SAFETY: only looks whether our own child has ended, and leaves collecting it to the event loop.
            unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                let flags = libc::WEXITED | libc::WNOWAIT | libc::WNOHANG;
                libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, flags) != 0 || info.si_signo != 0
            }
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ended() {
            assert!(Instant::now() < deadline, "the program never ended");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(100));
        drop(busy);
        shows("got yo");
    }

    #[cfg(target_os = "linux")]
    thread_local! {
        /// Terminals this thread opens are as where Linux won't open the program's side.
        pub(super) static REFUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn what_a_program_says_before_it_closes_its_terminal_shows_while_it_runs_on() {
        let s = crate::tests::hermetic();
        let dir = std::env::temp_dir().join(format!("molly-last-line-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&dir).unwrap();
        // Many times, since it depends on whether Molly reads before the terminal is closed.
        let script = r#"
t=$(tty)
exec 0<&- 1>&- 2>&-
i=0
while [ $i -lt 20 ]; do
  echo "line $i." >"$t"
  n=0
  while [ ! -e "seen$i" ] && [ $n -lt 1200 ]; do sleep 0.05; n=$((n+1)); done
  i=$((i+1))
done
"#;
        let program = Some(("/bin/sh".into(), vec!["-c".into(), script.into()]));
        let shell = Shell::spawn(9, dir.to_str().unwrap(), program, &fit(), false, s.jobs.sender()).expect("a pty");
        for i in 0..20 {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !shell.tail(40).contains(&format!("line {i}.")) {
                assert!(Instant::now() < deadline, "line {i} never showed: {}", shell.tail(40));
                std::thread::sleep(Duration::from_millis(5));
            }
            std::fs::write(dir.join(format!("seen{i}")), "").unwrap();
        }
        drop(shell);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The threads that read terminals, by the program in each.
    #[cfg(target_os = "linux")]
    pub(super) static READERS: Mutex<Vec<(u32, libc::pid_t)>> = Mutex::new(Vec::new());

    #[test]
    #[cfg(target_os = "linux")]
    fn a_program_that_closed_its_terminal_costs_no_processor_and_can_open_it_again() {
        let mut s = crate::tests::hermetic();
        let dir = std::env::temp_dir().join(format!("molly-closed-terminal-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&dir).unwrap();
        let script = r#"
t=$(tty)
printf ready
exec 0<&- 1>&- 2>&-
: > closed
i=0
while [ ! -e again ] && [ $i -lt 1200 ]; do sleep 0.05; i=$((i+1)); done
exec 0<"$t" 1>"$t" 2>&1
read line
echo "got $line"
exit 3
"#;
        let program = Some(("/bin/sh".into(), vec!["-c".into(), script.into()]));
        let shell = Shell::spawn(9, dir.to_str().unwrap(), program, &fit(), false, s.jobs.sender()).expect("a pty");
        let wait = |what: &str, done: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !done() {
                assert!(Instant::now() < deadline, "{what}: {}", shell.text());
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait("it never closed its terminal", &|| dir.join("closed").exists());
        let program = shell.front.as_ref().unwrap().0 as u32;
        let reader = || READERS.lock().unwrap().iter().rev().find(|(of, _)| *of == program).map(|(_, reader)| *reader);
        wait("Molly never listened to it", &|| reader().is_some());
        let reader = reader().unwrap();
        // What the thread has used, in hundredths of a second.
        let used = || {
            let stat = std::fs::read_to_string(format!("/proc/self/task/{reader}/stat")).unwrap();
            let after_name: Vec<u64> =
                stat.rsplit(')').next().unwrap().split_whitespace().map(|n| n.parse().unwrap_or(0)).collect();
            after_name[11] + after_name[12]
        };
        let quiet = |when: &str| {
            let mut spent = Vec::new();
            // On a slow machine Molly may take a while to notice.
            while spent.last().is_none_or(|&last| last > 2) {
                assert!(spent.len() < 8, "{when} each second took {spent:?} hundredths of a second");
                let before = used();
                std::thread::sleep(Duration::from_secs(1));
                spent.push(used() - before);
            }
        };
        quiet("closed,");
        shell.input("yo\r");
        shell.fit(&Fit::new(400.0, 300.0, 1.0));
        quiet("closed, with words waiting,");

        std::fs::write(dir.join("again"), "").unwrap();
        wait("what was typed meanwhile never arrived", &|| shell.text().contains("got yo"));
        s.shells.push(shell);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !s.shells[0].exited {
            assert!(Instant::now() < deadline, "the shell's exit never arrived");
            s.drain_jobs();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(s.shells[0].exit_code, Some(3));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn closing_a_terminal_escalates_for_its_shell_and_separate_job_groups() {
        let mut s = crate::tests::hermetic();
        let cwd = std::env::temp_dir();
        let script = r#"
trap '' HUP TERM
printf 'shell:%s\n' "$$"
set -m
/bin/sh -c 'trap "" HUP TERM; printf "background:%s\n" "$$"; exec /bin/sleep 60' &
/bin/sh -c 'trap "" HUP TERM; printf "foreground:%s\n" "$$"; exec /bin/sleep 60'
"#;
        s.shells.push(
            Shell::spawn(
                9,
                cwd.to_str().unwrap(),
                Some(("/bin/bash".into(), vec!["-c".into(), script.into()])),
                &fit(),
                false,
                s.jobs.sender(),
            )
            .expect("a pty"),
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        let pids: Vec<libc::pid_t> = ["shell:", "background:", "foreground:"]
            .into_iter()
            .map(|prefix| {
                loop {
                    let text = s.shells[0].text();
                    if let Some(pid) = text.lines().find_map(|line| line.strip_prefix(prefix)?.trim().parse().ok()) {
                        break pid;
                    }
                    assert!(Instant::now() < deadline, "PTY job did not start: {prefix}: {text}");
                    std::thread::sleep(PTY_POLL);
                }
            })
            .collect();
        for &pid in &pids {
            // SAFETY: these queries only observe the three processes started by this test.
            assert_eq!(unsafe { libc::getsid(pid) }, pids[0]);
            assert_eq!(unsafe { libc::getpgid(pid) }, pid, "expected distinct job groups");
        }
        let closing = Instant::now();
        s.close_terminal(9);
        assert!(s.shells.is_empty());
        assert_eq!(
            s.terminal_stops[0].recv_timeout(Duration::from_secs(2)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
        assert!(closing.elapsed() >= PTY_GRACE, "the shell and jobs should have survived the graceful signals");

        // SAFETY: the shell is Molly's child; waitpid must report that Alacritty already reaped it.
        assert_eq!(unsafe { libc::waitpid(pids[0], std::ptr::null_mut(), libc::WNOHANG) }, -1);
        assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ECHILD));
        let deadline = Instant::now() + Duration::from_secs(2);
        for pid in &pids[1..] {
            loop {
                let out =
                    crate::desktop::command("/bin/ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().unwrap();
                let state = String::from_utf8_lossy(&out.stdout);
                if state.trim().is_empty() || state.trim_start().starts_with('Z') {
                    break;
                }
                assert!(Instant::now() < deadline, "PTY job {pid} survived tab close");
                std::thread::sleep(PTY_POLL);
            }
        }
    }
}
