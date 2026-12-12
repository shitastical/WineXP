# WineXP coding standard

This document is normative. Every change to this repository is expected to
follow it. `cargo fmt --check`, `cargo clippy`, and `./scripts/check-style.sh`
are the mechanical half of that expectation; the rest is reviewed by a human.

The goal is not decoration. WineXP is a UI-heavy desktop environment where a
single `ui` function can easily grow to hundreds of lines of nested layout
code. That is exactly the shape this standard exists to prevent: a reader
should be able to follow any file top to bottom, like a book.

If a rule here blocks a genuine need, change the rule in the same pull request
and explain why. Do not quietly break it.

---

## 1. Module layout

```
src/
  main.rs        entry point and the update CLI
  core/          session state: app lifecycle, window manager, settings, accounts
  ui/            theme tokens, fonts, assets, and shared chrome (menus, taskbar,
                 Start menu, modal dialogs, balloon tips, icons)
  platform/      host integration: Wine C:\ bridge, host info, sound, browser
                 snapshots, install layout, self-update engine
  apps/          one module per XP application
  screens/       full-screen phases: boot, login, OOBE, install, updates
```

Dependency direction is strictly one-way:

```
main -> screens -> apps -> core -> ui
                   \-> platform -> (std only)
```

- `ui` never imports `core`, `apps`, or `screens`. It draws what it is given.
- `platform` never imports `ui`, `apps`, or `screens`. It performs I/O and
  returns data or a `Result`.
- `apps` may use `core` and `ui`; it reaches the filesystem only through
  `platform::vfs` and `platform::wine`.
- A new top-level module requires a one-line justification in the pull request;
  prefer extending an existing layer.

Every module directory has a `mod.rs` whose `//!` block states what belongs
there and what does not.

## 2. Function shape

A function is a paragraph. It should do one named thing, at one level of
detail, and read top to bottom without backtracking.

Hard limits:

- **60 lines.** `clippy::too_many_lines`, threshold in `clippy.toml`. Clippy
  leaves this lint off by default, so today it is a review rule rather than a
  gate; `docs/STYLE.md` §10 lists the functions that still exceed it.
- **4 indentation levels** (16 spaces). Enforced by `check-style.sh`.
- **Cognitive complexity 15.** `clippy::cognitive_complexity`, threshold in
  `clippy.toml`. Measured, not gated, for the same reason as the line limit.
- **6 parameters.** Enforced by `clippy::too_many_arguments`, which the default
  build does run.

How to stay inside those limits:

1. **Guard clauses early.** Handle the exceptional case, return, and keep the
   happy path at one indentation level.
2. **Extract instead of indent.** Any time you would write a fourth level of
   nesting, that inner block is asking to be a function with a name. "Draw the
   address bar", "apply the pending edit", "poll the update file" are names.
3. **One layer of abstraction per function.** A function that paints the title
   bar should not also decide which window is active, and vice versa.
4. **No nested `fn` definitions** inside another function. Nested functions
   hide state and make the outer function impossible to skim. Hoist to module
   level with a private name. (Closures passed to iterators are fine; a named
   `fn` inside a `fn` is not.)
5. **No `match` inside `match` inside `if`.** Flatten to a named function per
   arm, or use a dispatch table.
6. **Batch UI state into a struct** rather than threading six `&mut` locals
   through every helper.

The test for "too long" is not the line number, it is the reader: if a person
must scroll back to remember what the current block is doing, split it.

## 3. Documentation notation

Every function, method, type, trait, and constant carries a `///` doc block.
Module files start with `//!`. This is enforced by `check-style.sh`.

The standard shape for a non-trivial function:

```rust
/// Draws the Address bar and reports the navigation the user requested.
///
/// Exists because Explorer, My Computer, and Internet Explorer all present the
/// same bar but own different history stacks; keeping the widget here lets each
/// app pass only what it knows.
///
/// # Arguments
///
/// * `address` - the text currently shown in the editable field.
/// * `busy` - when true, the Go button is drawn disabled.
///
/// # Returns
///
/// The URL the user committed, or `None` while they are still typing.
///
/// # Side effects
///
/// None. The caller owns navigation.
fn address_bar(...) -> Option<String>
```

Rules for the text:

- **First line**: one sentence, imperative mood, ends with a period. It is what
  the item *is*.
- **Second paragraph (optional but wanted)**: why the item exists, what would
  break without it, or the decision behind it. This is the "notation" that
  keeps a future reader from deleting something subtle.
- **`# Arguments` / `# Returns` / `# Panics` / `# Side effects`** for anything
  non-obvious. Skip a section when it would only restate the signature; do not
  write `/// # Arguments\n/// * `x` - the x.`
- **`# Invariants`** where a struct or function depends on state that is not
  expressible in the type (draw order, focus ownership, prefix validity).
- Cross-reference with intra-doc links: [`crate::platform::vfs`].

