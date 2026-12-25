//! How each agent gets onto this computer: its maker's guide, the command that page gives, and what
//! the agent asks of someone who has none yet.

/// Each agent's official install page.
pub fn guide(id: &str) -> Option<&'static str> {
    Some(match id {
        "claude" => "https://code.claude.com/docs/en/setup",
        "codex" => "https://developers.openai.com/codex/cli",
        "antigravity" => "https://antigravity.google/docs/getting-started/",
        "opencode" => "https://opencode.ai/docs/",
        "cursor" => "https://docs.grok.com/build/overview#install",
        "kiro" => "https://kiro.dev/docs/getting-started/installation/",
        "fx" => "https://fx.sh/",
        "pi" => "https://pi.dev/",
        "muse" => "https://meta-models.github.io/muse-code-sdk/",
        "copilot" => "https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/install-copilot-cli",
        _ => return None,
    })
}

/// The command its maker's page gives to install an agent, for `/bin/sh` or PowerShell. An agent
/// without one here is installed by following [`guide`]. For Windows, OpenCode's page gives a file
/// and no command: this one puts that file where OpenCode's own installer does.
pub fn command(id: &str, windows: bool) -> Option<&'static str> {
    Some(match (id, windows) {
        ("claude", false) => "curl -fsSL https://claude.ai/install.sh | bash",
        ("claude", true) => "irm https://claude.ai/install.ps1 | iex",
        ("codex", false) => "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
        ("codex", true) => "irm https://chatgpt.com/codex/install.ps1 | iex",
        ("opencode", false) => "curl -fsSL https://opencode.ai/v2/install | bash",
        // No double quotes: they would have to survive the way to PowerShell.
        ("opencode", true) => {
            "$zip = Join-Path $env:TEMP 'opencode.zip'; \
            irm ('https://opencode.ai/update/api/latest/cli/opencode/opencode-windows-' + \
            $(if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64-baseline' }) + '.zip') -OutFile $zip; \
            Expand-Archive $zip (Join-Path $HOME '.opencode\\bin') -Force; del $zip"
        }
        _ => return None,
    })
}

/// What an agent asks of someone who has none yet.
pub fn needs(id: &str) -> Option<&'static str> {
    Some(match id {
        "claude" => "Needs a paid Claude plan",
        "codex" => "Needs a ChatGPT account",
        "antigravity" => "Needs a Google account",
        "opencode" => "Free to start, no account",
        "copilot" => "Needs a GitHub account",
        _ => return None,
    })
}

/// It answers without an account or a plan.
pub fn starts_free(id: &str) -> bool {
    id == "opencode"
}

/// What to do about an install that came to nothing, from what its installer wrote.
pub fn why(said: &str) -> &'static str {
    let said = said.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| said.contains(word));
    // Its download had nowhere to go. curl says no more than that, and it's not the connection.
    let unwritten = says(&["curl: (23)"]);
    let offline = "Molly couldn’t download it. Check your internet connection, then try again.";
    match () {
        _ if says(&["no space left on device", "not enough space on the disk"]) => {
            "This computer’s disk is full. Make some room, then try again."
        }
        // Both downloaders name themselves before what went wrong.
        _ if !unwritten
            && says(&[
                "curl: (",
                "invoke-restmethod",
                "irm :",
                "could not resolve host",
                "network is unreachable",
                "timed out",
            ]) =>
        {
            offline
        }
        _ if says(&["permission denied", "access is denied", "operation not permitted"]) => {
            "This computer didn’t allow it. Its guide may say what to do."
        }
        _ if unwritten => "Molly couldn’t save the download. Make some room on this computer, then try again.",
        // An installer that keeps its downloader quiet says it in its own words.
        _ if says(&["failed to fetch", "failed to resolve the latest", "could not fetch", "download failed"]) => {
            offline
        }
        _ => "Its installer stopped early. Try again, or choose another agent.",
    }
}

/// How far an install is, from the last share its installer wrote: `■■■･･･  52%`.
pub fn progress(said: &str) -> Option<u8> {
    let before = &said[..said.rfind('%')?];
    let digits = before.len() - before.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.').len();
    let share = before[before.len() - digits..].split('.').next()?.parse().ok()?;
    (share <= 100).then_some(share)
}

/// What to say while an installer that hasn't ended stands still, on one line as what it takes the
/// place of. A row has room for the second half.
pub const SLOW: [&str; 2] = ["Taking longer than usual.", "Check your internet connection"];

pub const NO_TERMINAL: &str = "Molly couldn’t open a terminal for it. Its guide has the steps.";

/// The program that installs `id`, or why it can't run here. `None` where only its guide helps.
pub fn program(id: &str) -> Option<Result<(String, Vec<String>), &'static str>> {
    let line = command(id, cfg!(windows))?;
    if cfg!(unix) && !cfg!(test) {
        let find = crate::agent::tool_finder();
        if find("curl").is_none() {
            return Some(Err(get_curl(|tool| find(tool).is_some())));
        }
    }
    Some(Ok(run(line, crate::agent::agent_path(), cfg!(windows))))
}

/// How to get curl, which some systems come without, with the installer this one has.
fn get_curl(has: impl Fn(&str) -> bool) -> &'static str {
    match () {
        _ if has("apt") => "It needs a program called curl. Run “sudo apt install curl” in a terminal, then try again.",
        _ if has("dnf") => "It needs a program called curl. Run “sudo dnf install curl” in a terminal, then try again.",
        _ if has("pacman") => {
            "It needs a program called curl. Run “sudo pacman -S curl” in a terminal, then try again."
        }
        _ if has("zypper") => {
            "It needs a program called curl. Run “sudo zypper install curl” in a terminal, then try again."
        }
        _ => "It needs a program called curl. Install that first, then try again.",
    }
}

