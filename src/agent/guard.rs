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
///
/// Agents' shell tools give a command a group of its own. `led` names the groups led by something
/// that descends from the agents at work, while they still lead to it. It names none when `ps` or
/// `awk` is missing, or says anything but three numbers a line and this shell among them.
const WATCH: &str = r#"trap '' HUP INT TERM
led() {
  all=$(ps -axo pid=,ppid=,pgid=) && printf '%s\n' "$all" | awk -v held="$live" -v self=$$ '
    NF != 3 || /[^0-9 \t]/ { odd = 1; exit }
    { parent[$1] = $2; group[$1] = $3 }
    END {
      if (odd || !(self in group)) exit
      n = split(held, all, " ")
      for (i = 1; i <= n; i++) ours[all[i]] = 1
      for (pid in group) if (group[pid] in ours) known[pid] = 1
      do {
        more = 0
        for (pid in parent) if (!(pid in known) && (parent[pid] in known)) known[pid] = more = 1
      } while (more)
      for (pid in known) if (group[pid] == pid && !(pid in ours) && pid > 1 && pid != self) print pid
    }'
}
live=" "
while read -r op group; do
  case $op in
    +) live="$live$group ";;
    -) case $live in *" $group "*) live="${live%% $group *} ${live#* $group }";; esac;;
  esac
done
[ "$live" = " " ] && exit
more=
for group in $(led); do
  case $group in *[!0-9]*) more=; break;; *) more="$more$group ";; esac
