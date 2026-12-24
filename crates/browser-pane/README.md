# browser-pane

Molly's in-app Chromium browser: a Rune element that draws pages from the out-of-process CEF engine in `crates/browser-engine`. The two talk over a local Unix socket, and on macOS the frames arrive as IOSurfaces.

## Install

The macOS release ships the engine inside `Molly.app/Contents/Frameworks`. Molly
prefers that copy over a per-user install and updates it along with the app; browser
profiles remain in Molly's data folder. See [the release checklist](../../docs/release.md).

For development, build the engine and install it where Molly looks for it on this Mac:

```sh
crates/browser-engine/scripts/install-local.sh
```

For builds without a bundled engine that still need a download, package it, host both files
side by side, then build Molly with the two variables the script prints:

```sh
crates/browser-engine/scripts/package-molly.sh <out-dir> <index-url>
MOLLY_BROWSER_ENGINE_SOURCE=<index-url> MOLLY_BROWSER_ENGINE_TRUST=sha256:<hex> cargo build --release
```

Molly then downloads the zip on first use, checks its SHA-256 and runs nothing else. The engine is ad hoc signed unless `MAC_APP_SIGN` names a Developer ID identity when you package it. Set `MOLLY_TEAM_ID` to that identity's team at the same time so saved sign-ins are encrypted in the keychain.

## Usage

Open the right rail in a chat and choose Browser. Two ignored tests drive the real engine:

```sh
cargo test real_page -- --ignored
cargo test fresh_install -- --ignored
```

`fresh_install` needs `RUNE_DIRS_ROOT`, `MOLLY_BROWSER_ENGINE_SOURCE` and `MOLLY_BROWSER_ENGINE_TRUST` pointing at a package from `package-molly.sh`.

## License

MIT. Adapted from [opencode-rune](https://github.com/anomalyco/opencode-rune). See `crates/LICENSE-opencode-rune`.
