//! Ends the agents when Molly is gone without having ended them: killed, crashed, out of memory.
//! An agent whose input closes finishes its turn first, so it would work on with nobody to ask or
//! stop it, and beside the one that goes on once Molly is open again.
//!
//! A small shell outlives Molly for that moment. It hears which process groups are at work, and
//! when the pipe from Molly closes it ends those that still are. On Windows the job that holds each
//! agent does this (`conn::jobs`).

use std::io::Write;
use std::process::{ChildStdin, Stdio};
use std::sync::Mutex;

/// `+ 12` adds a group and `- 12` takes it away. An agent gets a moment to end its own commands.
const WATCH: &str = r#"trap '' HUP INT TERM
live=" "
while read -r op group; do
  case $op in
    +) live="$live$group ";;
    -) case $live in *" $group "*) live="${live%% $group *} ${live#* $group }";; esac;;
  esac
done
[ "$live" = " " ] && exit
for group in $live; do kill -s TERM -- "-$group"; done
for wait in 1 2 3; do
  sleep 1; left=
  for group in $live; do kill -s 0 -- "-$group" && left="$left $group"; done
  live=$left; [ -z "$live" ] && exit
done
for group in $live; do kill -s KILL -- "-$group"; done
"#;

pub(crate) struct Guard {
    pipe: Option<ChildStdin>,
    held: Vec<u32>,
}

static GUARD: Mutex<Guard> = Guard::new();

/// A process group that ends with Molly, until this is dropped.
pub(crate) struct Held(u32, &'static Mutex<Guard>);

pub(crate) fn hold(group: u32) -> Held {
    Guard::hold(&GUARD, group)
}

impl Guard {
    const fn new() -> Mutex<Self> {
        Mutex::new(Self { pipe: None, held: Vec::new() })
    }

    fn hold(guard: &'static Mutex<Self>, group: u32) -> Held {
        let mut g = guard.lock().unwrap_or_else(|e| e.into_inner());
        g.held.push(group);
        g.tell(&format!("+ {group}\n"));
        Held(group, guard)
    }

    /// Tells the shell, or starts one that hears of every group.
    fn tell(&mut self, line: &str) {
        if self.pipe.as_mut().is_some_and(|pipe| pipe.write_all(line.as_bytes()).is_ok()) || self.held.is_empty() {
            return;
        }
        self.pipe = start().ok();
        let all: String = self.held.iter().map(|group| format!("+ {group}\n")).collect();
        if let Some(pipe) = &mut self.pipe {
            let _ = pipe.write_all(all.as_bytes());
        }
    }
}

fn start() -> std::io::Result<ChildStdin> {
    use std::os::unix::process::CommandExt;
    let mut child = crate::desktop::command("/bin/sh")
        .args(["-c", WATCH, "molly-guard"])
        .current_dir("/")
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let pipe = child.stdin.take().expect("piped stdin");
    // It ends after Molly, or when another takes over: then nobody else waits for it.
    std::thread::Builder::new().name("molly-guard".into()).stack_size(64 * 1024).spawn(move || child.wait())?;
    Ok(pipe)
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut g = self.1.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = g.held.iter().position(|&group| group == self.0) {
            g.held.swap_remove(at);
        }
        g.tell(&format!("- {}\n", self.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    fn at_work(script: &str) -> Child {
        Command::new("/bin/sh").args(["-c", script]).process_group(0).spawn().unwrap()
    }

    fn ends(child: &mut Child, within: u64) -> bool {
        let deadline = Instant::now() + Duration::from_secs(within);
        while Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn what_still_works_when_molly_is_gone_ends_and_nothing_else() {
        static ONE: Mutex<Guard> = Guard::new();
        let (mut agent, mut stubborn) =
            (at_work("sleep 60 & wait"), at_work("trap '' TERM; while :; do sleep 1; done"));
        let (mut done, mut first) = (at_work("sleep 60"), at_work("sleep 60"));
        let kept = [Guard::hold(&ONE, first.id()), Guard::hold(&ONE, agent.id())];
        drop(Guard::hold(&ONE, done.id()));
        let last = Guard::hold(&ONE, stubborn.id());
        assert!(!ends(&mut agent, 1), "nothing ends while Molly is there");
        // The system closes the pipe, however Molly ended.
        ONE.lock().unwrap().pipe = None;
        assert!(ends(&mut agent, 5) && ends(&mut first, 5));
        assert!(ends(&mut stubborn, 10), "one that won't listen is made to");
        assert!(!ends(&mut done, 1), "a group taken away may be someone else's by now");
        done.kill().unwrap();
        done.wait().unwrap();
        drop((kept, last));
    }

    #[test]
    fn a_guard_that_was_ended_is_replaced_and_knows_them_all() {
        static ONE: Mutex<Guard> = Guard::new();
        let (mut a, mut b) = (at_work("sleep 60"), at_work("sleep 60"));
        let first = Guard::hold(&ONE, a.id());
        // A pipe nobody reads any more. A program that another test starts just then holds its other
        // end too, until it runs.
        let mut gone = Command::new("/bin/sh").args(["-c", "exit"]).stdin(Stdio::piped()).spawn().unwrap();
        let mut pipe = gone.stdin.take().unwrap();
        gone.wait().unwrap();
        while pipe.write_all(b"\n").is_ok() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let old = ONE.lock().unwrap().pipe.replace(pipe);
        let second = Guard::hold(&ONE, b.id());
        ONE.lock().unwrap().pipe = None;
        assert!(ends(&mut a, 5) && ends(&mut b, 5));
        drop((old, first, second));
    }
}