Comments inside functions explain *why*, never *what*. Delete any comment that
narrates the next line. Never leave commented-out code; git remembers it.

Do not restate Windows XP trivia in a comment when the code already says it.
Do record it when the number is non-obvious and load-bearing: a hue, a pixel
offset, a measured latency.

## 4. Naming

- Types: `UpperCamelCase`, whole words. `SndVol` only where XP's own name is
  that (`sndvol32`).
- Functions: verb phrases. `draw_`, `handle_`, `apply_`, `load_`, `save_`,
  `parse_`, `resolve_`, `spawn_`.
- Predicates: `is_`, `has_`, `can_`, `should_`.
- No abbreviations except established ones (`ctx`, `ui`, `rect`, `vfs`,
  `win`). `mgmt`, `dlg`, `btn`, `tmp`, `calc` are not established; write
  `management`, `dialog`, `button`, `scratch`, `compute`.
- A function whose name contains `and` usually wants to be two functions.
- Do not encode the type in the name (`btn_rect`), encode the role
  (`close_button_rect`).

## 5. Error handling

- Fallible work returns `Result<T, E>` with a domain error type that has a
  `Display` impl written for a user, not for a developer.
- No `unwrap()` or `expect()` in `core`, `platform`, `apps`, or `screens`
  outside `#[cfg(test)]`. `main` may `unwrap` only where the panic message
  names the invariant that failed at startup.
- Never report success for an operation that did not happen. If a dialog
  button cannot perform its action, it is disabled or it reports why.
- Degrade, do not crash: a missing preview, an unavailable browser helper, or a
  corrupt settings file must leave the shell usable.
- Log actionable diagnostics through the existing diagnostics surfaces
  (`--doctor`, `--update-log`), not `println!` scattered through UI code.

## 6. UI conventions

- Colours, metrics, and gradients come from [`crate::ui::theme`]. A raw
  `Color32::from_rgb(...)` in a screen is a smell unless it is a one-off asset
  tint; if it repeats, it belongs in the theme.
- Layout uses [`crate::apps::place`] for absolute-positioned children; do not
  hand-roll `UiBuilder` chains per app.
- Every app implements `XpApp` and receives an `AppCtx`. An app must not reach
  into global state; if it needs new data, add a field to `AppCtx` and document
  its ownership there.
- A window's own title comes from `XpApp::title`; never mutate the caption from
  inside `ui`.
- Painting order is back to front within a function, and functions are called
  in painting order. Do not draw a background after its content.

## 7. State and persistence

- Everything persisted lives under the per-user data directory resolved by
  [`crate::platform::setup`]; never write beside the binary.
- Settings and accounts load once at startup and save through an atomic
  write-temp-then-rename helper. Never write a partially serialised file.
- New persisted fields carry a default so older files keep loading. Removing a
  field is a migration, not a deletion.
- Anything that touches the Wine prefix goes through [`crate::platform::vfs`]
  or [`crate::platform::wine`]; those modules are the only ones allowed to know
  how a prefix is laid out.

## 8. Tests

- Pure logic gets in-file `#[cfg(test)]` tests next to the code.
- Filesystem, install, and update behaviour gets an integration test under
  `tests/`, using a temporary `HOME`, `XDG_*` and `WINEPREFIX`. Never let a
  test touch the real profile.
- A test name states the behaviour: `recycle_restores_original_name`, not
  `test_recycle_2`.
- Bug fixes add the failing test first where the behaviour is testable.
- A UI change that cannot be tested must say in the pull request how it was
  checked, and what was not checked.

## 9. Dependencies

- Adding a crate requires justification in the pull request: what it replaces,
  its maintenance state, and its licence. Prefer the standard library and what
  is already in `Cargo.toml`.
- Keep `#![forbid(unsafe_code)]` in `main.rs`. It is not negotiable.

## 10. Formatting and review checklist

Before requesting review:

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
./scripts/check-style.sh
cargo test
```

The four commands above are what CI runs. A pull request that fails any of them
is not reviewable.

Two of the §2 limits are measured but not yet gated, because clippy leaves
those lints off by default. Nothing in this repository should grow them:

```sh
cargo clippy --all-targets -- -W clippy::too_many_lines
cargo clippy --all-targets -- -W clippy::cognitive_complexity
```

Until the existing findings are split, the line limit is a review rule: do not
add a function over 60 lines, and split one when you touch it. Enabling the two
lints in CI is the goal, not a decision to take quietly.

Reviewer checklist:

- [ ] Can each changed function be described in one sentence?
- [ ] Does every new item carry a doc block that says *why* it exists?
- [ ] Is nesting at or below four levels, with guard clauses instead of `else`?
- [ ] Are new strings and colours sourced from theme/asset modules?
- [ ] Does failure surface to the user instead of being swallowed?
- [ ] Do the tests cover the new behaviour, or does the description explain
      the manual check?
