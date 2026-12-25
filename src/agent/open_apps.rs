//! Which of the programs an agent started on Windows are apps a person has open: a browser it
//! opened for a sign-in, say, or an editor with unsaved work. Those stay when Molly ends the agent
//! (`conn::jobs`), with everything that belongs to them.
//!
//! There's no list of names. An app is a windowed program, by its own word, that has a window to
//! be seen. By the window alone a server in a console window of its own would stay. By the kind of
//! program alone a hidden test browser would, with nobody to see and close it.

use std::collections::{BTreeMap, BTreeSet};

/// Those of `members` that belong to an app with a window. The ones `known` to stay by.
#[cfg(windows)]
pub(super) fn among(members: &BTreeSet<u32>, known: &BTreeSet<u32>) -> BTreeSet<u32> {
    use crate::dev_servers::windows::{processes, windowed_program};
    let seen = with_windows();
    let open: BTreeSet<u32> = members
        .iter()
        .copied()
        // One whose program can't be read may be an app: it stays.
        .filter(|pid| known.contains(pid) || (seen.contains(pid) && windowed_program(*pid) != Some(false)))
        .collect();
    if open.is_empty() { open } else { families(&open, members, &processes()) }
}

/// The `open` ones with what belongs to them: those of the same program that started them, and all
/// that any of these started. `processes` has each one's parent and program.
fn families(open: &BTreeSet<u32>, members: &BTreeSet<u32>, processes: &BTreeMap<u32, (u32, String)>) -> BTreeSet<u32> {
    let parent = |pid: u32| processes.get(&pid).map(|(parent, _)| *parent);
    let program = |pid: u32| processes.get(&pid).map(|(_, name)| name.to_lowercase());
    let mut kept = open.clone();
    for &pid in open {
        let mut at = pid;
        while let Some(up) = parent(at)
            && members.contains(&up)
            && program(up) == program(at)
            && kept.insert(up)
        {
            at = up;
        }
    }
    loop {
        let more: Vec<u32> = members
            .iter()
            .copied()
            .filter(|pid| !kept.contains(pid) && parent(*pid).is_some_and(|parent| kept.contains(&parent)))
            .collect();
        if more.is_empty() {
            return kept;
        }
        kept.extend(more);
    }
}

/// The processes with a window that can be seen, minimized ones included.
#[cfg(windows)]
pub(super) fn with_windows() -> BTreeSet<u32> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible};

    unsafe extern "system" fn each(window: HWND, out: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `out` is the set below, which outlives the call and which nothing else uses
        // meanwhile. A window that is gone by now is only reported as such.
        unsafe {
            let mut pid = 0;
            if IsWindowVisible(window) != 0 && GetWindowThreadProcessId(window, &mut pid) != 0 {
                (*(out as *mut BTreeSet<u32>)).insert(pid);
            }
        }
        1
    }
    let mut out = BTreeSet::new();
    // SAFETY: `each` runs only during the call.
    unsafe { EnumWindows(Some(each), &raw mut out as LPARAM) };
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An agent (1) whose shell (2) opened a browser, started a server and opened an editor.
    fn processes() -> BTreeMap<u32, (u32, String)> {
        [
            (1, 0, "agent.exe"),
            (2, 1, "cmd.exe"),
            // The browser starts itself again; the second has the window, and helpers.
            (10, 2, "browser.exe"),
            (11, 10, "Browser.exe"),
            (12, 11, "browser.exe"),
            (13, 10, "crash-reporter.exe"),
            (20, 2, "cmd.exe"),
            (21, 20, "node.exe"),
            // The editor's own terminal, and what runs in it.
            (30, 2, "editor.exe"),
            (31, 30, "powershell.exe"),
            (32, 31, "git.exe"),
        ]
        .into_iter()
        .map(|(pid, parent, name)| (pid, (parent, name.to_owned())))
        .collect()
    }

    fn kept(open: &[u32]) -> Vec<u32> {
        let processes = processes();
        families(&open.iter().copied().collect(), &processes.keys().copied().collect(), &processes)
            .into_iter()
            .collect()
    }

    #[test]
    fn an_app_stays_with_all_that_belongs_to_it_and_nothing_else_does() {
        assert_eq!(kept(&[11]), [10, 11, 12, 13]);
        assert_eq!(kept(&[30]), [30, 31, 32]);
        assert_eq!(kept(&[11, 30]), [10, 11, 12, 13, 30, 31, 32]);
        assert!(kept(&[]).is_empty());
    }

    #[test]
    fn an_app_whose_starter_is_gone_stays_too() {
        let mut processes = processes();
        processes.remove(&10);
        processes.remove(&2);
        let members = processes.keys().copied().collect();
        assert_eq!(families(&[11].into(), &members, &processes), [11, 12].into());
    }

    #[test]
    fn what_is_outside_the_job_is_never_taken_in() {
        let processes = processes();
        // Only the second browser process is in the job.
        assert_eq!(families(&[11].into(), &[11, 21].into(), &processes), [11].into());
    }
}
