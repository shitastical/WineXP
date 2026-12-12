# Contributing to WineXP

WineXP is a native Rust recreation of the Windows XP desktop for Linux. It is
built with `egui`/`eframe` and talks to a real Wine prefix for filesystem and
program launching.

Read [`docs/STYLE.md`](docs/STYLE.md) before your first change. It is the
normative coding standard; this file covers the workflow around it.

## Ground rules

1. **Do not regress a working workflow.** If your change makes an existing
   action slower, panic, or silently stop working, it is not ready.
2. **No fake success.** A button that cannot perform its action is disabled or
   explains why. "Looks right" is not "works".
3. **`#![forbid(unsafe_code)]` stays.** The crate's safety guarantee is the
   compiler's, not a reviewer's.
4. **Never touch the user's real Wine prefix or `$HOME`.** Development and
   tests use an isolated prefix; see below.
5. **Preserve unrelated work.** Do not reset or reformat files you did not
   change, and do not rewrite history that others may have based work on.

## Getting set up

```sh
cargo build          # debug build
./run.sh --debug     # build and launch
./run.sh --doctor    # environment diagnostics (Wine, browser, paths)
```

Requirements: a Rust toolchain (edition 2021), Wine for the Windows-program
features, and a Python 3 with PyGObject for WebKit-backed browsing. The shell
starts and is usable without the last two; those features report their absence.

## The five minutes before you open a pull request

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
./scripts/check-style.sh
cargo test
```

All four must pass. `check-style.sh` enforces two rules that clippy cannot see:
every function is documented, and no line nests deeper than four levels. The
length and complexity limits come from `clippy.toml`.

## What a good change looks like

- **One vertical slice.** A feature that works end to end — entry point, data,
  persistence, failure path — beats four half-finished screens.
- **Small functions.** If you cannot describe a function in one sentence, it is
  two functions. See `docs/STYLE.md` §2 for the mechanical limits and the
  extraction patterns.
- **Documented intent.** Every function gets a `///` block: what it is, and why
  it exists. The "why" is the part that saves the next reader.
- **Honest failure.** Return `Result`, disable the control, or show the error.
- **A test, or a stated manual check.** New logic gets a test. Anything that
  cannot be tested (a paint routine, a native window) gets a short description
  of what you verified by hand.

## Testing against an isolated profile

Never let a test or a manual experiment write to your real `$HOME` or Wine
prefix:

```sh
export HOME="$(mktemp -d)"
export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share"
export WINEPREFIX="$HOME/prefix"
cargo test
```

Integration tests under `tests/` follow the same rule and clean up after
themselves.

## Commits and pull requests

- Commit messages say *why* the change exists, not which files moved.
  `Restore the address-bar history on focus change` beats `update explorer.rs`.
- One logical change per commit. Formatting-only commits are fine but must not
  carry behaviour changes.
- A pull request description states: what changed, how it was verified, and
  what is still known-broken. Name the limitation; do not let a reviewer
  discover it.
- If you must bend a rule in `docs/STYLE.md`, update the rule in the same pull
  request and explain the exception.

## Reporting bugs

Include the output of `./run.sh --doctor`, the version from `./run.sh --version`,
your distribution and session type (X11 or Wayland), and the shortest sequence
of clicks or commands that reproduces the problem. If a log exists, attach
`target/launcher/latest.log`.
