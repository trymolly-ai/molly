# Taking part in Molly

Thank you for helping. Small, focused changes are the easiest to say yes to.

## Before you start

- **Found a bug?** Open an issue with what you did, what happened, and your system and Molly version.
- **Want to change how something looks or works?** Open an issue first. Molly stays small on purpose, so it's worth agreeing before you build.
- **Security problem?** Follow [SECURITY.md](SECURITY.md) instead of opening an issue.

## Make a change

1. Fork the repository and branch from `main`.
2. Set up as the [README](README.md#build-it) says.
3. Work in the short loop:

   ```sh
   scripts/dev.sh look timeline   # draws that screen to shots/timeline.png
   scripts/dev.sh test board      # runs the tests with "board" in their path
   ```

4. Before you open the pull request, run every test once:

   ```sh
   cargo fmt -p molly             # tidies the code
   scripts/dev.sh lint            # the formatting, and what Clippy finds
   scripts/dev.sh full            # every test
   ```

   If you changed a crate in `crates`, tidy that one too, as with `cargo fmt -p browser`.

[docs/design.md](docs/design.md) says what Molly should feel like, and has the rules for anything people see. [docs/execution.md](docs/execution.md) explains how chats, agents and accounts work together.

## In the code

| Folder | What's in it |
| --- | --- |
| `src/agent` | starting agents and talking to them |
| `src/pages`, `src/sidebar`, `src/overlays` | the chat and settings, the list of chats, and what opens over them |
| `src/board`, `src/design` | the board, and the live designs on it |
| `src/state.rs`, `src/store.rs` | what Molly knows while it runs, and how it's saved |
| `crates/browser` | the in-app browser: its engine's start and end, its tabs, and the pages they show |
| `crates/browser-engine` | the program that holds Chromium for it, a workspace of its own: run Cargo in that folder |
| `crates/browser-shared` | what those two agree on: their messages, and what a page may load |
| `crates/safe-download`, `crates/third-party-notices` | what checks downloads and licenses |
| `vendor` | the parts of [Rune](https://github.com/anomalyco/rune) that Molly changed |

Every file in `src` opens with a line on what it does.

- Molly has to work on macOS, Windows and Linux. Start other programs with `crate::desktop::command`, open files and links through `src/desktop.rs`, and write shortcut names through `src/keys.rs`.
- Colors, shadows and corner sizes live in `src/theme.rs`, movement in `src/motion.rs`, tooltips in `src/tips.rs` and icons in `src/icons.rs`. Use what's there before adding more.
- Neither the build nor Clippy has any warnings. Please keep it that way.
- When a test fails, find out whether Molly or the test is wrong, and fix that one.
- To draw a new screen with `scripts/dev.sh look`, add a scene in `src/main.rs`.

## The pull request

- Say what changes for the person using Molly, and why.
- For anything people can see, add a before and after picture, in light and dark.
- Say which systems you ran it on, and which you only compiled for.

A maintainer has to approve the first automatic checks on a new contributor's pull request, so they may not start right away.

By contributing, you agree that your work is shared under Molly's license, the [GPL, version 3](LICENSE).
