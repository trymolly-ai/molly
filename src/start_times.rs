//! Trial only: how long Molly takes to show its first window, and how much of that is the look for
//! agents. `molly --time-start` starts Molly over and over, each time with a data folder of its own.

use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const FLAG: &str = "--time-start";
/// Where a Molly that's being timed writes its times, and when it was started.
const TO: &str = "MOLLY_TIME_START_TO";
const SINCE: &str = "MOLLY_TIME_START_SINCE";
/// Set for one that doesn't look for agents.
const NO_LOOK: &str = "MOLLY_TIME_START_NO_LOOK";
const PAIRS: usize = 30;

static LOOKED: OnceLock<Duration> = OnceLock::new();

/// Runs the look for agents and notes how long it took, or `without` it.
pub fn look<T>(look: impl FnOnce() -> T, without: impl FnOnce() -> T) -> T {
    if std::env::var_os(NO_LOOK).is_some() {
        return without();
    }
    let from = Instant::now();
    let found = look();
    let _ = LOOKED.set(from.elapsed());
    found
}

/// The first frame was drawn. One that's being timed says so and is done.
pub fn drawn() {
    let Some(to) = std::env::var_os(TO) else { return };
    let since: u128 = std::env::var(SINCE).unwrap().parse().unwrap();
    let whole = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_micros() - since;
    std::fs::write(to, format!("{whole} {}", LOOKED.get().map_or(0, Duration::as_micros))).unwrap();
    std::process::exit(0);
}

/// Milliseconds until the first frame, and those the look took. `None` when none came in a minute.
fn start(looks: bool) -> Option<(f64, f64)> {
    let root = std::env::temp_dir().join(format!("molly-time-start-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&root).unwrap();
    let to = root.join("times");
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.env("RUNE_DIRS_ROOT", root.join("data")).env(TO, &to);
    if !looks {
        cmd.env(NO_LOOK, "1");
    }
    cmd.env(SINCE, SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_micros().to_string());
    let mut molly = cmd.spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(60);
    while molly.try_wait().unwrap().is_none() {
        if Instant::now() > end {
            let _ = molly.kill();
            let _ = molly.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let said = std::fs::read_to_string(to).ok();
    let _ = std::fs::remove_dir_all(root);
    let said = said?;
    let (whole, look) = said.split_once(' ')?;
    Some((whole.parse::<f64>().ok()? / 1000.0, look.parse::<f64>().ok()? / 1000.0))
}

/// The one in the middle, with the least and the most.
fn middle(mut all: Vec<f64>) -> String {
    all.sort_by(f64::total_cmp);
    match all.as_slice() {
        [] => "none".into(),
        [least, .., most] => format!("{:.1} ms ({least:.1} to {most:.1})", all[all.len() / 2]),
        [one] => format!("{one:.1} ms"),
    }
}

/// Prints the times, and returns whether every start came to its window.
pub fn run() -> bool {
    let folders = crate::agent::tool_dirs();
    let there = folders.iter().filter(|folder| folder.is_dir()).count();
    println!("Looks for {} agents in {} folders, {there} of them there", crate::agent::PROVIDERS.len(), folders.len());
    let first = start(true);
    match first {
        Some((whole, look)) => println!("First start: window after {whole:.1} ms, the look took {look:.1} ms"),
        None => println!("First start: no window"),
    }
    let (mut with, mut without, mut looks) = (Vec::new(), Vec::new(), Vec::new());
    for n in 0..PAIRS {
        // In turns, and each first as often, so a machine that gets slower or faster counts for both.
        for looking in [n % 2 == 0, n % 2 != 0] {
            let Some((whole, look)) = start(looking) else { continue };
            if looking {
                with.push(whole);
                looks.push(look);
            } else {
                without.push(whole);
            }
        }
    }
    let all = first.is_some() && with.len() + without.len() == 2 * PAIRS;
    println!("Later starts, {} with the look and {} without:", with.len(), without.len());
    println!("  window, with the look:    {}", middle(with));
    println!("  window, without it:       {}", middle(without));
    println!("  the look itself:          {}", middle(looks));
    all
}
