# Release checklist

How a Molly build is packaged, checked and smoke-tested before it goes out on this repository's [releases](https://github.com/trymolly-ai/molly/releases). Current builds are signed ad hoc, without a Developer ID or notarization. macOS may require approval again for each replacement under System Settings > Privacy & Security > Open Anyway.

## Make a release

1. Set the version in `Cargo.toml` and `Cargo.lock`, write what's new in `docs/release-notes/X.Y.Z.md`, and wait for
   **Checks** to pass on `main`.
2. In the Actions tab, open **Release** and press **Run workflow** on `main`. It builds Molly for macOS, Windows and
   Linux, installs and tries each build on a fresh machine, waits for **Checks** to pass on the same commit, then makes
   a draft release with the files and `SHA256SUMS.txt`. Only people who can change this repository see a draft.
3. Try the draft's files (see Manual smoke), finish its page and press **Publish release**, which also makes the
   `vX.Y.Z` tag.
4. Set `published` and the digests in `scripts/verify-app.sh` (two) and `scripts/verify-windows.ps1` (one) to this
   release's, so the next one is tried as an update from it.

Running it again before publishing replaces the draft's files. On another branch it makes no draft and keeps the files
with the run. Everything runs on GitHub's standard machines, which are free while the repository is public.

Molly 0.2.1 for Mac from before this repository was public, and everything older, looks for updates in
`ChloeVPin/Molly-releases`. The first release after 0.2.1 has to be published there too, with the DMGs and also the
ZIPs and `molly-manual-mac.yml` from the run's `mac` files, for 0.1. That version looks here from then on. Leave it
as that repository's latest release, and leave the repository in place, so a copy opened much later still finds its way.

## Updates on macOS

Molly checks the latest public release on launch and every six hours. Publish a
stable `vX.Y.Z` tag and keep the packager's DMG filenames unchanged. Confirm
the GitHub releases API reports `size` and `digest` (`sha256:...`) for each
architecture. Compare those digests with the local `SHA256SUMS.txt` before
publishing. A release without a matching artifact still links to GitHub.

When a release is out, an update key with a small dot appears beside Help in
the sidebar. It opens the update window: download (automatic by default,
under Settings > General), progress, then Install and restart. Molly
streams the matching DMG to its cache, checks size and SHA-256 against the
release, and keeps it quarantined. Nothing restarts on its own: Install and
restart waits for a press, names chats still working and asks again before
stopping them. It mounts the DMG read-only, checks the app's bundle
identifier and version, copies it beside the running copy, swaps the two
and relaunches. Quarantine is kept, so an unsigned build may need approving
again. A copy that can't replace itself (run from source, or a read-only
folder) offers the disk image in Finder instead.
Test both a new install and an upgrade from the last public version.

## Build and verify

```sh
scripts/build-engine.sh out/engine-arm64
scripts/package-app.sh --version X.Y.Z --engine-app "out/engine-arm64/Molly Browser Engine.app" out
scripts/verify-app.sh out
```

`package-app.sh` refuses to build unless `--version` matches `Cargo.toml`, `cargo test` passes, the release build has no warnings and every shipped crate's licence is on the allowlist in `crates/third-party-notices`. `verify-app.sh` checks each zip and DMG (arch, macOS 13.0 minimum, signature, Info.plist, version, `THIRD-PARTY-NOTICES.txt`, checksums), then launches this Mac's build with an empty data folder, quits it and checks nothing it started is left running.

Build the engine on the matching architecture using CMake and Ninja. For Intel releases also
pass `--engine-app-x64` with an Intel engine and install Rust's `x86_64-apple-darwin` target.
The packager stages the engine under `Molly.app/Contents/Frameworks`, retaining CEF credits,
its license and third-party notices. It signs CEF and the helper apps before the engine and Molly;
when using Developer ID, sign with hardened runtime and notarize the final DMG.

The verifier also checks the nested signature, architecture and notices in the ZIP and DMG.

On a Mac and on Windows the verifiers also update the published Molly to the new build. They download it from its
release, compare it with the digest written in the script, have it save a chat and a cookie, and replace it while it's
open. Then the new one has to open, load a page and still have both. What this can't show:

- the update window itself, and Molly's own download: the published Molly only takes files from a release page. The
  scripts do the steps after that, on a Mac as a copy of what `src/update_install.rs` does.
- a Mac app signed with a Developer ID, whose cookies are locked with a key from the keychain. Builds signed ad hoc
  use a fixed key.
- what macOS and SmartScreen ask about a download. GitHub's machines may be set up not to ask, and the scripts
  download without the mark a web browser leaves. If macOS holds the new app back, the script notes it and clears
  the mark, as Open Anyway would.
- that the chat looks right on screen: on a Mac only its files are checked. Windows also leaves a picture.
On the native architecture it uses Python 3 to serve a loopback-only test page, opens it
through the bundled engine with a fresh scratch profile and checks that the engine and its
helpers quit. The engine updates with Molly and doesn't download on first use. For a build
without an engine, use `--no-browser`.

## Windows and Linux

| File | Built by | Checked by |
| --- | --- | --- |
| `Molly-X.Y.Z-linux-x64.tar.gz`, `-linux-arm64.tar.gz` | `scripts/package-linux.sh out` on that kind of Linux machine | `scripts/verify-linux.sh <file>` |
| `Molly-X.Y.Z-windows-x64-setup.exe` | `scripts/package-windows.sh --engine-app <folder> out` on a Mac or Linux, with the browser engine `scripts/build-engine.sh` builds on Windows | `scripts/verify-windows.ps1 <file>` on Windows |

Keep the file names: Molly looks for exactly these in the latest release, checks size and SHA-256 as on macOS, and
installs over itself when asked. A release without one still links to its page. On Linux only a copy installed with
`install.sh` replaces itself, on Windows only one the installer put in `%LOCALAPPDATA%\Programs\Molly`.

The Linux app is built for glibc 2.35, so it runs on Ubuntu 22.04, Debian 12, Fedora 36 and later. The Windows
installer isn't signed. Windows may show "Windows protected your PC" the first time; people choose More info, then
Run anyway. Molly needs Windows 10 version 1803 or newer.

## Manual smoke

Run on a Mac with macOS 13 and one with the current macOS, each without Molly installed:

1. Download the DMG from the draft release and drag Molly to Applications.
2. Open it, then allow it under System Settings > Privacy & Security > Open Anyway.
3. First launch: Molly's setup opens and ends on a new chat, and in Settings > General, Molly's version, then Open-source licenses, opens the notices.
4. Set up one coding agent and send it a message.
5. Open the Browser tab: the bundled engine starts and loads a page without installing anything.
6. Quit Molly: Activity Monitor shows no Molly, agent or engine process.

| Version | macOS | Mac | Date | Result |
| --- | --- | --- | --- | --- |
| | 13 | | | |
| | current | | | |