/// Runs `line` as its maker's page has it typed, after showing it as a shell would.
fn run(line: &str, path: Option<String>, windows: bool) -> (String, Vec<String>) {
    if windows {
        // `|` and `;` are PowerShell's own here: no other shell reads the line before it.
        // Windows PowerShell draws a download's progress so often that a large one takes minutes more.
        let line = format!("$env:CODEX_NON_INTERACTIVE='1'; $ProgressPreference='SilentlyContinue'; {line}");
        return (
            "powershell.exe".to_owned(),
            ["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &line].map(str::to_owned).into(),
        );
    }
    let mut args: Vec<String> = path.map(|path| format!("PATH={path}")).into_iter().collect();
    // Its questions, such as starting Codex now, would wait in a terminal nobody has open.
    args.push("CODEX_NON_INTERACTIVE=1".to_owned());
    args.extend(["/bin/sh", "-c", r#"printf '$ %s\n\n' "$1"; eval "$1""#, "sh", line].map(str::to_owned));
    ("/usr/bin/env".to_owned(), args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_agent_molly_installs_has_a_guide_too() {
        for p in crate::agent::PROVIDERS {
            for windows in [false, true] {
                let Some(line) = command(p.id, windows) else { continue };
                assert!(guide(p.id).is_some(), "{}", p.id);
                assert_eq!(line.contains("irm https://") || line.contains("irm ('https://"), windows, "{line}");
                assert_eq!(line.starts_with("curl -fsSL https://"), !windows, "{line}");
                assert!(!line.contains('"'), "{line}");
            }
        }
    }

    /// The one setup leads with has to install itself everywhere.
    #[test]
    fn a_free_agent_installs_with_one_press_on_every_system() {
        let free: Vec<_> = crate::agent::PROVIDERS.iter().filter(|p| starts_free(p.id)).collect();
        assert!(!free.is_empty());
        for p in free {
            for windows in [false, true] {
                assert!(command(p.id, windows).is_some(), "{}, windows: {windows}", p.id);
            }
        }
    }

    #[test]
    fn an_install_is_as_far_as_its_installer_last_said() {
        for (said, share) in [
            ("■■■■■■■■■■■■■■■･･･････････････  33%", Some(33)),
            (" 12%\n######      41.7%", Some(41)),
            ("Installing opencode version: 2.6.7", None),
            ("100% of what 640% was", None),
            ("% Total    % Received", None),
        ] {
            assert_eq!(progress(said), share, "{said}");
        }
    }

    #[test]
    fn a_failed_install_says_what_to_do_about_it() {
        for (said, start) in [
            (
                "$ curl -fsSL https://a.example/i.sh | sh\n\ncurl: (6) Could not resolve host: a.example",
                "Molly couldn’t download it.",
            ),
            ("irm : The remote name could not be resolved: 'a.example'", "Molly couldn’t download it."),
            (
                "curl: (23) Failure writing output\nwrite error: No space left on device",
                "This computer’s disk is full.",
            ),
            (
                "curl: (23) Failure writing output to destination\nCould not write the download to /tmp/a.",
                "Molly couldn’t save the download.",
            ),
            ("sh: /tmp/a: Permission denied\ncurl: (23) Failure writing output", "This computer didn’t allow it."),
            ("Failed to fetch version information", "Molly couldn’t download it."),
            ("Failed to fetch package information", "Molly couldn’t download it."),
            ("Failed to resolve the latest Codex release version.", "Molly couldn’t download it."),
            ("Could not fetch GitHub release metadata for Codex latest.", "Molly couldn’t download it."),
            ("sh: /tmp/a: Permission denied\nDownload failed", "This computer didn’t allow it."),
            // It went on from another place after this.
            (
                "Could not download or verify https://a.example/x; retrying\nBad checksum",
                "Its installer stopped early.",
            ),
            ("Download failed", "Molly couldn’t download it."),
            ("mkdir: cannot create directory '/opt/a': Permission denied", "This computer didn’t allow it."),
            ("Unsupported architecture: riscv64", "Its installer stopped early."),
            ("", "Its installer stopped early."),
        ] {
            assert!(why(said).starts_with(start), "{said}: {}", why(said));
        }
    }

    #[test]
    fn someone_without_curl_is_told_how_to_get_it_on_their_system() {
        for (tool, line) in [
            ("apt", "“sudo apt install curl”"),
            ("dnf", "“sudo dnf install curl”"),
            ("pacman", "“sudo pacman -S curl”"),
            ("zypper", "“sudo zypper install curl”"),
        ] {
            let said = get_curl(|has| has == tool);
            assert!(said.contains(line) && said.ends_with("then try again."), "{said}");
        }
        assert!(get_curl(|_| false).contains("Install that first"));
    }

    #[test]
    fn powershell_reads_the_whole_command() {
        let (program, args) = run("irm https://a.example/i.ps1 | iex", None, true);
        assert_eq!((program.as_str(), args[3].as_str()), ("powershell.exe", "-Command"));
        assert!(args[4].ends_with("; irm https://a.example/i.ps1 | iex"));
    }

    #[cfg(unix)]
    #[test]
    fn a_command_is_shown_then_run_with_the_tools_path() {
        let (program, args) =
            run("echo \"it's $PATH\" | cat; echo $CODEX_NON_INTERACTIVE", Some("/usr/bin:/bin".into()), false);
        let out = std::process::Command::new(program).args(args).output().unwrap();
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            "$ echo \"it's $PATH\" | cat; echo $CODEX_NON_INTERACTIVE\n\nit's /usr/bin:/bin\n1\n"
        );
    }
}