done
live="$live$more"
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

    /// Whether the group is gone within `secs`.
    fn group_ends(group: u32, secs: u64) -> bool {
        let deadline = Instant::now() + Duration::from_secs(secs);
        // SAFETY: signal zero only checks whether the group is there.
        while unsafe { libc::killpg(group as libc::pid_t, 0) } == 0 {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    /// An agent at work, the command it runs in a group of its own, and what that one started in
    /// yet another. `set -m` gives each its group, as agents' shell tools do.
    ///
    /// The command's shell asks a child for its own number: a Mac's bash 3.2 has no `BASHPID`.
    fn with_commands(name: &str) -> (Child, [u32; 2]) {
        let told = std::env::temp_dir().join(format!("molly-guard-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&told);
        let script = format!(
            "set -m; (set -m; sleep 60 & /bin/sh -c 'echo $PPID $1' sh $! > '{0}.part'; mv '{0}.part' '{0}'; wait) & wait",
            told.display()
        );
        let agent = Command::new("/bin/bash").args(["-c", &script]).process_group(0).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let said = loop {
            match std::fs::read_to_string(&told) {
                Ok(said) => break said,
                Err(_) => assert!(Instant::now() < deadline, "the commands never started"),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        std::fs::remove_file(told).unwrap();
        let pids: Vec<u32> = said.split_whitespace().map(|pid| pid.parse().unwrap()).collect();
        let pids = [pids[0], pids[1]];
        for pid in pids {
            // SAFETY: getpgid only reads the group of a command this test started.
            assert_eq!(unsafe { libc::getpgid(pid as libc::pid_t) }, pid as libc::pid_t, "it leads its own group");
        }
        (agent, pids)
    }

    /// Ends what a test started and is still there.
    fn end_group(group: u32) {
        // SAFETY: a group this test started; ending one that's gone does nothing.
        unsafe { libc::killpg(group as libc::pid_t, libc::SIGKILL) };
    }

    /// As when Molly quits (`conn::stopping_and_quitting_reach_commands_in_their_own_groups`).
    #[test]
    fn commands_in_groups_of_their_own_end_too_and_nobody_elses_do() {
        static ONE: Mutex<Guard> = Guard::new();
        let (mut agent, commands) = with_commands("own");
        // Another program with commands of its own, which Molly never heard of, and one beside
        // Molly in this process's own group.
        let (mut other, others) = with_commands("other");
        let mut beside = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let held = Guard::hold(&ONE, agent.id());
        assert!(!ends(&mut agent, 1), "nothing ends while Molly is there");
        ONE.lock().unwrap().pipe = None;
        let ended = ends(&mut agent, 5) && commands.iter().all(|&group| group_ends(group, 5));
        // Past the moment in which the stubborn are made to end.
        std::thread::sleep(Duration::from_secs(4));
        let kept = other.try_wait().unwrap().is_none()
            && beside.try_wait().unwrap().is_none()
            && others.iter().all(|&group| !group_ends(group, 0));
        for group in [agent.id(), other.id()].into_iter().chain(commands).chain(others) {
            end_group(group);
        }
        beside.kill().unwrap();
        for child in [&mut agent, &mut other, &mut beside] {
            child.wait().unwrap();
        }
        assert!(ended, "a command an agent started runs on with nobody to stop it");
        assert!(kept, "another program was ended");
        drop(held);
    }

    #[test]
    fn without_a_plain_answer_only_the_agents_themselves_end() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = std::env::temp_dir().join(format!("molly-guard-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let real = |tool: &str| {
            ["/bin", "/usr/bin"]
                .map(|dir| std::path::Path::new(dir).join(tool))
                .into_iter()
                .find(|p| p.exists())
                .unwrap()
        };
        let whole = "\"$REAL\" -axo pid=,ppid=,pgid=";
        let ways: [(&str, Option<String>, bool); 7] = [
            ("no ps", None, true),
            ("no awk", Some(whole.into()), false),
            ("ps fails", Some(format!("{whole}; exit 1")), true),
            ("ps says nothing", Some("exit 0".into()), true),
            ("a line of words", Some(format!("echo PID PPID PGID; {whole}")), true),
            ("a line cut short", Some(format!("{whole}; echo 12 1")), true),
            ("not this shell", Some(format!("set -- $(\"$REAL\" -o pgid= -p $$); {whole} | grep -v \" $1\\$\"")), true),
        ];
        // Each has to wait a moment for what must not happen, so they go together.
        let wrong: Vec<String> = std::thread::scope(|scope| {
            let all: Vec<_> = ways
                .iter()
                .enumerate()
                .map(|(n, (what, ps, awk))| {
                    let (dir, real) = (root.join(n.to_string()), &real);
                    scope.spawn(move || {
                        std::fs::create_dir_all(&dir).unwrap();
                        for tool in ["sleep", "grep"].into_iter().chain(awk.then_some("awk")) {
                            symlink(real(tool), dir.join(tool)).unwrap();
                        }
                        if let Some(ps) = ps {
                            let script = format!("#!/bin/sh\nREAL='{}'\n{ps}\n", real("ps").display());
                            std::fs::write(dir.join("ps"), script).unwrap();
                            std::fs::set_permissions(dir.join("ps"), std::fs::Permissions::from_mode(0o755)).unwrap();
                        }
                        let (mut agent, commands) = with_commands(&format!("tools-{n}"));
                        let mut guard = Command::new("/bin/sh")
                            .args(["-c", WATCH])
                            .env("PATH", &dir)
                            .process_group(0)
                            .stdin(Stdio::piped())
                            .stderr(Stdio::null())
                            .spawn()
                            .unwrap();
                        writeln!(guard.stdin.take().unwrap(), "+ {}", agent.id()).unwrap();
                        let ended = ends(&mut agent, 6) && ends(&mut guard, 6);
                        let kept = commands.iter().all(|&group| !group_ends(group, 0));
                        for group in [agent.id()].into_iter().chain(commands) {
                            end_group(group);
                        }
                        let _ = guard.kill();
                        let _ = (agent.wait(), guard.wait());
                        (!ended || !kept)
                            .then(|| format!("{what}: agent ended {ended}, its commands left alone {kept}"))
                    })
                })
                .collect();
            all.into_iter().filter_map(|one| one.join().unwrap()).collect()
        });
        std::fs::remove_dir_all(&root).unwrap();
        assert!(wrong.is_empty(), "{wrong:?}");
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
