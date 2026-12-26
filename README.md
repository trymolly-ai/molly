<img src="packaging/Molly-256.png" alt="" width="72">

# Molly

A calm desktop app for working with AI coding agents. Molly runs the agents you already have, side by side, on your own computer. It's written in Rust and drawn with [Rune](https://github.com/anomalyco/rune), so there's no web page inside the window.

**[Download for Mac, Windows or Linux](https://github.com/trymolly-ai/molly/releases/latest)** · [Website](https://trymollyai.com) · [Discord](https://discord.gg/SW83FxMm6J)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/chat-dark.webp">
  <img src="docs/images/chat-light.webp" alt="A chat in Molly. The agent explains a change, and Molly asks before it runs a command." width="830">
</picture>

## What it does

- **Use the agents you have.** Claude Code, Codex, OpenCode, Copilot CLI, Antigravity and others, with the sign-ins they already use.
- **Run several at once.** Put chats next to each other, or give each one its own copy of the project so they don't get in each other's way.
- **Stay in charge.** Molly asks before an agent does something you haven't allowed.
- **See what changed.** Read changes line by line, undo them, commit, and open pull requests without leaving the chat.
- **Think on a board.** Keep notes, chats and live designs next to each other, where you and your agents can both work on them.

<img src="docs/images/board.webp" alt="A board in Molly with notes, a picture, a small pricing calculator and four chats." width="830">

## Where it runs

- **macOS** 13 or later, on Apple silicon and Intel. Molly isn't notarized by Apple yet, so macOS may block the first launch. [How to open it](https://support.apple.com/en-us/102445)
- **Windows** 10 or later. The installer isn't signed yet, so Windows may stop it: choose **More info**, then **Run anyway**.
- **Linux**, x64 and ARM: Ubuntu 22.04, Debian 12, Fedora 36 or later. Unpack the archive and run `./install.sh`.

## Build it

Install [Rust](https://rustup.rs), then:

```sh
scripts/dev.sh setup   # Linux only: installs the packages the build needs (apt)
cargo run
```

The first build takes a while. The in-app browser is a separate program, and Molly runs without it. To build it too, install CMake and Ninja, then run `scripts/build-engine.sh`.

## Take part

Bug reports, ideas and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) says how to start. Found a security problem? Please report it privately, as [SECURITY.md](SECURITY.md) describes.

## License

Molly is free software under the [GNU General Public License, version 3](LICENSE). You may use, change and share it. If you share a changed version, share its code under the same license.

Some parts come from other projects and keep their own licenses: the [browser crates](crates/LICENSE-opencode-rune) from opencode-rune, the [Rune](https://github.com/anomalyco/rune) crates in `vendor/`, the [Geist Mono font](packaging/fonts/GeistMono-LICENSE.txt) and the [background paintings](packaging/backgrounds/NOTICE.md).

The names and logos of the agents belong to their makers. The license covers Molly's code, not those, nor Molly's own name and logo.
