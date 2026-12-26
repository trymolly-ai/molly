//! Real starts, with this test program playing the engine: `pretend` below is what runs then.

use std::fs;
use std::time::Instant;

use browser_shared::ENGINE_REVISION;
use browser_shared::message::{At, SiteAnswers};

use super::*;

/// A run of an engine that plays `part`, with a folder of its own.
struct Run {
    engine: Engine,
    state: PathBuf,
}

impl Run {
    fn new(part: &str) -> Run {
        let state = std::env::temp_dir().join(format!("molly-engine-{part}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&state);
        Run { engine: Run::start(&state, part), state }
    }

    fn start(state: &std::path::Path, part: &str) -> Engine {
        let start = Start { state: state.to_owned(), language: None, gpu: None, after: None, instead: None };
        Engine::start(played_by(part, &start), Arc::new(|| {}))
    }

    fn hears(&self) -> ToMolly {
        soon("a word", || self.engine.inbox.next()).0
    }

    fn ends(&self) -> End {
        soon("the end", || self.engine.inbox.end())
    }

    fn log(&self) -> String {
        let profile = fs::read_dir(&self.state).unwrap().next().unwrap().unwrap().path();
        fs::read_to_string(profile.join(crate::log::THIS_RUN)).unwrap()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.state);
    }
}

fn soon<T>(what: &str, mut has: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(it) = has() {
            return it;
        }
        assert!(Instant::now() < until, "waited in vain for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn hello() -> ToEngine {
    ToEngine::Hello {
        revision: ENGINE_REVISION,
        dark: false,
        rate: 60,
        sites: SiteAnswers::new(),
        frames: Frames::Bytes,
    }
}

/// `start` with this program as the engine. It plays `part`, which is told in the one variable that nothing
/// else here reads, and writes down each start.
pub(crate) fn played_by(part: &str, start: &Start) -> Start {
    let args = ["engine::tests::pretend", "--exact", "--ignored", "--nocapture"].map(str::to_owned).to_vec();
    Start {
        state: start.state.clone(),
        language: Some(part.to_owned()),
        gpu: Some(start.gpu.clone().unwrap_or_default()),
        after: start.after.clone(),
        instead: Some((std::env::current_exe().unwrap(), args)),
    }
}

/// Not a test of its own.
#[test]
#[ignore]
fn pretend() {
    let part = std::env::var("MOLLY_BROWSER_LANGUAGE").unwrap_or_default();
    #[cfg(unix)]
    let (mut from, mut to) = {
        use std::os::fd::FromRawFd;
        // SAFETY: this process was started with its channel there, and nothing else uses it.
        #[allow(unsafe_code)]
        let from = unsafe { std::os::unix::net::UnixStream::from_raw_fd(0) };
        (from.try_clone().unwrap(), from)
    };
    #[cfg(windows)]
    let (mut from, mut to) = {
        let names = std::env::var("MOLLY_BROWSER_CHANNEL").unwrap();
        let (hears, says) = names.split_once(',').unwrap();
        (fs::File::open(hears).unwrap(), fs::File::options().write(true).open(says).unwrap())
    };
    if let Ok(card) = std::env::var("MOLLY_BROWSER_GPU") {
        let mut starts = fs::File::options().create(true).append(true).open("starts").unwrap();
        writeln!(starts, "{}", if card == "off" { "without the card" } else { "as usual" }).unwrap();
    }
    let mut say = |message: ToMolly| wire::write(&mut to, &message, &[]).unwrap();
    match &*part {
        // Only with a run before it, whose log is still there.
        "quits-first" if std::path::Path::new("molly-engine-before.log").exists() => {}
        "quits" | "quits-first" => {
            eprintln!("no room for a browser here");
            std::process::exit(3);
        }
        "never-answers" => thread::sleep(Duration::from_secs(60)),
        "loud" => {
            for _ in 0..1280 {
                io::stderr().write_all(&[b'x'; 8192]).unwrap();
            }
            eprintln!();
        }
        _ => {}
    }
    while let Ok(Some((message, _))) = wire::read::<ToEngine>(&mut from) {
        match message {
            ToEngine::Hello { .. } => say(ToMolly::Hello { revision: ENGINE_REVISION }),
            ToEngine::Open { .. } if part == "dies" => std::process::exit(1),
            ToEngine::Open { tab, .. } => say(ToMolly::At { tab, at: At { title: "Tea".into(), ..At::default() } }),
            ToEngine::Quit if part != "stays" => break,
            _ => {}
        }
    }
    if part == "stays" {
        thread::sleep(Duration::from_secs(60));
    }
}

fn open(tab: u64) -> ToEngine {
    ToEngine::Open {
        tab,
        source: browser_shared::message::Source::Web("about:blank".into()),
        size: browser_shared::message::Size { w: 1, h: 1, scale: 1.0 },
        zoom: 1.0,
        shown: true,
    }
}

#[test]
fn an_engine_starts_hears_what_waited_answers_and_leaves() {
    let mut run = Run::new("plays");
    // Said before there's a program to hear it.
    run.engine.send(hello(), vec![]);
    run.engine.send(open(4), vec![]);
    assert_eq!(run.hears(), ToMolly::Hello { revision: ENGINE_REVISION });
    assert!(matches!(run.hears(), ToMolly::At { tab: 4, .. }));
    run.engine.leave();
    assert_eq!(run.ends(), End::Left);
    assert!(
        run.log().contains("molly: started the engine") && run.log().contains("molly: the engine left"),
        "{}",
        run.log()
    );
}

#[test]
fn an_engine_that_quits_before_its_first_word_says_why() {
    let run = Run::new("quits");
    let End::Failed(failure) = run.ends() else { panic!("it failed") };
    assert_eq!(failure.why, Why::QuitStarting);
    assert!(failure.said.contains("no room for a browser here"), "{}", failure.said);
}

#[test]
fn an_engine_that_dies_later_stopped() {
    let run = Run::new("dies");
    run.engine.send(hello(), vec![]);
    run.engine.send(open(1), vec![]);
    assert_eq!(run.hears(), ToMolly::Hello { revision: ENGINE_REVISION });
    assert!(matches!(run.ends(), End::Failed(Failure { why: Why::Stopped, .. })));
}

#[test]
fn an_engine_that_wont_leave_is_ended() {
    for (part, gently) in [("never-answers", false), ("stays", true)] {
        let run = Run::new(part);
        soon("its start", || run.engine.stop.cut.lock().unwrap().is_some().then_some(()));
        let (inbox, began) = (run.engine.inbox.clone(), Instant::now());
        let Run { state, .. } = &run;
        let state = state.clone();
        run_end(run, gently);
        assert_eq!(soon("the end", || inbox.end()), End::Left, "{part}");
        assert!(began.elapsed() < Duration::from_secs(10));
        let _ = fs::remove_dir_all(state);
    }
}

fn run_end(mut run: Run, gently: bool) {
    let (engine, _) = Engine::played(Arc::new(|| {}));
    std::mem::replace(&mut run.engine, engine).end(gently);
}

#[test]
fn ten_megabytes_of_complaints_neither_stop_the_engine_nor_fill_the_disk() {
    let mut run = Run::new("loud");
    run.engine.send(hello(), vec![]);
    assert_eq!(run.hears(), ToMolly::Hello { revision: ENGINE_REVISION });
    // Only its start is there while it runs.
    assert!(run.log().len() < 65 * 1024, "{}", run.log().len());
    run.engine.leave();
    assert_eq!(run.ends(), End::Left);
    let log = run.log();
    assert!(log.len() < 129 * 1024 && log.ends_with("x\nmolly: the engine left\n"), "{}", log.len());
}

#[test]
fn the_newest_picture_waits_and_words_still_pass() {
    let (engine, _said) = Engine::played(Arc::new(|| {}));
    let frame = |tab, n| ToMolly::Frame { tab, n, w: 1, h: 1, layer: Layer::Page, carried: Carried::Bytes };
    for n in (1..=100).rev() {
        engine.inbox.put(frame(1, n), vec![0; 4]);
    }
    engine.inbox.put(frame(2, 1), vec![0; 4]);
    engine.inbox.put(frame(3, 1), vec![0; 5]);
    engine.inbox.put(ToMolly::Pong, vec![]);
    assert_eq!(engine.inbox.next().unwrap().0, ToMolly::Pong);
    let frames = engine.inbox.frames();
    assert_eq!(frames.iter().map(|((tab, _), frame)| (*tab, frame.n)).collect::<Vec<_>>(), [(1, 100), (2, 1)]);
}

#[test]
fn the_keys_people_give_their_agents_arent_passed_on() {
    for name in [
        "ANTHROPIC_API_KEY",
        "GITHUB_TOKEN",
        "aws_secret_access_key",
        "NPM_PASSWORD",
        "OPENAI_KEY",
        "GH_PAT",
        "MYSQL_PWD",
        "SSH_PASSPHRASE",
        "NPM_AUTH",
        "OPENAIAPIKEY",
    ] {
        assert!(is_secret(name, "x"), "{name}");
    }
    for name in ["PATH", "HOME", "DISPLAY", "XDG_RUNTIME_DIR", "KEYBOARD", "XAUTHORITY", "PWD", "OLDPWD", "PATHEXT"] {
        assert!(!is_secret(name, "x"), "{name}");
    }
    assert!(is_secret("DATABASE_URL", "postgres://ada:tea@localhost/shop"));
    assert!(!is_secret("HOMEPAGE", "https://example.com/@ada"));
    assert!(!is_secret("https_proxy", "http://ada:tea@proxy:3128"));
}
