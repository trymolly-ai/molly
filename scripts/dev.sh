#!/usr/bin/env bash
# The loop for changing Molly: see a change, test it, then run everything once before a pull request.
# macOS, Linux and Git Bash on Windows.
#
#   scripts/dev.sh setup                       Linux: install what the build needs
#   scripts/dev.sh look board pr-detail        build, then draw those scenes into shots/ (no window)
#   scripts/dev.sh look board -- --theme light the same, with any of Rune's own flags (`molly --help`)
#   scripts/dev.sh scenes [text]               the scenes there are, or those whose name has `text`
#   scripts/dev.sh test [text ...]             Molly's tests, or those whose path has any `text`
#   scripts/dev.sh speed [text]                times what people do most in a release build, or the steps with `text`
#   scripts/dev.sh lint                        the formatting, and what Clippy finds in the code
#   scripts/dev.sh full [1 or 2]               every test in the workspace, and no warnings; or a half
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

# Molly's own crates unoptimised, as the tests build them: an edit is ready in about 10 seconds, not
# 25 to 45. A plain `cargo build` is still the smooth one to use at a desktop.
export CARGO_PROFILE_DEV_OPT_LEVEL=0

say() { printf '%s\n' "$*" >&2; }

# Root may read and write anything, so tests about locked files fail as root (the usual user in a
# container). There, cargo runs without that one power.
as_user() {
  if [ "$(uname -s)" = Linux ] && [ "$(id -u)" = 0 ] && command -v setpriv >/dev/null; then
    setpriv --bounding-set=-dac_override,-dac_read_search "$@"
  else
    "$@"
  fi
}

setup() {
  if [ "$(uname -s)" != Linux ]; then
    say "Only Linux needs packages. Here, install Rust from https://rustup.rs."
    return
  fi
  if ! command -v apt-get >/dev/null; then
    say "No apt-get here. Install your system's versions of the packages listed in scripts/dev.sh."
    return 1
  fi
  local root=()
  [ "$(id -u)" = 0 ] || root=(sudo)
  # A machine may have its own zshrc: keep it, since apt would stop to ask.
  # zsh and fish are for the tests of their shell integration, mesa for drawing without a GPU.
  "${root[@]}" apt-get update -qq
  "${root[@]}" env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
    -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold \
    build-essential cmake pkg-config libasound2-dev libdbus-1-dev libegl-dev libgbm-dev libgtk-3-dev \
    libudev-dev libvulkan-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev mesa-vulkan-drivers \
    fish zsh
}

# Builds Molly and sets `molly` to where cargo put it (`CARGO_TARGET_DIR` may move it).
build() {
  molly=$(cargo build --message-format=json-render-diagnostics |
    sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -1)
  molly=${molly//\\\\/\/}
}

look() {
  local scenes=() scene work drawing=0 failed=0
  while [ $# -gt 0 ] && [ "$1" != -- ]; do scenes+=("$1"); shift; done
  [ $# -eq 0 ] || shift
  [ ${#scenes[@]} -gt 0 ] || { say "Name a scene. scripts/dev.sh scenes lists them."; return 2; }
  build
  mkdir -p shots
  work=$(mktemp -d)
  # A data folder of its own for each picture, so none shows or changes the real Molly's.
  for scene in "${scenes[@]}"; do
    rm -f "shots/$scene.png"
    RUNE_DIRS_ROOT="$work/$scene" "$molly" --scene "$scene" --settle "$@" --snap "shots/$scene.png" \
      >"$work/$scene.log" 2>&1 &
    # A few at a time: each draws on the processor where there's no GPU.
    drawing=$((drawing + 1))
    if [ $((drawing % 4)) -eq 0 ]; then wait; fi
  done
  wait
  for scene in "${scenes[@]}"; do
    if [ -f "shots/$scene.png" ]; then echo "shots/$scene.png"; else
      failed=1
      say "$scene wasn't drawn:"
      cat "$work/$scene.log" >&2
    fi
  done
  rm -rf "$work"
  return $failed
}

# Checks runs the tests on two machines where that's sooner. The first half is every test with one of
# these in its path, mostly those that run Git. The second is every test with none of them, so each test
# is in one half, a new one too. They take about as long as each other on Windows.
halves=(agent checkpoints copy_back git_ worktrees)

full() {
  local log word only=() build=(--bins --tests)
  case ${1:-} in
    '') ;;
    1) only=("${halves[@]}") build=(--tests) ;;
    2) for word in "${halves[@]}"; do only+=(--skip "$word"); done ;;
    *) say "The halves are 1 and 2."; return 2 ;;
  esac
  log=$(mktemp)
  # Cargo repeats a crate's warnings on every build, so none is missed when nothing was compiled.
  # The app and the tests at once, which is a third sooner than one after the other. The first half has
  # nothing to draw, so it leaves the app out.
  { cargo build --workspace "${build[@]}" && cargo test --workspace --no-run; } 2>&1 | tee "$log"
  if grep -q '^warning' "$log"; then
    say "The build has warnings; Molly's has none."
    return 1
  fi
  rm -f "$log"
  as_user cargo test --workspace --no-fail-fast -- ${only[@]+"${only[@]}"}
}

# Everything in the workspace. The browser's engine is a workspace of its own and isn't held to this yet.
lint() {
  local crates=(-p molly -p third-party-notices -p browser -p browser-shared -p safe-download)
  cargo fmt --check "${crates[@]}" || { say "Run: cargo fmt ${crates[*]}"; return 1; }
  cargo clippy "${crates[@]}" --all-targets --no-deps -- -D warnings
}

command=${1:-}
[ $# -eq 0 ] || shift
case $command in
  setup) setup ;;
  look) look "$@" ;;
  scenes) build; "$molly" --list-scenes | grep -F -- "${1:-}" ;;
  test) as_user cargo test -- "$@" ;;
  speed) MOLLY_SPEED="${1:-}" cargo test --release --bin molly -- --ignored --exact speed_tests::timings --nocapture --test-threads=1 ;;
  lint) lint ;;
  full) full "$@" ;;
  *) sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p;}' "$0" >&2; exit 2 ;;
esac
